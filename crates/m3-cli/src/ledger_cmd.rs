#![deny(clippy::float_arithmetic)]

//! Local, explicitly requested simulated buys only. No live execution or MCP tools.

use anyhow::{Context, Result, bail, ensure};
use m3_core::{
    Ticker, WorkspacePaths,
    model::parse_decimal_token,
    paper_ledger::{self, PaperBuyRequest},
};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn decimal(flag: &str, raw: &str) -> Result<Decimal> {
    parse_decimal_token(raw).map_err(|e| anyhow::anyhow!("invalid {flag}: {e}"))
}

fn parse_buy(ticker: &str, args: &[String]) -> Result<PaperBuyRequest> {
    let mut flags = BTreeMap::new();
    let (pairs, remainder) = args.as_chunks::<2>();
    ensure!(remainder.is_empty(), "ledger buy requires flag/value pairs");
    for [flag, value] in pairs {
        let flag = flag.as_str();
        ensure!(
            matches!(
                flag,
                "--price" | "--fee" | "--shares" | "--quote-date" | "--idempotency-key"
            ),
            "unknown ledger buy flag {flag}"
        );
        ensure!(
            flags.insert(flag, value.as_str()).is_none(),
            "duplicate flag {flag}"
        );
    }
    let value = |flag: &str| {
        flags
            .get(flag)
            .copied()
            .with_context(|| format!("missing {flag}"))
    };
    let amount = |flag: &str| decimal(flag, value(flag)?);
    Ok(PaperBuyRequest {
        ticker: Ticker::parse(ticker)?,
        shares: amount("--shares")?,
        price: amount("--price")?,
        fee: amount("--fee")?,
        quote_date: value("--quote-date")?.to_owned(),
        idempotency_key: value("--idempotency-key")?.to_owned(),
        missed: false,
    })
}

pub(crate) fn cmd_ledger(paths: &WorkspacePaths, args: &[String]) -> Result<Value> {
    let mut data = match args {
        [cmd, flag, cash] if cmd == "init" && flag == "--cash" => serde_json::to_value(
            paper_ledger::init_paper_ledger(paths, decimal(flag, cash)?)?,
        )?,
        [cmd, ticker, flags @ ..] if cmd == "buy" => {
            serde_json::to_value(paper_ledger::buy_paper(paths, &parse_buy(ticker, flags)?)?)?
        }
        [cmd] if cmd == "reconcile" => {
            serde_json::to_value(paper_ledger::reconcile_paper_ledger(paths)?)?
        }
        _ => bail!(
            "usage: m3 ledger init --cash <USD> | buy <TICKER> --shares <N> --price <USD> --fee <USD> --quote-date <YYYY-MM-DD> --idempotency-key <KEY> | reconcile"
        ),
    };
    data["scope_note"] = json!(paper_ledger::SCOPE_NOTE);
    Ok(json!({"schema_version": 1, "ok": true, "data": data}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use m3_core::{
        market,
        model::PriceSnapshot,
        store,
        understanding::{
            self, ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness,
            UnderstandingLevel,
        },
    };

    #[test]
    fn finite_cash_cli_replays_the_same_event_and_preserves_holdings_on_revocation() -> Result<()> {
        let root = store::atomic_temp_path(&std::env::temp_dir().join("m3-cli-d5"));
        std::fs::create_dir(&root)?;
        let paths = WorkspacePaths::from_root(root);
        let run = |args: &str| {
            let args: Vec<_> = args.split_whitespace().map(String::from).collect();
            crate::run(&paths, &args)
        };
        assert!(run("ledger init --cash 1e-29").is_err());
        assert!(run("ledger init --cash -1").is_err());
        let init = run("ledger init --cash 25.01")?;
        assert!(init["data"]["scope_note"].as_str().unwrap().contains("D5"));
        assert_eq!(init["data"]["initial_cash"], "25.01");
        understanding::confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: Default::default(),
                change_summary: "test fixture".into(),
                evidence_snapshot_id: None,
            },
        )?;
        run("valuation save QHMS --expected-version 0 --willing-price 13 --judgment-version 1")?;
        let now = store::now_ms();
        let quote = PriceSnapshot {
            schema_version: 1,
            symbol: "QHMS".into(),
            price: Decimal::new(125, 1),
            previous_close: None,
            currency: "USD".into(),
            exchange: "TEST".into(),
            market_time_ms: Some(now),
            fetched_at_ms: now,
            source_url: "fixture".into(),
        };
        store::write_json_atomic(&paths.price_path("QHMS"), &quote)?;
        let date = market::trade_date_from_snapshot(&quote).unwrap();
        let buy = format!(
            "ledger buy qhms --shares 2 --fee 0.01 --price 12.50 --quote-date {date} --idempotency-key first"
        );
        assert!(run(&format!("{buy} --shares 1")).is_err());
        assert!(run(&buy.replace("--fee 0.01", "")).is_err());
        assert_eq!(
            run(&buy.replace(&date, "2000-01-01"))
                .unwrap_err()
                .to_string(),
            "NoRetroactiveFill"
        );
        let result = run(&buy)?;
        assert_eq!(result["data"]["current_cash"], "0");
        assert_eq!(result["data"]["duplicate"], false);
        let retry = run(&buy)?;
        assert_eq!(retry["data"]["duplicate"], true);
        assert_eq!(result["data"]["fill"], retry["data"]["fill"]);
        let next = buy.replace("first", "second");
        assert_eq!(run(&next).unwrap_err().to_string(), "InsufficientCash");
        understanding::revoke_understanding(
            &paths,
            "QHMS",
            1,
            JudgmentOrigin::HumanDirect,
            "test withdrawal",
        )?;
        assert_eq!(
            run(&next).unwrap_err().to_string(),
            "IneligibleUnderstanding"
        );
        let ledger = run("ledger reconcile")?;
        assert_eq!(ledger["data"]["current_cash"], "0");
        assert_eq!(ledger["data"]["positions"]["QHMS"]["shares"], "2");
        assert_eq!(ledger["data"]["fills"], json!([result["data"]["fill"]]));
        assert!(!paths.journal_path().exists());
        std::fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[test]
    fn ledger_values_are_not_global_format_switches() {
        for flag in [
            "--cash",
            "--fee",
            "--price",
            "--shares",
            "--quote-date",
            "--idempotency-key",
        ] {
            let args = ["ledger".into(), flag.into(), "--pretty".into()];
            let (format, forwarded) = crate::extract_global_format(&args);
            assert_eq!(format, crate::OutputFormat::Auto);
            assert_eq!(forwarded, args);
        }
    }
}

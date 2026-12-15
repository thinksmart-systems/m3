//! `m3 today` CLI subcommand handlers (`status`, `resolve`).

use anyhow::{Context, Result, bail};
use m3_core::{
    store::{self, WorkspacePaths},
    today_review,
};
use serde_json::json;

const TODAY_USAGE: &str = "usage: m3 today [status | resolve <ITEM_KEY> --action maintain|revise|reject|wait [--ticker <TICKER>] [--note <TEXT>]]";

pub(crate) fn cmd_today(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[] } else { &args[1..] };
    match sub {
        "status" => cmd_today_status(paths, rest),
        "resolve" => cmd_today_resolve(paths, rest),
        _ => bail!("{TODAY_USAGE}"),
    }
}

fn cmd_today_status(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    if let Some(extra) = args.first() {
        bail!("unexpected argument for today status: {extra}");
    }
    let queue = today_review::build_today_review_from_workspace(paths, store::now_ms())?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": queue,
    }))
}

fn cmd_today_resolve(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut item_key: Option<String> = None;
    let mut ticker: Option<String> = None;
    let mut action: Option<String> = None;
    let mut note = String::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ticker" => {
                i += 1;
                ticker = Some(args.get(i).context("--ticker requires a symbol")?.clone());
            }
            "--action" => {
                i += 1;
                action = Some(
                    args.get(i)
                        .context("--action requires maintain|revise|reject|wait")?
                        .clone(),
                );
            }
            "--note" => {
                i += 1;
                note = args.get(i).context("--note requires text")?.clone();
            }
            flag if flag.starts_with('-') => bail!("unknown today resolve flag: {flag}"),
            value if item_key.is_none() => item_key = Some(value.to_owned()),
            extra => bail!("unexpected extra argument for today resolve: {extra}"),
        }
        i += 1;
    }

    let item_key = item_key.context(
        "usage: m3 today resolve <ITEM_KEY> --action maintain|revise|reject|wait [--ticker <TICKER>] [--note <TEXT>]",
    )?;
    let action = action.context("--action maintain|revise|reject|wait is required")?;
    let ticker = match ticker {
        Some(t) => t,
        None => today_review::parse_item_key(&item_key)?.ticker,
    };
    let resolution = today_review::parse_resolution_action(&action, &note)?;
    let record =
        today_review::resolve_today_review_item(paths, &item_key, &ticker, resolution, &note)?;

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "resolution": record,
        }
    }))
}

#[cfg(test)]
mod tests {
    use crate::run;
    use anyhow::{Context, Result};
    use m3_core::{
        store::{self, WorkspacePaths},
        understanding::{
            self, DraftUnderstandingRequest, JudgmentOrigin, OwnershipWillingness,
            SixQuestionNotes, UnderstandingLevel,
        },
    };
    use std::fs;

    #[test]
    fn cli_today_status_and_resolve_persist_across_reload() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "m3-cli-today-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root.clone());
        fs::create_dir_all(&paths.workbench_dir)?;

        // Seed an open P2 research question so `m3 today status` surfaces an item.
        let _ = understanding::save_understanding_draft(
            &paths,
            &DraftUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::NotYet,
                willing_to_own: OwnershipWillingness::Undecided,
                notes: SixQuestionNotes {
                    next_question: Some("Check mature-store renewal rate in Q2 filing".to_owned()),
                    ..SixQuestionNotes::default()
                },
                change_summary: "initial draft".to_owned(),
            },
        )?;

        let status = run(&paths, &["today".into(), "status".into()])?;
        assert_eq!(status["ok"], true);
        // Workspace has no sync_status.json yet, so coverage gap + open question both surface.
        let pending = status["data"]["pending_items"]
            .as_array()
            .context("expected pending_items array")?;
        let open_q = pending
            .iter()
            .find(|item| item["category"] == "open_research_question")
            .context("expected open_research_question item")?;
        let item_key = open_q["item_key"]
            .as_str()
            .context("expected item_key string")?
            .to_owned();

        // Resolve via CLI with `--action wait --note ...`.
        let resolved = run(
            &paths,
            &[
                "today".into(),
                "resolve".into(),
                item_key.clone(),
                "--action".into(),
                "wait".into(),
                "--note".into(),
                "Wait for Q2 10-Q footnote".into(),
            ],
        )?;
        assert_eq!(resolved["ok"], true);
        assert_eq!(resolved["data"]["resolution"]["item_key"], item_key);

        // Reloading `m3 today` shows the resolved item under `resolved_items`, not `pending_items`.
        let after = run(&paths, &["today".into()])?;
        let pending_after = after["data"]["pending_items"]
            .as_array()
            .context("expected pending_items array")?;
        assert!(
            !pending_after
                .iter()
                .any(|item| item["item_key"] == item_key)
        );
        let resolved_after = after["data"]["resolved_items"]
            .as_array()
            .context("expected resolved_items array")?;
        assert!(
            resolved_after
                .iter()
                .any(|item| item["item_key"] == item_key)
        );

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn cli_today_resolve_rejects_wrong_ticker_and_fabricated_key_and_pauses_plan_on_reject()
    -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "m3-cli-today-audit-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root.clone());
        fs::create_dir_all(&paths.workbench_dir)?;

        // Seed QHMS valuation plan (willing=40) + valid cached price=39 -> triggers plan_due item.
        let _ = run(
            &paths,
            &[
                "valuation".into(),
                "save".into(),
                "QHMS".into(),
                "--expected-version".into(),
                "0".into(),
                "--scenario".into(),
                "conservative:3:15".into(),
                "--willing-price".into(),
                "40".into(),
                "--reason".into(),
                "Wait for 40".into(),
            ],
        )?;
        let now = store::now_ms();
        let price_path = paths.price_path("QHMS");
        if let Some(parent) = price_path.parent() {
            fs::create_dir_all(parent)?;
        }
        store::write_json_atomic(
            &price_path,
            &m3_core::model::PriceSnapshot {
                schema_version: 1,
                symbol: "QHMS".to_owned(),
                currency: "USD".to_owned(),
                price: rust_decimal::Decimal::from(39),
                previous_close: None,
                exchange: "NASDAQ".to_owned(),
                market_time_ms: Some(now),
                fetched_at_ms: now,
                source_url: "https://example.test/quote/QHMS".to_owned(),
            },
        )?;

        let status = run(&paths, &["today".into(), "status".into()])?;
        let pending = status["data"]["pending_items"]
            .as_array()
            .context("expected pending_items array")?;
        let plan_item = pending
            .iter()
            .find(|i| i["category"] == "plan_due_or_price_reached" && i["ticker"] == "QHMS")
            .context("expected QHMS plan_due_or_price_reached item")?;
        let item_key = plan_item["item_key"]
            .as_str()
            .context("expected item_key")?
            .to_owned();

        // 1. OTHER attempting to resolve QHMS's item must fail; QHMS item stays pending.
        let wrong_ticker = run(
            &paths,
            &[
                "today".into(),
                "resolve".into(),
                item_key.clone(),
                "--ticker".into(),
                "OTHER".into(),
                "--action".into(),
                "maintain".into(),
            ],
        );
        assert!(wrong_ticker.is_err());

        // 2. Fabricated non-existent item_key must fail.
        let fake_key = run(
            &paths,
            &[
                "today".into(),
                "resolve".into(),
                "plan_due:QHMS:fabricated:rev1:jv0:pv1".into(),
                "--ticker".into(),
                "QHMS".into(),
                "--action".into(),
                "maintain".into(),
            ],
        );
        assert!(fake_key.is_err());

        // 3. Rejecting QHMS's item with correct ticker pauses the waiting plan so `--price 39`
        //    returns `paused_needs_review` instead of `triggered`.
        let rejected = run(
            &paths,
            &[
                "today".into(),
                "resolve".into(),
                item_key,
                "--ticker".into(),
                "QHMS".into(),
                "--action".into(),
                "reject".into(),
                "--note".into(),
                "Maintenance CapEx undermines premise".into(),
            ],
        )?;
        assert_eq!(rejected["ok"], true);

        let val_show = run(
            &paths,
            &[
                "valuation".into(),
                "show".into(),
                "QHMS".into(),
                "--price".into(),
                "39".into(),
            ],
        )?;
        assert_eq!(val_show["data"]["trigger"]["state"], "paused_needs_review");

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }
}

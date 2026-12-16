#![deny(clippy::float_arithmetic)]

//! CLI handler for `m3 compare capital` (P7 4-way opportunity-cost comparison).

use anyhow::{Context, Result, bail, ensure};
use m3_core::{
    WorkspacePaths,
    capital_compare::{CapitalCompareInputFile, CapitalCompareRequest, compare_four_way_capital},
    model::parse_decimal_token,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Dispatches `m3 compare <subcommand> ...`.
pub(crate) fn cmd_compare(paths: &WorkspacePaths, args: &[String]) -> Result<Value> {
    let Some((action, rest)) = args.split_first() else {
        bail!(
            "usage: m3 compare capital --amount <USD> --start <YYYY-MM-DD> --end <YYYY-MM-DD> --plan-a <TICKER> [--plan-a-version <N>] --alt-b <TICKER> [--benchmark SPY] --inputs <PATH>"
        );
    };
    match action.as_str() {
        "capital" => cmd_compare_capital(paths, rest),
        other => bail!("unknown compare subcommand `{other}`; see `m3 help compare`"),
    }
}

fn cmd_compare_capital(paths: &WorkspacePaths, args: &[String]) -> Result<Value> {
    let mut opts = BTreeMap::new();
    let mut iter = args.iter().map(String::as_str);
    while let Some(flag) = iter.next() {
        let val = iter
            .next()
            .with_context(|| format!("missing value for {flag}"))?;
        ensure!(opts.insert(flag, val).is_none(), "duplicate flag {flag}");
    }

    let mut req = |key: &str| opts.remove(key).with_context(|| format!("missing {key}"));
    let amount_raw = req("--amount")?;
    let capital_amount_usd = parse_decimal_token(amount_raw)
        .map_err(|e| anyhow::anyhow!("invalid --amount `{amount_raw}`: {e}"))?;
    let start_date = req("--start")?.to_owned();
    let end_date = req("--end")?.to_owned();
    let plan_a_ticker = req("--plan-a")?.to_owned();
    let alt_b_ticker = req("--alt-b")?.to_owned();
    let inputs_path = req("--inputs")?;
    let plan_a_version = opts
        .remove("--plan-a-version")
        .map(|v| {
            v.parse::<std::num::NonZeroU64>()
                .map(std::num::NonZeroU64::get)
        })
        .transpose()
        .context("--plan-a-version must be a positive integer")?;
    let benchmark_ticker = opts.remove("--benchmark").unwrap_or("SPY").to_owned();
    ensure!(
        opts.is_empty(),
        "unexpected flags: {:?}",
        opts.keys().collect::<Vec<_>>()
    );

    let raw_inputs = std::fs::read_to_string(inputs_path)
        .with_context(|| format!("failed to read --inputs file `{inputs_path}`"))?;
    let inputs: CapitalCompareInputFile = serde_json::from_str(&raw_inputs)
        .with_context(|| format!("failed to parse JSON in `{inputs_path}`"))?;

    let report = compare_four_way_capital(
        paths,
        &CapitalCompareRequest {
            capital_amount_usd,
            start_date,
            end_date,
            plan_a_ticker,
            plan_a_version,
            alt_b_ticker,
            benchmark_ticker,
            inputs,
        },
    )?;

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": report,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use m3_core::store::now_ms;
    use m3_core::understanding::{
        ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
        UnderstandingLevel, confirm_understanding,
    };
    use m3_core::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput, save_valuation_plan,
    };
    use rust_decimal::Decimal;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static CLI_CMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = CLI_CMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-cli-compare-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    #[test]
    fn compare_value_flags_are_consumed_before_global_format_flags() {
        for flag in [
            "--amount",
            "--start",
            "--end",
            "--plan-a",
            "--plan-a-version",
            "--alt-b",
            "--benchmark",
            "--inputs",
        ] {
            let args = ["compare", "capital", flag, "--json", "--pretty"].map(String::from);
            assert_eq!(
                crate::extract_global_format(&args),
                (crate::OutputFormat::Pretty, args[..4].to_vec())
            );
        }
    }

    #[test]
    fn cmd_compare_capital_runs_end_to_end_and_surfaces_four_mutually_exclusive_options()
    -> Result<()> {
        let paths = temp_ws("e2e");
        let notes = SixQuestionNotes {
            how_it_makes_money: "Recurring fees".to_owned(),
            why_customers_stay: "Switching costs".to_owned(),
            why_competitors_cant_replace: "Network scale".to_owned(),
            where_cash_goes: "Buybacks and dividends".to_owned(),
            management_trust: "Aligned".to_owned(),
            missing_knowledge: Some("Regulatory cap".to_owned()),
            ..SixQuestionNotes::default()
        };
        let u_a = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: notes.clone(),
                origin: JudgmentOrigin::HumanDirect,
                evidence_snapshot_id: None,
                change_summary: "Confirmed A".to_owned(),
            },
        )?;
        let _ = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "base".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(10)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    alert_price: Some(Decimal::from(160)),
                    waiting_reason: "Margin of safety".to_owned(),
                    linked_judgment_version: Some(u_a.current_version),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;
        let _ = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "BRK.B".to_owned(),
                expected_version: 0,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes,
                origin: JudgmentOrigin::HumanDirect,
                evidence_snapshot_id: None,
                change_summary: "Confirmed B".to_owned(),
            },
        )?;

        let input_path = paths.repo_root.join("compare_inputs.json");
        fs::write(
            &input_path,
            serde_json::to_string_pretty(&json!({
                "cash": { "annual_yield_pct": "3.5" },
                "assets": {
                    "COST": { "start_price": "100", "end_price": "120", "price_path": {"2099-03-01": "39"}, "dividends_per_share": "0", "entry_fee_bps": "5", "exit_fee_bps": "5" },
                    "BRK.B": { "start_price": "200", "end_price": "230", "dividends_per_share": "0", "entry_fee_bps": "5", "exit_fee_bps": "5" },
                    "SPY": { "start_price": "500", "end_price": "540", "dividends_per_share": "6", "entry_fee_bps": "2", "exit_fee_bps": "2" }
                }
            }))?,
        )?;

        let run = |version: &str| {
            let mut args = "capital --amount 10000 --start 2099-01-01 --end 2100-01-01 --plan-a COST --alt-b BRK.B --inputs"
                .split_whitespace().map(String::from).collect::<Vec<_>>();
            args.extend([
                input_path.to_string_lossy().into_owned(),
                "--plan-a-version".into(),
                version.into(),
            ]);
            cmd_compare(&paths, &args)
        };
        let out = run("1")?;
        assert_eq!(out["ok"], true);
        assert_eq!(out["data"]["mutually_exclusive"], true);
        assert_eq!(out["data"]["read_only_verified"], true);
        assert_eq!(out["data"]["options"].as_array().map(Vec::len), Some(4));
        assert_eq!(out["data"]["options"][3]["allocation_eligible"], false);

        let plan = &out["data"]["options"][1];
        assert_eq!(plan["kind"], "original_plan_a");
        assert_eq!(plan["plan_version"], 1);
        assert_eq!(plan["judgment_version"], 1);
        assert_eq!(plan["plan_execution"]["status"], "triggered");
        assert_eq!(plan["plan_execution"]["trigger_price"], "39");
        assert_eq!(plan["plan_execution"]["trigger_date"], "2099-03-01");
        assert_eq!(plan["outcome"]["status"], "complete");
        for invalid in ["0", "abc", "2"] {
            assert!(run(invalid).is_err());
        }
        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }
}

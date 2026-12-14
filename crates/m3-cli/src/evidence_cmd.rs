//! `m3 evidence` CLI subcommand handlers (`list [TICKER]`, `show <SNAPSHOT_ID>`).

use anyhow::{Context, Result, bail};
use m3_core::{evidence_snapshot, store::WorkspacePaths};
use serde_json::json;

const EVIDENCE_USAGE: &str = "usage: m3 evidence <list [TICKER] | show <SNAPSHOT_ID>>";

pub(crate) fn cmd_evidence(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "list" => cmd_evidence_list(paths, rest),
        "show" => cmd_evidence_show(paths, rest),
        _ => bail!("{EVIDENCE_USAGE}"),
    }
}

fn cmd_evidence_list(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            flag if flag.starts_with('-') => bail!("unknown evidence list flag: {flag}"),
            value if ticker.is_none() => ticker = Some(value),
            extra => bail!("unexpected extra argument for evidence list: {extra}"),
        }
    }
    let snapshots = evidence_snapshot::list_evidence_snapshots(paths, ticker)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "ticker_filter": ticker.map(|t| t.trim().to_ascii_uppercase()),
            "count": snapshots.len(),
            "snapshots": snapshots,
        }
    }))
}

fn cmd_evidence_show(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut snapshot_id: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            flag if flag.starts_with('-') => bail!("unknown evidence show flag: {flag}"),
            value if snapshot_id.is_none() => snapshot_id = Some(value),
            extra => bail!("unexpected extra argument for evidence show: {extra}"),
        }
    }
    let snapshot_id = snapshot_id.context("usage: m3 evidence show <SNAPSHOT_ID>")?;
    let verification = evidence_snapshot::verify_evidence_snapshot(paths, snapshot_id)?;
    let snapshot = evidence_snapshot::load_evidence_snapshot(paths, snapshot_id)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "verification": verification,
            "snapshot": snapshot,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run;
    use m3_core::{
        calculator,
        model::{Bucket, DataSource, MungerReport, StrikeZoneStatus, ValuationAssumptions},
        store,
    };
    use std::fs;

    #[test]
    fn cli_evidence_list_and_show_verify_snapshots() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "m3-cli-evidence-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root.clone());
        fs::create_dir_all(&paths.workbench_dir)?;

        let report = MungerReport {
            schema_version: calculator::REPORT_SCHEMA_VERSION,
            computed_at_ms: store::now_ms(),
            ticker: "AAPL".to_owned(),
            name: "Apple Inc.".to_owned(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: Some("0000320193".to_owned()),
            currency: "USD".to_owned(),
            circle: "Consumer Ecosystem".to_owned(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: rust_decimal::Decimal::from(15),
                multiple_high: rust_decimal::Decimal::from(20),
                target_return_pct: rust_decimal::Decimal::from(10),
                expected_growth_pct: rust_decimal::Decimal::from(8),
                strike_price_override: None,
            },
            price: None,
            raw_sha256: Some(
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
            ),
            latest_filing_end: Some("2025-09-27".to_owned()),
            annual_rows: Vec::new(),
            ttm_row: None,
            latest_ytd: None,
            roic_5y_avg_pct: None,
            roic_5y_stddev_pct: None,
            gross_margin_5y_avg_pct: None,
            gross_margin_5y_stddev_pct: None,
            share_change_3y_pct: None,
            share_change_5y_pct: None,
            net_debt: None,
            net_debt_to_owner_earnings: None,
            fy_valuation: None,
            ttm_valuation: None,
            warnings: Vec::new(),
            status: StrikeZoneStatus::Wait,
            provenance_summary: Vec::new(),
        };
        let captured = evidence_snapshot::capture_evidence_snapshot(&paths, &report)?;

        let listed = run(&paths, &["evidence".into(), "list".into(), "aapl".into()])?;
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["data"]["count"], 1);
        assert_eq!(
            listed["data"]["snapshots"][0]["snapshot_id"],
            captured.snapshot_id
        );

        let shown = run(
            &paths,
            &[
                "evidence".into(),
                "show".into(),
                captured.snapshot_id.clone(),
            ],
        )?;
        assert_eq!(shown["ok"], true);
        assert_eq!(shown["data"]["verification"]["valid"], true);
        assert_eq!(shown["data"]["snapshot"]["ticker"], "AAPL");

        // Missing snapshot fails cleanly.
        assert!(
            run(
                &paths,
                &[
                    "evidence".into(),
                    "show".into(),
                    "ev-000000000000000000000000".into()
                ]
            )
            .is_err()
        );

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }
}

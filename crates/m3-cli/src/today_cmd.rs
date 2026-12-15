//! `m3 today` CLI subcommand handlers (`status`, `resolve`, `record-coverage`).

use anyhow::{Context, Result, bail};
use m3_core::{
    store::{self, WorkspacePaths},
    today_review::{
        self, CompanyCoverageStatus, CompanySourceCoverage, CoverageSource, WaitTriggerCondition,
    },
};
use serde_json::json;

const TODAY_USAGE: &str = "usage: m3 today [status | resolve <ITEM_KEY> --action maintain|revise|reject|wait [--ticker <TICKER>] [--note <TEXT>] [--wait-filing <FORM> | --wait-until <YYYY-MM-DD>] | record-coverage <TICKER> --source sec_filing_events|daily_price --through <YYYY-MM-DD> [--status complete|failed] [--reason <TEXT>]]";

pub(crate) fn cmd_today(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[] } else { &args[1..] };
    match sub {
        "status" => cmd_today_status(paths, rest),
        "resolve" => cmd_today_resolve(paths, rest),
        "record-coverage" => cmd_today_record_coverage(paths, rest),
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
    let mut wait_filing: Option<String> = None;
    let mut wait_until: Option<String> = None;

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
            "--wait-filing" => {
                i += 1;
                wait_filing = Some(
                    args.get(i)
                        .context("--wait-filing requires a form type (e.g. 10-Q, 10-K, AnyFiling)")?
                        .clone(),
                );
            }
            "--wait-until" => {
                i += 1;
                wait_until = Some(
                    args.get(i)
                        .context("--wait-until requires YYYY-MM-DD")?
                        .clone(),
                );
            }
            flag if flag.starts_with('-') => bail!("unknown today resolve flag: {flag}"),
            value if item_key.is_none() => item_key = Some(value.to_owned()),
            extra => bail!("unexpected extra argument for today resolve: {extra}"),
        }
        i += 1;
    }

    let item_key = item_key.context(
        "usage: m3 today resolve <ITEM_KEY> --action maintain|revise|reject|wait [--ticker <TICKER>] [--note <TEXT>] [--wait-filing <FORM> | --wait-until <YYYY-MM-DD>]",
    )?;
    let action = action.context("--action maintain|revise|reject|wait is required")?;
    let ticker = match ticker {
        Some(t) => t,
        None => today_review::parse_item_key(&item_key)?.ticker,
    };
    let resolution = today_review::parse_resolution_action(&action, &note)?;
    if wait_filing.is_some() && wait_until.is_some() {
        bail!("--wait-filing and --wait-until are mutually exclusive");
    }
    let record = match (wait_filing, wait_until) {
        (Some(form_type), None) => {
            if !matches!(
                resolution,
                today_review::ReviewResolution::WaitNextFiling { .. }
            ) {
                bail!("--wait-filing is only valid with --action wait");
            }
            today_review::resolve_today_review_wait(
                paths,
                &item_key,
                &ticker,
                WaitTriggerCondition::NextFiling {
                    form_type,
                    min_filing_date: None,
                    note: note.clone(),
                },
            )?
        }
        (None, Some(target_date)) => {
            if !matches!(
                resolution,
                today_review::ReviewResolution::WaitNextFiling { .. }
            ) {
                bail!("--wait-until is only valid with --action wait");
            }
            today_review::resolve_today_review_wait(
                paths,
                &item_key,
                &ticker,
                WaitTriggerCondition::UntilDate {
                    target_date,
                    note: note.clone(),
                },
            )?
        }
        (None, None) => {
            today_review::resolve_today_review_item(paths, &item_key, &ticker, resolution, &note)?
        }
        (Some(_), Some(_)) => unreachable!(),
    };

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "resolution": record,
        }
    }))
}

fn cmd_today_record_coverage(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<String> = None;
    let mut source: Option<String> = None;
    let mut through: Option<String> = None;
    let mut status_raw = "complete".to_owned();
    let mut reason: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--source" => {
                i += 1;
                source = Some(
                    args.get(i)
                        .context("--source requires sec_filing_events|daily_price")?
                        .clone(),
                );
            }
            "--through" => {
                i += 1;
                through = Some(
                    args.get(i)
                        .context("--through requires YYYY-MM-DD")?
                        .clone(),
                );
            }
            "--status" => {
                i += 1;
                status_raw = args
                    .get(i)
                    .context("--status requires complete|failed")?
                    .clone();
            }
            "--reason" => {
                i += 1;
                reason = Some(args.get(i).context("--reason requires text")?.clone());
            }
            flag if flag.starts_with('-') => bail!("unknown today record-coverage flag: {flag}"),
            value if ticker.is_none() => ticker = Some(value.to_owned()),
            extra => bail!("unexpected extra argument for today record-coverage: {extra}"),
        }
        i += 1;
    }

    let ticker = ticker.context(
        "usage: m3 today record-coverage <TICKER> --source sec_filing_events|daily_price --through <YYYY-MM-DD> [--status complete|failed] [--reason <TEXT>]",
    )?;
    let source: CoverageSource = source
        .context("--source sec_filing_events|daily_price is required")?
        .parse()?;
    let checked_through_date = through.context("--through <YYYY-MM-DD> is required")?;

    let status = match status_raw.trim().to_ascii_lowercase().as_str() {
        "complete" => {
            if reason.is_some() {
                bail!("--reason is only valid when --status is failed");
            }
            CompanyCoverageStatus::Complete
        }
        "failed" | "partial_failure" => {
            let reason = reason
                .map(|r| r.trim().to_owned())
                .filter(|r| !r.is_empty())
                .context("--reason is required when --status is failed")?;
            CompanyCoverageStatus::PartialFailure { reason }
        }
        other => bail!("unsupported coverage status `{other}` (expected complete|failed)"),
    };

    let record = today_review::record_company_coverage(
        paths,
        CompanySourceCoverage {
            ticker,
            source,
            checked_through_date,
            checked_at_ms: store::now_ms(),
            status,
        },
    )?;

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "coverage": record,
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

        // Resolve via CLI with `--action wait --wait-filing 10-Q --note ...`.
        let resolved = run(
            &paths,
            &[
                "today".into(),
                "resolve".into(),
                item_key.clone(),
                "--action".into(),
                "wait".into(),
                "--wait-filing".into(),
                "10-Q".into(),
                "--note".into(),
                "Wait for Q2 10-Q footnote".into(),
            ],
        )?;
        assert_eq!(resolved["ok"], true);
        assert_eq!(resolved["data"]["resolution"]["item_key"], item_key);
        assert_eq!(
            resolved["data"]["resolution"]["wait_condition"]["kind"],
            "next_filing"
        );
        assert_eq!(
            resolved["data"]["resolution"]["wait_condition"]["form_type"],
            "10-Q"
        );

        // Reloading `m3 today` shows the resolved item under `resolved_items` and active wait in `waiting_items`.
        let after = run(&paths, &["today".into()])?;
        let waiting_after = after["data"]["waiting_items"]
            .as_array()
            .context("expected waiting_items array")?;
        assert_eq!(waiting_after.len(), 1);
        assert_eq!(waiting_after[0]["item_key"], item_key);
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

    #[test]
    fn cli_today_record_coverage_reaches_all_quiet_and_reports_partial_failure() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "m3-cli-today-cov-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root.clone());
        fs::create_dir_all(&paths.workbench_dir)?;

        // Seed 2 watchlist companies via workbench/watchlist.json.
        store::write_json_atomic(
            &paths.watchlist_path(),
            &m3_core::model::WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "SPY".to_owned(),
                default_target_return_pct: rust_decimal::Decimal::from(15),
                companies: vec![
                    m3_core::model::CompanyEntry {
                        ticker: "AAPL".to_owned(),
                        name: "Apple Inc.".to_owned(),
                        bucket: m3_core::model::Bucket::Core,
                        source: m3_core::model::DataSource::SecEdgar,
                        cik: Some("0000320193".to_owned()),
                        currency: "USD".to_owned(),
                        circle: String::new(),
                        too_hard_reason: None,
                        assumptions: m3_core::model::ValuationAssumptions {
                            multiple_low: rust_decimal::Decimal::from(15),
                            multiple_high: rust_decimal::Decimal::from(20),
                            target_return_pct: rust_decimal::Decimal::from(15),
                            expected_growth_pct: rust_decimal::Decimal::from(8),
                            strike_price_override: None,
                        },
                    },
                    m3_core::model::CompanyEntry {
                        ticker: "MSFT".to_owned(),
                        name: "Microsoft Corp.".to_owned(),
                        bucket: m3_core::model::Bucket::Core,
                        source: m3_core::model::DataSource::SecEdgar,
                        cik: Some("0000789019".to_owned()),
                        currency: "USD".to_owned(),
                        circle: String::new(),
                        too_hard_reason: None,
                        assumptions: m3_core::model::ValuationAssumptions {
                            multiple_low: rust_decimal::Decimal::from(15),
                            multiple_high: rust_decimal::Decimal::from(20),
                            target_return_pct: rust_decimal::Decimal::from(15),
                            expected_growth_pct: rust_decimal::Decimal::from(8),
                            strike_price_override: None,
                        },
                    },
                ],
            },
        )?;

        let today_str = m3_core::today_review::coverage_date_for_ms(store::now_ms());

        // Record AAPL complete, MSFT failed -> CoverageIncomplete naming only MSFT.
        let rec_aapl = run(
            &paths,
            &[
                "today".into(),
                "record-coverage".into(),
                "AAPL".into(),
                "--source".into(),
                "sec_filing_events".into(),
                "--through".into(),
                today_str.clone(),
            ],
        )?;
        assert_eq!(rec_aapl["ok"], true);

        let rec_msft_fail = run(
            &paths,
            &[
                "today".into(),
                "record-coverage".into(),
                "MSFT".into(),
                "--source".into(),
                "sec_filing_events".into(),
                "--through".into(),
                today_str.clone(),
                "--status".into(),
                "failed".into(),
                "--reason".into(),
                "SEC EDGAR 503 timeout".into(),
            ],
        )?;
        assert_eq!(rec_msft_fail["ok"], true);

        let partial = run(&paths, &["today".into(), "status".into()])?;
        assert_eq!(
            partial["data"]["quiet_state"]["state"],
            "coverage_incomplete"
        );
        let missing = partial["data"]["company_coverage"]["missing_or_failed_tickers"]
            .as_array()
            .context("expected missing_or_failed_tickers array")?;
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0]["ticker"], "MSFT");
        assert_eq!(missing[0]["source"], "sec_filing_events");
        assert!(
            missing[0]["reason"]
                .as_str()
                .unwrap_or("")
                .contains("SEC EDGAR 503 timeout")
        );

        // Now record MSFT complete -> AllQuietVerified.
        let rec_msft_ok = run(
            &paths,
            &[
                "today".into(),
                "record-coverage".into(),
                "MSFT".into(),
                "--source".into(),
                "sec_filing_events".into(),
                "--through".into(),
                today_str,
            ],
        )?;
        assert_eq!(rec_msft_ok["ok"], true);

        let quiet = run(&paths, &["today".into(), "status".into()])?;
        assert_eq!(quiet["data"]["quiet_state"]["state"], "all_quiet_verified");
        assert_eq!(
            quiet["data"]["company_coverage"]["checked_tickers"]
                .as_array()
                .map(Vec::len),
            Some(2)
        );
        assert_eq!(
            quiet["data"]["company_coverage"]["missing_or_failed_tickers"]
                .as_array()
                .map(Vec::len),
            Some(0)
        );

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }
}

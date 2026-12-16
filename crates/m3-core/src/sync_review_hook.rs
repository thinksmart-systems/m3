#![deny(clippy::float_arithmetic)]

//! Production post-sync review hook (`m3-core::sync_review_hook`).
//!
//! Bridges daily workspace sync (`store::sync_all`) directly into:
//! 1. Per-company, per-source coverage ledger (`workbench/today_coverage.json`) — recording
//!    `SecFilingEvents` and `DailyPrice` as `Complete` on success or `PartialFailure { reason }`
//!    on timeout/offline/error while preserving the prior `last_success_ms`.
//! 2. Verified `EvidenceSnapshot` capture for newly synced company reports.
//! 3. Automatic idempotent operating-condition checks (`operating_monitor_auto`) so next-quarter
//!    `OwnerEarningsPerShare` deterioration triggers `OperatingChange` and pauses the linked plan
//!    exactly once without requiring any CLI invocation, while undisclosed / `ManualFilingRead`
//!    metrics remain `NeedsManualVerification`.

use crate::evidence_snapshot;
use crate::model::{SyncStatusFile, SyncTickerStatus};
use crate::operating_monitor::{self, OperatingConditionVerdict};
use crate::operating_monitor_auto;
use crate::store::{self, WorkspacePaths, now_ms};
use crate::today_review::{
    self, CompanyCoverageStatus, CompanySourceCoverage, CoverageSource, record_company_coverage,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// Summary returned by [`run_post_sync_review_hook`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncReviewHookReport {
    pub sync_ms: u64,
    pub checked_through_date: String,
    pub coverage_recorded: usize,
    pub snapshots_captured: Vec<String>,
    pub auto_checked_tickers: Vec<String>,
    pub newly_challenged_tickers: Vec<String>,
    pub manual_verification_tickers: Vec<String>,
    pub non_fatal_warnings: Vec<String>,
}

/// Runs the production post-sync hook after `store::sync_all` finishes:
/// - Writes per-company `DailyPrice` coverage entries (preserving prior `last_success_ms` on
///   partial failures). Note: `SecFilingEvents` coverage is recorded strictly by
///   [`record_sec_submissions_coverage`] after an actual SEC submissions check succeeds — never
///   from XBRL Company Facts alone.
/// - Captures verified `EvidenceSnapshot`s for tickers whose financial reports refreshed.
/// - Runs `operating_monitor_auto::auto_check_operating_conditions` idempotently for tracked
///   tickers with operating conditions.
pub fn run_post_sync_review_hook(
    paths: &WorkspacePaths,
    status: &SyncStatusFile,
) -> Result<SyncReviewHookReport> {
    let sync_ms = if status.synced_at_ms > 0 {
        status.synced_at_ms
    } else {
        now_ms()
    };
    let checked_through_date = today_review::coverage_date_for_ms(sync_ms);

    let mut report = SyncReviewHookReport {
        sync_ms,
        checked_through_date: checked_through_date.clone(),
        ..SyncReviewHookReport::default()
    };

    for ticker_status in &status.tickers {
        let ticker = ticker_status.ticker.trim().to_ascii_uppercase();
        if ticker.is_empty() {
            continue;
        }

        // 1. Record DailyPrice coverage (Complete or PartialFailure preserving last_success_ms).
        //    SecFilingEvents is intentionally NOT marked Complete here: SEC submissions / 8-K /
        //    proxy filing checks are recorded by `record_sec_submissions_coverage`.
        let price_cov_status = if ticker_status.price_ok {
            CompanyCoverageStatus::Complete
        } else {
            CompanyCoverageStatus::PartialFailure {
                reason: price_failure_reason(ticker_status),
            }
        };
        match record_company_coverage(
            paths,
            CompanySourceCoverage::new(
                ticker.clone(),
                CoverageSource::DailyPrice,
                checked_through_date.clone(),
                sync_ms,
                price_cov_status,
            ),
        ) {
            Ok(_) => report.coverage_recorded += 1,
            Err(err) => report
                .non_fatal_warnings
                .push(format!("{ticker} price coverage record failed: {err:#}")),
        }

        // 3. Capture verified EvidenceSnapshot from the freshly computed report whenever
        //    SEC/financial sync succeeded (avoids redundant XBRL recomputation).
        let mut check_as_of_ms = sync_ms;
        if ticker_status.financials_ok {
            let report_path = paths.computed_report_path(&ticker);
            if report_path.exists() {
                match store::read_json::<crate::model::MungerReport>(&report_path)
                    .and_then(|rep| evidence_snapshot::capture_evidence_snapshot(paths, &rep))
                {
                    Ok(snap) => {
                        check_as_of_ms = check_as_of_ms.max(snap.captured_at_ms);
                        report.snapshots_captured.push(snap.snapshot_id);
                    }
                    Err(err) => report
                        .non_fatal_warnings
                        .push(format!("{ticker} snapshot capture skipped: {err:#}")),
                }
            }
        }

        // 4. Automatically run idempotent verified-snapshot operating checks for tracked companies
        //    that have operating conditions defined.
        match operating_monitor::list_operating_conditions(paths, &ticker) {
            Ok(conditions) if !conditions.is_empty() => {
                match operating_monitor_auto::auto_check_operating_conditions(
                    paths,
                    &ticker,
                    check_as_of_ms,
                ) {
                    Ok(auto_report) => {
                        report.auto_checked_tickers.push(ticker.clone());
                        let has_challenge = auto_report.monitor_report.results.iter().any(|r| {
                            matches!(
                                r.verdict,
                                OperatingConditionVerdict::PremiseChallenged { .. }
                            )
                        });
                        if has_challenge && !auto_report.idempotent_noop {
                            report.newly_challenged_tickers.push(ticker.clone());
                        }
                        let has_manual = auto_report.monitor_report.results.iter().any(|r| {
                            matches!(
                                r.verdict,
                                OperatingConditionVerdict::NeedsManualVerification { .. }
                            )
                        });
                        if has_manual {
                            report.manual_verification_tickers.push(ticker.clone());
                        }
                    }
                    Err(err) => report
                        .non_fatal_warnings
                        .push(format!("{ticker} auto-check failed: {err:#}")),
                }
            }
            Ok(_) => {}
            Err(err) => report.non_fatal_warnings.push(format!(
                "{ticker} operating conditions load failed: {err:#}"
            )),
        }
    }

    Ok(report)
}

/// Records per-company `SecFilingEvents` coverage strictly after an actual SEC submissions check
/// (`events::incremental_sec_catchup`) succeeds or fails, preserving each company's prior
/// `last_success_ms` on `PartialFailure`.
pub fn record_sec_submissions_coverage(
    paths: &WorkspacePaths,
    outcomes: &[(String, std::result::Result<(), String>)],
    now_ms_val: u64,
) -> Result<usize> {
    let sync_ms = if now_ms_val > 0 { now_ms_val } else { now_ms() };
    let checked_through_date = today_review::coverage_date_for_ms(sync_ms);
    let mut recorded = 0usize;
    for (raw_ticker, outcome) in outcomes {
        let ticker = raw_ticker.trim().to_ascii_uppercase();
        if ticker.is_empty() {
            continue;
        }
        let status = match outcome {
            Ok(()) => CompanyCoverageStatus::Complete,
            Err(reason) => {
                let trimmed = reason.trim();
                CompanyCoverageStatus::PartialFailure {
                    reason: if trimmed.is_empty() {
                        "SEC submissions check failed".to_owned()
                    } else {
                        trimmed.to_owned()
                    },
                }
            }
        };
        if record_company_coverage(
            paths,
            CompanySourceCoverage::new(
                ticker,
                CoverageSource::SecFilingEvents,
                checked_through_date.clone(),
                sync_ms,
                status,
            ),
        )
        .is_ok()
        {
            recorded += 1;
        }
    }
    Ok(recorded)
}

/// Records `PartialFailure` `DailyPrice` coverage for every tracked watchlist company when
/// `store::sync_all` fails before producing a per-ticker [`SyncStatusFile`] (e.g. offline/DNS
/// error), preserving each company's prior `last_success_ms`.
pub fn record_total_sync_failure_coverage(
    paths: &WorkspacePaths,
    reason: &str,
    now_ms_val: u64,
) -> Result<usize> {
    let wl = store::load_watchlist(paths)?;
    let sync_ms = if now_ms_val > 0 { now_ms_val } else { now_ms() };
    let checked_through_date = today_review::coverage_date_for_ms(sync_ms);
    let trimmed = reason.trim();
    let msg = if trimmed.is_empty() {
        "workspace sync failed".to_owned()
    } else {
        trimmed.to_owned()
    };

    let mut recorded = 0usize;
    for company in &wl.companies {
        let ticker = company.ticker.trim().to_ascii_uppercase();
        if ticker.is_empty() {
            continue;
        }
        if record_company_coverage(
            paths,
            CompanySourceCoverage::new(
                ticker,
                CoverageSource::DailyPrice,
                checked_through_date.clone(),
                sync_ms,
                CompanyCoverageStatus::PartialFailure {
                    reason: msg.clone(),
                },
            ),
        )
        .is_ok()
        {
            recorded += 1;
        }
    }
    Ok(recorded)
}

fn price_failure_reason(status: &SyncTickerStatus) -> String {
    status
        .error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| "daily price sync failed".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Bucket, CompanyEntry, DataSource, MungerReport, PriceSnapshot, WatchlistFile,
    };
    use crate::operating_monitor::{
        ComparisonOp, ConditionCheckMode, OperatingCondition, OperatingMetricKind,
        define_operating_condition,
    };
    use crate::today_review::{
        ReviewCategory, TodayQuietState, build_today_review_from_workspace, load_company_coverage,
    };
    use crate::understanding::{
        ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
        UnderstandingLevel, confirm_understanding,
    };
    use crate::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput, load_valuation_history,
        save_valuation_plan,
    };
    use anyhow::Context;
    use rust_decimal::Decimal;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static HOOK_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = HOOK_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-sync-hook-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    fn seed_watchlist(paths: &WorkspacePaths, tickers: &[&str]) -> Result<()> {
        let wl = WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "SPY".to_owned(),
            default_target_return_pct: Decimal::from(15),
            companies: tickers
                .iter()
                .map(|t| CompanyEntry {
                    ticker: (*t).to_owned(),
                    name: format!("{t} Corp"),
                    bucket: Bucket::Core,
                    source: DataSource::SecEdgar,
                    cik: Some("0000909832".to_owned()),
                    currency: "USD".to_owned(),
                    circle: "Quality".to_owned(),
                    too_hard_reason: None,
                    assumptions: crate::model::ValuationAssumptions {
                        multiple_low: Decimal::from(12),
                        multiple_high: Decimal::from(18),
                        target_return_pct: Decimal::from(15),
                        expected_growth_pct: Decimal::from(8),
                        strike_price_override: None,
                    },
                })
                .collect(),
        };
        store::save_watchlist(paths, &wl)
    }

    #[allow(clippy::too_many_arguments)]
    fn write_report_and_price(
        paths: &WorkspacePaths,
        ticker: &str,
        period_label: &str,
        period_end: &str,
        strict_oe: i64,
        diluted_shares: i64,
        price_val: i64,
        now_ms_val: u64,
    ) -> Result<()> {
        let price = PriceSnapshot {
            schema_version: 1,
            symbol: ticker.to_owned(),
            price: Decimal::from(price_val),
            previous_close: None,
            currency: "USD".to_owned(),
            exchange: "NASDAQ".to_owned(),
            market_time_ms: Some(now_ms_val.saturating_sub(60_000)),
            fetched_at_ms: now_ms_val,
            source_url: format!("https://example.test/quote/{ticker}"),
        };
        let price_path = paths.price_path(ticker);
        if let Some(parent) = price_path.parent() {
            fs::create_dir_all(parent)?;
        }
        store::write_json_atomic(&price_path, &price)?;

        let report: MungerReport = serde_json::from_value(serde_json::json!({
            "schema_version": crate::calculator::REPORT_SCHEMA_VERSION,
            "computed_at_ms": now_ms_val,
            "ticker": ticker,
            "name": format!("{ticker} Corp"),
            "bucket": "core",
            "source": "sec_edgar",
            "cik": "0000909832",
            "currency": "USD",
            "circle": "Quality",
            "assumptions": {
                "multiple_low": "12",
                "multiple_high": "18",
                "target_return_pct": "15",
                "expected_growth_pct": "8"
            },
            "price": price,
            "raw_sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "latest_filing_end": period_end,
            "annual_rows": [{
                "label": period_label,
                "period_end": period_end,
                "revenue": "1000000000",
                "gross_profit": "400000000",
                "gross_margin_pct": "40",
                "ebit": "200000000",
                "roic_pct": "22",
                "ocf": "210000000",
                "capex": "30000000",
                "fcf": "180000000",
                "sbc": "5000000",
                "strict_owner_earnings": strict_oe.to_string(),
                "equity": "800000000",
                "diluted_shares": diluted_shares.to_string()
            }],
            "warnings": [],
            "status": "wait",
            "provenance_summary": [],
        }))?;
        let report_path = paths.computed_report_path(ticker);
        if let Some(parent) = report_path.parent() {
            fs::create_dir_all(parent)?;
        }
        store::write_json_atomic(&report_path, &report)?;
        Ok(())
    }

    #[test]
    fn post_sync_hook_records_coverage_preserves_prior_success_on_failure_and_recovers_on_retry()
    -> Result<()> {
        let paths = temp_ws("coverage-retry");
        seed_watchlist(&paths, &["COST", "QHMS"])?;
        let t1: u64 = 1_780_272_000_000; // 2026-06-01T00:00:00Z
        let t2: u64 = t1 + 3_600_000; // 1 hour later
        let t3: u64 = t2 + 3_600_000; // retry 1 hour later

        // 1. Initial sync_all succeeds for both COST and QHMS, recording DailyPrice only.
        //    Without an actual SEC submissions check, Today MUST NOT claim AllQuietVerified!
        let status_ok = SyncStatusFile {
            schema_version: 1,
            synced_at_ms: t1,
            tickers: vec![
                SyncTickerStatus {
                    ticker: "COST".to_owned(),
                    financials_ok: true,
                    price_ok: true,
                    error: None,
                },
                SyncTickerStatus {
                    ticker: "QHMS".to_owned(),
                    financials_ok: true,
                    price_ok: true,
                    error: None,
                },
            ],
            benchmark_ok: true,
            benchmark_error: None,
        };
        let hook1 = run_post_sync_review_hook(&paths, &status_ok)?;
        assert_eq!(hook1.coverage_recorded, 2);
        let q_before_sec = build_today_review_from_workspace(&paths, t1 + 60_000)?;
        assert!(
            matches!(
                q_before_sec.quiet_state,
                TodayQuietState::CoverageIncomplete { .. }
            ),
            "sync_all alone must never mark SecFilingEvents complete before SEC submissions are checked"
        );

        // Once SEC submissions catch-up succeeds for both COST and QHMS, Today reaches AllQuietVerified.
        let sec_ok = record_sec_submissions_coverage(
            &paths,
            &[("COST".to_owned(), Ok(())), ("QHMS".to_owned(), Ok(()))],
            t1,
        )?;
        assert_eq!(sec_ok, 2);
        let q1 = build_today_review_from_workspace(&paths, t1 + 60_000)?;
        assert!(matches!(
            q1.quiet_state,
            TodayQuietState::AllQuietVerified { .. }
        ));

        // 2. Second SEC submissions check fails for QHMS (offline timeout) while COST succeeds.
        let _ = record_sec_submissions_coverage(
            &paths,
            &[
                ("COST".to_owned(), Ok(())),
                (
                    "QHMS".to_owned(),
                    Err("SEC EDGAR request timed out (offline)".to_owned()),
                ),
            ],
            t2,
        )?;

        // QHMS coverage entry records PartialFailure AND preserves prior t1 last_success_ms!
        let ledger = load_company_coverage(&paths)?;
        let qhms_sec = ledger
            .entries
            .get("QHMS:sec_filing_events")
            .context("expected QHMS sec coverage entry")?;
        assert!(matches!(
            qhms_sec.status,
            CompanyCoverageStatus::PartialFailure { .. }
        ));
        assert_eq!(qhms_sec.last_success_ms, Some(t1));
        assert_eq!(
            qhms_sec.last_success_through_date.as_deref(),
            Some("2026-06-01")
        );

        // Today names ONLY QHMS in missing_or_failed_tickers (COST remains checked).
        let q2 = build_today_review_from_workspace(&paths, t2 + 60_000)?;
        assert!(matches!(
            q2.quiet_state,
            TodayQuietState::CoverageIncomplete { .. }
        ));
        let cov = q2
            .company_coverage
            .as_ref()
            .context("expected company_coverage")?;
        assert_eq!(cov.checked_tickers, vec!["COST".to_owned()]);
        assert_eq!(cov.missing_or_failed_tickers.len(), 1);
        assert_eq!(cov.missing_or_failed_tickers[0].ticker, "QHMS");
        assert!(cov.missing_or_failed_tickers[0].reason.contains("offline"));

        // 3. Retry succeeds for both -> Today returns to AllQuietVerified.
        let _ = record_sec_submissions_coverage(
            &paths,
            &[("COST".to_owned(), Ok(())), ("QHMS".to_owned(), Ok(()))],
            t3,
        )?;
        let status_retry = SyncStatusFile {
            synced_at_ms: t3,
            ..status_ok
        };
        let _ = run_post_sync_review_hook(&paths, &status_retry)?;
        let q3 = build_today_review_from_workspace(&paths, t3 + 60_000)?;
        assert!(matches!(
            q3.quiet_state,
            TodayQuietState::AllQuietVerified { .. }
        ));

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn post_sync_hook_auto_checks_next_quarter_oe_deterioration_once_and_keeps_renewal_manual()
    -> Result<()> {
        let paths = temp_ws("auto-check-next-quarter");
        seed_watchlist(&paths, &["QHMS"])?;
        let t1: u64 = now_ms().saturating_sub(86_400_000);
        let t2: u64 = now_ms();

        // Confirm HumanDirect understanding v1 + waiting valuation plan v1 (willing_price = 40).
        let u = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "Recurring subscriptions".to_owned(),
                    why_customers_stay: "High retention".to_owned(),
                    why_competitors_cant_replace: "Distribution scale".to_owned(),
                    where_cash_goes: "Disciplined reinvestment".to_owned(),
                    management_trust: "Aligned".to_owned(),
                    missing_knowledge: Some("Renewal rate disclosure".to_owned()),
                    ..SixQuestionNotes::default()
                },
                origin: JudgmentOrigin::HumanDirect,
                evidence_snapshot_id: None,
                change_summary: "Confirmed QHMS v1".to_owned(),
            },
        )?;
        let _ = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(3)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    alert_price: Some(Decimal::from(42)),
                    waiting_reason: "Wait for 40".to_owned(),
                    linked_judgment_version: Some(u.current_version),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;

        // Define 1 AutoCheckable OwnerEarningsPerShare < 3.0 + 1 ManualFilingRead renewal condition.
        let _ = define_operating_condition(
            &paths,
            OperatingCondition {
                ticker: "QHMS".to_owned(),
                condition_id: "oe_floor".to_owned(),
                description: "Owner earnings per share stays >= 3.00".to_owned(),
                metric: OperatingMetricKind::OwnerEarningsPerShare,
                op: ComparisonOp::LessThan,
                threshold: Some(Decimal::from(3)),
                linked_judgment_version: Some(u.current_version),
                check_mode: ConditionCheckMode::AutoCheckable,
                source_wording: Some("每股股东盈余跌破 3 元必须暂停估值计划".to_owned()),
                disclosed_required: true,
                created_at_ms: t1,
            },
        )?;
        let _ = define_operating_condition(
            &paths,
            OperatingCondition {
                ticker: "QHMS".to_owned(),
                condition_id: "renewal_manual".to_owned(),
                description: "Check member renewal rate in 10-K".to_owned(),
                metric: OperatingMetricKind::CustomDisclosedMetric {
                    name: "member_renewal_rate".to_owned(),
                },
                op: ComparisonOp::NoComparison,
                threshold: None,
                linked_judgment_version: Some(u.current_version),
                check_mode: ConditionCheckMode::ManualFilingRead,
                source_wording: Some("老会员续费率是否连续两期下降".to_owned()),
                disclosed_required: true,
                created_at_ms: t1,
            },
        )?;

        // Period 1 sync: OE/sh = 3.50 (350M / 100M shares), price = 45 -> intact, plan stays v1.
        write_report_and_price(&paths, "QHMS", "FY2025", "2025-12-31", 350, 100, 45, t1)?;
        let sync1 = SyncStatusFile {
            schema_version: 1,
            synced_at_ms: t1,
            tickers: vec![SyncTickerStatus {
                ticker: "QHMS".to_owned(),
                financials_ok: true,
                price_ok: true,
                error: None,
            }],
            benchmark_ok: true,
            benchmark_error: None,
        };
        let hook1 = run_post_sync_review_hook(&paths, &sync1)?;
        assert_eq!(hook1.snapshots_captured.len(), 1);
        assert!(hook1.newly_challenged_tickers.is_empty());
        assert_eq!(hook1.manual_verification_tickers, vec!["QHMS".to_owned()]);
        assert_eq!(
            load_valuation_history(&paths, "QHMS")?.map(|h| h.current_version),
            Some(1)
        );

        // Period 2 sync: OE/sh drops to 2.50 (250 / 100), price drops to 39 -> hook automatically
        // captures Period 2 snapshot, challenges `oe_floor`, pauses plan to v2, and surfaces
        // OperatingChange BEFORE PlanDueOrPriceReached in Today without any CLI!
        write_report_and_price(&paths, "QHMS", "FY2026", "2026-06-01", 250, 100, 39, t2)?;
        let sync2 = SyncStatusFile {
            synced_at_ms: t2,
            ..sync1.clone()
        };
        let hook2 = run_post_sync_review_hook(&paths, &sync2)?;
        assert_eq!(hook2.newly_challenged_tickers, vec!["QHMS".to_owned()]);
        assert_eq!(hook2.manual_verification_tickers, vec!["QHMS".to_owned()]);
        assert_eq!(
            load_valuation_history(&paths, "QHMS")?.map(|h| h.current_version),
            Some(2)
        );

        let q2 = build_today_review_from_workspace(&paths, t2 + 60_000)?;
        assert!(!q2.pending_items.is_empty());
        assert_eq!(
            q2.pending_items[0].category,
            ReviewCategory::OperatingChange,
            "OperatingChange must surface first above price drop"
        );
        assert!(q2.pending_items[0].plan_paused_for_review);

        // Repeat sync on identical Period 2 data must be 100% idempotent (no duplicate challenge,
        // plan stays v2).
        let hook2_repeat = run_post_sync_review_hook(&paths, &sync2)?;
        assert!(hook2_repeat.newly_challenged_tickers.is_empty());
        assert_eq!(
            load_valuation_history(&paths, "QHMS")?.map(|h| h.current_version),
            Some(2)
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }
}

//! End-to-end P0–P4 integration acceptance test using the Qinghe Membership Store (`QHMS`) case.
//!
//! Exercises the full owner journey across P0 (backup/restore/cleanup/evidence snapshots),
//! P1 (honest `NotStarted` and zero-LLM read-only discovery), P2 (confirmed 6-question
//! understanding with unconfirmed draft isolation), P3 (deterministic `Decimal` scenarios with
//! willing/alert waiting plan), and P4 (`operating_monitor` -> `today_review` priority, plan
//! pause, owner rejection, and post-recovery verification).

use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use rust_decimal::Decimal;

use m3_core::backup::{
    RestoreMode, create_workspace_backup, restore_workspace_backup, verify_workspace_backup,
};
use m3_core::discovery::{
    DiscoveryOptions, DiscoveryScanState, build_discovery_feed, build_discovery_feed_from_rows,
};
use m3_core::evidence_snapshot::{capture_evidence_snapshot, load_evidence_snapshot};
use m3_core::lake::{UniverseRow, UniverseSummary};
use m3_core::model::{
    AnnualMetricRow, Bucket, DataSource, MungerReport, PriceSnapshot, StrikeZoneStatus,
    ValuationAssumptions,
};
use m3_core::operating_monitor::{
    ComparisonOp, MetricObservation, OperatingCondition, OperatingConditionVerdict,
    OperatingMetricKind, define_operating_condition, evaluate_operating_conditions,
    load_latest_operating_report,
};
use m3_core::storage::{StorageCategory, clean_storage_category};
use m3_core::store::{self, WorkspacePaths};
use m3_core::today_review::{
    ReviewCategory, ReviewResolution, build_today_review_from_workspace, load_today_review_ledger,
    resolve_today_review_item,
};
use m3_core::understanding::{
    ConfirmUnderstandingRequest, DraftUnderstandingRequest, JudgmentOrigin, OwnershipWillingness,
    SixQuestionNotes, UnderstandingLevel, confirm_understanding, load_understanding,
    save_understanding_draft,
};
use m3_core::valuation_plan::{
    OwnerWaitingPlan, SaveValuationPlanRequest, ScenarioCalculation, ValuationScenarioInput,
    WaitingTrigger, evaluate_plan_trigger_checked, load_valuation_history, save_valuation_plan,
};

static E2E_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_ws(label: &str) -> WorkspacePaths {
    let seq = E2E_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "m3-e2e-{label}-{}-{}-{seq}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&root);
    let paths = WorkspacePaths::from_root(root);
    let _ = fs::create_dir_all(&paths.workbench_dir);
    paths
}

fn write_cached_price(paths: &WorkspacePaths, ticker: &str, price: i64, ts_ms: u64) -> Result<()> {
    let path = paths.price_path(ticker);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    store::write_json_atomic(
        &path,
        &PriceSnapshot {
            schema_version: 1,
            symbol: ticker.to_owned(),
            currency: "USD".to_owned(),
            price: Decimal::from(price),
            previous_close: None,
            exchange: "NASDAQ".to_owned(),
            market_time_ms: Some(ts_ms),
            fetched_at_ms: ts_ms,
            source_url: format!("https://example.test/quote/{ticker}"),
        },
    )
}

fn qhms_row() -> UniverseRow {
    UniverseRow {
        ticker: "QHMS".to_owned(),
        cik: "0000909832".to_owned(),
        name: "Qinghe Membership Store Inc.".to_owned(),
        exchange: "NASDAQ".to_owned(),
        sic: Some(5331),
        sic_description: Some("Warehouse Clubs".to_owned()),
        is_financial: false,
        latest_filing_end: Some("2025-12-31".to_owned()),
        years_of_data: 5,
        quality_score: Decimal::new(880, 1),
        in_price_pool: true,
        in_watchlist: false,
        bucket_opt: None,
        latest_price: Some(Decimal::from(78)),
        strike_price: Some(Decimal::from(45)),
        distance_to_strike_pct: Some(Decimal::new(733, 1)),
        strict_fcf_yield_pct: Some(Decimal::new(38, 1)),
        roic_5y_avg_pct: Some(Decimal::new(245, 1)),
        roic_5y_stddev_pct: Some(Decimal::new(18, 1)),
        gross_margin_5y_avg_pct: Some(Decimal::new(132, 1)),
        gross_margin_5y_stddev_pct: Some(Decimal::new(4, 1)),
        share_change_3y_pct: Some(Decimal::new(-6, 1)),
        sbc_to_ocf_pct: Some(Decimal::new(55, 1)),
        net_debt_to_oe: Some(Decimal::new(-4, 1)),
        strict_owner_earnings: Some(Decimal::from(600_000_000i64)),
        warnings_count: 0,
        warnings_json: "[]".to_owned(),
        raw_sha256: Some("a".repeat(64)),
    }
}

fn cheap_incomplete_row() -> UniverseRow {
    UniverseRow {
        ticker: "CHEP".to_owned(),
        cik: "0001234567".to_owned(),
        name: "Cheap Incomplete Corp.".to_owned(),
        exchange: "NYSE".to_owned(),
        sic: Some(3559),
        sic_description: Some("Industrial Equipment".to_owned()),
        is_financial: false,
        latest_filing_end: None,
        years_of_data: 1,
        quality_score: Decimal::from(30),
        in_price_pool: false,
        in_watchlist: false,
        bucket_opt: None,
        latest_price: Some(Decimal::from(9)),
        strike_price: Some(Decimal::from(18)),
        distance_to_strike_pct: Some(Decimal::new(-500, 1)),
        strict_fcf_yield_pct: Some(Decimal::new(150, 1)),
        roic_5y_avg_pct: None,
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: None,
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: None,
        sbc_to_ocf_pct: None,
        net_debt_to_oe: None,
        strict_owner_earnings: None,
        warnings_count: 2,
        warnings_json: r#"["incomplete_filing_history"]"#.to_owned(),
        raw_sha256: None,
    }
}

fn qhms_report(now: u64, raw_sha256: &str) -> MungerReport {
    MungerReport {
        schema_version: m3_core::calculator::REPORT_SCHEMA_VERSION,
        computed_at_ms: now,
        ticker: "QHMS".to_owned(),
        name: "Qinghe Membership Store Inc.".to_owned(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0000909832".to_owned()),
        currency: "USD".to_owned(),
        circle: "Warehouse Clubs".to_owned(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(18),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(6),
            strike_price_override: Some(Decimal::from(40)),
        },
        price: Some(PriceSnapshot {
            schema_version: 1,
            symbol: "QHMS".to_owned(),
            price: Decimal::from(78),
            previous_close: None,
            currency: "USD".to_owned(),
            exchange: "NASDAQ".to_owned(),
            market_time_ms: Some(now),
            fetched_at_ms: now,
            source_url: "https://example.test/quote/QHMS".to_owned(),
        }),
        raw_sha256: Some(raw_sha256.to_owned()),
        latest_filing_end: Some("2025-12-31".to_owned()),
        annual_rows: vec![AnnualMetricRow {
            label: "FY2025".to_owned(),
            period_end: "2025-12-31".to_owned(),
            revenue: Decimal::from(8_000_000_000i64),
            gross_profit: Decimal::from(1_056_000_000i64),
            gross_margin_pct: Some(Decimal::new(132, 1)),
            ebit: Decimal::from(760_000_000i64),
            nopat: None,
            invested_capital: None,
            roic_pct: Some(Decimal::new(245, 1)),
            roic_note: None,
            roic_total_capital_pct: None,
            ocf: Decimal::from(920_000_000i64),
            capex: Decimal::from(280_000_000i64),
            fcf: Decimal::from(640_000_000i64),
            sbc: Some(Decimal::from(40_000_000i64)),
            strict_owner_earnings: Some(Decimal::from(600_000_000i64)),
            sbc_to_ocf_pct: None,
            buybacks: None,
            cash_and_st: None,
            total_debt: None,
            net_debt: None,
            equity: Decimal::from(2_400_000_000i64),
            diluted_shares: Decimal::from(200_000_000i64),
        }],
        ttm_row: None,
        latest_ytd: None,
        roic_5y_avg_pct: Some(Decimal::new(245, 1)),
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: Some(Decimal::new(132, 1)),
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: Some(Decimal::new(-6, 1)),
        share_change_5y_pct: None,
        net_debt: Some(Decimal::from(-240_000_000i64)),
        net_debt_to_owner_earnings: Some(Decimal::new(-40, 2)),
        fy_valuation: None,
        ttm_valuation: None,
        warnings: Vec::new(),
        status: StrikeZoneStatus::Wait,
        provenance_summary: Vec::new(),
    }
}

fn bind_structured_disclosures_e2e(
    paths: &WorkspacePaths,
    ticker: &str,
    filename: &str,
    rows: &mut [MetricObservation],
) -> Result<String> {
    use sha2::{Digest, Sha256};
    let rel = format!("data/munger/lake/raw/sec/{filename}");
    let full = paths.repo_root.join(&rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent)?;
    }
    let disclosures: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "ticker": ticker.to_ascii_uppercase(),
                "metric": r.metric,
                "fiscal_period": r.fiscal_period,
                "value": r.value.map(|v| v.normalize().to_string()),
                "unit": r.unit,
                "denominator": r.denominator,
                "definition_id": r.definition_id,
            })
        })
        .collect();
    let payload = serde_json::to_vec_pretty(&serde_json::json!({
        "ticker": ticker.to_ascii_uppercase(),
        "disclosures": disclosures,
    }))?;
    fs::write(&full, &payload)?;
    let digest = Sha256::digest(&payload);
    let mut sha = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut sha, "{b:02x}");
    }
    for r in rows {
        r.source_ref = rel.clone();
        r.source_sha256 = sha.clone();
    }
    Ok(sha)
}

#[test]
fn qinghe_membership_store_full_p0_through_p4_acceptance_flow() -> Result<()> {
    let paths = temp_ws("qinghe-p0-p4");
    let now = store::now_ms();
    let watchlist_path = paths.watchlist_path();

    // 1. Empty workspace with no sync -> NotStarted (NEVER false Scanning), watchlist untouched.
    let empty_feed = build_discovery_feed(&paths, None, &DiscoveryOptions::default())?;
    assert_eq!(empty_feed.state, DiscoveryScanState::NotStarted);
    assert!(!empty_feed.llm_required);
    assert!(!empty_feed.mutates_personal_watchlist);
    assert!(!watchlist_path.exists());

    // 2. Discover QHMS (stable, high-priced) vs CHEP (cheap, incomplete) -> QHMS returned with
    //    doubt + next material; CHEP held back with explicit data gaps; watchlist untouched.
    let summary = UniverseSummary {
        total_companies: 2,
        parsed_financial_companies: 2,
        non_financial_companies: 2,
        priced_count: 2,
        quality_pool_count: 1,
        strike_zone_count: 0,
        last_sec_sync_ms: Some(now),
        last_price_sync_ms: Some(now),
    };
    let feed = build_discovery_feed_from_rows(
        &summary,
        &[qhms_row(), cheap_incomplete_row()],
        &DiscoveryOptions::default(),
        false,
    );
    assert_eq!(feed.state, DiscoveryScanState::Ready);
    assert_eq!(feed.candidates.len(), 1);
    let qhms_cand = &feed.candidates[0];
    assert_eq!(qhms_cand.ticker, "QHMS");
    assert!(qhms_cand.is_expensive);
    assert!(!qhms_cand.strongest_doubt.is_empty());
    assert!(!qhms_cand.next_material.is_empty());
    assert_eq!(feed.incomplete_skipped.len(), 1);
    assert_eq!(feed.incomplete_skipped[0].ticker, "CHEP");
    assert!(!feed.incomplete_skipped[0].data_gaps.is_empty());
    assert!(!watchlist_path.exists());

    // 3. Capture immutable EvidenceSnapshot v1, confirm 6-question understanding (Understood+Yes),
    //    and register testable operating falsification condition (member_renewal_rate 2-period drop).
    let raw_sha_v1 = "a".repeat(64);
    let snap = capture_evidence_snapshot(&paths, &qhms_report(now, &raw_sha_v1))?;
    assert_eq!(snap.ticker, "QHMS");

    let confirmed = confirm_understanding(
        &paths,
        &ConfirmUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: SixQuestionNotes {
                how_it_makes_money: "Membership fees + high-turnover curated staples".to_owned(),
                why_customers_stay: "Scale sourcing keeps unit prices below peers".to_owned(),
                why_competitors_cant_replace: "Dense club logistics & private-label trust"
                    .to_owned(),
                where_cash_goes: "Disciplined new clubs & owner returns".to_owned(),
                management_trust: "Conservative balance sheet, transparent member disclosures"
                    .to_owned(),
                falsification_facts: vec![
                    "Same-cohort member renewal rate drops 2 consecutive quarters".to_owned(),
                ],
                next_question: None,
                review_at_hint: Some("Check Q2 10-Q renewal disclosure".to_owned()),
                ..SixQuestionNotes::default()
            },
            change_summary: "Initial confirmed understanding for QHMS".to_owned(),
            evidence_snapshot_id: Some(snap.snapshot_id.clone()),
        },
    )?;
    assert_eq!(confirmed.current_version, 1);

    let cond = define_operating_condition(
        &paths,
        OperatingCondition {
            source_wording: None,
            check_mode: Default::default(),
            condition_id: "member_renewal_2q_drop".to_owned(),
            ticker: "QHMS".to_owned(),
            linked_judgment_version: Some(1),
            description: "Old-member renewal rate stays stable (fails on 2 consecutive drops)"
                .to_owned(),
            metric: OperatingMetricKind::CustomDisclosedMetric {
                name: "member_renewal_rate".to_owned(),
            },
            op: ComparisonOp::DropsConsecutivePeriods { periods: 2 },
            threshold: None,
            disclosed_required: true,
            created_at_ms: 0,
        },
    )?;
    assert_eq!(cond.condition_id, "member_renewal_2q_drop");

    // 4. Create P3 valuation plan linked to confirmed judgment v1:
    //    Conservative 3 * 15 = 45, Base 4 * 18 = 72, willing = 40, alert = 42.
    let plan_v1 = save_valuation_plan(
        &paths,
        &SaveValuationPlanRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            scenarios: vec![
                ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(3)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: Some("Normalized club upkeep".to_owned()),
                },
                ValuationScenarioInput {
                    label: "base".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(4)),
                    multiple: Some(Decimal::from(18)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: None,
                },
            ],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(40)),
                alert_price: Some(Decimal::from(42)),
                waiting_reason: "Wait for 40 (early alert at 42)".to_owned(),
                linked_judgment_version: Some(1),
                evidence_snapshot_id: Some(snap.snapshot_id.clone()),
                ..OwnerWaitingPlan::default()
            },
            formula_description: Some("per_share_owner_earnings * multiple".to_owned()),
        },
    )?;
    assert_eq!(
        plan_v1.scenarios[0].calculation,
        ScenarioCalculation::Computed {
            reference_price: Decimal::from(45),
        }
    );
    assert_eq!(
        plan_v1.scenarios[1].calculation,
        ScenarioCalculation::Computed {
            reference_price: Decimal::from(72),
        }
    );

    // 4a. At price 41 -> AlertReached & Today surfaces independent `alert_price` item.
    write_cached_price(&paths, "QHMS", 41, now)?;
    let trig_41 = evaluate_plan_trigger_checked(&paths, "QHMS", &plan_v1, Decimal::from(41), now)?;
    assert!(matches!(
        trig_41,
        WaitingTrigger::AlertReached {
            willing_price,
            alert_price,
            current_price,
            ..
        } if willing_price == Some(Decimal::from(40))
            && alert_price == Decimal::from(42)
            && current_price == Decimal::from(41)
    ));
    let q_41 = build_today_review_from_workspace(&paths, now)?;
    let alert_item = q_41
        .pending_items
        .iter()
        .find(|i| {
            i.category == ReviewCategory::PlanDueOrPriceReached && i.source_id == "alert_price"
        })
        .context("expected independent alert_price item at 41")?;
    assert_eq!(alert_item.item_key, "plan_due:QHMS:alert_price:ep1:jv1:pv1");
    let _ = resolve_today_review_item(
        &paths,
        &alert_item.item_key,
        "QHMS",
        ReviewResolution::Maintain,
        "noted early alert at 41",
    )?;

    // 4b. Saving an unconfirmed draft does NOT re-trigger the resolved alert_price item!
    let draft = save_understanding_draft(
        &paths,
        &DraftUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 1,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: SixQuestionNotes {
                how_it_makes_money: "Draft note while reading Q1".to_owned(),
                ..SixQuestionNotes::default()
            },
            change_summary: "Unconfirmed working draft".to_owned(),
        },
    )?;
    assert_eq!(draft.current_version, 2);
    let q_after_draft = build_today_review_from_workspace(&paths, now + 1_000)?;
    assert!(
        q_after_draft
            .pending_items
            .iter()
            .all(|i| i.category != ReviewCategory::PlanDueOrPriceReached),
        "unconfirmed draft edit must not re-trigger resolved alert_price item"
    );

    // 5. Period-2 filing arrives: operating_monitor detects PremiseChallenged (2 consecutive drops
    //    in member_renewal_rate with structured verified disclosure content), pauses plan, and price drops to 39.
    let metric = OperatingMetricKind::CustomDisclosedMetric {
        name: "member_renewal_rate".to_owned(),
    };
    let mut renewal_obs = [
        MetricObservation {
            ticker: "QHMS".to_owned(),
            metric: metric.clone(),
            fiscal_period: "2025Q4".to_owned(),
            disclosed_at_date: "2026-02-15".to_owned(),
            value: Some(Decimal::new(925, 1)),
            source_sha256: String::new(),
            source_ref: String::new(),
            filing_version: None,
            unit: Some("percent".to_owned()),
            denominator: Some("existing_members".to_owned()),
            definition_id: Some("same_cohort_v1".to_owned()),
            manual_note: None,
        },
        MetricObservation {
            ticker: "QHMS".to_owned(),
            metric: metric.clone(),
            fiscal_period: "2026Q1".to_owned(),
            disclosed_at_date: "2026-05-10".to_owned(),
            value: Some(Decimal::new(901, 1)),
            source_sha256: String::new(),
            source_ref: String::new(),
            filing_version: None,
            unit: Some("percent".to_owned()),
            denominator: Some("existing_members".to_owned()),
            definition_id: Some("same_cohort_v1".to_owned()),
            manual_note: None,
        },
        MetricObservation {
            ticker: "QHMS".to_owned(),
            metric,
            fiscal_period: "2026Q2".to_owned(),
            disclosed_at_date: "2026-08-12".to_owned(),
            value: Some(Decimal::new(874, 1)),
            source_sha256: String::new(),
            source_ref: String::new(),
            filing_version: None,
            unit: Some("percent".to_owned()),
            denominator: Some("existing_members".to_owned()),
            definition_id: Some("same_cohort_v1".to_owned()),
            manual_note: None,
        },
    ];
    let filing_sha = bind_structured_disclosures_e2e(
        &paths,
        "QHMS",
        "QHMS_p2_renewal_disclosures.json",
        &mut renewal_obs,
    )?;
    let monitor_report = evaluate_operating_conditions(&paths, "QHMS", &renewal_obs, now + 2_000)?;
    assert_eq!(monitor_report.paused_plan_version, Some(2));
    assert!(matches!(
        &monitor_report.results[0].verdict,
        OperatingConditionVerdict::PremiseChallenged { source_sha256, .. }
            if source_sha256 == &filing_sha
    ));

    write_cached_price(&paths, "QHMS", 39, now + 2_000)?;

    // 6. build_today_review_from_workspace surfaces OperatingChange FIRST (before PlanDueOrPriceReached)
    //    with prior assumption + primary-source evidence, and waiting plan is PausedNeedsReview.
    let q_39 = build_today_review_from_workspace(&paths, now + 2_000)?;
    let op_idx = q_39
        .pending_items
        .iter()
        .position(|i| i.category == ReviewCategory::OperatingChange && i.ticker == "QHMS")
        .context("expected OperatingChange item from operating_monitor")?;
    let plan_idx = q_39
        .pending_items
        .iter()
        .position(|i| i.category == ReviewCategory::PlanDueOrPriceReached && i.ticker == "QHMS")
        .context("expected PlanDueOrPriceReached item at 39")?;
    assert!(
        op_idx < plan_idx,
        "OperatingChange (idx {op_idx}) MUST precede PlanDueOrPriceReached (idx {plan_idx})"
    );
    let op_item = &q_39.pending_items[op_idx];
    assert!(
        op_item
            .prior_assumption
            .as_deref()
            .is_some_and(|s| s.contains("renewal rate"))
    );
    assert!(op_item.new_evidence.as_deref().is_some_and(|s| {
        s.contains("QHMS_p2_renewal_disclosures.json") && s.contains(&filing_sha[..16])
    }));
    assert!(op_item.plan_paused_for_review);
    let paused_plan_item = &q_39.pending_items[plan_idx];
    assert!(paused_plan_item.plan_paused_for_review);
    assert_eq!(
        paused_plan_item
            .price_vs_willing
            .as_ref()
            .map(|p| p.trigger_state.as_str()),
        Some("paused_needs_review")
    );

    // 7. Owner resolves OperatingChange with Reject (abandoning plan) -> evaluate_plan_trigger_checked
    //    at 39 returns PausedNeedsReview (NEVER Triggered).
    let reject_note =
        "Abandoning QHMS plan: same-cohort member renewal dropped 2 consecutive quarters";
    let reject_rec = resolve_today_review_item(
        &paths,
        &op_item.item_key,
        "QHMS",
        ReviewResolution::Reject,
        reject_note,
    )?;
    assert_eq!(reject_rec.resolution, ReviewResolution::Reject);
    let latest_plan = load_valuation_history(&paths, "QHMS")?
        .context("expected QHMS valuation history")?
        .versions
        .last()
        .cloned()
        .context("expected latest QHMS plan")?;
    assert!(latest_plan.waiting_plan.needs_review);
    let trig_after_reject = evaluate_plan_trigger_checked(
        &paths,
        "QHMS",
        &latest_plan,
        Decimal::from(39),
        now + 3_000,
    )?;
    assert!(matches!(
        trig_after_reject,
        WaitingTrigger::PausedNeedsReview { .. }
    ));

    // 8. Seed cleanable caches -> backup -> verify -> clean ALL 4 cleanable categories ->
    //    restore into fresh copy -> verify every personal artifact & abandoned plan state intact!
    fs::create_dir_all(paths.lake_dir().join("raw/sec/bulk"))?;
    fs::write(
        paths.lake_dir().join("raw/sec/bulk/companyfacts.zip"),
        b"zip",
    )?;
    fs::create_dir_all(paths.lake_dir().join("raw/sec/filings"))?;
    fs::write(
        paths.lake_dir().join("raw/sec/filings/0000909832.json"),
        b"{}",
    )?;
    // Initialize a real DuckDB lakehouse so backup & DuckDbLakehouse cleanup exercise real export.
    let db = m3_core::lake::LakeDb::open(&paths)?;
    drop(db);

    let backup_dir = paths.repo_root.join("backup_bundle");
    let _ = create_workspace_backup(&paths, &backup_dir)?;
    let verified = verify_workspace_backup(&backup_dir)?;
    assert!(verified.verified_files > 0);

    for cat in [
        StorageCategory::SecBulkArchives,
        StorageCategory::SecFilingsCache,
        StorageCategory::QuotesAndCache,
        StorageCategory::DuckDbLakehouse,
    ] {
        let _ = clean_storage_category(&paths, None, cat)?;
    }

    let restored_root = paths.repo_root.join("restored_copy");
    let _ = restore_workspace_backup(&backup_dir, &restored_root, RestoreMode::IntoCopy)?;
    let restored = WorkspacePaths::from_root(restored_root);

    // Verify P2 understanding (confirmed v1 + draft v2) survived intact.
    let restored_u =
        load_understanding(&restored, "QHMS")?.context("restored understanding missing")?;
    assert_eq!(restored_u.history.len(), 1);
    assert_eq!(
        restored_u.history[0].evidence_snapshot_id.as_deref(),
        Some(snap.snapshot_id.as_str())
    );

    // Verify P0 immutable evidence snapshot survived intact.
    let restored_snap = load_evidence_snapshot(&restored, &snap.snapshot_id)?;
    assert_eq!(restored_snap.ticker, "QHMS");

    // Verify P3 valuation history (45 / 72 / willing 40 / alert 42) survived intact.
    let restored_val =
        load_valuation_history(&restored, "QHMS")?.context("restored valuation history missing")?;
    assert_eq!(
        restored_val.versions[0].scenarios[0].calculation,
        ScenarioCalculation::Computed {
            reference_price: Decimal::from(45),
        }
    );
    assert_eq!(
        restored_val.versions[0].scenarios[1].calculation,
        ScenarioCalculation::Computed {
            reference_price: Decimal::from(72),
        }
    );
    assert_eq!(
        restored_val.versions[0].waiting_plan.willing_price,
        Some(Decimal::from(40))
    );
    assert_eq!(
        restored_val.versions[0].waiting_plan.alert_price,
        Some(Decimal::from(42))
    );

    // Verify operating_monitor latest report & rejection audit survived intact.
    let restored_op = load_latest_operating_report(&restored, "QHMS")?
        .context("restored operating_monitor report missing")?;
    assert!(matches!(
        &restored_op.results[0].verdict,
        OperatingConditionVerdict::PremiseChallenged { source_sha256, .. }
            if source_sha256 == &filing_sha
    ));
    let restored_ledger = load_today_review_ledger(&restored)?;
    let restored_reject = restored_ledger
        .resolutions
        .get(&op_item.item_key)
        .context("restored rejection audit missing")?;
    assert_eq!(restored_reject.resolution, ReviewResolution::Reject);
    assert_eq!(restored_reject.note, reject_note);

    // Abandoned plan in restored workspace NEVER spuriously triggers at 39!
    let restored_latest_plan = restored_val
        .versions
        .last()
        .context("expected latest restored plan")?;
    let restored_trig = evaluate_plan_trigger_checked(
        &restored,
        "QHMS",
        restored_latest_plan,
        Decimal::from(39),
        now + 4_000,
    )?;
    assert!(matches!(
        restored_trig,
        WaitingTrigger::PausedNeedsReview { .. }
    ));

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn operating_monitor_preserves_challenged_history_and_distinct_condition_ids() -> Result<()> {
    let paths = temp_ws("op-monitor-history-and-ids");
    let now = store::now_ms();
    let metric = OperatingMetricKind::CapexToOcf;

    // Register two distinct condition IDs whose naive `:` -> `_` sanitization would collide.
    for (id, desc) in [
        ("renewal:drop", "Colon condition: CapEx/OCF <= 0.50"),
        ("renewal_drop", "Underscore condition: CapEx/OCF <= 0.50"),
    ] {
        let _ = define_operating_condition(
            &paths,
            OperatingCondition {
                source_wording: None,
                check_mode: Default::default(),
                condition_id: id.to_owned(),
                ticker: "QHMS".to_owned(),
                linked_judgment_version: None,
                description: desc.to_owned(),
                metric: metric.clone(),
                op: ComparisonOp::GreaterThan,
                threshold: Some(Decimal::new(50, 2)),
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;
    }

    let mut capex_all = [
        MetricObservation {
            ticker: "QHMS".to_owned(),
            metric: metric.clone(),
            fiscal_period: "2026Q2".to_owned(),
            disclosed_at_date: "2026-08-12".to_owned(),
            value: Some(Decimal::new(72, 2)),
            source_sha256: String::new(),
            source_ref: String::new(),
            filing_version: None,
            unit: Some("ratio".to_owned()),
            denominator: None,
            definition_id: None,
            manual_note: None,
        },
        MetricObservation {
            ticker: "QHMS".to_owned(),
            metric: metric.clone(),
            fiscal_period: "2026Q3".to_owned(),
            disclosed_at_date: "2026-11-10".to_owned(),
            value: Some(Decimal::new(35, 2)),
            source_sha256: String::new(),
            source_ref: String::new(),
            filing_version: None,
            unit: Some("ratio".to_owned()),
            denominator: None,
            definition_id: None,
            manual_note: None,
        },
        MetricObservation {
            ticker: "QHMS".to_owned(),
            metric,
            fiscal_period: "2026Q4".to_owned(),
            disclosed_at_date: "2026-08-12".to_owned(),
            value: Some(Decimal::new(85, 2)),
            source_sha256: String::new(),
            source_ref: String::new(),
            filing_version: None,
            unit: Some("ratio".to_owned()),
            denominator: None,
            definition_id: None,
            manual_note: None,
        },
    ];
    let _ =
        bind_structured_disclosures_e2e(&paths, "QHMS", "QHMS_capex_series.json", &mut capex_all)?;
    let _ =
        evaluate_operating_conditions(&paths, "QHMS", std::slice::from_ref(&capex_all[0]), now)?;

    // Subsequent non-preview check with EMPTY observations returns NeedsManualVerification,
    // but MUST NOT erase prior challenged verdicts from `challenged_history` or Today!
    let empty_check = evaluate_operating_conditions(&paths, "QHMS", &[], now + 1_000)?;
    assert!(empty_check.results.iter().all(|r| matches!(
        r.verdict,
        OperatingConditionVerdict::NeedsManualVerification { .. }
    )));
    assert_eq!(empty_check.challenged_history.len(), 2);

    let queue = build_today_review_from_workspace(&paths, now + 2_000)?;
    let op_items: Vec<_> = queue
        .pending_items
        .iter()
        .filter(|i| i.category == ReviewCategory::OperatingChange && i.ticker == "QHMS")
        .collect();
    assert_eq!(
        op_items.len(),
        2,
        "both `renewal:drop` and `renewal_drop` must remain independently reviewable after an empty check"
    );
    assert_ne!(op_items[0].item_key, op_items[1].item_key);

    // Resolving both challenges and saving a revised, unpaused valuation plan MUST NOT re-emit
    // the already-addressed challenges or re-pause the revised plan; and a subsequent `Intact`
    // check clears `active_challenges` while preserving immutable `challenged_history`!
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
                waiting_reason: "Initial plan".to_owned(),
                needs_review: true,
                ..OwnerWaitingPlan::default()
            },
            formula_description: None,
        },
    )?;
    let q_with_plan = build_today_review_from_workspace(&paths, now + 2_500)?;
    let revised_v2 = save_valuation_plan(
        &paths,
        &SaveValuationPlanRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 1,
            scenarios: vec![ValuationScenarioInput {
                label: "conservative".to_owned(),
                per_share_owner_earnings: Some(Decimal::new(25, 1)),
                multiple: Some(Decimal::from(14)),
                assumptions_source: "2026Q2 10-Q revised".to_owned(),
                maintenance_capex_note: None,
            }],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(32)),
                waiting_reason: "Revised lower willing price".to_owned(),
                needs_review: false,
                ..OwnerWaitingPlan::default()
            },
            formula_description: None,
        },
    )?;
    assert_eq!(revised_v2.version, 2);
    assert!(!revised_v2.waiting_plan.needs_review);
    for item in q_with_plan
        .pending_items
        .iter()
        .filter(|i| i.category == ReviewCategory::OperatingChange && i.ticker == "QHMS")
    {
        let rec = resolve_today_review_item(
            &paths,
            &item.item_key,
            "QHMS",
            ReviewResolution::Revise,
            "Lowered willing price to reflect higher CapEx",
        )?;
        assert_eq!(rec.revised_valuation_plan_version, Some(2));
    }

    let q_after_revise = build_today_review_from_workspace(&paths, now + 3_000)?;
    assert!(
        q_after_revise
            .pending_items
            .iter()
            .all(|i| i.category != ReviewCategory::OperatingChange),
        "already-resolved challenge must not re-emit or re-pause revised valuation plan"
    );
    let plan_after_revise =
        load_valuation_history(&paths, "QHMS")?.context("expected revised plan")?;
    assert_eq!(plan_after_revise.current_version, 2);
    assert!(
        !plan_after_revise
            .versions
            .last()
            .context("expected v2")?
            .waiting_plan
            .needs_review
    );

    // Re-evaluating the EXACT same already-resolved observations MUST NOT re-pause revised v2!
    let repeat_same = evaluate_operating_conditions(
        &paths,
        "QHMS",
        std::slice::from_ref(&capex_all[0]),
        now + 3_500,
    )?;
    assert_eq!(repeat_same.paused_plan_version, None);
    let plan_after_repeat = load_valuation_history(&paths, "QHMS")?
        .context("expected unpaused v2 after repeat check")?;
    assert_eq!(plan_after_repeat.current_version, 2);
    assert!(
        !plan_after_repeat
            .versions
            .last()
            .context("expected v2")?
            .waiting_plan
            .needs_review
    );

    let intact_report = evaluate_operating_conditions(
        &paths,
        "QHMS",
        std::slice::from_ref(&capex_all[1]),
        now + 4_000,
    )?;
    assert!(intact_report.active_challenges.is_empty());
    assert_eq!(intact_report.challenged_history.len(), 2);

    // A NEW observation from the SAME source_sha256 with a different observed_value
    // MUST produce a distinct verdict fingerprint so prior resolution cannot silently suppress it!
    let _ = evaluate_operating_conditions(
        &paths,
        "QHMS",
        std::slice::from_ref(&capex_all[2]),
        now + 5_000,
    )?;
    let q_new_evidence = build_today_review_from_workspace(&paths, now + 5_500)?;
    let new_op_items: Vec<_> = q_new_evidence
        .pending_items
        .iter()
        .filter(|i| i.category == ReviewCategory::OperatingChange && i.ticker == "QHMS")
        .collect();
    assert_eq!(
        new_op_items.len(),
        2,
        "different observed_value/evidence_ref from same source_sha256 must surface fresh pending items"
    );

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

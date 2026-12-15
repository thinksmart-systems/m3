//! Headless native desktop cross-period E2E acceptance suite (B6).
//!
//! Exercises the full M3 P0–P4 personal research lifecycle inside headless
//! `nsh_core::Core<ApproxTextEngine>` with **zero LLM calls** and an isolated
//! empty workspace:
//! - **Period 1**: Honest `NotStarted` empty discovery -> B1 primary-source excerpt &
//!   open research doubt -> B2 `HumanDirect` understanding v1 binding excerpt & verified
//!   evidence snapshot -> B3 `MonitorStore` auto-checkable `OwnerEarningsPerShare` +
//!   manual-reading renewal-rate conditions -> A7 valuation plan (`3×15=45`, `4×18=72`,
//!   `alert_price=42`, `willing_price=40`) proving `41 -> AlertReached` (`investment_eligible=false`)
//!   and `39 -> Triggered`.
//! - **Period 2**: Verified Period 2 snapshot showing `OwnerEarningsPerShare` deterioration (`B4`)
//!   and price `39` -> Today surfaces Operating Challenge **above** Price Trigger and pauses plan ->
//!   A4 Compare Evidence preserves exact v1 wording/excerpt/snapshot and keeps focus on close ->
//!   A5 Cancel Revise keeps item pending -> A6 explicit Wait persists across full `Core` restart ->
//!   explicit Reject -> B5 cleanup dry-run + backup + restore to an empty directory ->
//!   full cross-check of every restored artifact against `m3_core`.

use crate::stores::backup_store::RestoreCheckStatus;
use crate::stores::monitor_store::{MonitorStore, Trigger};
use crate::stores::{AppStore, BackupStore, DiscoveryStore, M2Store};
use m3_core::discovery::{self, DiscoveryOptions, DiscoveryScanState};
use m3_core::discovery_excerpts::{self, DiscoveryMode, ExcerptLookup};
use m3_core::evidence_snapshot;
use m3_core::model::{
    AnnualMetricRow, Bucket, CompanyEntry, DataSource, MungerReport, PriceSnapshot,
    StrikeZoneStatus, ValuationAssumptions, WatchlistFile,
};
use m3_core::operating_monitor::{
    self, ConditionCheckMode, OperatingConditionVerdict, OperatingMetricKind,
};
use m3_core::operating_monitor_auto;
use m3_core::storage::StorageCategory;
use m3_core::store::{self, WorkspacePaths};
use m3_core::today_review::{self, ReviewCategory, ReviewResolution, WaitTriggerCondition};
use m3_core::understanding::{
    self, ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
    UnderstandingLevel,
};
use m3_core::understanding_evidence::BoundPrimaryExcerpt;
use m3_core::valuation_plan::{
    self, OwnerWaitingPlan, PlanQuote, SaveValuationPlanRequest, ScenarioCalculation,
    ValuationScenarioInput, WaitingTrigger,
};
use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
use nsh_core::prelude::{px, signal, size};
use nsh_core::{ApproxTextEngine, Core, Op};
use rust_decimal::Decimal;
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static B6_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let seq = B6_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "m3_nsh_b6_e2e_{label}_{}_{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn run_in_core(core: &mut Core<ApproxTextEngine>, call: u32, f: impl FnOnce() + 'static) {
    let slot = RefCell::new(Some(f));
    core.apply(Op::Rust(RustOp {
        call,
        run: RustCall::Op(Box::new(move |_| {
            if let Some(cb) = slot.borrow_mut().take() {
                cb();
            }
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
}

fn pump_until(
    core: &mut Core<ApproxTextEngine>,
    pred: impl Fn(&mut Core<ApproxTextEngine>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !pred(core) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for off-thread NSH store task completion"
        );
        core.run_component_tasks();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn sample_annual_row(
    label: &str,
    period_end: &str,
    revenue: i64,
    strict_oe: i64,
    diluted_shares: i64,
) -> AnnualMetricRow {
    AnnualMetricRow {
        label: label.to_owned(),
        period_end: period_end.to_owned(),
        revenue: Decimal::from(revenue),
        gross_profit: Decimal::from(revenue / 3),
        gross_margin_pct: Some(Decimal::from(33)),
        ebit: Decimal::from(strict_oe),
        nopat: None,
        invested_capital: None,
        roic_pct: Some(Decimal::from(20)),
        roic_note: None,
        roic_total_capital_pct: None,
        ocf: Decimal::from(strict_oe + 50),
        capex: Decimal::from(50),
        fcf: Decimal::from(strict_oe),
        sbc: Some(Decimal::ZERO),
        strict_owner_earnings: Some(Decimal::from(strict_oe)),
        sbc_to_ocf_pct: Some(Decimal::ZERO),
        buybacks: None,
        cash_and_st: Some(Decimal::from(100)),
        total_debt: Some(Decimal::ZERO),
        net_debt: Some(Decimal::from(-100)),
        equity: Decimal::from(1000),
        diluted_shares: Decimal::from(diluted_shares),
    }
}

fn build_report(
    ticker: &str,
    cik: &str,
    raw_sha256: &str,
    rows: Vec<AnnualMetricRow>,
    price: Decimal,
) -> MungerReport {
    MungerReport {
        schema_version: m3_core::calculator::REPORT_SCHEMA_VERSION,
        computed_at_ms: store::now_ms(),
        ticker: ticker.to_owned(),
        name: "Qinghe Membership Stores".to_owned(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some(cik.to_owned()),
        currency: "USD".to_owned(),
        circle: "Membership Retail".to_owned(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            target_return_pct: Decimal::from(10),
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(18),
            expected_growth_pct: Decimal::from(6),
            strike_price_override: None,
        },
        price: Some(PriceSnapshot {
            schema_version: 1,
            symbol: ticker.to_owned(),
            price,
            previous_close: Some(price),
            currency: "USD".to_owned(),
            exchange: "NYSE".to_owned(),
            market_time_ms: Some(store::now_ms()),
            fetched_at_ms: store::now_ms(),
            source_url: "https://example.test/price/QHMS".to_owned(),
        }),
        raw_sha256: Some(raw_sha256.to_owned()),
        latest_filing_end: rows.last().map(|r| r.period_end.clone()),
        annual_rows: rows,
        ttm_row: None,
        latest_ytd: None,
        roic_5y_avg_pct: Some(Decimal::from(20)),
        roic_5y_stddev_pct: Some(Decimal::from(1)),
        gross_margin_5y_avg_pct: Some(Decimal::from(33)),
        gross_margin_5y_stddev_pct: Some(Decimal::from(1)),
        share_change_3y_pct: Some(Decimal::ZERO),
        share_change_5y_pct: Some(Decimal::ZERO),
        net_debt: Some(Decimal::from(-100)),
        net_debt_to_owner_earnings: Some(Decimal::ZERO),
        fy_valuation: None,
        ttm_valuation: None,
        warnings: Vec::new(),
        status: StrikeZoneStatus::Wait,
        provenance_summary: Vec::new(),
    }
}

#[test]
fn b6_native_cross_period_e2e_discovery_to_signoff_challenge_restart_and_backup_restore() {
    let ws_root = temp_dir("workspace");
    let backup_dir = temp_dir("backup");
    let restore_dir = temp_dir("restore");
    let paths = WorkspacePaths::from_root(ws_root.clone());
    let cik = "0000909832";

    // =========================================================================
    // PERIOD 1: Clean empty workspace -> Honest NotStarted -> Excerpt (B1) ->
    //           HumanDirect Sign-Off (B2) -> Operating Conditions (B3) ->
    //           Valuation & Alert Plan (A7)
    // =========================================================================

    // 1. Clean empty workspace with zero LLM configuration MUST show honest NotStarted.
    let empty_home =
        discovery::build_discovery_feed(&paths, None, &DiscoveryOptions::default()).unwrap();
    assert_eq!(
        empty_home.state,
        DiscoveryScanState::NotStarted,
        "clean empty workspace must honestly report NotStarted, never fake scanning"
    );
    assert!(empty_home.candidates.is_empty());

    // 2. Seed primary-source 10-K filing text & watchlist + Period 1 verified EvidenceSnapshot.
    fs::create_dir_all(&paths.workbench_dir).unwrap();
    fs::create_dir_all(paths.lake_raw_sec_dir()).unwrap();
    let filing_dir = paths.lake_dir().join("raw/filings").join(cik);
    fs::create_dir_all(&filing_dir).unwrap();
    fs::write(
        filing_dir.join("0000909832-24-000010.txt"),
        concat!(
            "FORM 10-K\n\n",
            "ITEM 1. BUSINESS\n",
            "Qinghe Membership Stores operates membership clubs. Membership fees are a primary driver of operating income and existing-member renewal rates exceeded 92 percent in fiscal 2024.\n\n",
            "Disciplined club expansion keeps maintenance capital low relative to owner earnings.\n"
        ),
    )
    .unwrap();

    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".to_owned(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "QHMS".to_owned(),
                name: "Qinghe Membership Stores".to_owned(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some(cik.to_owned()),
                currency: "USD".to_owned(),
                circle: "Membership Retail".to_owned(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    target_return_pct: Decimal::from(10),
                    multiple_low: Decimal::from(15),
                    multiple_high: Decimal::from(18),
                    expected_growth_pct: Decimal::from(6),
                    strike_price_override: None,
                },
            }],
        },
    )
    .unwrap();

    // Period 1 report & verified EvidenceSnapshot: OwnerEarningsPerShare = 340 / 100 = 3.40.
    let report_p1 = build_report(
        "QHMS",
        cik,
        &"11".repeat(32),
        vec![sample_annual_row("FY2024", "2024-12-31", 500, 340, 100)],
        Decimal::from(48),
    );
    store::write_json_atomic(&paths.computed_report_path("QHMS"), &report_p1).unwrap();
    let snap_p1 = evidence_snapshot::capture_evidence_snapshot(&paths, &report_p1).unwrap();

    // 3. Open primary-source excerpt & save a research doubt through headless DiscoveryStore (B1).
    let mut core = Core::new(ApproxTextEngine, size(px(1280.0), px(800.0)));
    let ds_slot: Rc<RefCell<Option<DiscoveryStore>>> = Rc::new(RefCell::new(None));
    {
        let ds_init = ds_slot.clone();
        let p = paths.clone();
        run_in_core(&mut core, 1, move || {
            let (_owner, ds) = create_root(DiscoveryStore::new);
            ds.open_excerpt(
                p,
                "QHMS".to_owned(),
                Some(cik.to_owned()),
                Some("2024-12-31".to_owned()),
                false,
            );
            *ds_init.borrow_mut() = Some(ds);
        });
    }
    {
        let ds_poll = ds_slot.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let ds = ds_poll.borrow().unwrap();
            run_in_core(c, 2, move || {
                *d.borrow_mut() = !ds.excerpt_loading.get_untracked()
                    && ds.excerpt_result.with_untracked(|r| r.is_some());
            });
            *done.borrow()
        });
    }

    let bound_excerpt_slot: Rc<RefCell<Option<BoundPrimaryExcerpt>>> = Rc::new(RefCell::new(None));
    {
        let ds_act = ds_slot.clone();
        let be_slot = bound_excerpt_slot.clone();
        let p = paths.clone();
        run_in_core(&mut core, 3, move || {
            let ds = ds_act.borrow().unwrap();
            let lookup = ds.excerpt_result.get_untracked().expect("excerpt loaded");
            match lookup {
                ExcerptLookup::Available(ex) => {
                    assert_eq!(ex.ticker, "QHMS");
                    assert!(!ex.is_demo);
                    assert!(ex.excerpt_text.contains("Membership fees"));
                    let bound =
                        BoundPrimaryExcerpt::from_primary_excerpt(&ex, store::now_ms()).unwrap();
                    *be_slot.borrow_mut() = Some(bound);
                    ds.save_open_question(
                        p,
                        "QHMS".to_owned(),
                        "老会员续费率是否真的稳定在 92% 以上？".to_owned(),
                        Some(ex.section_label),
                        Some(ex.filing_period),
                        false,
                    );
                }
                ExcerptLookup::Missing(m) => panic!("expected available excerpt, got {m:?}"),
            }
        });
    }
    {
        let ds_poll = ds_slot.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let ds = ds_poll.borrow().unwrap();
            run_in_core(c, 4, move || {
                *d.borrow_mut() = !ds.question_saving.get_untracked()
                    && !ds.open_questions_for("QHMS", false).is_empty();
            });
            *done.borrow()
        });
    }
    let bound_excerpt_p1 = bound_excerpt_slot.borrow().clone().unwrap();
    let saved_notes =
        discovery_excerpts::load_discovery_notes(&paths, DiscoveryMode::Workspace).unwrap();
    assert!(
        saved_notes
            .open_questions
            .get("QHMS")
            .is_some_and(|qs| !qs.is_empty()),
        "open research doubt persisted"
    );

    // 4. Confirm HumanDirect understanding v1 binding Period 1 excerpt + EvidenceSnapshot (B2).
    let v1_wording = "会员费持续增长且老会员续费率稳定在 92% 以上";
    let confirmed = understanding::confirm_understanding_with_excerpts(
        &paths,
        &ConfirmUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: SixQuestionNotes {
                how_it_makes_money: v1_wording.to_owned(),
                why_customers_stay: "低价精选与稳定会员复购".to_owned(),
                why_competitors_cant_replace: "会员规模与供应链效率".to_owned(),
                where_cash_goes: "低维护资本开支与稳健开店".to_owned(),
                management_trust: "公开披露关键经营指标".to_owned(),
                falsification_facts: vec![
                    "每股股东盈余跌破 3 元".to_owned(),
                    "同口径老会员续费率连续两期下降".to_owned(),
                ],
                ..Default::default()
            },
            change_summary: "Period 1 human sign-off with bound primary excerpt & snapshot"
                .to_owned(),
            evidence_snapshot_id: Some(snap_p1.snapshot_id.clone()),
        },
        std::slice::from_ref(&bound_excerpt_p1),
    )
    .unwrap();
    assert_eq!(confirmed.current_version, 1);
    assert_eq!(confirmed.history[0].bound_excerpts.len(), 1);
    assert_eq!(
        confirmed.history[0].evidence_snapshot_id.as_deref(),
        Some(snap_p1.snapshot_id.as_str())
    );

    // 5. Create AutoCheckable OwnerEarningsPerShare (< 3) + ManualFilingRead renewal condition
    //    via headless MonitorStore on AppStore (B3).
    let app_slot: Rc<RefCell<Option<AppStore>>> = Rc::new(RefCell::new(None));
    let mon_slot: Rc<RefCell<Option<MonitorStore>>> = Rc::new(RefCell::new(None));
    {
        let a_init = app_slot.clone();
        let m_init = mon_slot.clone();
        let p = paths.clone();
        let rec = confirmed.clone();
        run_in_core(&mut core, 10, move || {
            let (_owner, (app, mon)) = create_root(|| {
                let app = AppStore::new(p);
                app.selected_ticker.set("QHMS".to_owned());
                app.company_open.set(true);
                app.m2.understanding_record.set(Some(rec));
                let mon = MonitorStore::new(app);
                (app, mon)
            });
            *a_init.borrow_mut() = Some(app);
            *m_init.borrow_mut() = Some(mon);
        });
    }
    // Wait for initial MonitorStore load to complete.
    {
        let m_poll = mon_slot.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let mon = m_poll.borrow().unwrap();
            run_in_core(c, 11, move || {
                *d.borrow_mut() = !mon.busy.get_untracked();
            });
            *done.borrow()
        });
    }

    // 5a. AutoCheckable OwnerEarningsPerShare < 3
    {
        let m_act = mon_slot.clone();
        run_in_core(&mut core, 12, move || {
            let mon = m_act.borrow().unwrap();
            assert!(mon.eligible());
            mon.open();
            mon.wording.set("保守情形每股股东盈余跌破 3 元".to_owned());
            mon.mode.set(ConditionCheckMode::AutoCheckable);
            mon.metric.set(OperatingMetricKind::OwnerEarningsPerShare);
            mon.trigger.set(Trigger::Below);
            mon.value.set("3".to_owned());
            mon.review();
            assert!(mon.reviewed.get_untracked().is_some());
            mon.save();
        });
    }
    {
        let m_poll = mon_slot.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let mon = m_poll.borrow().unwrap();
            run_in_core(c, 13, move || {
                *d.borrow_mut() =
                    !mon.busy.get_untracked() && mon.saved.with_untracked(|v| v.len() == 1);
            });
            *done.borrow()
        });
    }

    // 5b. ManualFilingRead renewal-rate condition from human wording
    {
        let m_act = mon_slot.clone();
        run_in_core(&mut core, 14, move || {
            let mon = m_act.borrow().unwrap();
            mon.open();
            mon.wording
                .set("同口径老会员续费率连续两期下降需核对年报附注".to_owned());
            mon.mode.set(ConditionCheckMode::ManualFilingRead);
            mon.review();
            assert!(mon.reviewed.get_untracked().is_some());
            mon.save();
        });
    }
    {
        let m_poll = mon_slot.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let mon = m_poll.borrow().unwrap();
            run_in_core(c, 15, move || {
                *d.borrow_mut() =
                    !mon.busy.get_untracked() && mon.saved.with_untracked(|v| v.len() == 2);
            });
            *done.borrow()
        });
    }

    let conditions = operating_monitor::list_operating_conditions(&paths, "QHMS").unwrap();
    assert_eq!(conditions.len(), 2);
    assert!(
        conditions
            .iter()
            .any(|c| c.check_mode == ConditionCheckMode::AutoCheckable
                && c.metric == OperatingMetricKind::OwnerEarningsPerShare)
    );
    assert!(
        conditions
            .iter()
            .any(|c| c.check_mode == ConditionCheckMode::ManualFilingRead)
    );

    // 6. Save valuation plan (A7): conservative 3×15=45, base 4×18=72, alert_price=42, willing_price=40.
    let plan_v1 = valuation_plan::save_valuation_plan(
        &paths,
        &SaveValuationPlanRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            scenarios: vec![
                ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(3)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "3 x 15 = 45".to_owned(),
                    maintenance_capex_note: None,
                },
                ValuationScenarioInput {
                    label: "base".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(4)),
                    multiple: Some(Decimal::from(18)),
                    assumptions_source: "4 x 18 = 72".to_owned(),
                    maintenance_capex_note: None,
                },
            ],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(40)),
                alert_price: Some(Decimal::from(42)),
                linked_judgment_version: Some(1),
                ..Default::default()
            },
            formula_description: Some(
                "Owner Earnings per Share * Conservative Multiple".to_owned(),
            ),
        },
    )
    .unwrap();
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

    let now = store::now_ms();
    let at_41 = valuation_plan::evaluate_plan_status(
        &plan_v1,
        Some(&confirmed),
        &PlanQuote::Current(Decimal::from(41)),
        now,
    )
    .unwrap();
    assert!(matches!(at_41.trigger, WaitingTrigger::AlertReached { .. }));
    assert!(
        !at_41.investment_eligible,
        "41 is above willing_price 40 (AlertReached only) -> investment_eligible must be false"
    );

    let at_39 = valuation_plan::evaluate_plan_status(
        &plan_v1,
        Some(&confirmed),
        &PlanQuote::Current(Decimal::from(39)),
        now,
    )
    .unwrap();
    assert!(matches!(at_39.trigger, WaitingTrigger::Triggered { .. }));
    assert!(at_39.investment_eligible);

    // =========================================================================
    // PERIOD 2: Deteriorated Filing Snapshot (B4) + Price 39 ->
    //           Today Operating Challenge Above Price Trigger ->
    //           A4 Compare Evidence -> A5 Cancel Revise -> A6 Wait + Restart ->
    //           Explicit Reject -> B5 Cleanup Dry-Run + Backup + Restore & Reconcile
    // =========================================================================

    std::thread::sleep(Duration::from_millis(5));
    let report_p2 = build_report(
        "QHMS",
        cik,
        &"22".repeat(32),
        vec![
            sample_annual_row("FY2024", "2024-12-31", 500, 340, 100),
            sample_annual_row("FY2025", "2025-12-31", 520, 250, 100),
        ],
        Decimal::from(39),
    );
    store::write_json_atomic(&paths.computed_report_path("QHMS"), &report_p2).unwrap();
    let snap_p2 = evidence_snapshot::capture_evidence_snapshot(&paths, &report_p2).unwrap();

    // 7. Run B4 auto-check against Period 2 verified snapshot: challenges OE/share (2.50 < 3),
    //    keeps ManualFilingRead as NeedsManualVerification, pauses plan v1 -> v2, and is idempotent.
    let auto1 = operating_monitor_auto::auto_check_operating_conditions(
        &paths,
        "QHMS",
        snap_p2.captured_at_ms,
    )
    .unwrap();
    assert!(!auto1.idempotent_noop);
    assert_eq!(auto1.monitor_report.paused_plan_version, Some(2));
    assert!(auto1.monitor_report.results.iter().any(|r| matches!(
        r.verdict,
        OperatingConditionVerdict::PremiseChallenged { observed_value, .. }
            if observed_value == Decimal::new(25, 1)
    )));
    assert!(auto1.monitor_report.results.iter().any(|r| matches!(
        r.verdict,
        OperatingConditionVerdict::NeedsManualVerification { .. }
    )));
    let auto2 = operating_monitor_auto::auto_check_operating_conditions(
        &paths,
        "QHMS",
        snap_p2.captured_at_ms + 1_000,
    )
    .unwrap();
    assert!(auto2.idempotent_noop);
    assert_eq!(auto2.monitor_report.paused_plan_version, Some(2));

    // 8. Refresh Today queue via headless M2Store and verify OperatingChange appears ABOVE PriceTrigger.
    let m2_slot: Rc<RefCell<Option<M2Store>>> = Rc::new(RefCell::new(None));
    {
        let m2_init = m2_slot.clone();
        let p = paths.clone();
        run_in_core(&mut core, 20, move || {
            let (_owner, m2) = create_root(M2Store::new);
            m2.refresh_today_review_guarded(p, false, false);
            *m2_init.borrow_mut() = Some(m2);
        });
    }
    {
        let m2_poll = m2_slot.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let m2 = m2_poll.borrow().unwrap();
            run_in_core(c, 21, move || {
                *d.borrow_mut() = !m2.today_review_loading.get_untracked()
                    && m2.today_review.with_untracked(|q| q.is_some());
            });
            *done.borrow()
        });
    }

    let op_item_slot: Rc<RefCell<Option<today_review::TodayReviewItem>>> =
        Rc::new(RefCell::new(None));
    let price_item_slot: Rc<RefCell<Option<today_review::TodayReviewItem>>> =
        Rc::new(RefCell::new(None));
    {
        let m2_read = m2_slot.clone();
        let op_out = op_item_slot.clone();
        let pr_out = price_item_slot.clone();
        run_in_core(&mut core, 22, move || {
            let m2 = m2_read.borrow().unwrap();
            let queue = m2.today_review.get_untracked().expect("today queue loaded");
            let op_idx = queue
                .pending_items
                .iter()
                .position(|i| i.category == ReviewCategory::OperatingChange)
                .expect("operating challenge item must be present");
            let price_idx = queue
                .pending_items
                .iter()
                .position(|i| i.category == ReviewCategory::PlanDueOrPriceReached)
                .expect("price trigger item must be present");
            assert!(
                op_idx < price_idx,
                "Operating challenge ({op_idx}) MUST surface above Price trigger ({price_idx})"
            );
            *op_out.borrow_mut() = Some(queue.pending_items[op_idx].clone());
            *pr_out.borrow_mut() = Some(queue.pending_items[price_idx].clone());
        });
    }
    let op_item = op_item_slot.borrow().clone().unwrap();
    let price_item = price_item_slot.borrow().clone().unwrap();

    // 9. Open A4 Compare Evidence -> verify exact v1 wording/excerpt/snapshot -> close & keep focus.
    {
        let m2_act = m2_slot.clone();
        let p = paths.clone();
        let item = op_item.clone();
        run_in_core(&mut core, 23, move || {
            let m2 = m2_act.borrow().unwrap();
            m2.open_today_comparison(p, item);
        });
    }
    {
        let m2_poll = m2_slot.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let m2 = m2_poll.borrow().unwrap();
            run_in_core(c, 24, move || {
                *d.borrow_mut() = !m2.today_compare_loading.get_untracked()
                    && m2.today_compare_data.with_untracked(|v| v.is_some());
            });
            *done.borrow()
        });
    }
    {
        let m2_act = m2_slot.clone();
        let expected_key = op_item.item_key.clone();
        let expected_snap = snap_p1.snapshot_id.clone();
        run_in_core(&mut core, 25, move || {
            let m2 = m2_act.borrow().unwrap();
            let cmp = m2
                .today_compare_data
                .get_untracked()
                .expect("comparison loaded");
            assert_eq!(cmp.bound_judgment_version, 1);
            assert!(
                cmp.historical_judgment
                    .as_ref()
                    .is_some_and(|j| j.how_it_makes_money.contains(v1_wording)),
                "A4 comparison must preserve exact v1 wording"
            );
            assert!(
                cmp.evidence_snapshots
                    .iter()
                    .any(|s| s.snapshot_id == expected_snap),
                "A4 comparison must bind Period 1 snapshot (never overwritten by Period 2)"
            );
            m2.close_today_comparison();
            assert_eq!(
                m2.today_compare_focused_key.get_untracked().as_deref(),
                Some(expected_key.as_str()),
                "closing A4 comparison must preserve focus on the same item"
            );
            assert!(
                m2.today_review
                    .get_untracked()
                    .unwrap()
                    .pending_items
                    .iter()
                    .any(|i| i.item_key == expected_key),
                "closing A4 comparison must NEVER resolve the review item"
            );
        });
    }

    // 10. A5 Revise -> Cancel without confirming -> item MUST remain pending.
    {
        let m2_act = m2_slot.clone();
        let item = op_item.clone();
        run_in_core(&mut core, 26, move || {
            let m2 = m2_act.borrow().unwrap();
            m2.start_today_revision(&item);
            assert!(m2.pending_today_revision.get_untracked().is_some());
            m2.cancel_today_revision();
            assert!(m2.pending_today_revision.get_untracked().is_none());
            assert!(
                m2.today_review
                    .get_untracked()
                    .unwrap()
                    .pending_items
                    .iter()
                    .any(|i| i.item_key == item.item_key),
                "cancelling Revise without confirming must leave item pending"
            );
        });
    }

    // 11. A6 explicit Wait on OperatingChange item -> persists explicit trigger across restart!
    {
        let m2_act = m2_slot.clone();
        let p = paths.clone();
        let item = op_item.clone();
        run_in_core(&mut core, 27, move || {
            let m2 = m2_act.borrow().unwrap();
            let syncing = signal(false);
            let catching = signal(false);
            m2.resolve_today_item_wait(
                p,
                item.item_key,
                item.ticker,
                WaitTriggerCondition::NextFiling {
                    form_type: "10-Q".to_owned(),
                    min_filing_date: None,
                    note: "Wait for next 10-Q renewal disclosure".to_owned(),
                },
                syncing,
                catching,
            );
        });
    }
    {
        let m2_poll = m2_slot.clone();
        let waited_key = op_item.item_key.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let m2 = m2_poll.borrow().unwrap();
            let wk = waited_key.clone();
            run_in_core(c, 28, move || {
                *d.borrow_mut() = !m2.today_review_loading.get_untracked()
                    && m2.today_review.with_untracked(|q| {
                        q.as_ref()
                            .is_some_and(|q| !q.pending_items.iter().any(|i| i.item_key == wk))
                    });
            });
            *done.borrow()
        });
    }

    // 12. Record explicit Reject on the remaining PriceTrigger item.
    {
        let m2_act = m2_slot.clone();
        let p = paths.clone();
        let item = price_item.clone();
        run_in_core(&mut core, 29, move || {
            let m2 = m2_act.borrow().unwrap();
            let syncing = signal(false);
            let catching = signal(false);
            m2.resolve_today_item(
                p,
                item.item_key,
                item.ticker,
                ReviewResolution::Reject,
                "Reject price trigger while operating premise is challenged".to_owned(),
                syncing,
                catching,
            );
        });
    }
    {
        let m2_poll = m2_slot.clone();
        let rejected_key = price_item.item_key.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let m2 = m2_poll.borrow().unwrap();
            let rk = rejected_key.clone();
            run_in_core(c, 30, move || {
                *d.borrow_mut() = !m2.today_review_loading.get_untracked()
                    && m2.today_review.with_untracked(|q| {
                        q.as_ref()
                            .is_some_and(|q| !q.pending_items.iter().any(|i| i.item_key == rk))
                    });
            });
            *done.borrow()
        });
    }

    // 13. Close & RESTART headless Core completely from disk, verifying Wait & Reject survive!
    drop(ds_slot);
    drop(app_slot);
    drop(mon_slot);
    drop(m2_slot);
    drop(core);

    let mut restarted_core = Core::new(ApproxTextEngine, size(px(1280.0), px(800.0)));
    let m2_restarted: Rc<RefCell<Option<M2Store>>> = Rc::new(RefCell::new(None));
    {
        let m2_init = m2_restarted.clone();
        let p = paths.clone();
        run_in_core(&mut restarted_core, 40, move || {
            let (_owner, m2) = create_root(M2Store::new);
            m2.refresh_today_review_guarded(p, false, false);
            *m2_init.borrow_mut() = Some(m2);
        });
    }
    {
        let m2_poll = m2_restarted.clone();
        pump_until(&mut restarted_core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let m2 = m2_poll.borrow().unwrap();
            run_in_core(c, 41, move || {
                *d.borrow_mut() = !m2.today_review_loading.get_untracked()
                    && m2.today_review.with_untracked(|q| q.is_some());
            });
            *done.borrow()
        });
    }
    {
        let m2_check = m2_restarted.clone();
        let waited_key = op_item.item_key.clone();
        let rejected_key = price_item.item_key.clone();
        run_in_core(&mut restarted_core, 42, move || {
            let m2 = m2_check.borrow().unwrap();
            let q = m2
                .today_review
                .get_untracked()
                .expect("restarted queue loaded");
            assert!(
                !q.pending_items
                    .iter()
                    .any(|i| i.item_key == waited_key || i.item_key == rejected_key),
                "waited and rejected items must remain suppressed across restart"
            );
        });
    }

    // 14. B5 Cleanup Dry-Run + Backup + Restore to empty directory through headless BackupStore.
    let bk_slot: Rc<RefCell<Option<BackupStore>>> = Rc::new(RefCell::new(None));
    {
        let bk_init = bk_slot.clone();
        let p = paths.clone();
        run_in_core(&mut restarted_core, 50, move || {
            let (_owner, bk) = create_root(BackupStore::new);
            bk.run_cleanup_dry_run(p, None, Some(StorageCategory::SecFilingsCache));
            *bk_init.borrow_mut() = Some(bk);
        });
    }
    {
        let bk_poll = bk_slot.clone();
        pump_until(&mut restarted_core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let bk = bk_poll.borrow().unwrap();
            run_in_core(c, 51, move || {
                *d.borrow_mut() = !bk.cleanup_preview_loading.get_untracked()
                    && bk.cleanup_preview.with_untracked(|v| v.is_some());
            });
            *done.borrow()
        });
    }
    {
        let bk_act = bk_slot.clone();
        let p = paths.clone();
        let bd = backup_dir.clone();
        run_in_core(&mut restarted_core, 52, move || {
            let bk = bk_act.borrow().unwrap();
            let dry = bk.cleanup_preview.get_untracked().expect("dry run loaded");
            assert!(
                !dry.protected_assets.is_empty(),
                "cleanup dry-run must enumerate protected personal assets"
            );
            bk.create_backup(p, bd);
        });
    }
    {
        let bk_poll = bk_slot.clone();
        pump_until(&mut restarted_core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let bk = bk_poll.borrow().unwrap();
            run_in_core(c, 53, move || {
                *d.borrow_mut() = !bk.backup_busy.get_untracked()
                    && bk.backup_create_report.with_untracked(|v| v.is_some());
            });
            *done.borrow()
        });
    }
    {
        let bk_act = bk_slot.clone();
        let p = paths.clone();
        let bd = backup_dir.clone();
        let rd = restore_dir.clone();
        run_in_core(&mut restarted_core, 54, move || {
            let bk = bk_act.borrow().unwrap();
            bk.restore_to_empty_dir(p, bd, rd);
        });
    }
    {
        let bk_poll = bk_slot.clone();
        pump_until(&mut restarted_core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let bk = bk_poll.borrow().unwrap();
            run_in_core(c, 55, move || {
                *d.borrow_mut() = !bk.restore_busy.get_untracked()
                    && bk.restore_checklist.with_untracked(|v| v.is_some());
            });
            *done.borrow()
        });
    }
    {
        let bk_check = bk_slot.clone();
        run_in_core(&mut restarted_core, 56, move || {
            let bk = bk_check.borrow().unwrap();
            let checklist = bk
                .restore_checklist
                .get_untracked()
                .expect("restore checklist loaded");
            assert!(
                checklist
                    .items
                    .iter()
                    .all(|item| item.status != RestoreCheckStatus::Mismatch),
                "all 4 post-restore verification items must pass without mismatch: {:?}",
                checklist.items
            );
        });
    }

    // 15. Cross-check EVERY persisted record in the restored copy against `m3_core`.
    let restored_paths = WorkspacePaths::from_root(restore_dir.clone());
    let restored_wl = store::load_watchlist(&restored_paths).unwrap();
    assert_eq!(restored_wl.companies.len(), 1);
    assert_eq!(restored_wl.companies[0].ticker, "QHMS");

    let restored_u = understanding::load_understanding(&restored_paths, "QHMS")
        .unwrap()
        .expect("understanding v1 restored");
    assert_eq!(restored_u.current_version, 1);
    assert_eq!(restored_u.history[0].notes.how_it_makes_money, v1_wording);
    assert_eq!(restored_u.history[0].bound_excerpts.len(), 1);
    assert_eq!(
        restored_u.history[0].evidence_snapshot_id.as_deref(),
        Some(snap_p1.snapshot_id.as_str())
    );

    assert!(
        evidence_snapshot::verify_evidence_snapshot(&restored_paths, &snap_p1.snapshot_id)
            .unwrap()
            .valid
    );
    assert!(
        evidence_snapshot::verify_evidence_snapshot(&restored_paths, &snap_p2.snapshot_id)
            .unwrap()
            .valid
    );

    let restored_conds =
        operating_monitor::list_operating_conditions(&restored_paths, "QHMS").unwrap();
    assert_eq!(restored_conds.len(), 2);

    let restored_plan = valuation_plan::load_valuation_history(&restored_paths, "QHMS")
        .unwrap()
        .expect("valuation plan history restored");
    assert_eq!(restored_plan.current_version, 2);
    assert!(
        restored_plan
            .versions
            .last()
            .unwrap()
            .waiting_plan
            .needs_review
    );

    let restored_ledger = today_review::load_today_review_ledger(&restored_paths).unwrap();
    let waited_entry = restored_ledger
        .resolutions
        .get(&op_item.item_key)
        .expect("explicit wait entry restored");
    assert!(matches!(
        waited_entry.resolution,
        ReviewResolution::WaitNextFiling { .. }
    ));
    assert!(matches!(
        waited_entry.wait_condition,
        Some(WaitTriggerCondition::NextFiling { ref form_type, .. }) if form_type == "10-Q"
    ));
    let rejected_entry = restored_ledger
        .resolutions
        .get(&price_item.item_key)
        .expect("explicit reject entry restored");
    assert_eq!(rejected_entry.resolution, ReviewResolution::Reject);

    let restored_notes =
        discovery_excerpts::load_discovery_notes(&restored_paths, DiscoveryMode::Workspace)
            .unwrap();
    assert!(
        restored_notes
            .open_questions
            .get("QHMS")
            .is_some_and(|qs| !qs.is_empty()),
        "discovery open question restored"
    );

    let _ = fs::remove_dir_all(&ws_root);
    let _ = fs::remove_dir_all(&backup_dir);
    let _ = fs::remove_dir_all(&restore_dir);
}

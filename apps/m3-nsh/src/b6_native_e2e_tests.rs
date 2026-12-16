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
use crate::stores::sync_review_bridge;
use crate::stores::{AppStore, BackupStore, DiscoveryStore, M2Store};
use crate::views::understanding_panel::{
    UnderstandingEditorState, submit_understanding_confirm, submit_understanding_revoke,
};
use crate::views::valuation_diff_view;
use crate::views::valuation_panel::{ValuationEditorState, submit_valuation_plan};
use m3_core::discovery::{self, DiscoveryOptions, DiscoveryScanState};
use m3_core::discovery_excerpts::{self, DiscoveryMode, ExcerptLookup, PrimarySourceExcerpt};
use m3_core::evidence_snapshot;
use m3_core::model::{
    AnnualMetricRow, Bucket, CompanyEntry, DataSource, MungerReport, PriceSnapshot,
    StrikeZoneStatus, SyncStatusFile, SyncTickerStatus, ValuationAssumptions, WatchlistFile,
};
use m3_core::operating_monitor::{self, ConditionCheckMode, OperatingMetricKind};
use m3_core::storage::StorageCategory;
use m3_core::store::{self, WorkspacePaths};
use m3_core::sync_review_hook;
use m3_core::today_review::{self, ReviewCategory, ReviewResolution, WaitTriggerCondition};
use m3_core::understanding::{self, OwnershipWillingness, UnderstandingLevel};
use m3_core::understanding_evidence::ExcerptVerificationStatus;
use m3_core::valuation_plan::{self, PlanQuote, ScenarioCalculation, WaitingTrigger};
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

    // Period 1 raw SEC issuer JSON (for H2 preserved provenance) + report: OE/share = 340 / 100 = 3.40.
    let raw_sec_p1 = br#"{"cik":909832,"entityName":"Qinghe Membership Stores","facts":{}}"#;
    let raw_sec_p1_sha = "6c842dc3d7889be0218f08532639af7347ac045a446973e25f99c2f048035b98";
    let sec_cache_path = paths.sec_raw_path(cik);
    fs::create_dir_all(sec_cache_path.parent().unwrap()).unwrap();
    fs::write(&sec_cache_path, raw_sec_p1).unwrap();
    let report_p1 = build_report(
        "QHMS",
        cik,
        raw_sec_p1_sha,
        vec![sample_annual_row("FY2024", "2024-12-31", 500, 340, 100)],
        Decimal::from(48),
    );
    store::write_json_atomic(&paths.computed_report_path("QHMS"), &report_p1).unwrap();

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

    let viewed_excerpt_slot: Rc<RefCell<Option<PrimarySourceExcerpt>>> =
        Rc::new(RefCell::new(None));
    {
        let ds_act = ds_slot.clone();
        let ve_slot = viewed_excerpt_slot.clone();
        let p = paths.clone();
        run_in_core(&mut core, 3, move || {
            let ds = ds_act.borrow().unwrap();
            let lookup = ds.excerpt_result.get_untracked().expect("excerpt loaded");
            match lookup {
                ExcerptLookup::Available(ex) => {
                    assert_eq!(ex.ticker, "QHMS");
                    assert!(!ex.is_demo);
                    assert!(ex.excerpt_text.contains("Membership fees"));
                    *ve_slot.borrow_mut() = Some(ex.clone());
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
    let viewed_excerpt_p1 = viewed_excerpt_slot.borrow().clone().unwrap();
    let saved_notes =
        discovery_excerpts::load_discovery_notes(&paths, DiscoveryMode::Workspace).unwrap();
    assert!(
        saved_notes
            .open_questions
            .get("QHMS")
            .is_some_and(|qs| !qs.is_empty()),
        "open research doubt persisted"
    );

    // 4. Confirm HumanDirect understanding v1 through real desktop AppStore + UnderstandingEditorState
    //    (binding viewed Period 1 excerpt + auto-captured H2 preserved EvidenceSnapshot), and prove
    //    2-company switching (`QHMS` <-> `COST`), stale-window guard, and revoke + re-confirm.
    let v1_wording = "会员费持续增长且老会员续费率稳定在 92% 以上";
    let owners_slot: Rc<RefCell<Vec<nsh_core::element::Owner>>> = Rc::new(RefCell::new(Vec::new()));
    let app_slot: Rc<RefCell<Option<AppStore>>> = Rc::new(RefCell::new(None));
    let mon_slot: Rc<RefCell<Option<MonitorStore>>> = Rc::new(RefCell::new(None));
    let u_ed_slot: Rc<RefCell<Option<UnderstandingEditorState>>> = Rc::new(RefCell::new(None));
    {
        let o_init = owners_slot.clone();
        let a_init = app_slot.clone();
        let m_init = mon_slot.clone();
        let u_init = u_ed_slot.clone();
        let p = paths.clone();
        let ex_p1 = viewed_excerpt_p1.clone();
        run_in_core(&mut core, 10, move || {
            let (owner, (app, mon, u_ed)) = create_root(|| {
                let app = AppStore::new(p);
                app.selected_ticker.set("QHMS".to_owned());
                app.company_open.set(true);
                app.discovery.selected_demo_mode.set(false);
                app.discovery
                    .excerpt_result
                    .set(Some(ExcerptLookup::Available(ex_p1)));
                let mon = MonitorStore::new(app);
                let u_ed = UnderstandingEditorState::new("QHMS");
                u_ed.understanding.set(UnderstandingLevel::Understood);
                u_ed.willing_to_own.set(OwnershipWillingness::Yes);
                u_ed.how_it_makes_money.set(v1_wording.to_owned());
                u_ed.why_customers_stay
                    .set("低价精选与稳定会员复购".to_owned());
                u_ed.why_competitors_cant_replace
                    .set("会员规模与供应链效率".to_owned());
                u_ed.where_cash_goes
                    .set("低维护资本开支与稳健开店".to_owned());
                u_ed.management_trust.set("公开披露关键经营指标".to_owned());
                u_ed.falsification_facts
                    .set("每股股东盈余跌破 3 元\n同口径老会员续费率连续两期下降".to_owned());
                // Two-step sign-off guard: submitting without confirm_armed must refuse.
                submit_understanding_confirm(app, u_ed);
                assert!(
                    u_ed.form_error.get_untracked().is_some(),
                    "unarmed confirmation must be blocked by two-step sign-off guard"
                );
                // Stale-window guard: switching to COST while editor is bound to QHMS must refuse.
                u_ed.confirm_armed.set(true);
                u_ed.form_error.set(None);
                app.selected_ticker.set("COST".to_owned());
                submit_understanding_confirm(app, u_ed);
                assert!(
                    u_ed.form_error.get_untracked().is_some(),
                    "stale-window ticker mismatch must block confirmation"
                );
                // Switch back to QHMS and submit cleanly.
                app.selected_ticker.set("QHMS".to_owned());
                u_ed.form_error.set(None);
                submit_understanding_confirm(app, u_ed);
                (app, mon, u_ed)
            });
            o_init.borrow_mut().push(owner);
            *a_init.borrow_mut() = Some(app);
            *m_init.borrow_mut() = Some(mon);
            *u_init.borrow_mut() = Some(u_ed);
        });
    }
    {
        let u_poll = u_ed_slot.clone();
        let a_poll = app_slot.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let u_ed = u_poll.borrow().unwrap();
            let app = a_poll.borrow().unwrap();
            run_in_core(c, 11, move || {
                *d.borrow_mut() = !u_ed.submitting.get_untracked()
                    && app
                        .m2
                        .understanding_record
                        .with_untracked(|r| r.as_ref().is_some_and(|u| u.current_version == 1));
            });
            *done.borrow()
        });
    }
    let confirmed = understanding::load_understanding(&paths, "QHMS")
        .unwrap()
        .expect("QHMS understanding v1 persisted via desktop editor");
    assert_eq!(confirmed.current_version, 1);
    assert_eq!(confirmed.history[0].bound_excerpts.len(), 1);
    assert_eq!(
        confirmed.history[0].bound_excerpts[0].verification_status,
        ExcerptVerificationStatus::VerifiedPrimarySource,
        "local SEC filing excerpt must be cryptographically VerifiedPrimarySource"
    );
    let snap_p1_id = confirmed.history[0]
        .evidence_snapshot_id
        .clone()
        .expect("Period 1 snapshot auto-captured on desktop sign-off");
    assert!(
        evidence_snapshot::verify_evidence_snapshot(&paths, &snap_p1_id)
            .unwrap()
            .preserved_sec_verified,
        "H2 preserved SEC original must be verified for Period 1 snapshot"
    );

    // 4b. 2-company switch (`COST`): confirm v1 -> revoke v2 -> re-confirm v3 via desktop editor.
    let cost_u_slot: Rc<RefCell<Option<UnderstandingEditorState>>> = Rc::new(RefCell::new(None));
    {
        let o_init = owners_slot.clone();
        let a_act = app_slot.clone();
        let c_init = cost_u_slot.clone();
        run_in_core(&mut core, 101, move || {
            let app = a_act.borrow().unwrap();
            let (owner, c_ed) = create_root(|| {
                app.selected_ticker.set("COST".to_owned());
                let ed = UnderstandingEditorState::new("COST");
                ed.understanding.set(UnderstandingLevel::Understood);
                ed.willing_to_own.set(OwnershipWillingness::Yes);
                ed.how_it_makes_money
                    .set("Warehouse membership fees".to_owned());
                ed.confirm_armed.set(true);
                submit_understanding_confirm(app, ed);
                ed
            });
            o_init.borrow_mut().push(owner);
            *c_init.borrow_mut() = Some(c_ed);
        });
    }
    {
        let c_poll = cost_u_slot.clone();
        let p_poll = paths.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let ed = c_poll.borrow().unwrap();
            let p = p_poll.clone();
            run_in_core(c, 102, move || {
                let v1 = understanding::load_understanding(&p, "COST")
                    .ok()
                    .flatten()
                    .is_some_and(|u| u.current_version == 1);
                *d.borrow_mut() = !ed.submitting.get_untracked() && v1;
            });
            *done.borrow()
        });
    }
    {
        let a_act = app_slot.clone();
        let c_act = cost_u_slot.clone();
        run_in_core(&mut core, 103, move || {
            let app = a_act.borrow().unwrap();
            let ed = c_act.borrow().unwrap();
            ed.expected_version.set(1);
            ed.revoke_reason
                .set("Re-checking renewal cohort data".to_owned());
            submit_understanding_revoke(app, ed);
        });
    }
    {
        let c_poll = cost_u_slot.clone();
        let p_poll = paths.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let ed = c_poll.borrow().unwrap();
            let p = p_poll.clone();
            run_in_core(c, 104, move || {
                let v2 = understanding::load_understanding(&p, "COST")
                    .ok()
                    .flatten()
                    .is_some_and(|u| {
                        u.current_version == 2 && !understanding::is_owner_eligible(&u)
                    });
                *d.borrow_mut() = !ed.submitting.get_untracked() && v2;
            });
            *done.borrow()
        });
    }
    {
        let a_act = app_slot.clone();
        let c_act = cost_u_slot.clone();
        run_in_core(&mut core, 105, move || {
            let app = a_act.borrow().unwrap();
            let ed = c_act.borrow().unwrap();
            ed.expected_version.set(2);
            ed.understanding.set(UnderstandingLevel::Understood);
            ed.willing_to_own.set(OwnershipWillingness::Yes);
            ed.how_it_makes_money
                .set("Warehouse membership fees re-verified".to_owned());
            ed.confirm_armed.set(true);
            submit_understanding_confirm(app, ed);
        });
    }
    {
        let c_poll = cost_u_slot.clone();
        let p_poll = paths.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let ed = c_poll.borrow().unwrap();
            let p = p_poll.clone();
            run_in_core(c, 106, move || {
                let v3 = understanding::load_understanding(&p, "COST")
                    .ok()
                    .flatten()
                    .is_some_and(|u| {
                        u.current_version == 3 && understanding::is_owner_eligible(&u)
                    });
                *d.borrow_mut() = !ed.submitting.get_untracked() && v3;
            });
            *done.borrow()
        });
    }
    // Switch back to QHMS and reload M2 state before creating operating conditions.
    {
        let a_act = app_slot.clone();
        let p = paths.clone();
        run_in_core(&mut core, 107, move || {
            let app = a_act.borrow().unwrap();
            app.selected_ticker.set("QHMS".to_owned());
            app.m2.load_company_m2_state(p, "QHMS");
        });
    }
    {
        let m_poll = mon_slot.clone();
        let a_poll = app_slot.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let mon = m_poll.borrow().unwrap();
            let app = a_poll.borrow().unwrap();
            run_in_core(c, 108, move || {
                *d.borrow_mut() = !mon.busy.get_untracked()
                    && app.m2.understanding_ticker.get_untracked().as_deref() == Some("QHMS")
                    && app
                        .m2
                        .understanding_record
                        .with_untracked(|r| r.as_ref().is_some_and(|u| u.current_version == 1));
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

    // 6. Save valuation plan (A7) via desktop ValuationEditorState + submit_valuation_plan:
    //    conservative 3×15=45, base 4×18=72, alert_price=42, willing_price=40.
    let v_ed_slot: Rc<RefCell<Option<ValuationEditorState>>> = Rc::new(RefCell::new(None));
    {
        let o_init = owners_slot.clone();
        let a_act = app_slot.clone();
        let v_init = v_ed_slot.clone();
        run_in_core(&mut core, 16, move || {
            let app = a_act.borrow().unwrap();
            let (owner, v_ed) = create_root(|| {
                let v_ed = ValuationEditorState::new("QHMS");
                v_ed.cons_oe.set("3".to_owned());
                v_ed.cons_mult.set("15".to_owned());
                v_ed.cons_source.set("3 x 15 = 45".to_owned());
                v_ed.base_oe.set("4".to_owned());
                v_ed.base_mult.set("18".to_owned());
                v_ed.base_source.set("4 x 18 = 72".to_owned());
                v_ed.willing_price.set("40".to_owned());
                v_ed.alert_price.set("42".to_owned());
                submit_valuation_plan(app, v_ed);
                v_ed
            });
            o_init.borrow_mut().push(owner);
            *v_init.borrow_mut() = Some(v_ed);
        });
    }
    {
        let v_poll = v_ed_slot.clone();
        let p_poll = paths.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let v_ed = v_poll.borrow().unwrap();
            let p = p_poll.clone();
            run_in_core(c, 17, move || {
                let saved = valuation_plan::load_valuation_history(&p, "QHMS")
                    .ok()
                    .flatten()
                    .is_some_and(|h| h.current_version == 1);
                *d.borrow_mut() = !v_ed.submitting.get_untracked() && saved;
            });
            *done.borrow()
        });
    }
    let plan_v1 = valuation_plan::load_valuation_history(&paths, "QHMS")
        .unwrap()
        .expect("QHMS valuation plan v1 persisted via desktop editor")
        .versions
        .into_iter()
        .last()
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

    // 6b. P3 Valuation Revision Diff (`45 -> 30` with `willing_price=40 > 30` warning) via
    //     desktop ValuationEditorState on COST so QHMS stays at v1 for Period 2 auto-pause.
    let cost_v_slot: Rc<RefCell<Option<ValuationEditorState>>> = Rc::new(RefCell::new(None));
    {
        let o_init = owners_slot.clone();
        let a_act = app_slot.clone();
        let cv_init = cost_v_slot.clone();
        run_in_core(&mut core, 18, move || {
            let app = a_act.borrow().unwrap();
            let (owner, cv_ed) = create_root(|| {
                app.selected_ticker.set("COST".to_owned());
                let cv_ed = ValuationEditorState::new("COST");
                cv_ed.cons_oe.set("3".to_owned());
                cv_ed.cons_mult.set("15".to_owned());
                cv_ed.cons_source.set("FY2024 baseline".to_owned());
                cv_ed.willing_price.set("40".to_owned());
                cv_ed.waiting_reason.set("Wait for $40".to_owned());
                submit_valuation_plan(app, cv_ed);
                cv_ed
            });
            o_init.borrow_mut().push(owner);
            *cv_init.borrow_mut() = Some(cv_ed);
        });
    }
    {
        let cv_poll = cost_v_slot.clone();
        let p_poll = paths.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let cv_ed = cv_poll.borrow().unwrap();
            let p = p_poll.clone();
            run_in_core(c, 19, move || {
                let saved = valuation_plan::load_valuation_history(&p, "COST")
                    .ok()
                    .flatten()
                    .is_some_and(|h| h.current_version == 1);
                *d.borrow_mut() = !cv_ed.submitting.get_untracked() && saved;
            });
            *done.borrow()
        });
    }
    {
        let a_act = app_slot.clone();
        let cv_act = cost_v_slot.clone();
        let hist_v1 = valuation_plan::load_valuation_history(&paths, "COST")
            .unwrap()
            .unwrap();
        run_in_core(&mut core, 110, move || {
            let app = a_act.borrow().unwrap();
            let cv_ed = cv_act.borrow().unwrap();
            cv_ed.seed_from_history("COST", Some(&hist_v1));
            cv_ed.cons_oe.set("2".to_owned());
            cv_ed
                .cons_source
                .set("FY2025 margin compression".to_owned());
            cv_ed
                .waiting_reason
                .set("OE/sh dropped 3 -> 2; re-checking $40 willing price".to_owned());
            submit_valuation_plan(app, cv_ed);
        });
    }
    {
        let cv_poll = cost_v_slot.clone();
        let p_poll = paths.clone();
        pump_until(&mut core, move |c| {
            let done = Rc::new(RefCell::new(false));
            let d = done.clone();
            let cv_ed = cv_poll.borrow().unwrap();
            let p = p_poll.clone();
            run_in_core(c, 111, move || {
                let saved = valuation_plan::load_valuation_history(&p, "COST")
                    .ok()
                    .flatten()
                    .is_some_and(|h| h.current_version == 2);
                *d.borrow_mut() = !cv_ed.submitting.get_untracked() && saved;
            });
            *done.borrow()
        });
    }
    let cost_hist = valuation_plan::load_valuation_history(&paths, "COST")
        .unwrap()
        .expect("COST v2 saved");
    let rev_diff = valuation_diff_view::build_valuation_revision_diff(&cost_hist)
        .expect("v1->v2 revision diff built");
    assert_eq!(
        rev_diff.scenarios[0].prior_ref_price,
        Some(Decimal::from(45))
    );
    assert_eq!(
        rev_diff.scenarios[0].revised_ref_price,
        Some(Decimal::from(30))
    );
    assert_eq!(
        rev_diff.scenarios[0].delta_ref_price,
        Some(Decimal::from(-15))
    );
    assert_eq!(
        rev_diff.willing_exceeds_conservative_warning,
        Some((Decimal::from(40), Decimal::from(30))),
        "willing_price 40 > revised conservative 30 must surface explicit warning"
    );
    {
        let a_act = app_slot.clone();
        run_in_core(&mut core, 112, move || {
            a_act
                .borrow()
                .unwrap()
                .selected_ticker
                .set("QHMS".to_owned());
        });
    }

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

    // 7. Run H3 post-sync review hook + desktop sync_review_bridge::apply_sync_completion:
    //    captures verified Period 2 snapshot, challenges OE/share (2.50 < 3), keeps
    //    ManualFilingRead as NeedsManualVerification, pauses plan v1 -> v2, and is idempotent.
    let sync_status_1 = SyncStatusFile {
        schema_version: 1,
        synced_at_ms: store::now_ms(),
        benchmark_ok: true,
        benchmark_error: None,
        tickers: vec![SyncTickerStatus {
            ticker: "QHMS".to_owned(),
            financials_ok: true,
            price_ok: true,
            error: None,
        }],
    };
    let hook1 = sync_review_hook::run_post_sync_review_hook(&paths, &sync_status_1).unwrap();
    assert!(!hook1.snapshots_captured.is_empty());
    assert_eq!(hook1.newly_challenged_tickers, vec!["QHMS".to_owned()]);
    let paused_plan = valuation_plan::load_valuation_history(&paths, "QHMS")
        .unwrap()
        .expect("QHMS plan exists");
    assert_eq!(paused_plan.current_version, 2);
    assert!(
        paused_plan
            .versions
            .last()
            .unwrap()
            .waiting_plan
            .needs_review
    );

    let mut sync_status_2 = sync_status_1.clone();
    sync_status_2.synced_at_ms += 1_000;
    let hook2 = sync_review_hook::run_post_sync_review_hook(&paths, &sync_status_2).unwrap();
    assert!(
        hook2.newly_challenged_tickers.is_empty(),
        "second post-sync hook on unchanged Period 2 snapshot must be idempotent"
    );
    assert_eq!(
        valuation_plan::load_valuation_history(&paths, "QHMS")
            .unwrap()
            .unwrap()
            .current_version,
        2
    );

    let snap_p2_id = evidence_snapshot::list_evidence_snapshots(&paths, Some("QHMS"))
        .unwrap()
        .into_iter()
        .find(|s| s.snapshot_id != snap_p1_id)
        .expect("Period 2 snapshot captured by post-sync review hook")
        .snapshot_id;

    // 8. Apply sync completion on the UI thread via sync_review_bridge::apply_sync_completion
    //    and verify OperatingChange appears ABOVE PriceTrigger in AppStore::m2.today_review.
    let m2_slot: Rc<RefCell<Option<M2Store>>> = Rc::new(RefCell::new(None));
    {
        let a_act = app_slot.clone();
        let m2_init = m2_slot.clone();
        let started_root = paths.repo_root.clone();
        let sync_res = Ok((sync_status_1, hook1));
        run_in_core(&mut core, 20, move || {
            let app = a_act.borrow().unwrap();
            sync_review_bridge::apply_sync_completion(app, &started_root, sync_res);
            assert!(
                app.notice
                    .get_untracked()
                    .is_some_and(|(n, is_err)| !is_err && n.contains("QHMS")),
                "desktop sync notice must announce QHMS operating review trigger"
            );
            *m2_init.borrow_mut() = Some(app.m2);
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
        let expected_snap = snap_p1_id.clone();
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
        Some(snap_p1_id.as_str())
    );
    assert_eq!(
        restored_u.history[0].bound_excerpts[0].verification_status,
        ExcerptVerificationStatus::VerifiedPrimarySource
    );

    let restored_snap_p1 =
        evidence_snapshot::verify_evidence_snapshot(&restored_paths, &snap_p1_id).unwrap();
    assert!(restored_snap_p1.valid);
    assert!(
        restored_snap_p1.preserved_sec_verified,
        "H2 preserved SEC original must survive cache cleanup + backup + restore"
    );
    assert!(
        evidence_snapshot::verify_evidence_snapshot(&restored_paths, &snap_p2_id)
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

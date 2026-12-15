//! Headless reactive tests for M2 desktop 3-entry convergence and P1–P3 integration.

use crate::stores::{M2Store, PrimaryNavGroup, WorkspaceTab};
use m3_core::discovery::DiscoveryScanState;
use m3_core::i18n::UiLang;
use m3_core::store::WorkspacePaths;
use m3_core::today_review::{self, ReviewCategory, ReviewResolution, TodayQuietState};
use m3_core::understanding::{
    self, ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
    UnderstandingLevel,
};
use m3_core::valuation_plan::{
    self, OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput,
};
use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
use nsh_core::prelude::{px, size};
use nsh_core::{ApproxTextEngine, Core, Op};
use rust_decimal::Decimal;
use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_empty_workspace(label: &str) -> WorkspacePaths {
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "m3_nsh_m2_test_{label}_{}_{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    WorkspacePaths::from_root(root)
}

// NSH catches panics inside RustCall. Require a completed callback and return its value
// so tests can assert on reactive snapshots outside that boundary.
fn run_in_core<T: 'static>(
    core: &mut Core<ApproxTextEngine>,
    call: u32,
    f: impl FnOnce() -> T + 'static,
) -> T {
    let result = Rc::new(Cell::new(None));
    let out = result.clone();
    let slot = RefCell::new(Some(f));
    core.apply(Op::Rust(RustOp {
        call,
        run: RustCall::Op(Box::new(move |_| {
            if let Some(cb) = slot.borrow_mut().take() {
                out.set(Some(cb()));
            }
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
    result.take().expect("NSH callback did not complete")
}

fn pump_until(
    core: &mut Core<ApproxTextEngine>,
    mut pred: impl FnMut(&mut Core<ApproxTextEngine>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pred(core) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for off-thread M2 reactive state"
        );
        core.run_component_tasks();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn m2_empty_workspace_discovery_loads_off_thread_without_mutating_watchlist() {
    let paths = temp_empty_workspace("discovery_readonly");
    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let m2_slot: Rc<RefCell<Option<M2Store>>> = Rc::new(RefCell::new(None));

    // 1. Initialize M2Store inside NSH runtime and trigger off-thread P1 discovery.
    let m2_init = m2_slot.clone();
    let p1 = paths.clone();
    run_in_core(&mut core, 1, move || {
        let (_owner, m2) = create_root(M2Store::new);
        m2.refresh_discovery(p1, false, None);
        *m2_init.borrow_mut() = Some(m2);
    });

    let m2_poll = m2_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_poll.borrow().unwrap();
        run_in_core(c, 2, move || {
            *r.borrow_mut() = !m2.discovery_loading.get_untracked()
                && m2.discovery_feed.get_untracked().is_some();
        });
        *ready.borrow()
    });

    let m2_check = m2_slot.clone();
    let p2 = paths.clone();
    run_in_core(&mut core, 3, move || {
        let m2 = m2_check.borrow().unwrap();
        let feed = m2.discovery_feed.get_untracked().unwrap();
        assert_eq!(feed.state, DiscoveryScanState::NotStarted);
        assert!(!feed.llm_required);
        assert!(!feed.mutates_personal_watchlist);
        // Toggle isolated read-only demo fixture.
        m2.set_discovery_demo(p2, true);
    });

    let m2_poll2 = m2_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_poll2.borrow().unwrap();
        run_in_core(c, 4, move || {
            *r.borrow_mut() = !m2.discovery_loading.get_untracked()
                && m2
                    .discovery_feed
                    .get_untracked()
                    .is_some_and(|f| f.demo_mode);
        });
        *ready.borrow()
    });

    let m2_check2 = m2_slot.clone();
    let p3 = paths.clone();
    run_in_core(&mut core, 5, move || {
        let m2 = m2_check2.borrow().unwrap();
        let demo = m2.discovery_feed.get_untracked().unwrap();
        assert_eq!(demo.state, DiscoveryScanState::Ready);
        assert_eq!(demo.candidates.len(), 1);
        assert!(demo.candidates[0].is_expensive);
        assert_eq!(demo.incomplete_skipped.len(), 1);
        m2.exclude_discovery_ticker(p3, "QHMS");
    });

    let m2_poll3 = m2_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_poll3.borrow().unwrap();
        run_in_core(c, 6, move || {
            *r.borrow_mut() = !m2.discovery_loading.get_untracked()
                && m2
                    .discovery_feed
                    .get_untracked()
                    .is_some_and(|f| f.candidates.is_empty());
        });
        *ready.borrow()
    });

    // Personal workbench files must NEVER be created by discovery, demo, or dismiss.
    assert!(!paths.watchlist_path().exists());
    assert!(!paths.dossiers_dir().exists());
    assert!(!paths.journal_path().exists());
    assert!(!paths.lake_db_path().exists());

    let _ = fs::remove_dir_all(&paths.repo_root);
}

fn seed_cost_plan(paths: &WorkspacePaths) {
    // Seed COST with P2 confirmed + P3 waiting plan ($40 willing price).
    understanding::confirm_understanding(
        paths,
        &ConfirmUnderstandingRequest {
            ticker: "COST".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: SixQuestionNotes {
                how_it_makes_money: "Membership fees".to_owned(),
                next_question: Some("Check renewal cohort".to_owned()),
                ..SixQuestionNotes::default()
            },
            change_summary: "COST v1".to_owned(),
            evidence_snapshot_id: None,
        },
    )
    .unwrap();
    valuation_plan::save_valuation_plan(
        paths,
        &SaveValuationPlanRequest {
            ticker: "COST".to_owned(),
            expected_version: 0,
            scenarios: vec![ValuationScenarioInput {
                label: "conservative".to_owned(),
                per_share_owner_earnings: Some(Decimal::from(3)),
                multiple: Some(Decimal::from(15)),
                assumptions_source: "owner".to_owned(),
                maintenance_capex_note: None,
            }],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(40)),
                alert_price: Some(Decimal::from(42)),
                waiting_reason: "Wait for 40".to_owned(),
                expires_at_ms: None,
                linked_judgment_version: Some(1),
                evidence_snapshot_id: None,
                needs_review: false,
            },
            formula_description: None,
        },
    )
    .unwrap();
}

fn load_cost_company(core: &mut Core<ApproxTextEngine>, paths: WorkspacePaths) -> M2Store {
    let m2 = run_in_core(core, 10, move || {
        let (_owner, m2) = create_root(M2Store::new);
        m2.load_company_m2_state(paths, "COST");
        m2
    });
    pump_until(core, move |c| {
        run_in_core(c, 11, move || {
            !m2.understanding_loading.get_untracked() && !m2.valuation_loading.get_untracked()
        })
    });
    m2
}

fn monitor_company_store(paths: &WorkspacePaths) -> crate::stores::AppStore {
    let app = crate::stores::AppStore::new(paths.clone());
    app.lang.set(UiLang::En);
    app.company_open.set(true);
    app.selected_ticker.set("COST".into());
    app.m2.understanding_ticker.set(Some("COST".into()));
    app.m2
        .understanding_record
        .set(understanding::load_understanding(paths, "COST").unwrap());
    app
}

#[test]
fn monitor_company_without_a_report_shows_the_saved_note_and_its_mode() {
    use m3_core::operating_monitor::{
        ConditionCheckMode, OperatingCondition, define_operating_condition,
    };
    use nsh_core::{
        MountItem,
        element::{Props, Root},
        prelude::*,
    };

    #[derive(Clone, PartialEq, Props)]
    struct CompanyProps {
        root: Prop<SharedString>,
    }

    #[component]
    fn Company(props: CompanyProps) -> impl IntoElement {
        let paths = WorkspacePaths::from_root(props.root.get().to_string().into());
        crate::views::company::company_view(monitor_company_store(&paths))
    }

    let paths = temp_empty_workspace("monitor_company");
    seed_cost_plan(&paths);
    let note = OperatingCondition::from_wording(
        "note".into(),
        "COST",
        1,
        "Do customers return?".into(),
        ConditionCheckMode::RecordOnly,
        None,
    )
    .unwrap();
    define_operating_condition(&paths, note).unwrap();
    let root = paths.repo_root.display().to_string();
    let mut core = Core::new(ApproxTextEngine, size(px(1380.0), px(880.0)));
    core.mount_root(&Root::new::<Company>(move || CompanyProps {
        root: root.clone().into(),
    }));
    let mut labels = Vec::new();
    pump_until(&mut core, |c| {
        if let Some(batch) = c.commit() {
            for item in batch.items {
                if let MountItem::Text { text, .. } = item {
                    labels.push(text.text.clone());
                }
            }
        }
        labels.iter().any(|s| s == "Do customers return?")
    });
    assert!(labels.iter().any(|s| s.contains("Record only")));
    assert!(labels.iter().any(|s| s == "Add a doubt"));
    fs::remove_dir_all(paths.repo_root).unwrap();
}

#[test]
fn monitor_sign_off_is_single_use_and_cannot_follow_the_user_across_contexts() {
    use crate::stores::monitor_store::MonitorStore;
    use m3_core::operating_monitor::{ConditionCheckMode, list_operating_conditions};

    let first = temp_empty_workspace("monitor_a");
    let second = temp_empty_workspace("monitor_b");
    for paths in [&first, &second] {
        seed_cost_plan(paths);
    }
    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let initial = first.clone();
    let (app, editor) = run_in_core(&mut core, 1, move || {
        create_root(|| {
            let app = monitor_company_store(&initial);
            (app, MonitorStore::new(app))
        })
        .1
    });
    let wait = |core: &mut Core<ApproxTextEngine>| {
        pump_until(core, move |c| run_in_core(c, 2, move || !editor.busy.get()));
    };
    let review = move || {
        editor.open();
        editor.wording.set("Cash per share declining?".into());
        editor.mode.set(ConditionCheckMode::AutoCheckable);
        editor.value.set("3.000000000000000001".into());
        editor.review();
        assert!(editor.reviewed.get().is_some());
    };
    let rejected = move || {
        editor.save();
        assert!(editor.error.get().is_some());
        assert!(editor.reviewed.get().is_none());
    };
    wait(&mut core);
    run_in_core(&mut core, 3, move || {
        review();
        editor.close();
        editor.open();
        rejected();
        review();
        editor.withdraw();
        rejected();
        review();
        editor.wording.set("Changed assumption".into());
        rejected();
        review();
        app.selected_ticker.set("MCO".into());
        rejected();
        app.selected_ticker.set("COST".into());
    });
    wait(&mut core);
    let next = second.clone();
    run_in_core(&mut core, 4, move || {
        review();
        app.paths.set(next); // Same ticker, same eligible v1. Only the workspace changed.
    });
    run_in_core(&mut core, 5, move || {
        assert!(!editor.editing());
        assert!(editor.reviewed.get().is_none());
        rejected();
    });
    wait(&mut core);
    for paths in [&first, &second] {
        assert!(list_operating_conditions(paths, "COST").unwrap().is_empty());
    }
    run_in_core(&mut core, 6, move || {
        review();
        editor.save();
    });
    wait(&mut core);
    let saved = list_operating_conditions(&second, "COST").unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(
        saved[0].threshold,
        Some(Decimal::new(3_000_000_000_000_000_001, 18))
    );
    assert_eq!(saved[0].linked_judgment_version, Some(1));
    run_in_core(&mut core, 7, move || {
        rejected();
        review();
    });
    let revised = understanding::confirm_understanding(
        &second,
        &ConfirmUnderstandingRequest {
            ticker: "COST".into(),
            expected_version: 1,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: SixQuestionNotes::default(),
            change_summary: "Revised thesis".into(),
            evidence_snapshot_id: None,
        },
    )
    .unwrap();
    run_in_core(&mut core, 8, move || {
        app.m2.understanding_record.set(Some(revised));
        rejected();
        review();
    });
    let revoked = understanding::revoke_understanding(
        &second,
        "COST",
        2,
        JudgmentOrigin::HumanDirect,
        "Check the premise",
    )
    .unwrap();
    run_in_core(&mut core, 9, move || {
        app.m2.understanding_record.set(Some(revoked));
        rejected();
    });
    wait(&mut core);
    assert_eq!(list_operating_conditions(&second, "COST").unwrap(), saved);
    fs::remove_dir_all(first.repo_root).unwrap();
    fs::remove_dir_all(second.repo_root).unwrap();
}

#[test]
fn guarded_discovery_refresh_updates_company_quote_without_reloading_the_plan() {
    use m3_core::{store, valuation_plan::EvaluatedPlanStatus};
    use nsh_core::prelude::effect;

    let paths = temp_empty_workspace("same_plan_quote");
    seed_cost_plan(&paths);
    let now = store::now_ms();
    let write_quote = |price: &str, timestamp: u64| {
        store::write_json_atomic(
            &paths.price_path("COST"),
            &serde_json::json!({
                "schema_version": 1, "symbol": "COST", "price": price, "currency": "USD",
                "exchange": "NASDAQ", "market_time_ms": timestamp, "fetched_at_ms": now,
                "source_url": "test"
            }),
        )
        .unwrap();
    };
    write_quote("41", now - 1000);
    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let m2 = load_cost_company(&mut core, paths.clone());
    let company_status = move || {
        let history = m2.valuation_history.get_untracked().unwrap();
        valuation_plan::evaluate_plan_status(
            history.versions.last().unwrap(),
            m2.understanding_record.get_untracked().as_ref(),
            &m2.valuation_quote.get_untracked(),
            now,
        )
        .unwrap()
    };
    let before = run_in_core(&mut core, 12, company_status);
    assert!(matches!(
        before.trigger,
        valuation_plan::WaitingTrigger::AlertReached { .. }
    ));
    assert!(!before.investment_eligible);
    // Neither editor's backing record should be cleared or re-seeded by a quote refresh.
    let observations = Rc::new(Cell::new(0));
    let count = observations.clone();
    run_in_core(&mut core, 13, move || {
        create_root(move || {
            effect(move || {
                m2.understanding_record.get();
                m2.valuation_history.get();
                count.set(count.get() + 1);
            })
        });
    });
    write_quote("39", now);
    let sync_paths = paths.clone();
    run_in_core(&mut core, 14, move || {
        m2.refresh_discovery_guarded(sync_paths, false, false, None);
    });
    pump_until(&mut core, move |c| {
        run_in_core(c, 15, move || {
            !m2.discovery_loading.get_untracked() && !m2.today_review_loading.get_untracked()
        })
    });
    let cli = m3_cli::run(&paths, &["valuation".into(), "show".into(), "COST".into()]).unwrap();
    let cli: EvaluatedPlanStatus = serde_json::from_value(cli["data"].clone()).unwrap();
    let today = run_in_core(&mut core, 16, move || m2.today_review.get_untracked()).unwrap();
    let company = run_in_core(&mut core, 17, company_status);
    assert_eq!(company.plan_version, 1);
    assert_eq!(company.quote_price, Some(Decimal::from(39)));
    assert_eq!(company.quote_timestamp_ms, Some(now));
    assert!(company.investment_eligible);
    assert_eq!(company, today.plan_statuses["COST"]);
    assert_eq!(company, cli);
    assert_eq!(observations.get(), 1, "only the initial record observation");
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn m2_switching_companies_loads_exact_p2_and_p3_records_without_cross_company_bleed() {
    let paths = temp_empty_workspace("company_isolation");

    seed_cost_plan(&paths);

    // Seed MCO with P2 Understood+No (ineligible) and NO P3 valuation plan.
    understanding::confirm_understanding(
        &paths,
        &ConfirmUnderstandingRequest {
            ticker: "MCO".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::No,
            notes: SixQuestionNotes {
                rejection_reason: Some("Too cyclical for now".to_owned()),
                ..SixQuestionNotes::default()
            },
            change_summary: "MCO v1".to_owned(),
            evidence_snapshot_id: None,
        },
    )
    .unwrap();

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let m2 = load_cost_company(&mut core, paths.clone());

    // Assert COST P2+P3 loaded, then immediately switch to MCO.
    let p2 = paths.clone();
    run_in_core(&mut core, 12, move || {
        assert_eq!(
            m2.understanding_ticker.get_untracked().as_deref(),
            Some("COST")
        );
        let cost_u = m2.understanding_record.get_untracked().unwrap();
        assert_eq!(cost_u.ticker, "COST");
        assert!(understanding::is_owner_eligible(&cost_u));
        let cost_v = m2.valuation_history.get_untracked().unwrap();
        assert_eq!(cost_v.ticker, "COST");
        assert_eq!(
            cost_v.versions.last().unwrap().waiting_plan.willing_price,
            Some(Decimal::from(40))
        );

        m2.load_company_m2_state(p2, "MCO");
        // Immediately cleared on switch so COST never bleeds into MCO while loading.
        assert!(m2.understanding_record.get_untracked().is_none());
        assert!(m2.valuation_history.get_untracked().is_none());
    });

    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        run_in_core(c, 13, move || {
            *r.borrow_mut() =
                !m2.understanding_loading.get_untracked() && !m2.valuation_loading.get_untracked();
        });
        *ready.borrow()
    });

    run_in_core(&mut core, 14, move || {
        assert_eq!(
            m2.understanding_ticker.get_untracked().as_deref(),
            Some("MCO")
        );
        let mco_u = m2.understanding_record.get_untracked().unwrap();
        assert_eq!(mco_u.ticker, "MCO");
        assert!(!understanding::is_owner_eligible(&mco_u));
        assert!(m2.valuation_history.get_untracked().is_none());
    });

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn m2_primary_nav_maps_cleanly_to_three_groups_preserving_all_workspace_tabs() {
    assert_eq!(
        PrimaryNavGroup::all(),
        [
            PrimaryNavGroup::Today,
            PrimaryNavGroup::Company,
            PrimaryNavGroup::PortfolioReview,
        ]
    );
    assert_eq!(PrimaryNavGroup::Today.label_for(UiLang::Zh), "今天");
    assert_eq!(PrimaryNavGroup::Company.label_for(UiLang::Zh), "公司");
    assert_eq!(
        PrimaryNavGroup::PortfolioReview.label_for(UiLang::Zh),
        "组合与复盘"
    );

    // Every non-Settings WorkspaceTab maps cleanly to one of the 3 M2 groups.
    assert_eq!(
        PrimaryNavGroup::from_tab(WorkspaceTab::Inbox),
        Some(PrimaryNavGroup::Today)
    );
    assert_eq!(
        PrimaryNavGroup::from_tab(WorkspaceTab::Universe),
        Some(PrimaryNavGroup::Today)
    );
    assert_eq!(
        PrimaryNavGroup::from_tab(WorkspaceTab::Baskets),
        Some(PrimaryNavGroup::Company)
    );
    assert_eq!(
        PrimaryNavGroup::from_tab(WorkspaceTab::Industry),
        Some(PrimaryNavGroup::Company)
    );
    assert_eq!(
        PrimaryNavGroup::from_tab(WorkspaceTab::Journal),
        Some(PrimaryNavGroup::PortfolioReview)
    );
    assert_eq!(PrimaryNavGroup::from_tab(WorkspaceTab::Settings), None);

    // Contextual secondary views remain reachable under Today and Company.
    assert_eq!(PrimaryNavGroup::Today.default_tab(), WorkspaceTab::Inbox);
    assert_eq!(
        PrimaryNavGroup::Today.contextual_tab(),
        Some(WorkspaceTab::Universe)
    );
    assert_eq!(
        PrimaryNavGroup::Company.default_tab(),
        WorkspaceTab::Baskets
    );
    assert_eq!(
        PrimaryNavGroup::Company.contextual_tab(),
        Some(WorkspaceTab::Industry)
    );
    assert_eq!(
        PrimaryNavGroup::PortfolioReview.default_tab(),
        WorkspaceTab::Journal
    );

    // Primary sidebar entries are strictly 3 (`Today`, `Company`, `PortfolioReview`), while
    // `Universe` and `Industry` are separated into the quieter secondary Tools section.
    let primary = PrimaryNavGroup::primary_tabs();
    let tools = PrimaryNavGroup::secondary_tool_tabs();
    assert_eq!(
        primary,
        [
            WorkspaceTab::Inbox,
            WorkspaceTab::Baskets,
            WorkspaceTab::Journal
        ]
    );
    assert_eq!(tools, [WorkspaceTab::Universe, WorkspaceTab::Industry]);
    for tab in tools {
        assert!(!primary.contains(&tab));
    }
}

#[test]
fn m2_today_review_loads_honest_coverage_and_persists_owner_resolution() {
    let paths = temp_empty_workspace("today_review_p4");
    fs::create_dir_all(&paths.workbench_dir).unwrap();

    // Seed an open P2 research question so the P4 Today queue surfaces an actionable item.
    understanding::save_understanding_draft(
        &paths,
        &understanding::DraftUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::NotYet,
            willing_to_own: OwnershipWillingness::Undecided,
            notes: SixQuestionNotes {
                next_question: Some("Verify mature-store renewal rate in Q2 filing".to_owned()),
                ..SixQuestionNotes::default()
            },
            change_summary: "seed open question".to_owned(),
        },
    )
    .unwrap();

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let m2_slot: Rc<RefCell<Option<M2Store>>> = Rc::new(RefCell::new(None));

    // 1. Trigger off-thread P4 Today review load.
    let m2_init = m2_slot.clone();
    let p1 = paths.clone();
    run_in_core(&mut core, 20, move || {
        let (_owner, m2) = create_root(M2Store::new);
        m2.refresh_today_review(p1);
        *m2_init.borrow_mut() = Some(m2);
    });

    let m2_poll = m2_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_poll.borrow().unwrap();
        run_in_core(c, 21, move || {
            *r.borrow_mut() = !m2.today_review_loading.get_untracked()
                && m2.today_review.get_untracked().is_some();
        });
        *ready.borrow()
    });

    // 2. Assert honest CoverageIncomplete/HasPendingItems (never AllQuietVerified) and resolve item.
    let item_key_slot: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let m2_check = m2_slot.clone();
    let key_out = item_key_slot.clone();
    let p2 = paths.clone();
    run_in_core(&mut core, 22, move || {
        let m2 = m2_check.borrow().unwrap();
        let queue = m2.today_review.get_untracked().unwrap();
        assert!(!matches!(
            queue.quiet_state,
            TodayQuietState::AllQuietVerified { .. }
        ));
        let open_q = queue
            .pending_items
            .iter()
            .find(|i| i.category == ReviewCategory::OpenResearchQuestion && i.ticker == "QHMS")
            .expect("expected QHMS open research question in Today queue");
        let key = open_q.item_key.clone();
        *key_out.borrow_mut() = Some(key.clone());

        let idle_a = nsh_core::prelude::signal(false);
        let idle_b = nsh_core::prelude::signal(false);
        m2.resolve_today_item(
            p2,
            key,
            "QHMS".to_owned(),
            ReviewResolution::WaitNextFiling {
                reason: "Wait for Q2 10-Q renewal disclosure".to_owned(),
            },
            "Checked Q1 summary".to_owned(),
            idle_a,
            idle_b,
        );
    });

    let target_key = item_key_slot.borrow().clone().unwrap();
    let m2_poll2 = m2_slot.clone();
    let key_poll = target_key.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_poll2.borrow().unwrap();
        let k = key_poll.clone();
        run_in_core(c, 23, move || {
            *r.borrow_mut() = !m2.today_review_loading.get_untracked()
                && m2.today_review.get_untracked().is_some_and(|q| {
                    q.resolved_items.iter().any(|i| i.item_key == k)
                        && !q.pending_items.iter().any(|i| i.item_key == k)
                });
        });
        *ready.borrow()
    });

    // 3. Verify resolution durably persisted on disk and survives reload.
    let ledger = today_review::load_today_review_ledger(&paths).unwrap();
    assert!(ledger.resolutions.contains_key(&target_key));
    assert_eq!(ledger.resolution_history.len(), 1);

    // 4. Verify honest CoverageIncomplete when queue has no non-coverage pending items.
    let reloaded = today_review::build_today_review_from_workspace(&paths, 0).unwrap();
    assert!(matches!(
        reloaded.quiet_state,
        TodayQuietState::CoverageIncomplete { .. }
    ));

    // 5. Overlapping resolutions on the same workspace must NOT drop each other when refresh
    // increments `today_review_gen` (guarded by `workspace_epoch` instead).
    for (sym, q) in [
        ("AAPL", "Verify services margin durability"),
        ("MSFT", "Verify Azure CapEx payback"),
    ] {
        understanding::save_understanding_draft(
            &paths,
            &understanding::DraftUnderstandingRequest {
                ticker: sym.to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::NotYet,
                willing_to_own: OwnershipWillingness::Undecided,
                notes: SixQuestionNotes {
                    next_question: Some(q.to_owned()),
                    ..SixQuestionNotes::default()
                },
                change_summary: "seed overlap test".to_owned(),
            },
        )
        .unwrap();
    }
    let key_a = "open_question:AAPL:understanding:v1:jv1:pv0";
    let key_b = "open_question:MSFT:understanding:v1:jv1:pv0";
    let m2_overlap = m2_slot.clone();
    let p_ov1 = paths.clone();
    let p_ov2 = paths.clone();
    run_in_core(&mut core, 24, move || {
        let m2 = m2_overlap.borrow().unwrap();
        let idle_a = nsh_core::prelude::signal(false);
        let idle_b = nsh_core::prelude::signal(false);
        m2.resolve_today_item(
            p_ov1,
            key_a.to_owned(),
            "AAPL".to_owned(),
            ReviewResolution::Maintain,
            "overlap-1".to_owned(),
            idle_a,
            idle_b,
        );
        m2.resolve_today_item(
            p_ov2,
            key_b.to_owned(),
            "MSFT".to_owned(),
            ReviewResolution::Maintain,
            "overlap-2".to_owned(),
            idle_a,
            idle_b,
        );
    });
    let p_poll = paths.clone();
    pump_until(&mut core, move |_| {
        today_review::load_today_review_ledger(&p_poll)
            .map(|l| l.resolutions.contains_key(key_a) && l.resolutions.contains_key(key_b))
            .unwrap_or(false)
    });

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn a4_today_comparison_open_close_preserves_focus_keeps_unresolved_and_guards_stale_actions() {
    let paths = temp_empty_workspace("a4_compare_drawer");
    let _ = understanding::confirm_understanding(
        &paths,
        &ConfirmUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: SixQuestionNotes {
                how_it_makes_money: "Membership fees".to_owned(),
                why_customers_stay: "High renewal".to_owned(),
                why_competitors_cant_replace: "Scale".to_owned(),
                where_cash_goes: "Store expansion".to_owned(),
                management_trust: "Aligned".to_owned(),
                falsification_facts: vec!["Renewal < 85%".to_owned()],
                next_question: Some("Verify Q3 renewal rate footnote".to_owned()),
                ..SixQuestionNotes::default()
            },
            change_summary: "v1 confirm".to_owned(),
            evidence_snapshot_id: None,
        },
    )
    .unwrap();

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let m2_slot: Rc<RefCell<Option<M2Store>>> = Rc::new(RefCell::new(None));

    let m2_init = m2_slot.clone();
    let p1 = paths.clone();
    run_in_core(&mut core, 1, move || {
        let (_owner, m2) = create_root(M2Store::new);
        m2.refresh_today_review(p1);
        *m2_init.borrow_mut() = Some(m2);
    });

    // Wait for Today review queue to load with QHMS pending item.
    let m2_poll = m2_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_poll.borrow().unwrap();
        run_in_core(c, 2, move || {
            *r.borrow_mut() = !m2.today_review_loading.get_untracked()
                && m2
                    .today_review
                    .get_untracked()
                    .is_some_and(|q| q.pending_items.iter().any(|i| i.ticker == "QHMS"));
        });
        *ready.borrow()
    });

    // Open comparison drawer for QHMS pending item.
    let item_slot: Rc<RefCell<Option<today_review::TodayReviewItem>>> = Rc::new(RefCell::new(None));
    let m2_open = m2_slot.clone();
    let item_save = item_slot.clone();
    let p2 = paths.clone();
    run_in_core(&mut core, 3, move || {
        let m2 = m2_open.borrow().unwrap();
        let queue = m2.today_review.get_untracked().unwrap();
        let item = queue
            .pending_items
            .iter()
            .find(|i| i.ticker == "QHMS")
            .unwrap()
            .clone();
        *item_save.borrow_mut() = Some(item.clone());
        m2.open_today_comparison(p2, item);
    });

    let m2_cmp_poll = m2_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_cmp_poll.borrow().unwrap();
        run_in_core(c, 4, move || {
            *r.borrow_mut() = !m2.today_compare_loading.get_untracked()
                && m2.today_compare_data.get_untracked().is_some();
        });
        *ready.borrow()
    });

    // Verify loaded comparison + close preserves focus & keeps item unresolved + rejects stale action.
    let m2_verify = m2_slot.clone();
    let item_read = item_slot.clone();
    let p3 = paths.clone();
    run_in_core(&mut core, 5, move || {
        let m2 = m2_verify.borrow().unwrap();
        let item = item_read.borrow().as_ref().unwrap().clone();
        let cmp = m2.today_compare_data.get_untracked().unwrap();
        assert_eq!(cmp.ticker, "QHMS");
        assert_eq!(cmp.bound_judgment_version, 1);
        assert_eq!(
            cmp.historical_judgment.as_ref().unwrap().how_it_makes_money,
            "Membership fees"
        );

        // Stale/wrong-ticker comparison action must be rejected without writing.
        let mut wrong_cmp = cmp.clone();
        wrong_cmp.ticker = "OTHER".to_owned();
        let idle = nsh_core::prelude::signal(false);
        assert!(
            m2.resolve_from_today_comparison(
                p3.clone(),
                wrong_cmp,
                ReviewResolution::Maintain,
                String::new(),
                idle,
                idle,
            )
            .is_err()
        );

        // Closing drawer preserves focus on the same item and keeps it unresolved.
        m2.close_today_comparison();
        assert_eq!(m2.today_compare_item_key.get_untracked(), None);
        assert_eq!(
            m2.today_compare_focused_key.get_untracked().as_deref(),
            Some(item.item_key.as_str())
        );

        // Resolving from a closed/stale drawer must also be rejected.
        assert!(
            m2.resolve_from_today_comparison(
                p3,
                cmp,
                ReviewResolution::Maintain,
                String::new(),
                idle,
                idle,
            )
            .is_err()
        );
    });

    // Confirm nothing was written to workbench/today_reviews.json.
    let ledger = today_review::load_today_review_ledger(&paths).unwrap();
    assert!(ledger.resolutions.is_empty());

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn a5_revise_flow_opens_editor_keeps_pending_on_draft_or_cancel_and_resolves_only_on_confirmed_change()
 {
    let paths = temp_empty_workspace("a5_real_revise_flow");
    let _ = understanding::confirm_understanding(
        &paths,
        &ConfirmUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: SixQuestionNotes {
                how_it_makes_money: "v1 fees".to_owned(),
                why_customers_stay: "v1 sticky".to_owned(),
                why_competitors_cant_replace: "v1 scale".to_owned(),
                where_cash_goes: "v1 stores".to_owned(),
                management_trust: "v1 aligned".to_owned(),
                falsification_facts: vec!["renewal < 85%".to_owned()],
                next_question: Some("Check Q3 renewal".to_owned()),
                ..SixQuestionNotes::default()
            },
            change_summary: "v1 confirm".to_owned(),
            evidence_snapshot_id: None,
        },
    )
    .unwrap();

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let m2_slot: Rc<RefCell<Option<M2Store>>> = Rc::new(RefCell::new(None));
    let m2_init = m2_slot.clone();
    let p1 = paths.clone();
    run_in_core(&mut core, 1, move || {
        let (_owner, m2) = create_root(M2Store::new);
        m2.refresh_today_review(p1);
        *m2_init.borrow_mut() = Some(m2);
    });

    let m2_poll = m2_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_poll.borrow().unwrap();
        run_in_core(c, 2, move || {
            *r.borrow_mut() = !m2.today_review_loading.get_untracked()
                && m2
                    .today_review
                    .get_untracked()
                    .is_some_and(|q| q.pending_items.iter().any(|i| i.ticker == "QHMS"));
        });
        *ready.borrow()
    });

    // 1. Clicking Revise opens pending revision context WITHOUT resolving the item; cancelling keeps it pending.
    let item_slot: Rc<RefCell<Option<today_review::TodayReviewItem>>> = Rc::new(RefCell::new(None));
    let m2_rev = m2_slot.clone();
    let item_save = item_slot.clone();
    let p2 = paths.clone();
    run_in_core(&mut core, 3, move || {
        let m2 = m2_rev.borrow().unwrap();
        let item = m2
            .today_review
            .get_untracked()
            .unwrap()
            .pending_items
            .into_iter()
            .find(|i| i.ticker == "QHMS")
            .unwrap();
        *item_save.borrow_mut() = Some(item.clone());
        m2.start_today_revision(&item);
        assert!(m2.pending_today_revision.get_untracked().is_some());

        // Cancelling keeps item unresolved.
        m2.cancel_today_revision();
        assert!(m2.pending_today_revision.get_untracked().is_none());

        // Re-start Revise, save a DRAFT (no confirmation), and verify non-advancing version does not resolve!
        m2.start_today_revision(&item);
        let idle = nsh_core::prelude::signal(false);
        assert!(!m2.complete_pending_revision_after_understanding_confirm(
            p2.clone(),
            "QHMS",
            1,
            "still v1",
            idle,
            idle,
        ));
        // Wrong ticker confirmation also must not resolve QHMS's pending revision.
        assert!(!m2.complete_pending_revision_after_understanding_confirm(
            p2.clone(),
            "OTHER",
            2,
            "other company",
            idle,
            idle,
        ));
        // Empty revision summary must not resolve.
        assert!(!m2.complete_pending_revision_after_understanding_confirm(
            p2, "QHMS", 2, "   ", idle, idle,
        ));
    });
    assert!(
        today_review::load_today_review_ledger(&paths)
            .unwrap()
            .resolutions
            .is_empty()
    );

    // 2. Persist real confirmed judgment v2, then complete pending revision -> resolves ONCE with linked v2!
    let _ = understanding::confirm_understanding_replacing(
        &paths,
        &ConfirmUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 1,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: SixQuestionNotes {
                how_it_makes_money: "v2 fees".to_owned(),
                why_customers_stay: "v2 renewal checked".to_owned(),
                why_competitors_cant_replace: "v2 scale".to_owned(),
                where_cash_goes: "v2 stores".to_owned(),
                management_trust: "v2 aligned".to_owned(),
                falsification_facts: vec!["renewal < 85%".to_owned()],
                next_question: Some("Check Q3 renewal".to_owned()),
                ..SixQuestionNotes::default()
            },
            change_summary: "Updated renewal evidence in v2".to_owned(),
            evidence_snapshot_id: None,
        },
    )
    .unwrap();

    let m2_done = m2_slot.clone();
    let p3 = paths.clone();
    run_in_core(&mut core, 4, move || {
        let m2 = m2_done.borrow().unwrap();
        let idle = nsh_core::prelude::signal(false);
        assert!(m2.complete_pending_revision_after_understanding_confirm(
            p3.clone(),
            "QHMS",
            2,
            "Updated renewal evidence in v2",
            idle,
            idle,
        ));
        // Repeating completion is a no-op (pending revision already cleared).
        assert!(!m2.complete_pending_revision_after_understanding_confirm(
            p3,
            "QHMS",
            2,
            "Updated renewal evidence in v2",
            idle,
            idle,
        ));
    });

    let p_poll = paths.clone();
    let expected_key = item_slot.borrow().as_ref().unwrap().item_key.clone();
    let poll_key = expected_key.clone();
    pump_until(&mut core, move |_| {
        today_review::load_today_review_ledger(&p_poll)
            .map(|l| l.resolutions.contains_key(&poll_key))
            .unwrap_or(false)
    });

    let ledger = today_review::load_today_review_ledger(&paths).unwrap();
    assert_eq!(ledger.resolution_history.len(), 1);
    let rec = ledger.resolutions.get(&expected_key).unwrap();
    assert_eq!(rec.resolution, ReviewResolution::Revise);
    assert_eq!(rec.revised_understanding_version, Some(2));
    assert_eq!(rec.note, "Updated renewal evidence in v2");

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn a6_wait_condition_persists_across_reload_and_data_gap_uses_recheck_not_reject() {
    use crate::views::today_review_panel::{allows_investment_reject, shows_recheck_action};
    use m3_core::today_review::WaitTriggerCondition;

    // 1. DataGapOrStale exposes Recheck instead of investment Reject.
    assert!(!allows_investment_reject(ReviewCategory::DataGapOrStale));
    assert!(shows_recheck_action(ReviewCategory::DataGapOrStale));
    assert!(allows_investment_reject(ReviewCategory::OperatingChange));
    assert!(!shows_recheck_action(ReviewCategory::OperatingChange));

    // 2. Desktop Wait Condition selection persists durably across Today reload.
    let paths = temp_empty_workspace("a6_wait_desktop");
    let _ = understanding::save_understanding_draft(
        &paths,
        &understanding::DraftUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::NotYet,
            willing_to_own: OwnershipWillingness::Undecided,
            notes: SixQuestionNotes {
                next_question: Some("Wait for FY2098 annual renewal disclosure".to_owned()),
                ..SixQuestionNotes::default()
            },
            change_summary: "seed wait test".to_owned(),
        },
    )
    .unwrap();

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let m2_slot: Rc<RefCell<Option<M2Store>>> = Rc::new(RefCell::new(None));
    let m2_init = m2_slot.clone();
    let p1 = paths.clone();
    run_in_core(&mut core, 1, move || {
        let (_owner, m2) = create_root(M2Store::new);
        m2.refresh_today_review(p1);
        *m2_init.borrow_mut() = Some(m2);
    });

    let m2_poll = m2_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_poll.borrow().unwrap();
        run_in_core(c, 2, move || {
            *r.borrow_mut() = !m2.today_review_loading.get_untracked()
                && m2
                    .today_review
                    .get_untracked()
                    .is_some_and(|q| q.pending_items.iter().any(|i| i.ticker == "QHMS"));
        });
        *ready.borrow()
    });

    let key_slot: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let m2_wait = m2_slot.clone();
    let key_save = key_slot.clone();
    let p2 = paths.clone();
    run_in_core(&mut core, 3, move || {
        let m2 = m2_wait.borrow().unwrap();
        let item = m2
            .today_review
            .get_untracked()
            .unwrap()
            .pending_items
            .into_iter()
            .find(|i| i.ticker == "QHMS")
            .unwrap();
        *key_save.borrow_mut() = item.item_key.clone();
        m2.open_today_wait_picker(item.item_key.clone(), "2099-03-31".to_owned());
        assert_eq!(
            m2.today_wait_picker_key.get_untracked().as_deref(),
            Some(item.item_key.as_str())
        );
        let idle = nsh_core::prelude::signal(false);
        m2.resolve_today_item_wait(
            p2,
            item.item_key,
            "QHMS".to_owned(),
            WaitTriggerCondition::UntilDate {
                target_date: "2099-03-31".to_owned(),
                note: "Wait for FY2098 annual report".to_owned(),
            },
            idle,
            idle,
        );
    });

    let m2_poll2 = m2_slot.clone();
    let key_check = key_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let m2 = m2_poll2.borrow().unwrap();
        let k = key_check.borrow().clone();
        run_in_core(c, 4, move || {
            *r.borrow_mut() = !m2.today_review_loading.get_untracked()
                && m2.today_wait_picker_key.get_untracked().is_none()
                && m2.today_review.get_untracked().is_some_and(|q| {
                    q.waiting_items
                        .iter()
                        .any(|w| w.item_key == k && !w.reopened)
                });
        });
        *ready.borrow()
    });

    // Reloading fresh from disk preserves the active wait condition without re-alerting.
    let reloaded = today_review::build_today_review_from_workspace(&paths, 0).unwrap();
    assert_eq!(reloaded.waiting_items.len(), 1);
    assert_eq!(reloaded.waiting_items[0].ticker, "QHMS");
    assert!(!reloaded.waiting_items[0].reopened);

    let _ = fs::remove_dir_all(&paths.repo_root);
}

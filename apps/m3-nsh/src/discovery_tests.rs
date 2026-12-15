//! Headless reactive & integration tests for B1:
//! Primary-source SEC filing excerpts on Discovery candidate cards, saving open research
//! questions, durable deferrals (surviving reload without becoming rejections), and strict
//! Demo mode workspace isolation.

use crate::stores::DiscoveryStore;
use m3_core::discovery_excerpts::{self, DiscoveryCandidateStatus, ExcerptLookup};
use m3_core::store::WorkspacePaths;
use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
use nsh_core::prelude::{px, size};
use nsh_core::{ApproxTextEngine, Core, Op};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_ws(label: &str) -> WorkspacePaths {
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root: PathBuf = std::env::temp_dir().join(format!(
        "m3_nsh_b1_test_{label}_{}_{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    WorkspacePaths::from_root(root)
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
    let deadline = Instant::now() + Duration::from_secs(10);
    while !pred(core) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for off-thread DiscoveryStore completion"
        );
        core.run_component_tasks();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn b1_candidate_excerpt_open_question_and_deferral_persist_across_reload_without_rejection() {
    let paths = temp_ws("workspace_persist");
    let cik = "0000909832";
    let filing_dir = paths.lake_dir().join("raw/filings").join(cik);
    fs::create_dir_all(&filing_dir).unwrap();
    fs::write(
        filing_dir.join("0000909832-25-000042.txt"),
        concat!(
            "FORM 10-K\n\n",
            "ITEM 1. BUSINESS\n",
            "Costco Wholesale operates membership warehouses. Membership fees are a primary driver of operating income and renewal rates exceeded 92 percent in fiscal 2025.\n\n",
            "Our disciplined warehouse expansion keeps maintenance capital low relative to cash flow.\n"
        ),
    )
    .unwrap();

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let store_slot: Rc<RefCell<Option<DiscoveryStore>>> = Rc::new(RefCell::new(None));

    // 1. Open primary-source excerpt from candidate card.
    let slot_init = store_slot.clone();
    let p1 = paths.clone();
    run_in_core(&mut core, 1, move || {
        let (_owner, ds) = create_root(DiscoveryStore::new);
        ds.open_excerpt(
            p1,
            "COST".to_owned(),
            Some(cik.to_owned()),
            Some("2025-08-31".to_owned()),
            false,
        );
        *slot_init.borrow_mut() = Some(ds);
    });

    let slot_poll = store_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let ds = slot_poll.borrow().unwrap();
        run_in_core(c, 2, move || {
            *r.borrow_mut() = !ds.excerpt_loading.get_untracked()
                && ds.excerpt_result.with_untracked(|v| v.is_some());
        });
        *ready.borrow()
    });

    // 2. Assert excerpt is real primary-source text, then save open question + defer with reason.
    let slot_act = store_slot.clone();
    let p2 = paths.clone();
    let p3 = paths.clone();
    run_in_core(&mut core, 3, move || {
        let ds = slot_act.borrow().unwrap();
        let lookup = ds.excerpt_result.get_untracked().expect("excerpt loaded");
        match lookup {
            ExcerptLookup::Available(ex) => {
                assert_eq!(ex.ticker, "COST");
                assert!(!ex.is_demo);
                assert!(ex.excerpt_text.contains("Membership fees"));
                assert!(!ex.surrounding_context.is_empty());
                ds.save_open_question(
                    p2,
                    "COST".to_owned(),
                    "会员费上涨能否证明续费？".to_owned(),
                    Some(ex.section_label),
                    Some(ex.filing_period),
                    false,
                );
            }
            ExcerptLookup::Missing(m) => panic!("expected available excerpt, got {m:?}"),
        }
        ds.submit_deferral(
            p3,
            "COST".to_owned(),
            "等下季报披露续费率后再决定".to_owned(),
            false,
        );
    });

    let slot_poll2 = store_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let ds = slot_poll2.borrow().unwrap();
        run_in_core(c, 4, move || {
            *r.borrow_mut() = !ds.question_saving.get_untracked()
                && !ds.defer_saving.get_untracked()
                && ds.deferral_for("COST", false).is_some()
                && !ds.open_questions_for("COST", false).is_empty();
        });
        *ready.borrow()
    });

    // 3. Simulate restart with a fresh DiscoveryStore and reload from disk.
    let reloaded_slot: Rc<RefCell<Option<DiscoveryStore>>> = Rc::new(RefCell::new(None));
    let r_init = reloaded_slot.clone();
    let p4 = paths.clone();
    run_in_core(&mut core, 5, move || {
        let (_owner, fresh) = create_root(DiscoveryStore::new);
        fresh.load_workspace_notes(p4);
        *r_init.borrow_mut() = Some(fresh);
    });

    let r_poll = reloaded_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let ds = r_poll.borrow().unwrap();
        run_in_core(c, 6, move || {
            *r.borrow_mut() = ds.workspace_notes_loaded.get_untracked();
        });
        *ready.borrow()
    });

    let r_assert = reloaded_slot.clone();
    let p5 = paths.clone();
    run_in_core(&mut core, 7, move || {
        let ds = r_assert.borrow().unwrap();
        let def = ds
            .deferral_for("COST", false)
            .expect("deferral survived reload");
        assert_eq!(def.status, DiscoveryCandidateStatus::Deferred);
        assert_eq!(def.reason, "等下季报披露续费率后再决定");

        let qs = ds.open_questions_for("COST", false);
        assert_eq!(qs.len(), 1);
        assert_eq!(qs[0].question, "会员费上涨能否证明续费？");

        // Typing a question draft for COST and switching to another company/mode clears the draft.
        ds.question_draft.set("Draft for COST".to_owned());
        ds.open_excerpt(
            p5,
            "QHMS".to_owned(),
            Some("0009000001".to_owned()),
            None,
            true,
        );
        assert!(ds.question_draft.get_untracked().is_empty());
    });

    // Watchlist MUST remain untouched (deferral never becomes a watchlist rejection).
    assert!(!paths.watchlist_path().exists());

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn b1_demo_mode_excerpt_question_and_deferral_stay_isolated_from_real_workspace() {
    let paths = temp_ws("demo_isolated");
    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let store_slot: Rc<RefCell<Option<DiscoveryStore>>> = Rc::new(RefCell::new(None));

    let slot_init = store_slot.clone();
    let p1 = paths.clone();
    run_in_core(&mut core, 1, move || {
        let (_owner, ds) = create_root(DiscoveryStore::new);
        ds.open_excerpt(
            p1,
            "QHMS".to_owned(),
            Some("0009000001".to_owned()),
            Some("2025-12-31".to_owned()),
            true,
        );
        *slot_init.borrow_mut() = Some(ds);
    });

    let slot_poll = store_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let ds = slot_poll.borrow().unwrap();
        run_in_core(c, 2, move || {
            *r.borrow_mut() = !ds.excerpt_loading.get_untracked()
                && ds.excerpt_result.with_untracked(|v| v.is_some());
        });
        *ready.borrow()
    });

    let slot_act = store_slot.clone();
    let p2 = paths.clone();
    let p3 = paths.clone();
    run_in_core(&mut core, 3, move || {
        let ds = slot_act.borrow().unwrap();
        let lookup = ds
            .excerpt_result
            .get_untracked()
            .expect("demo excerpt loaded");
        match lookup {
            ExcerptLookup::Available(ex) => {
                assert!(ex.is_demo);
                assert_eq!(ex.ticker, "QHMS");
            }
            ExcerptLookup::Missing(m) => panic!("expected QHMS demo excerpt, got {m:?}"),
        }
        ds.save_open_question(
            p2,
            "QHMS".to_owned(),
            "会员费上涨能否证明续费？".to_owned(),
            None,
            None,
            true,
        );
        ds.submit_deferral(
            p3,
            "QHMS".to_owned(),
            "仅在演示模式下稍后看".to_owned(),
            true,
        );
    });

    let slot_poll2 = store_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let ds = slot_poll2.borrow().unwrap();
        run_in_core(c, 4, move || {
            *r.borrow_mut() = !ds.question_saving.get_untracked()
                && !ds.defer_saving.get_untracked()
                && ds.deferral_for("QHMS", true).is_some()
                && !ds.open_questions_for("QHMS", true).is_empty();
        });
        *ready.borrow()
    });

    // Real workspace MUST have zero files created or modified by Demo actions.
    assert!(!discovery_excerpts::discovery_notes_path(&paths).exists());
    assert!(!paths.workbench_dir.exists());
    assert!(!paths.watchlist_path().exists());

    let _ = fs::remove_dir_all(&paths.repo_root);
}

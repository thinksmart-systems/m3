//! Headless reactive & integration tests for B5:
//! Desktop Cleanup Dry-Run Preview, Backup/Verify, Safe Restore to Empty Directory
//! with 4-Item Post-Restore Checklist, and Corrupt Archive Fail-Closed Safety.

use crate::stores::BackupStore;
use crate::stores::backup_store::{ProtectedAssetKind, RestoreCheckKind, RestoreCheckStatus};
use m3_core::evidence_snapshot;
use m3_core::model::{
    AnnualMetricRow, Bucket, CompanyEntry, DataSource, MungerReport, PriceSnapshot,
    StrikeZoneStatus, ValuationAssumptions, WatchlistFile,
};
use m3_core::proactive::BriefingPeriod;
use m3_core::storage::{self, StorageCategory};
use m3_core::store::{self, WorkspacePaths};
use m3_core::understanding::{
    self, ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
    UnderstandingLevel,
};
use m3_core::usage_ledger;
use m3_core::valuation_plan::{
    self, OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput,
};
use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
use nsh_core::prelude::{px, size};
use nsh_core::{ApproxTextEngine, Core, Op};
use rust_decimal::Decimal;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "m3_nsh_b5_test_{label}_{}_{seq}",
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
    let deadline = Instant::now() + Duration::from_secs(10);
    while !pred(core) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for off-thread BackupStore completion"
        );
        core.run_component_tasks();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn snapshot_tree_bytes(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, cur: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(cur) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                walk(base, &path, out);
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn sample_assumptions() -> ValuationAssumptions {
    ValuationAssumptions {
        target_return_pct: Decimal::from(10),
        multiple_low: Decimal::from(12),
        multiple_high: Decimal::from(18),
        expected_growth_pct: Decimal::from(8),
        strike_price_override: None,
    }
}

fn seed_full_research_workspace(paths: &WorkspacePaths) {
    fs::create_dir_all(&paths.workbench_dir).unwrap();
    fs::create_dir_all(paths.lake_raw_sec_dir()).unwrap();

    // (a) Rejection / Too-Hard record in watchlist.json
    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".to_owned(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![
            CompanyEntry {
                ticker: "QHMS".to_owned(),
                name: "Qinghe Medical".to_owned(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000909832".to_owned()),
                currency: "USD".to_owned(),
                circle: "Healthcare".to_owned(),
                too_hard_reason: None,
                assumptions: sample_assumptions(),
            },
            CompanyEntry {
                ticker: "NVDA".to_owned(),
                name: "NVIDIA".to_owned(),
                bucket: Bucket::TooHard,
                source: DataSource::SecEdgar,
                cik: Some("0001045810".to_owned()),
                currency: "USD".to_owned(),
                circle: "Semiconductors".to_owned(),
                too_hard_reason: Some("Opaque cyclical supply chain".to_owned()),
                assumptions: sample_assumptions(),
            },
        ],
    };
    store::save_watchlist(paths, &wl).unwrap();

    // (b) Human confirmed sign-off (`understanding`) + an `OwnershipWillingness::No` rejection
    let notes = SixQuestionNotes {
        how_it_makes_money: "Recurring diagnostics consumables".to_owned(),
        next_question: Some("Verify overseas distributor mix".to_owned()),
        ..SixQuestionNotes::default()
    };
    understanding::confirm_understanding(
        paths,
        &ConfirmUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes,
            evidence_snapshot_id: None,
            change_summary: "Initial confirmed sign-off".to_owned(),
        },
    )
    .unwrap();
    understanding::confirm_understanding(
        paths,
        &ConfirmUnderstandingRequest {
            ticker: "MSFT".to_owned(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::No,
            notes: SixQuestionNotes {
                rejection_reason: Some("Too capital intensive at current multiple".to_owned()),
                ..SixQuestionNotes::default()
            },
            evidence_snapshot_id: None,
            change_summary: "Understood but unwilling to own".to_owned(),
        },
    )
    .unwrap();

    // Valuation plan (Protected Research Asset)
    valuation_plan::save_valuation_plan(
        paths,
        &SaveValuationPlanRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            scenarios: vec![ValuationScenarioInput {
                label: "conservative".to_owned(),
                per_share_owner_earnings: Some(Decimal::from(4)),
                multiple: Some(Decimal::from(15)),
                assumptions_source: "owner".to_owned(),
                maintenance_capex_note: Some("Steady replacement".to_owned()),
            }],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(40)),
                alert_price: Some(Decimal::from(42)),
                waiting_reason: "Wait for margin of safety".to_owned(),
                expires_at_ms: None,
                linked_judgment_version: Some(1),
                evidence_snapshot_id: None,
                needs_review: false,
            },
            formula_description: None,
        },
    )
    .unwrap();

    // (c) Preserved original citation / evidence snapshot + raw SEC file
    let raw_sec_path = paths.sec_raw_path("0000909832");
    let raw_sec_bytes = br#"{"cik":"0000909832","entityName":"Qinghe Medical","facts":{}}"#;
    store::write_atomic(&raw_sec_path, raw_sec_bytes).unwrap();

    let report = MungerReport {
        schema_version: m3_core::calculator::REPORT_SCHEMA_VERSION,
        computed_at_ms: 1_700_000_000_250,
        ticker: "QHMS".to_owned(),
        name: "Qinghe Medical".to_owned(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0000909832".to_owned()),
        currency: "USD".to_owned(),
        circle: "Healthcare".to_owned(),
        too_hard_reason: None,
        assumptions: sample_assumptions(),
        price: Some(PriceSnapshot {
            schema_version: 1,
            symbol: "QHMS".to_owned(),
            price: Decimal::from(45),
            previous_close: None,
            currency: "USD".to_owned(),
            exchange: "NASDAQ".to_owned(),
            market_time_ms: Some(1_700_000_000_250),
            fetched_at_ms: 1_700_000_000_250,
            source_url: "https://example.test/price".to_owned(),
        }),
        raw_sha256: None,
        latest_filing_end: Some("2025-12-31".to_owned()),
        annual_rows: vec![AnnualMetricRow {
            label: "FY2025".to_owned(),
            period_end: "2025-12-31".to_owned(),
            revenue: Decimal::from(1_000_000_i64),
            gross_profit: Decimal::from(620_000_i64),
            gross_margin_pct: Some(Decimal::new(620, 1)),
            ebit: Decimal::from(280_000_i64),
            nopat: None,
            invested_capital: None,
            roic_pct: Some(Decimal::new(240, 1)),
            roic_note: None,
            roic_total_capital_pct: None,
            ocf: Decimal::from(250_000_i64),
            capex: Decimal::from(30_000_i64),
            fcf: Decimal::from(220_000_i64),
            sbc: Some(Decimal::from(10_000_i64)),
            strict_owner_earnings: Some(Decimal::from(210_000_i64)),
            sbc_to_ocf_pct: None,
            buybacks: None,
            cash_and_st: None,
            total_debt: None,
            net_debt: None,
            equity: Decimal::from(900_000_i64),
            diluted_shares: Decimal::from(50_000_i64),
        }],
        ttm_row: None,
        latest_ytd: None,
        roic_5y_avg_pct: Some(Decimal::new(240, 1)),
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: Some(Decimal::new(620, 1)),
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: None,
        share_change_5y_pct: None,
        net_debt: Some(Decimal::ZERO),
        net_debt_to_owner_earnings: Some(Decimal::ZERO),
        fy_valuation: None,
        ttm_valuation: None,
        warnings: Vec::new(),
        status: StrikeZoneStatus::Wait,
        provenance_summary: Vec::new(),
    };
    evidence_snapshot::capture_evidence_snapshot(paths, &report).unwrap();

    // (d) Model usage ledger record
    usage_ledger::record_briefing_summary_usage(
        paths,
        "req-brief-2026-01",
        "brief-2026-01",
        BriefingPeriod::Daily,
        "2026-01-15",
        1_700_000_000_300,
        1_650,
        Decimal::new(12, 2),
        false,
    )
    .unwrap();

    // Coverage ledger file
    let cov_path = paths.workbench_dir.join("today_coverage.json");
    fs::write(&cov_path, br#"{"schema_version":1,"records":[]}"#).unwrap();
}

#[test]
fn b5_cleanup_dry_run_separates_protected_assets_from_rebuildable_caches_and_requires_confirmation()
{
    let root = temp_dir("dry_run");
    let paths = WorkspacePaths::from_root(root.clone());
    seed_full_research_workspace(&paths);

    // Add rebuildable quote cache file so QuotesAndCache has non-zero bytes.
    let raw_dir = paths.data_dir.join("raw");
    fs::create_dir_all(&raw_dir).unwrap();
    let quote_cache_file = raw_dir.join("QHMS.json");
    fs::write(&quote_cache_file, br#"{"price":"45.00"}"#).unwrap();

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let store_slot: Rc<RefCell<Option<BackupStore>>> = Rc::new(RefCell::new(None));

    let slot_init = store_slot.clone();
    let p1 = paths.clone();
    run_in_core(&mut core, 1, move || {
        let (_owner, backup) = create_root(BackupStore::new);
        backup.run_cleanup_dry_run(p1, None, Some(StorageCategory::QuotesAndCache));
        *slot_init.borrow_mut() = Some(backup);
    });

    let slot_poll = store_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let backup = slot_poll.borrow().unwrap();
        run_in_core(c, 2, move || {
            *r.borrow_mut() = !backup.cleanup_preview_loading.get_untracked()
                && backup.cleanup_preview.with_untracked(|p| p.is_some());
        });
        *ready.borrow()
    });

    // Dry-run MUST NOT delete anything on disk.
    assert!(quote_cache_file.exists());
    assert!(paths.watchlist_path().exists());

    let slot_check = store_slot.clone();
    let verified = Rc::new(RefCell::new(false));
    let v_out = verified.clone();
    run_in_core(&mut core, 3, move || {
        let backup = slot_check.borrow().unwrap();
        let preview = backup
            .cleanup_preview
            .get_untracked()
            .expect("cleanup preview populated");

        // Protected Research Assets clearly separated & non-empty.
        assert_eq!(preview.protected_assets.len(), 6);
        for kind in [
            ProtectedAssetKind::Understandings,
            ProtectedAssetKind::ValuationPlans,
            ProtectedAssetKind::RejectionsAndTooHard,
            ProtectedAssetKind::EvidenceSnapshots,
            ProtectedAssetKind::UsageLedger,
            ProtectedAssetKind::CoverageLedger,
        ] {
            let item = preview
                .protected_assets
                .iter()
                .find(|a| a.kind == kind)
                .expect("expected protected bucket");
            assert!(
                item.record_count >= 1,
                "expected non-zero count for {kind:?}"
            );
        }

        // Rebuildable caches list excludes PersonalWorkbench and includes QuotesAndCache.
        assert!(
            preview
                .rebuildable_caches
                .iter()
                .all(|c| c.category != StorageCategory::PersonalWorkbench)
        );
        let quotes = preview
            .rebuildable_caches
            .iter()
            .find(|c| c.category == StorageCategory::QuotesAndCache)
            .expect("QuotesAndCache present");
        assert!(quotes.bytes > 0);

        // Explicit confirmation gate refuses protected or unstaged categories.
        assert_eq!(
            backup.take_confirmed_cleanup(StorageCategory::PersonalWorkbench),
            None
        );
        assert_eq!(
            backup.take_confirmed_cleanup(StorageCategory::SecFilingsCache),
            None
        );
        // Accepts staged category once and consumes confirmation.
        assert_eq!(
            backup.take_confirmed_cleanup(StorageCategory::QuotesAndCache),
            Some(StorageCategory::QuotesAndCache)
        );
        assert_eq!(
            backup.take_confirmed_cleanup(StorageCategory::QuotesAndCache),
            None
        );
        *v_out.borrow_mut() = true;
    });
    assert!(*verified.borrow());

    // After explicit confirmation, cleaning QuotesAndCache removes only the cache, keeping all protected assets.
    let freed = storage::clean_storage_category(&paths, None, StorageCategory::QuotesAndCache)
        .expect("clean quotes cache");
    assert!(freed > 0);
    assert!(!quote_cache_file.exists());
    assert!(paths.watchlist_path().exists());
    assert!(usage_ledger::usage_ledger_path(&paths).exists());
    assert!(
        understanding::understanding_path(&paths, "QHMS")
            .unwrap()
            .exists()
    );
    assert!(
        !evidence_snapshot::list_evidence_snapshots(&paths, None)
            .unwrap()
            .is_empty()
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn b5_backup_verify_restore_to_empty_dir_confirms_all_four_checklist_items() {
    let source_root = temp_dir("restore_source");
    let backup_root = temp_dir("restore_bundle");
    let target_root = temp_dir("restore_target_empty");
    let source_paths = WorkspacePaths::from_root(source_root.clone());
    seed_full_research_workspace(&source_paths);

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let store_slot: Rc<RefCell<Option<BackupStore>>> = Rc::new(RefCell::new(None));

    // 1. Create & verify backup through BackupStore.
    let slot_init = store_slot.clone();
    let p_create = source_paths.clone();
    let b_dir = backup_root.clone();
    run_in_core(&mut core, 1, move || {
        let (_owner, backup) = create_root(BackupStore::new);
        backup.create_backup(p_create, b_dir);
        *slot_init.borrow_mut() = Some(backup);
    });

    let slot_poll = store_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let backup = slot_poll.borrow().unwrap();
        run_in_core(c, 2, move || {
            *r.borrow_mut() = !backup.backup_busy.get_untracked()
                && (backup.backup_verify_report.with_untracked(|v| v.is_some())
                    || backup.backup_error.with_untracked(|e| e.is_some()));
        });
        *ready.borrow()
    });

    // 2. Restore into empty target directory and run 4-item post-restore checklist.
    let slot_restore = store_slot.clone();
    let p_restore = source_paths.clone();
    let b_dir2 = backup_root.clone();
    let t_dir = target_root.clone();
    run_in_core(&mut core, 3, move || {
        let backup = slot_restore.borrow().unwrap();
        assert!(
            backup.backup_error.get_untracked().is_none(),
            "unexpected backup error: {:?}",
            backup.backup_error.get_untracked()
        );
        let verify = backup
            .backup_verify_report
            .get_untracked()
            .expect("backup verify report");
        assert!(verify.verified_files >= 5);
        backup.restore_to_empty_dir(p_restore, b_dir2, t_dir);
    });

    let slot_poll2 = store_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let backup = slot_poll2.borrow().unwrap();
        run_in_core(c, 4, move || {
            *r.borrow_mut() = !backup.restore_busy.get_untracked()
                && (backup.restore_checklist.with_untracked(|v| v.is_some())
                    || backup.restore_error.with_untracked(|e| e.is_some()));
        });
        *ready.borrow()
    });

    let slot_assert = store_slot.clone();
    let passed = Rc::new(RefCell::new(false));
    let p_out = passed.clone();
    run_in_core(&mut core, 5, move || {
        let backup = slot_assert.borrow().unwrap();
        assert!(
            backup.restore_error.get_untracked().is_none(),
            "unexpected restore error: {:?}",
            backup.restore_error.get_untracked()
        );
        let checklist = backup
            .restore_checklist
            .get_untracked()
            .expect("post-restore checklist");
        assert!(checklist.all_passed);
        assert_eq!(checklist.items.len(), 4);
        for kind in [
            RestoreCheckKind::RejectionRecord,
            RestoreCheckKind::HumanConfirmedSignOff,
            RestoreCheckKind::PreservedEvidenceSnapshot,
            RestoreCheckKind::ModelUsageLedger,
        ] {
            let item = checklist
                .items
                .iter()
                .find(|i| i.kind == kind)
                .expect("expected checklist item");
            assert_eq!(
                item.status,
                RestoreCheckStatus::Matched,
                "expected Matched for {kind:?}, got {item:?}"
            );
            assert!(item.source_count >= 1);
            assert_eq!(item.source_count, item.restored_count);
        }
        *p_out.borrow_mut() = true;
    });
    assert!(*passed.borrow());

    let _ = fs::remove_dir_all(&source_root);
    let _ = fs::remove_dir_all(&backup_root);
    let _ = fs::remove_dir_all(&target_root);
}

#[test]
fn b5_corrupt_backup_is_rejected_and_original_workspace_stays_byte_for_byte_intact() {
    let source_root = temp_dir("corrupt_source");
    let backup_root = temp_dir("corrupt_bundle");
    let target_root = temp_dir("corrupt_target_empty");
    let source_paths = WorkspacePaths::from_root(source_root.clone());
    seed_full_research_workspace(&source_paths);

    // Create a valid backup first, then snapshot exact bytes of every file in source workspace.
    m3_core::backup::create_workspace_backup(&source_paths, &backup_root).unwrap();
    let bytes_before = snapshot_tree_bytes(&source_root);

    // Tamper a byte inside the backup bundle's watchlist.json.
    let backed_watchlist = backup_root.join("files/workbench/watchlist.json");
    let mut tampered = fs::read(&backed_watchlist).unwrap();
    tampered.push(b' ');
    fs::write(&backed_watchlist, tampered).unwrap();

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let store_slot: Rc<RefCell<Option<BackupStore>>> = Rc::new(RefCell::new(None));

    // 1. Verify tampered backup -> must fail closed.
    let slot_init = store_slot.clone();
    let b_dir = backup_root.clone();
    run_in_core(&mut core, 1, move || {
        let (_owner, backup) = create_root(BackupStore::new);
        backup.verify_backup(b_dir);
        *slot_init.borrow_mut() = Some(backup);
    });

    let slot_poll = store_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let backup = slot_poll.borrow().unwrap();
        run_in_core(c, 2, move || {
            *r.borrow_mut() = !backup.backup_busy.get_untracked()
                && backup.backup_error.with_untracked(|e| e.is_some());
        });
        *ready.borrow()
    });

    // 2. Attempt restore of tampered backup -> must fail closed and leave target + original untouched.
    let slot_restore = store_slot.clone();
    let p_src = source_paths.clone();
    let b_dir2 = backup_root.clone();
    let t_dir = target_root.clone();
    run_in_core(&mut core, 3, move || {
        let backup = slot_restore.borrow().unwrap();
        assert!(backup.backup_verify_report.get_untracked().is_none());
        assert!(backup.backup_error.get_untracked().is_some());
        backup.restore_to_empty_dir(p_src, b_dir2, t_dir);
    });

    let slot_poll2 = store_slot.clone();
    pump_until(&mut core, move |c| {
        let ready = Rc::new(RefCell::new(false));
        let r = ready.clone();
        let backup = slot_poll2.borrow().unwrap();
        run_in_core(c, 4, move || {
            *r.borrow_mut() = !backup.restore_busy.get_untracked()
                && backup.restore_error.with_untracked(|e| e.is_some());
        });
        *ready.borrow()
    });

    let slot_assert = store_slot.clone();
    run_in_core(&mut core, 5, move || {
        let backup = slot_assert.borrow().unwrap();
        assert!(backup.restore_checklist.get_untracked().is_none());
        let err = backup
            .restore_error
            .get_untracked()
            .expect("expected corrupt backup error");
        assert!(
            err.to_ascii_lowercase().contains("sha-256")
                || err.to_ascii_lowercase().contains("byte length")
                || err.to_ascii_lowercase().contains("mismatch"),
            "unexpected diagnostic error: {err}"
        );
    });

    // Original workspace MUST remain 100% byte-for-byte intact.
    let bytes_after = snapshot_tree_bytes(&source_root);
    assert_eq!(bytes_before, bytes_after);
    // Target directory must NOT contain restored workbench files.
    assert!(!target_root.join("workbench/watchlist.json").exists());

    // Also verify attempting to restore directly onto the active workspace root is refused.
    let self_restore_err = crate::stores::backup_store::restore_backup_to_empty_dir_and_verify(
        &source_paths,
        &backup_root,
        &source_root,
    )
    .expect_err("must refuse restoring onto active workspace root");
    assert!(
        self_restore_err
            .to_string()
            .contains("outside active workspace")
    );

    // A manifest-valid backup containing malformed JSON in watchlist.json or inbox_triage.json
    // MUST fail verification rather than silently passing as EmptyInBoth.
    let corrupt_json_src = temp_dir("corrupt_json_src");
    let corrupt_json_bundle = temp_dir("corrupt_json_bundle");
    let corrupt_json_target = temp_dir("corrupt_json_target");
    let corrupt_paths = WorkspacePaths::from_root(corrupt_json_src.clone());
    fs::create_dir_all(&corrupt_paths.workbench_dir).unwrap();
    fs::write(corrupt_paths.watchlist_path(), b"{ not valid json").unwrap();
    m3_core::backup::create_workspace_backup(&corrupt_paths, &corrupt_json_bundle).unwrap();
    let corrupt_json_err = crate::stores::backup_store::restore_backup_to_empty_dir_and_verify(
        &corrupt_paths,
        &corrupt_json_bundle,
        &corrupt_json_target,
    )
    .expect_err("must propagate invalid watchlist JSON instead of returning EmptyInBoth");
    assert!(corrupt_json_err.to_string().contains("watchlist"));

    let _ = fs::remove_dir_all(&corrupt_json_src);
    let _ = fs::remove_dir_all(&corrupt_json_bundle);
    let _ = fs::remove_dir_all(&corrupt_json_target);
    let _ = fs::remove_dir_all(&source_root);
    let _ = fs::remove_dir_all(&backup_root);
    let _ = fs::remove_dir_all(&target_root);
}

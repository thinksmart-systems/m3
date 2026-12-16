//! Reactive Desktop Backup, Cleanup Dry-Run & Restore Verification store (`apps/m3-nsh`).
//!
//! Surfaces `m3_core::storage` and `m3_core::backup` inside Settings -> Data without adding
//! a new top-level navigation entry or touching `m2_store.rs`:
//! - Cleanup dry-run preview clearly separates Protected Research Assets from Rebuildable Caches
//!   and gates every deletion behind explicit preview + user confirmation.
//! - Backup creation + SHA-256 manifest integrity verification.
//! - Safe restore to an empty target directory (`RestoreMode::IntoCopy`) with a 4-item
//!   post-restore verification checklist (rejection/too-hard, human confirmed sign-off,
//!   preserved evidence snapshot, and model usage ledger).
//! - Corrupt/tampered archives fail closed without touching or switching the active workspace.

use crate::stores::async_bridge::run_blocking_result;
use anyhow::{Context, Result, ensure};
use m3_core::backup::{self, BackupCreateReport, BackupVerifyReport, RestoreMode};
use m3_core::durable_research;
use m3_core::evidence_snapshot;
use m3_core::lake_l1::{SignalInboxRow, SignalStatus};
use m3_core::model::Bucket;
use m3_core::storage::{self, CleanupPolicy, StorageCategory, StorageCleanupAudit};
use m3_core::store::{self, WorkspacePaths};
use m3_core::understanding::{
    self, JudgmentOrigin, OwnershipWillingness, UnderstandingLevel, UnderstandingVersion,
};
use m3_core::usage_ledger;
use m3_core::valuation_plan;
use nsh_core::prelude::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Protected research asset bucket surfaced in the Cleanup Dry-Run Preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtectedAssetKind {
    Understandings,
    ValuationPlans,
    RejectionsAndTooHard,
    EvidenceSnapshots,
    UsageLedger,
    CoverageLedger,
}

/// Measured summary for one Protected Research Asset bucket (never eligible for cache cleanup).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedAssetSummary {
    pub kind: ProtectedAssetKind,
    pub record_count: usize,
    pub bytes: u64,
    pub relative_path: String,
}

/// Measured summary for one Rebuildable Cache bucket shown in the Cleanup Dry-Run Preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuildableCacheSummary {
    pub category: StorageCategory,
    pub file_count: u64,
    pub bytes: u64,
    pub policy: CleanupPolicy,
    pub policy_reason: String,
}

/// Complete read-only Cleanup Dry-Run Preview separating Protected Research Assets from
/// Rebuildable Caches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupDryRunPreview {
    pub audit: StorageCleanupAudit,
    pub protected_assets: Vec<ProtectedAssetSummary>,
    pub rebuildable_caches: Vec<RebuildableCacheSummary>,
    pub blocked_mixed_categories: Vec<StorageCategory>,
    pub protected_total_bytes: u64,
    pub rebuildable_total_bytes: u64,
}

/// One of the 4 required P0 post-restore verification checklist items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RestoreCheckKind {
    RejectionRecord,
    HumanConfirmedSignOff,
    PreservedEvidenceSnapshot,
    ModelUsageLedger,
}

/// Verification outcome for a single post-restore checklist item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreCheckStatus {
    /// Source workspace contained records and the restored copy matched them exactly.
    Matched,
    /// Neither source nor restored workspace contained records of this kind.
    EmptyInBoth,
    /// Missing, tampered, or mismatched data detected in the restored workspace.
    Mismatch,
}

/// Single row in [`PostRestoreChecklist`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreCheckItem {
    pub kind: RestoreCheckKind,
    pub status: RestoreCheckStatus,
    pub source_count: usize,
    pub restored_count: usize,
    pub sample_label: Option<String>,
    pub detail: String,
}

/// Structured result of restoring a verified backup into an empty directory and checking
/// all 4 required research-asset invariants against the source workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostRestoreChecklist {
    pub source_root: PathBuf,
    pub restored_root: PathBuf,
    pub backup_dir: PathBuf,
    pub verified_files: usize,
    pub restored_files: usize,
    pub restored_bytes: u64,
    pub all_passed: bool,
    pub items: Vec<RestoreCheckItem>,
}

fn dir_json_count_and_bytes(dir: &Path) -> (usize, u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut count = 0usize;
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            count = count.saturating_add(1);
            bytes = bytes.saturating_add(meta.len());
        }
    }
    (count, bytes)
}

fn file_bytes_if_exists(path: &Path) -> u64 {
    fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .unwrap_or(0)
}

fn resolve_path_with_ancestor(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut tail = Vec::new();
    let mut cursor = abs.as_path();
    while fs::symlink_metadata(cursor).is_err() {
        let Some(name) = cursor.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            break;
        };
        cursor = parent;
    }
    let mut resolved = fs::canonicalize(cursor).unwrap_or_else(|_| cursor.to_path_buf());
    for part in tail.into_iter().rev() {
        resolved.push(part);
    }
    resolved
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RejectionFingerprint {
    source: &'static str,
    key: String,
    reason: String,
}

#[derive(serde::Deserialize)]
struct InboxTriageFileMirror {
    #[serde(rename = "schema_version")]
    _schema_version: u32,
    signals: BTreeMap<String, SignalInboxRow>,
}

fn collect_rejections(paths: &WorkspacePaths) -> Result<Vec<RejectionFingerprint>> {
    let mut out = Vec::new();
    let wl_path = paths.watchlist_path();
    match fs::symlink_metadata(&wl_path) {
        Ok(_) => {
            let wl = store::load_watchlist(paths)
                .with_context(|| format!("failed to read watchlist {}", wl_path.display()))?;
            for company in wl.companies {
                match company.bucket {
                    Bucket::TooHard => out.push(RejectionFingerprint {
                        source: "watchlist_too_hard",
                        key: company.ticker,
                        reason: company.too_hard_reason.unwrap_or_default(),
                    }),
                    Bucket::Out => out.push(RejectionFingerprint {
                        source: "watchlist_out",
                        key: company.ticker,
                        reason: company.too_hard_reason.unwrap_or_default(),
                    }),
                    _ => {}
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(anyhow::Error::new(err)
                .context(format!("failed to stat watchlist {}", wl_path.display())));
        }
    }

    let triage_path = durable_research::inbox_triage_path(paths);
    match fs::symlink_metadata(&triage_path) {
        Ok(_) => {
            let file: InboxTriageFileMirror =
                store::read_json(&triage_path).with_context(|| {
                    format!(
                        "failed to read durable inbox triage {}",
                        triage_path.display()
                    )
                })?;
            for sig in file.signals.into_values() {
                if sig.status == SignalStatus::TooHard {
                    out.push(RejectionFingerprint {
                        source: "inbox_too_hard",
                        key: format!("{}:{}", sig.primary_ticker, sig.signal_id),
                        reason: sig.title,
                    });
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(anyhow::Error::new(err).context(format!(
                "failed to stat durable inbox triage {}",
                triage_path.display()
            )));
        }
    }
    let u_dir = understanding::understanding_dir(paths);
    if let Ok(entries) = fs::read_dir(&u_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(record) = understanding::load_understanding(paths, stem)
                .with_context(|| format!("failed to load understanding for {stem}"))?
            else {
                continue;
            };
            for (bucket_tag, ver) in record
                .history
                .iter()
                .map(|v| ("history", v))
                .chain(record.draft_history.iter().map(|v| ("draft_history", v)))
                .chain(record.active_draft.iter().map(|v| ("active_draft", v)))
            {
                if ver.willing_to_own == OwnershipWillingness::No
                    || ver.understanding == UnderstandingLevel::NotYet
                {
                    out.push(RejectionFingerprint {
                        source: "understanding_rejection",
                        key: format!("{}@{bucket_tag}:v{}", record.ticker, ver.version),
                        reason: format!(
                            "{}/{}/{}/{}",
                            ver.status,
                            ver.understanding,
                            ver.willing_to_own,
                            ver.notes.rejection_reason.as_deref().unwrap_or_default()
                        ),
                    });
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

fn collect_confirmed_signoffs(
    paths: &WorkspacePaths,
) -> Result<BTreeMap<(String, u64), UnderstandingVersion>> {
    let mut out = BTreeMap::new();
    let u_dir = understanding::understanding_dir(paths);
    let Ok(entries) = fs::read_dir(&u_dir) else {
        return Ok(out);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(record) = understanding::load_understanding(paths, stem)
            .with_context(|| format!("failed to load understanding for {stem}"))?
        else {
            continue;
        };
        for ver in record.history {
            if ver.origin == JudgmentOrigin::HumanDirect && ver.confirmed_at_ms.is_some() {
                out.insert((record.ticker.clone(), ver.version), ver);
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EvidenceSnapshotFingerprint {
    snapshot_id: String,
    ticker: String,
    content_sha256: String,
    preserved_sec_sha256: Option<String>,
}

fn collect_evidence_snapshots(
    paths: &WorkspacePaths,
    verify_integrity: bool,
) -> Result<BTreeMap<String, EvidenceSnapshotFingerprint>> {
    let listed = evidence_snapshot::list_evidence_snapshots(paths, None)?;
    let mut out = BTreeMap::new();
    for item in listed {
        if verify_integrity {
            evidence_snapshot::verify_evidence_snapshot(paths, &item.snapshot_id).with_context(
                || {
                    format!(
                        "restored evidence snapshot `{}` failed cryptographic verification",
                        item.snapshot_id
                    )
                },
            )?;
        }
        let snap = evidence_snapshot::load_evidence_snapshot(paths, &item.snapshot_id)?;
        out.insert(
            snap.snapshot_id.clone(),
            EvidenceSnapshotFingerprint {
                snapshot_id: snap.snapshot_id,
                ticker: snap.ticker,
                content_sha256: snap.content_sha256,
                preserved_sec_sha256: snap.raw_sec_preserved_ref.map(|r| r.sha256),
            },
        );
    }
    Ok(out)
}

/// Runs a pure read-only Cleanup Dry-Run audit using `m3_core::storage::audit_workspace_storage`,
/// separating Protected Research Assets from Rebuildable Caches.
pub fn build_cleanup_dry_run(
    paths: &WorkspacePaths,
    updater_dir: Option<&Path>,
) -> CleanupDryRunPreview {
    let audit = storage::audit_workspace_storage(paths, updater_dir);

    let (u_count, u_bytes) = dir_json_count_and_bytes(&understanding::understanding_dir(paths));
    let (v_count, v_bytes) = dir_json_count_and_bytes(&valuation_plan::valuation_plans_dir(paths));
    let rejection_count = collect_rejections(paths).map(|r| r.len()).unwrap_or(0);
    let rejection_bytes = file_bytes_if_exists(&paths.watchlist_path()).saturating_add(
        file_bytes_if_exists(&durable_research::inbox_triage_path(paths)),
    );
    let (ev_count, ev_bytes) =
        dir_json_count_and_bytes(&evidence_snapshot::evidence_snapshots_dir(paths));
    let ev_total_bytes = ev_bytes.saturating_add(audit.preserved_sec_snapshot_bytes);
    let usage_path = usage_ledger::usage_ledger_path(paths);
    let usage_count = usage_ledger::list_usage_entries(paths)
        .map(|v| v.len())
        .unwrap_or(0);
    let usage_bytes = file_bytes_if_exists(&usage_path);
    let coverage_path = paths.workbench_dir.join("today_coverage.json");
    let coverage_bytes = file_bytes_if_exists(&coverage_path);
    let coverage_count = usize::from(coverage_bytes > 0);

    let protected_assets = vec![
        ProtectedAssetSummary {
            kind: ProtectedAssetKind::Understandings,
            record_count: u_count,
            bytes: u_bytes,
            relative_path: "workbench/understanding/".to_owned(),
        },
        ProtectedAssetSummary {
            kind: ProtectedAssetKind::ValuationPlans,
            record_count: v_count,
            bytes: v_bytes,
            relative_path: "workbench/valuation_plans/".to_owned(),
        },
        ProtectedAssetSummary {
            kind: ProtectedAssetKind::RejectionsAndTooHard,
            record_count: rejection_count,
            bytes: rejection_bytes,
            relative_path: "workbench/watchlist.json + research_store/inbox_triage.json".to_owned(),
        },
        ProtectedAssetSummary {
            kind: ProtectedAssetKind::EvidenceSnapshots,
            record_count: ev_count
                .saturating_add(usize::try_from(audit.preserved_sec_snapshot_files).unwrap_or(0)),
            bytes: ev_total_bytes,
            relative_path: "workbench/evidence_snapshots/ + lake/raw/sec/preserved/".to_owned(),
        },
        ProtectedAssetSummary {
            kind: ProtectedAssetKind::UsageLedger,
            record_count: usage_count,
            bytes: usage_bytes,
            relative_path: "workbench/research_store/usage_ledger.json".to_owned(),
        },
        ProtectedAssetSummary {
            kind: ProtectedAssetKind::CoverageLedger,
            record_count: coverage_count,
            bytes: coverage_bytes,
            relative_path: "workbench/today_coverage.json".to_owned(),
        },
    ];

    let rebuildable_caches: Vec<RebuildableCacheSummary> = audit
        .report
        .categories
        .iter()
        .filter(|cat| cat.policy != CleanupPolicy::ProtectedPersonal)
        .map(|cat| RebuildableCacheSummary {
            category: cat.category,
            file_count: cat.file_count,
            bytes: cat.bytes,
            policy: cat.policy,
            policy_reason: cat.policy_reason.clone(),
        })
        .collect();

    let blocked_mixed_categories = audit.blocked_categories.clone();
    let protected_total_bytes = audit.report.protected_bytes;
    let rebuildable_total_bytes = audit.report.cleanable_bytes;

    CleanupDryRunPreview {
        audit,
        protected_assets,
        rebuildable_caches,
        blocked_mixed_categories,
        protected_total_bytes,
        rebuildable_total_bytes,
    }
}

/// Creates a workspace backup bundle and immediately runs SHA-256 manifest verification on it.
pub fn create_and_verify_backup(
    paths: &WorkspacePaths,
    dest_dir: &Path,
) -> Result<(BackupCreateReport, BackupVerifyReport)> {
    let created = backup::create_workspace_backup(paths, dest_dir)?;
    let verified = backup::verify_workspace_backup(&created.backup_dir)?;
    Ok((created, verified))
}

/// Verifies a backup bundle's manifest schema, file sizes, and SHA-256 digests.
pub fn verify_backup_bundle(backup_dir: &Path) -> Result<BackupVerifyReport> {
    backup::verify_workspace_backup(backup_dir)
}

/// Restores a verified backup bundle into an empty target directory (`RestoreMode::IntoCopy`)
/// and verifies all 4 P0 research-asset invariants against `source_paths`.
///
/// Fails closed if the backup is corrupt/tampered or if `target_dir` overlaps the active
/// source workspace — leaving `source_paths` 100% untouched.
pub fn restore_backup_to_empty_dir_and_verify(
    source_paths: &WorkspacePaths,
    backup_dir: &Path,
    target_dir: &Path,
) -> Result<PostRestoreChecklist> {
    let resolved_source = resolve_path_with_ancestor(&source_paths.repo_root);
    let resolved_target = resolve_path_with_ancestor(target_dir);
    ensure!(
        resolved_target != resolved_source
            && !resolved_target.starts_with(&resolved_source)
            && !resolved_source.starts_with(&resolved_target),
        "restore target {} must be a separate empty directory outside active workspace {}",
        target_dir.display(),
        source_paths.repo_root.display()
    );

    // Fail closed on corrupt/tampered archives BEFORE touching target_dir.
    let verify_report = backup::verify_workspace_backup(backup_dir)?;
    let restore_report =
        backup::restore_workspace_backup(backup_dir, target_dir, RestoreMode::IntoCopy)?;

    let restored_paths = WorkspacePaths::from_root(target_dir.to_path_buf());

    // (a) Rejection / Too-Hard records
    let src_rejections = collect_rejections(source_paths)?;
    let dst_rejections = collect_rejections(&restored_paths)?;
    let rej_item = build_check_item(
        RestoreCheckKind::RejectionRecord,
        src_rejections.len(),
        dst_rejections.len(),
        src_rejections == dst_rejections,
        dst_rejections
            .first()
            .map(|r| format!("{} ({})", r.key, r.source)),
        if src_rejections == dst_rejections {
            format!(
                "{} rejection/too-hard record(s) matched",
                dst_rejections.len()
            )
        } else {
            format!(
                "mismatch: source {} vs restored {}",
                src_rejections.len(),
                dst_rejections.len()
            )
        },
    );

    // (b) Human confirmed sign-off (`understanding`)
    let src_signoffs = collect_confirmed_signoffs(source_paths)?;
    let dst_signoffs = collect_confirmed_signoffs(&restored_paths)?;
    let signoff_item = build_check_item(
        RestoreCheckKind::HumanConfirmedSignOff,
        src_signoffs.len(),
        dst_signoffs.len(),
        src_signoffs == dst_signoffs,
        dst_signoffs
            .values()
            .next()
            .map(|s| format!("{} v{} ({})", s.ticker, s.version, s.willing_to_own)),
        if src_signoffs == dst_signoffs {
            format!("{} confirmed human sign-off(s) matched", dst_signoffs.len())
        } else {
            format!(
                "mismatch: source {} vs restored {}",
                src_signoffs.len(),
                dst_signoffs.len()
            )
        },
    );

    // (c) Preserved original citation / evidence snapshot + active operating-challenge sources
    //     (with cryptographic SHA-256 verification on restored disk)
    let src_snaps = collect_evidence_snapshots(source_paths, false)?;
    let dst_snaps = collect_evidence_snapshots(&restored_paths, true)?;
    let (checked_challenges, missing_challenge_sources) =
        m3_core::operating_monitor::verify_all_persisted_challenge_sources(&restored_paths)?;
    let evidence_ok = src_snaps == dst_snaps && missing_challenge_sources.is_empty();
    let snap_item = build_check_item(
        RestoreCheckKind::PreservedEvidenceSnapshot,
        src_snaps.len() + checked_challenges,
        dst_snaps.len() + checked_challenges.saturating_sub(missing_challenge_sources.len()),
        evidence_ok,
        dst_snaps
            .values()
            .next()
            .map(|s| format!("{} ({})", s.snapshot_id, s.ticker))
            .or_else(|| missing_challenge_sources.first().cloned()),
        if !missing_challenge_sources.is_empty() {
            format!(
                "missing referenced operating-challenge primary source(s): {}",
                missing_challenge_sources.join("; ")
            )
        } else if src_snaps == dst_snaps {
            if checked_challenges > 0 {
                format!(
                    "{} evidence snapshot(s) + {} preserved operating-challenge source(s) SHA-256 verified",
                    dst_snaps.len(),
                    checked_challenges
                )
            } else {
                format!(
                    "{} evidence snapshot(s) + preserved SEC SHA-256 verified",
                    dst_snaps.len()
                )
            }
        } else {
            format!(
                "mismatch: source {} vs restored {}",
                src_snaps.len(),
                dst_snaps.len()
            )
        },
    );

    // (d) Model usage ledger record
    let src_usage = usage_ledger::list_usage_entries(source_paths)?;
    let dst_usage = usage_ledger::list_usage_entries(&restored_paths)?;
    let usage_item = build_check_item(
        RestoreCheckKind::ModelUsageLedger,
        src_usage.len(),
        dst_usage.len(),
        src_usage == dst_usage,
        dst_usage
            .first()
            .map(|u| format!("{} (${} USD)", u.request_id, u.cost_usd)),
        if src_usage == dst_usage {
            format!("{} usage ledger entry/entries matched", dst_usage.len())
        } else {
            format!(
                "mismatch: source {} vs restored {}",
                src_usage.len(),
                dst_usage.len()
            )
        },
    );

    let items = vec![rej_item, signoff_item, snap_item, usage_item];
    let all_passed = items
        .iter()
        .all(|item| item.status != RestoreCheckStatus::Mismatch);

    Ok(PostRestoreChecklist {
        source_root: source_paths.repo_root.clone(),
        restored_root: target_dir.to_path_buf(),
        backup_dir: backup_dir.to_path_buf(),
        verified_files: verify_report.verified_files,
        restored_files: restore_report.restored_files,
        restored_bytes: restore_report.restored_bytes,
        all_passed,
        items,
    })
}

fn build_check_item(
    kind: RestoreCheckKind,
    source_count: usize,
    restored_count: usize,
    equal: bool,
    sample_label: Option<String>,
    detail: String,
) -> RestoreCheckItem {
    let status = if !equal {
        RestoreCheckStatus::Mismatch
    } else if source_count == 0 {
        RestoreCheckStatus::EmptyInBoth
    } else {
        RestoreCheckStatus::Matched
    };
    RestoreCheckItem {
        kind,
        status,
        source_count,
        restored_count,
        sample_label,
        detail,
    }
}

/// Copyable reactive handle owning Desktop Backup, Cleanup Dry-Run & Restore state.
#[derive(Clone, Copy)]
pub struct BackupStore {
    // ── Cleanup Dry-Run Preview & Confirmation Gate ──────────────────────────
    pub cleanup_preview: Signal<Option<CleanupDryRunPreview>>,
    pub cleanup_preview_loading: Signal<bool>,
    pub cleanup_preview_error: Signal<Option<String>>,
    pub pending_cleanup_category: Signal<Option<StorageCategory>>,
    cleanup_gen: Signal<u64>,

    // ── Backup Create & Integrity Verification ───────────────────────────────
    pub backup_dest_input: Signal<String>,
    pub backup_busy: Signal<bool>,
    pub backup_create_report: Signal<Option<BackupCreateReport>>,
    pub backup_verify_path_input: Signal<String>,
    pub backup_verify_report: Signal<Option<BackupVerifyReport>>,
    pub backup_error: Signal<Option<String>>,
    backup_gen: Signal<u64>,

    // ── Restore to Empty Directory & Post-Restore Checklist ──────────────────
    pub restore_target_input: Signal<String>,
    pub restore_busy: Signal<bool>,
    pub restore_checklist: Signal<Option<PostRestoreChecklist>>,
    pub restore_error: Signal<Option<String>>,
    restore_gen: Signal<u64>,

    workspace_epoch: Signal<u64>,
}

impl Default for BackupStore {
    fn default() -> Self {
        Self::new()
    }
}

impl BackupStore {
    pub fn new() -> Self {
        Self {
            cleanup_preview: signal_with(None, SignalEquals::Never),
            cleanup_preview_loading: signal(false),
            cleanup_preview_error: signal(None),
            pending_cleanup_category: signal(None),
            cleanup_gen: signal(0),

            backup_dest_input: signal(String::new()),
            backup_busy: signal(false),
            backup_create_report: signal_with(None, SignalEquals::Never),
            backup_verify_path_input: signal(String::new()),
            backup_verify_report: signal_with(None, SignalEquals::Never),
            backup_error: signal(None),
            backup_gen: signal(0),

            restore_target_input: signal(String::new()),
            restore_busy: signal(false),
            restore_checklist: signal_with(None, SignalEquals::Never),
            restore_error: signal(None),
            restore_gen: signal(0),

            workspace_epoch: signal(0),
        }
    }

    /// Clears all workspace-bound previews, pending confirmations, and reports on workspace switch.
    pub fn reset_for_workspace(self) {
        self.workspace_epoch
            .set(self.workspace_epoch.get_untracked().wrapping_add(1));
        self.cleanup_preview.set(None);
        self.cleanup_preview_loading.set(false);
        self.cleanup_preview_error.set(None);
        self.pending_cleanup_category.set(None);
        self.backup_busy.set(false);
        self.backup_create_report.set(None);
        self.backup_verify_report.set(None);
        self.backup_error.set(None);
        self.restore_busy.set(false);
        self.restore_checklist.set(None);
        self.restore_error.set(None);
    }

    /// Runs a pure read-only Cleanup Dry-Run Preview (`audit_workspace_storage`) off-thread.
    /// Optionally stages `pending_category` for explicit user confirmation — NEVER deletes files.
    pub fn run_cleanup_dry_run(
        self,
        paths: WorkspacePaths,
        updater_dir: Option<PathBuf>,
        pending_category: Option<StorageCategory>,
    ) {
        let epoch = self.workspace_epoch.get_untracked();
        let next_gen = self.cleanup_gen.get_untracked().wrapping_add(1);
        self.cleanup_gen.set(next_gen);
        self.cleanup_preview_loading.set(true);
        self.cleanup_preview_error.set(None);
        if let Some(cat) = pending_category {
            if cat.is_cleanable() {
                self.pending_cleanup_category.set(Some(cat));
            } else {
                self.pending_cleanup_category.set(None);
            }
        }

        run_blocking_result(
            move || build_cleanup_dry_run(&paths, updater_dir.as_deref()),
            move |preview| {
                if self.workspace_epoch.get_untracked() != epoch
                    || self.cleanup_gen.get_untracked() != next_gen
                {
                    return;
                }
                self.cleanup_preview_loading.set(false);
                self.cleanup_preview.set(Some(preview));
            },
        );
    }

    /// Cancels any staged cleanup confirmation without deleting files.
    pub fn cancel_pending_cleanup(self) {
        self.pending_cleanup_category.set(None);
    }

    /// Re-runs the read-only Cleanup Dry-Run Preview after an asynchronous cache cleanup finishes,
    /// only if a preview is currently loaded for the active workspace.
    pub fn refresh_cleanup_preview_if_loaded(self, paths: WorkspacePaths) {
        if self.cleanup_preview.with_untracked(|p| p.is_some()) {
            self.run_cleanup_dry_run(paths, m3_core::app_config::updater_dir().ok(), None);
        }
    }

    /// Validates that a cleanup category has an active dry-run preview AND explicit user
    /// confirmation before returning it for execution. Consumes the pending confirmation.
    pub fn take_confirmed_cleanup(self, category: StorageCategory) -> Option<StorageCategory> {
        if !category.is_cleanable() {
            return None;
        }
        let has_preview = self.cleanup_preview.with_untracked(|p| p.is_some());
        let pending = self.pending_cleanup_category.get_untracked();
        if has_preview && pending == Some(category) {
            self.pending_cleanup_category.set(None);
            Some(category)
        } else {
            None
        }
    }

    /// Creates a workspace backup bundle at `dest_dir` and immediately verifies its SHA-256 manifest.
    pub fn create_backup(self, paths: WorkspacePaths, dest_dir: PathBuf) {
        if dest_dir.as_os_str().is_empty() {
            self.backup_error
                .set(Some("Backup destination directory is required".to_owned()));
            return;
        }
        let epoch = self.workspace_epoch.get_untracked();
        let next_gen = self.backup_gen.get_untracked().wrapping_add(1);
        self.backup_gen.set(next_gen);
        self.backup_busy.set(true);
        self.backup_error.set(None);
        self.backup_create_report.set(None);
        self.backup_verify_report.set(None);

        run_blocking_result(
            move || create_and_verify_backup(&paths, &dest_dir).map_err(|e| format!("{e:#}")),
            move |res| {
                if self.workspace_epoch.get_untracked() != epoch
                    || self.backup_gen.get_untracked() != next_gen
                {
                    return;
                }
                self.backup_busy.set(false);
                match res {
                    Ok((created, verified)) => {
                        let dir_str = created.backup_dir.to_string_lossy().into_owned();
                        self.backup_verify_path_input.set(dir_str);
                        self.backup_create_report.set(Some(created));
                        self.backup_verify_report.set(Some(verified));
                        self.backup_error.set(None);
                    }
                    Err(err) => {
                        self.backup_create_report.set(None);
                        self.backup_verify_report.set(None);
                        self.backup_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Verifies an existing backup bundle's manifest and SHA-256 digests off-thread.
    pub fn verify_backup(self, backup_dir: PathBuf) {
        if backup_dir.as_os_str().is_empty() {
            self.backup_error
                .set(Some("Backup bundle directory is required".to_owned()));
            return;
        }
        let epoch = self.workspace_epoch.get_untracked();
        let next_gen = self.backup_gen.get_untracked().wrapping_add(1);
        self.backup_gen.set(next_gen);
        self.backup_busy.set(true);
        self.backup_error.set(None);
        self.backup_verify_report.set(None);

        run_blocking_result(
            move || verify_backup_bundle(&backup_dir).map_err(|e| format!("{e:#}")),
            move |res| {
                if self.workspace_epoch.get_untracked() != epoch
                    || self.backup_gen.get_untracked() != next_gen
                {
                    return;
                }
                self.backup_busy.set(false);
                match res {
                    Ok(report) => {
                        self.backup_verify_report.set(Some(report));
                        self.backup_error.set(None);
                    }
                    Err(err) => {
                        self.backup_verify_report.set(None);
                        self.backup_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Restores a verified backup bundle into an empty directory (`RestoreMode::IntoCopy`)
    /// and runs the 4-item post-restore verification checklist against `source_paths`.
    /// Never overwrites or switches the active workspace on failure.
    pub fn restore_to_empty_dir(
        self,
        source_paths: WorkspacePaths,
        backup_dir: PathBuf,
        target_dir: PathBuf,
    ) {
        if backup_dir.as_os_str().is_empty() || target_dir.as_os_str().is_empty() {
            self.restore_error.set(Some(
                "Both backup bundle directory and empty target directory are required".to_owned(),
            ));
            return;
        }
        let epoch = self.workspace_epoch.get_untracked();
        let next_gen = self.restore_gen.get_untracked().wrapping_add(1);
        self.restore_gen.set(next_gen);
        self.restore_busy.set(true);
        self.restore_error.set(None);
        self.restore_checklist.set(None);

        run_blocking_result(
            move || {
                restore_backup_to_empty_dir_and_verify(&source_paths, &backup_dir, &target_dir)
                    .map_err(|e| format!("{e:#}"))
            },
            move |res| {
                if self.workspace_epoch.get_untracked() != epoch
                    || self.restore_gen.get_untracked() != next_gen
                {
                    return;
                }
                self.restore_busy.set(false);
                match res {
                    Ok(checklist) => {
                        self.restore_checklist.set(Some(checklist));
                        self.restore_error.set(None);
                    }
                    Err(err) => {
                        self.restore_checklist.set(None);
                        self.restore_error.set(Some(err));
                    }
                }
            },
        );
    }
}

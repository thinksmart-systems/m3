//! Workspace storage breakdown, cleanup risk audit, and safe cache cleanup (`m3-core::storage`).
//!
//! Computes hardlink-aware byte totals across SEC bulk archives, cached filing texts,
//! DuckDB/Parquet lakehouse files, quotes/computed caches, and protected personal workbench files.
//! Enforces P0 research-asset protection: categories that hold personal records or still mix
//! rebuildable caches with durable research/usage history are explicitly classified and blocked
//! from cache cleanup.

use crate::lake::LakeDb;
use crate::store::{WorkspacePaths, now_ms};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Safety classification for a local storage category under P0 research-asset protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupPolicy {
    /// Purely rebuildable cache; safe to delete without losing research history or usage.
    SafeRebuildable,
    /// Temporarily blocked from cleanup because rebuildable cache and durable research/usage
    /// records still share storage (for example `m3.duckdb` holds `research_runs`,
    /// `signal_triage`, and `circle_briefings`).
    BlockedMixedData,
    /// Protected personal research records; never eligible for cache cleanup.
    ProtectedPersonal,
}

/// Logical storage bucket surfaced in Settings (macOS Storage style) and CLI/MCP audits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageCategory {
    SecBulkArchives,
    SecFilingsCache,
    DuckDbLakehouse,
    QuotesAndCache,
    PersonalWorkbench,
}

impl StorageCategory {
    /// Returns the P0 cleanup safety policy for this storage category.
    pub const fn cleanup_policy(self) -> CleanupPolicy {
        match self {
            Self::SecBulkArchives
            | Self::SecFilingsCache
            | Self::DuckDbLakehouse
            | Self::QuotesAndCache => CleanupPolicy::SafeRebuildable,
            Self::PersonalWorkbench => CleanupPolicy::ProtectedPersonal,
        }
    }

    /// Returns true only when this category can be deleted safely without losing
    /// personal research history, preserved provenance snapshots, or model usage records.
    pub const fn is_cleanable(self) -> bool {
        matches!(self.cleanup_policy(), CleanupPolicy::SafeRebuildable)
    }

    /// Human-readable explanation of why this category is cleanable, blocked, or protected.
    pub const fn cleanup_policy_reason(self) -> &'static str {
        match self {
            Self::SecBulkArchives => {
                "Rebuildable bulk SEC ZIP archives; preserved/ provenance snapshots and .sync.lock are kept intact."
            }
            Self::SecFilingsCache => {
                "Rebuildable cached raw 10-K/10-Q/8-K filing texts; re-fetched on demand from SEC EDGAR."
            }
            Self::DuckDbLakehouse => {
                "Rebuildable L0/L1 DuckDB & Parquet indexes; durable research_runs, signal_triage, and circle_briefings live in workbench/research_store/ and are migrated before deletion."
            }
            Self::QuotesAndCache => {
                "Rebuildable raw quotes, computed reports, sync status, and updater staging files; update-check-cache.json is preserved."
            }
            Self::PersonalWorkbench => {
                "Protected personal research workspace: watchlist, dossiers, memos, industries, manual financials, budget config, and journal."
            }
        }
    }

    /// Protected sub-assets or tables associated with this category that cleanup must never remove.
    pub const fn protected_records(self) -> &'static [&'static str] {
        match self {
            Self::SecBulkArchives => &[
                "data/munger/lake/raw/sec/preserved/ (SHA-256 verified raw SEC snapshots)",
                "data/munger/lake/raw/sec/.sync.lock",
            ],
            Self::SecFilingsCache => &[],
            Self::DuckDbLakehouse => &[
                "workbench/research_store/ (durable research_runs, signal_triage, and circle_briefings migrated before DuckDB cleanup)",
            ],
            Self::QuotesAndCache => &["updater/update-check-cache.json"],
            Self::PersonalWorkbench => &[
                "workbench/watchlist.json",
                "workbench/journal.json",
                "workbench/dossiers/",
                "workbench/memos/",
                "workbench/industries/",
                "workbench/manual_financials/",
                "workbench/budget.json",
                "workbench/alan_sessions/",
                "workbench/research_store/ (durable research_runs, signal_triage, and circle_briefings)",
                "data/munger/lake/raw/sec/preserved/ (SHA-256 verified raw SEC snapshots)",
            ],
        }
    }
}

/// Measured disk usage and cleanup eligibility for a single [`StorageCategory`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageCategoryReport {
    pub category: StorageCategory,
    pub bytes: u64,
    pub file_count: u64,
    pub cleanable: bool,
    pub policy: CleanupPolicy,
    pub policy_reason: String,
    pub protected_records: Vec<String>,
    pub reveal_path: PathBuf,
}

/// Complete local storage scan across all categories for a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageReport {
    pub total_bytes: u64,
    pub cleanable_bytes: u64,
    pub protected_bytes: u64,
    pub categories: Vec<StorageCategoryReport>,
    pub scanned_at_ms: u64,
}

/// Row-count inspection for a durable research/usage table currently stored inside `m3.duckdb`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixedDbTableAudit {
    pub table: String,
    pub row_count: Option<u64>,
    pub reason: String,
}

/// Pre-cleanup risk audit listing cleanable caches, blocked mixed stores, protected records,
/// preserved SEC provenance snapshots, and durable table counts inside `m3.duckdb`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageCleanupAudit {
    pub report: StorageReport,
    pub cleanable_categories: Vec<StorageCategory>,
    pub blocked_categories: Vec<StorageCategory>,
    pub protected_categories: Vec<StorageCategory>,
    pub preserved_sec_snapshot_files: u64,
    pub preserved_sec_snapshot_bytes: u64,
    pub lake_mixed_tables: Vec<MixedDbTableAudit>,
    pub lake_audit_warning: Option<String>,
}

#[derive(Default)]
struct ScanAcc {
    bytes: u64,
    files: u64,
    seen_inodes: HashSet<(u64, u64)>,
}

impl ScanAcc {
    fn record_file_meta(&mut self, meta: &fs::Metadata) {
        self.files = self.files.saturating_add(1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let key = (meta.dev(), meta.ino());
            if !self.seen_inodes.insert(key) {
                return;
            }
        }
        self.bytes = self.bytes.saturating_add(meta.len());
    }

    fn scan_path(&mut self, path: &Path, skip_names: &[&str]) {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return;
        };
        if meta.file_type().is_symlink() {
            return;
        }
        if meta.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && skip_names.contains(&name)
            {
                return;
            }
            self.record_file_meta(&meta);
            return;
        }
        if !meta.is_dir() {
            return;
        }
        let Ok(entries) = fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            let child = entry.path();
            if let Some(name) = child.file_name().and_then(|n| n.to_str())
                && skip_names.contains(&name)
            {
                continue;
            }
            self.scan_path(&child, &[]);
        }
    }
}

const SEC_BULK_PROTECTED_NAMES: &[&str] = &[".sync.lock", "preserved"];

fn measure_category(
    paths: &WorkspacePaths,
    updater_dir: Option<&Path>,
    category: StorageCategory,
) -> StorageCategoryReport {
    let mut acc = ScanAcc::default();
    let reveal_path = match category {
        StorageCategory::SecBulkArchives => {
            let dir = paths.lake_raw_sec_dir();
            acc.scan_path(&dir, SEC_BULK_PROTECTED_NAMES);
            dir
        }
        StorageCategory::SecFilingsCache => {
            let dir = paths.lake_dir().join("raw/filings");
            acc.scan_path(&dir, &[]);
            dir
        }
        StorageCategory::DuckDbLakehouse => {
            let lake_dir = paths.lake_dir();
            acc.scan_path(&paths.lake_parquet_dir(), &[]);
            if let Ok(entries) = fs::read_dir(&lake_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("m3.duckdb"))
                    {
                        acc.scan_path(&p, &[]);
                    }
                }
            }
            lake_dir
        }
        StorageCategory::QuotesAndCache => {
            acc.scan_path(&paths.data_dir.join("raw"), &[]);
            acc.scan_path(&paths.data_dir.join("computed"), &[]);
            acc.scan_path(&paths.sync_status_path(), &[]);
            if let Some(upd) = updater_dir {
                acc.scan_path(upd, &["update-check-cache.json"]);
            }
            paths.data_dir.clone()
        }
        StorageCategory::PersonalWorkbench => {
            acc.scan_path(&paths.workbench_dir, &[]);
            acc.scan_path(&paths.lake_preserved_raw_sec_dir(), &[]);
            paths.workbench_dir.clone()
        }
    };

    let policy = category.cleanup_policy();
    StorageCategoryReport {
        category,
        bytes: acc.bytes,
        file_count: acc.files,
        cleanable: category.is_cleanable(),
        policy,
        policy_reason: category.cleanup_policy_reason().to_owned(),
        protected_records: category
            .protected_records()
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        reveal_path,
    }
}

/// Scans all local workspace and optional updater storage buckets without following symlinks.
///
/// Hardlinked files shared within a bucket (e.g. active SEC generations) are counted once.
pub fn scan_workspace_storage(paths: &WorkspacePaths, updater_dir: Option<&Path>) -> StorageReport {
    let categories = [
        StorageCategory::SecBulkArchives,
        StorageCategory::SecFilingsCache,
        StorageCategory::DuckDbLakehouse,
        StorageCategory::QuotesAndCache,
        StorageCategory::PersonalWorkbench,
    ]
    .into_iter()
    .map(|cat| measure_category(paths, updater_dir, cat))
    .collect::<Vec<_>>();

    let total_bytes: u64 = categories.iter().map(|c| c.bytes).sum();
    let cleanable_bytes: u64 = categories
        .iter()
        .filter(|c| c.cleanable)
        .map(|c| c.bytes)
        .sum();
    let protected_bytes = total_bytes.saturating_sub(cleanable_bytes);

    StorageReport {
        total_bytes,
        cleanable_bytes,
        protected_bytes,
        categories,
        scanned_at_ms: now_ms(),
    }
}

fn inspect_lake_mixed_tables(paths: &WorkspacePaths) -> (Vec<MixedDbTableAudit>, Option<String>) {
    const MIXED_TABLES: &[(&str, &str)] = &[
        (
            "research_runs",
            "Persists L2 deep research history, model/token/USD usage, and weekly auto-run quotas",
        ),
        (
            "signal_triage",
            "Persists L1.5 Alan Circle Watchdog triage classifications and verbatim quotes",
        ),
        (
            "circle_briefings",
            "Persists daily/weekly Circle Briefings and AI executive summary call counts",
        ),
    ];

    let default_rows = || {
        MIXED_TABLES
            .iter()
            .map(|(table, reason)| MixedDbTableAudit {
                table: (*table).to_owned(),
                row_count: None,
                reason: (*reason).to_owned(),
            })
            .collect::<Vec<_>>()
    };

    if !paths.lake_db_path().is_file() {
        return (default_rows(), None);
    }

    let db = match LakeDb::open_read_only_if_exists(paths) {
        Ok(Some(db)) => db,
        Ok(None) => return (default_rows(), None),
        Err(err) => {
            return (
                default_rows(),
                Some(format!(
                    "could not open m3.duckdb read-only during storage audit: {err:#}"
                )),
            );
        }
    };

    let mut audits = Vec::with_capacity(MIXED_TABLES.len());
    let mut warnings = Vec::new();
    for (table, reason) in MIXED_TABLES {
        let exists_res: Result<bool, duckdb::Error> = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = ?",
                [*table],
                |r| r.get::<_, i64>(0),
            )
            .map(|count| count > 0);
        let row_count = match exists_res {
            Ok(false) => Some(0),
            Ok(true) => {
                let sql = format!("SELECT COUNT(*) FROM {table}");
                match db.conn.query_row(&sql, [], |r| r.get::<_, i64>(0)) {
                    Ok(n) => Some(u64::try_from(n.max(0)).unwrap_or(0)),
                    Err(err) => {
                        warnings.push(format!("count failed for {table}: {err}"));
                        None
                    }
                }
            }
            Err(err) => {
                warnings.push(format!("table check failed for {table}: {err}"));
                None
            }
        };
        audits.push(MixedDbTableAudit {
            table: (*table).to_owned(),
            row_count,
            reason: (*reason).to_owned(),
        });
    }

    let warning = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("; "))
    };
    (audits, warning)
}

/// Runs a pre-cleanup risk audit across the workspace, reporting every category's cleanup policy,
/// preserved SEC provenance snapshots, and durable table counts inside `m3.duckdb`.
pub fn audit_workspace_storage(
    paths: &WorkspacePaths,
    updater_dir: Option<&Path>,
) -> StorageCleanupAudit {
    let report = scan_workspace_storage(paths, updater_dir);
    let mut cleanable_categories = Vec::new();
    let mut blocked_categories = Vec::new();
    let mut protected_categories = Vec::new();

    for cat in &report.categories {
        match cat.policy {
            CleanupPolicy::SafeRebuildable => cleanable_categories.push(cat.category),
            CleanupPolicy::BlockedMixedData => blocked_categories.push(cat.category),
            CleanupPolicy::ProtectedPersonal => protected_categories.push(cat.category),
        }
    }

    let mut preserved_acc = ScanAcc::default();
    preserved_acc.scan_path(&paths.lake_preserved_raw_sec_dir(), &[]);

    let (lake_mixed_tables, lake_audit_warning) = inspect_lake_mixed_tables(paths);

    StorageCleanupAudit {
        report,
        cleanable_categories,
        blocked_categories,
        protected_categories,
        preserved_sec_snapshot_files: preserved_acc.files,
        preserved_sec_snapshot_bytes: preserved_acc.bytes,
        lake_mixed_tables,
        lake_audit_warning,
    }
}

fn remove_path_if_exists(path: &Path) -> Result<()> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path).with_context(|| format!("failed to remove {}", path.display()))?;
    } else if meta.is_dir() {
        fs::remove_dir_all(path)
            .with_context(|| format!("failed to remove directory {}", path.display()))?;
    }
    Ok(())
}

/// Safely clears a rebuildable cache [`StorageCategory`] and returns bytes freed.
///
/// Refuses [`StorageCategory::PersonalWorkbench`], exports any unmigrated legacy durable rows
/// from `m3.duckdb` into `workbench/research_store/` before cleaning
/// [`StorageCategory::DuckDbLakehouse`] (refusing deletion if migration fails on a corrupt DB),
/// and preserves `data/munger/lake/raw/sec/preserved/` when cleaning SEC bulk archives.
pub fn clean_storage_category(
    paths: &WorkspacePaths,
    updater_dir: Option<&Path>,
    category: StorageCategory,
) -> Result<u64> {
    match category.cleanup_policy() {
        CleanupPolicy::ProtectedPersonal => {
            bail!("Personal workbench data is protected and cannot be deleted by cache cleanup");
        }
        CleanupPolicy::BlockedMixedData => {
            bail!(
                "DuckDB lakehouse cleanup is disabled to protect unseparated research_runs, signal_triage, and circle_briefings records in m3.duckdb"
            );
        }
        CleanupPolicy::SafeRebuildable => {}
    }

    let before = measure_category(paths, updater_dir, category).bytes;

    match category {
        StorageCategory::SecBulkArchives => {
            let dir = paths.lake_raw_sec_dir();
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if let Some(name) = p.file_name().and_then(|n| n.to_str())
                        && SEC_BULK_PROTECTED_NAMES.contains(&name)
                    {
                        continue;
                    }
                    remove_path_if_exists(&p)?;
                }
            }
        }
        StorageCategory::SecFilingsCache => {
            remove_path_if_exists(&paths.lake_dir().join("raw/filings"))?;
        }
        StorageCategory::QuotesAndCache => {
            remove_path_if_exists(&paths.data_dir.join("raw"))?;
            remove_path_if_exists(&paths.data_dir.join("computed"))?;
            remove_path_if_exists(&paths.sync_status_path())?;
            if let Some(upd) = updater_dir
                && let Ok(entries) = fs::read_dir(upd)
            {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.file_name().and_then(|n| n.to_str()) == Some("update-check-cache.json") {
                        continue;
                    }
                    remove_path_if_exists(&p)?;
                }
            }
        }
        StorageCategory::DuckDbLakehouse => {
            crate::durable_research::export_before_duckdb_cleanup(paths)?;
            remove_path_if_exists(&paths.lake_parquet_dir())?;
            let lake_dir = paths.lake_dir();
            if let Ok(entries) = fs::read_dir(&lake_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("m3.duckdb"))
                    {
                        remove_path_if_exists(&p)?;
                    }
                }
            }
        }
        StorageCategory::PersonalWorkbench => unreachable!(),
    }

    let after = measure_category(paths, updater_dir, category).bytes;
    Ok(before.saturating_sub(after))
}

/// Formats byte counts cleanly for macOS-style storage summaries (`0 B`, `KB`, `MB`, `GB`).
#[allow(clippy::float_arithmetic)]
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    if bytes == 0 {
        return "0 B".to_owned();
    }
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < 10.0 * KB {
        format!("{:.1} KB", b / KB)
    } else if b < MB {
        format!("{:.0} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "m3_storage_test_{tag}_{}_{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn format_bytes_formats_boundaries_cleanly() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(16 * 1024), "16 KB");
        assert_eq!(format_bytes(12 * 1024 * 1024), "12.0 MB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
    }

    #[test]
    fn scan_dedups_hardlinks_blocks_mixed_duckdb_and_preserves_sec_snapshots() {
        let root = temp_root("hardlink_clean");
        let paths = WorkspacePaths::from_root(root.clone());
        let upd = root.join("updater");
        fs::create_dir_all(paths.lake_raw_sec_generations_dir().join("gen-1")).unwrap();
        fs::create_dir_all(paths.lake_preserved_raw_sec_dir()).unwrap();
        fs::create_dir_all(paths.lake_dir().join("raw/filings")).unwrap();
        fs::create_dir_all(paths.lake_parquet_dir()).unwrap();
        fs::create_dir_all(paths.data_dir.join("raw/prices")).unwrap();
        fs::create_dir_all(paths.workbench_dir.clone()).unwrap();
        fs::create_dir_all(&upd).unwrap();

        let zip_top = paths.lake_raw_sec_dir().join("companyfacts.zip");
        let zip_gen = paths
            .lake_raw_sec_generations_dir()
            .join("gen-1/companyfacts.zip");
        fs::write(&zip_top, vec![b'x'; 2000]).unwrap();
        fs::hard_link(&zip_top, &zip_gen).unwrap();
        fs::write(paths.lake_raw_sec_dir().join(".sync.lock"), b"").unwrap();
        let preserved_snap = paths
            .lake_preserved_raw_sec_dir()
            .join("CIK0000320193-deadbeef.json");
        fs::write(&preserved_snap, vec![b'v'; 777]).unwrap();

        fs::write(
            paths.lake_dir().join("raw/filings/0001-10k.txt"),
            vec![b'f'; 500],
        )
        .unwrap();
        fs::write(paths.lake_db_path(), vec![b'd'; 300]).unwrap();
        fs::write(
            paths.lake_parquet_dir().join("part.parquet"),
            vec![b'p'; 100],
        )
        .unwrap();
        fs::write(paths.data_dir.join("raw/prices/AAPL.json"), vec![b'q'; 50]).unwrap();
        fs::write(upd.join("staged.tar.gz"), vec![b'u'; 70]).unwrap();
        fs::write(upd.join("update-check-cache.json"), b"{}").unwrap();

        let watchlist = paths.watchlist_path();
        fs::write(&watchlist, br#"{"companies":[]}"#).unwrap();
        let wl_len = fs::metadata(&watchlist).unwrap().len();

        let rep = scan_workspace_storage(&paths, Some(&upd));
        assert_eq!(rep.categories.len(), 5);
        let bulk = rep
            .categories
            .iter()
            .find(|c| c.category == StorageCategory::SecBulkArchives)
            .unwrap();
        // Hardlink ensures 2000 bytes is counted once; .sync.lock and preserved/ are excluded.
        assert_eq!(bulk.bytes, 2000);
        assert_eq!(bulk.file_count, 2);
        assert!(bulk.cleanable);
        assert_eq!(bulk.policy, CleanupPolicy::SafeRebuildable);

        let db = rep
            .categories
            .iter()
            .find(|c| c.category == StorageCategory::DuckDbLakehouse)
            .unwrap();
        assert_eq!(db.bytes, 400);
        assert!(db.cleanable);
        assert_eq!(db.policy, CleanupPolicy::SafeRebuildable);

        let quotes = rep
            .categories
            .iter()
            .find(|c| c.category == StorageCategory::QuotesAndCache)
            .unwrap();
        assert_eq!(quotes.bytes, 120);
        assert!(quotes.cleanable);

        let wb = rep
            .categories
            .iter()
            .find(|c| c.category == StorageCategory::PersonalWorkbench)
            .unwrap();
        assert_eq!(wb.bytes, wl_len + 777);
        assert!(!wb.cleanable);
        assert_eq!(wb.policy, CleanupPolicy::ProtectedPersonal);

        assert_eq!(rep.total_bytes, 2000 + 500 + 400 + 120 + wl_len + 777);
        assert_eq!(rep.cleanable_bytes, 2000 + 500 + 400 + 120);
        assert_eq!(rep.protected_bytes, wl_len + 777);

        // Refuses cleaning PersonalWorkbench
        assert!(
            clean_storage_category(&paths, Some(&upd), StorageCategory::PersonalWorkbench).is_err()
        );
        assert!(watchlist.exists());

        // Refuses cleaning DuckDbLakehouse when m3.duckdb is corrupt/unreadable so original is preserved
        let db_err = clean_storage_category(&paths, Some(&upd), StorageCategory::DuckDbLakehouse)
            .unwrap_err();
        assert!(db_err.to_string().contains("refusing to clean DuckDB"));
        assert!(paths.lake_db_path().exists());
        assert!(paths.lake_parquet_dir().join("part.parquet").exists());

        // Cleaning SecBulkArchives frees 2000B and preserves both .sync.lock and preserved/ snapshots
        let freed_bulk =
            clean_storage_category(&paths, Some(&upd), StorageCategory::SecBulkArchives).unwrap();
        assert_eq!(freed_bulk, 2000);
        assert!(paths.lake_raw_sec_dir().join(".sync.lock").exists());
        assert!(preserved_snap.exists());

        // Cleaning QuotesAndCache removes staged bundle + raw/prices while preserving update-check-cache.json
        let freed_q =
            clean_storage_category(&paths, Some(&upd), StorageCategory::QuotesAndCache).unwrap();
        assert_eq!(freed_q, 120);
        assert!(upd.join("update-check-cache.json").exists());
        assert!(!upd.join("staged.tar.gz").exists());

        // Workbench, DuckDB, and preserved SEC snapshot stayed completely intact
        assert!(watchlist.exists());
        assert!(paths.lake_db_path().exists());
        assert!(preserved_snap.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn audit_reports_mixed_duckdb_row_counts_and_handles_corrupt_db_gracefully() {
        let root = temp_root("audit_mixed_db");
        let paths = WorkspacePaths::from_root(root.clone());
        fs::create_dir_all(paths.lake_preserved_raw_sec_dir()).unwrap();
        fs::write(
            paths
                .lake_preserved_raw_sec_dir()
                .join("CIK0000000001-abc.json"),
            b"{}",
        )
        .unwrap();

        let db = LakeDb::open(&paths).unwrap();
        db.ensure_l2_schema().unwrap();
        // Insert a legacy row directly into m3.duckdb to verify audit reports unmigrated table counts.
        db.conn
            .execute(
                "INSERT INTO research_runs (
                    run_id, ticker, trigger, focus, model, input_tokens, output_tokens,
                    cost_usd, started_at_ms, finished_at_ms, status, error, memo_path,
                    perspectives_json, citations_json
                 ) VALUES ('audit-run-1', 'COST', 'manual', NULL, 'mock-model', 100, 50,
                           '0', 1700000000000, 1700000001000, 'completed', NULL, NULL, '[]', '[]')",
                [],
            )
            .unwrap();
        drop(db);

        let audit = audit_workspace_storage(&paths, None);
        assert_eq!(
            audit.cleanable_categories,
            vec![
                StorageCategory::SecBulkArchives,
                StorageCategory::SecFilingsCache,
                StorageCategory::DuckDbLakehouse,
                StorageCategory::QuotesAndCache,
            ]
        );
        assert!(audit.blocked_categories.is_empty());
        assert_eq!(
            audit.protected_categories,
            vec![StorageCategory::PersonalWorkbench]
        );
        assert_eq!(audit.preserved_sec_snapshot_files, 1);
        assert_eq!(audit.preserved_sec_snapshot_bytes, 2);
        assert!(audit.lake_audit_warning.is_none());
        let runs_audit = audit
            .lake_mixed_tables
            .iter()
            .find(|t| t.table == "research_runs")
            .unwrap();
        assert_eq!(runs_audit.row_count, Some(1));

        // Corrupt m3.duckdb yields a diagnostic warning and clean_storage_category refuses deletion.
        fs::write(paths.lake_db_path(), b"not-a-valid-duckdb-file").unwrap();
        let corrupt_audit = audit_workspace_storage(&paths, None);
        assert!(corrupt_audit.lake_audit_warning.is_some());
        assert!(clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).is_err());
        assert!(paths.lake_db_path().exists());

        let _ = fs::remove_dir_all(&root);
    }
}

//! Protected durable storage for L2 research runs, L1.5 signal triage records,
//! and calm circle briefings under `workbench/research_store/`.
//!
//! Separates durable user/AI research history and token/USD usage from the
//! rebuildable `m3.duckdb` + `lake/parquet/` analytical cache, and transparently
//! backfills any legacy rows stored inside `m3.duckdb`.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use duckdb::{Connection, OptionalExt, params};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::lake::LakeDb;
use crate::lake_l1::{L1Summary, SignalInboxRow, SignalKind, SignalStatus, read_signal_inbox_row};
use crate::lake_l2::{MonthlyBudgetUsage, ResearchRunRow, ResearchRunStatus};
use crate::proactive::{self, BriefingPeriod, CircleBriefing, SignalTriageRecord, TriageVerdict};
use crate::store::{self, WorkspacePaths};

const DURABLE_RESEARCH_SCHEMA_VERSION: u32 = 1;
static STORE_WRITE_MUTEX: Mutex<()> = Mutex::new(());

fn with_store_write_lock<T>(paths: &WorkspacePaths, op: impl FnOnce() -> Result<T>) -> Result<T> {
    let _in_proc_guard = STORE_WRITE_MUTEX
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = research_store_dir(paths);
    fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create durable research dir {}", dir.display()))?;
    let lock_path = dir.join(".store.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open durable store lock {}", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("failed to lock durable store {}", lock_path.display()))?;
    let result = op();
    let _ = lock_file.unlock();
    result
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ResearchRunsFile {
    schema_version: u32,
    runs: BTreeMap<String, ResearchRunRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SignalTriageFile {
    schema_version: u32,
    records: BTreeMap<String, SignalTriageRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CircleBriefingsFile {
    schema_version: u32,
    briefings: BTreeMap<String, CircleBriefing>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct BriefingSummaryUsageEntry {
    entry_id: String,
    briefing_id: String,
    period: BriefingPeriod,
    period_key: String,
    recorded_at_ms: u64,
    tokens_used: u64,
    #[serde(with = "crate::model::serde_decimal")]
    cost_usd: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BriefingSummaryUsageFile {
    schema_version: u32,
    entries: BTreeMap<String, BriefingSummaryUsageEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InboxTriageFile {
    schema_version: u32,
    signals: BTreeMap<String, SignalInboxRow>,
}

/// Counts of legacy rows backfilled from `m3.duckdb` into `workbench/research_store/`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationSummary {
    pub research_runs_migrated: usize,
    pub signal_triages_migrated: usize,
    pub circle_briefings_migrated: usize,
    pub inbox_triages_migrated: usize,
}

impl MigrationSummary {
    pub fn total_migrated(&self) -> usize {
        self.research_runs_migrated
            + self.signal_triages_migrated
            + self.circle_briefings_migrated
            + self.inbox_triages_migrated
    }
}

/// Directory holding durable research history and usage records inside protected `workbench/`.
pub fn research_store_dir(paths: &WorkspacePaths) -> PathBuf {
    paths.workbench_dir.join("research_store")
}

/// Durable JSON path for `research_runs`.
pub fn research_runs_path(paths: &WorkspacePaths) -> PathBuf {
    research_store_dir(paths).join("research_runs.json")
}

/// Durable JSON path for `signal_triage`.
pub fn signal_triage_path(paths: &WorkspacePaths) -> PathBuf {
    research_store_dir(paths).join("signal_triage.json")
}

/// Durable JSON path for `circle_briefings`.
pub fn circle_briefings_path(paths: &WorkspacePaths) -> PathBuf {
    research_store_dir(paths).join("circle_briefings.json")
}

/// Durable append-only JSON path for briefing summary usage ledger.
pub fn briefing_usage_path(paths: &WorkspacePaths) -> PathBuf {
    research_store_dir(paths).join("briefing_usage.json")
}

/// Durable JSON path for user-triaged `signal_inbox` decisions (`too_hard`, `watch`, `archived`, etc.).
pub fn inbox_triage_path(paths: &WorkspacePaths) -> PathBuf {
    research_store_dir(paths).join("inbox_triage.json")
}

fn normalize_usd_cost(value: Decimal) -> Decimal {
    if value <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    value.round_dp(6).normalize()
}

fn load_research_runs_map(paths: &WorkspacePaths) -> Result<BTreeMap<String, ResearchRunRow>> {
    let path = research_runs_path(paths);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let file: ResearchRunsFile = store::read_json(&path)?;
    Ok(file.runs)
}

fn save_research_runs_map(
    paths: &WorkspacePaths,
    runs: &BTreeMap<String, ResearchRunRow>,
) -> Result<()> {
    let file = ResearchRunsFile {
        schema_version: DURABLE_RESEARCH_SCHEMA_VERSION,
        runs: runs.clone(),
    };
    store::write_json_atomic(&research_runs_path(paths), &file)
}

fn load_signal_triages_map(paths: &WorkspacePaths) -> Result<BTreeMap<String, SignalTriageRecord>> {
    let path = signal_triage_path(paths);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let file: SignalTriageFile = store::read_json(&path)?;
    Ok(file.records)
}

fn save_signal_triages_map(
    paths: &WorkspacePaths,
    records: &BTreeMap<String, SignalTriageRecord>,
) -> Result<()> {
    let file = SignalTriageFile {
        schema_version: DURABLE_RESEARCH_SCHEMA_VERSION,
        records: records.clone(),
    };
    store::write_json_atomic(&signal_triage_path(paths), &file)
}

fn load_circle_briefings_map(paths: &WorkspacePaths) -> Result<BTreeMap<String, CircleBriefing>> {
    let path = circle_briefings_path(paths);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let file: CircleBriefingsFile = store::read_json(&path)?;
    Ok(file.briefings)
}

fn save_circle_briefings_map(
    paths: &WorkspacePaths,
    briefings: &BTreeMap<String, CircleBriefing>,
) -> Result<()> {
    let file = CircleBriefingsFile {
        schema_version: DURABLE_RESEARCH_SCHEMA_VERSION,
        briefings: briefings.clone(),
    };
    store::write_json_atomic(&circle_briefings_path(paths), &file)
}

fn load_briefing_usage_map(
    paths: &WorkspacePaths,
) -> Result<BTreeMap<String, BriefingSummaryUsageEntry>> {
    let path = briefing_usage_path(paths);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let file: BriefingSummaryUsageFile = store::read_json(&path)?;
    Ok(file.entries)
}

fn save_briefing_usage_map(
    paths: &WorkspacePaths,
    entries: &BTreeMap<String, BriefingSummaryUsageEntry>,
) -> Result<()> {
    let file = BriefingSummaryUsageFile {
        schema_version: DURABLE_RESEARCH_SCHEMA_VERSION,
        entries: entries.clone(),
    };
    store::write_json_atomic(&briefing_usage_path(paths), &file)
}

fn load_inbox_triage_map(paths: &WorkspacePaths) -> Result<BTreeMap<String, SignalInboxRow>> {
    let path = inbox_triage_path(paths);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let file: InboxTriageFile = store::read_json(&path)?;
    Ok(file.signals)
}

fn save_inbox_triage_map(
    paths: &WorkspacePaths,
    signals: &BTreeMap<String, SignalInboxRow>,
) -> Result<()> {
    let file = InboxTriageFile {
        schema_version: DURABLE_RESEARCH_SCHEMA_VERSION,
        signals: signals.clone(),
    };
    store::write_json_atomic(&inbox_triage_path(paths), &file)
}

fn table_exists_in_conn(conn: &Connection, table_name: &str) -> Result<bool> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = ?",
        [table_name],
        |r| r.get(0),
    )?;
    Ok(exists > 0)
}

fn read_triaged_inbox_rows_from_conn(conn: &Connection) -> Result<Vec<SignalInboxRow>> {
    let mut stmt = conn.prepare(
        "SELECT signal_id, kind, score, primary_ticker, tickers_json,
                title, summary, evidence_json, status, event_id,
                created_at_ms, updated_at_ms
         FROM signal_inbox
         WHERE LOWER(status) != 'unread'
         ORDER BY updated_at_ms DESC, signal_id ASC",
    )?;
    let rows = stmt.query_map([], read_signal_inbox_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .context("failed to read user-triaged signal_inbox rows from DuckDB")
}

/// Updates a `signal_inbox` row status in DuckDB and mirrors non-`unread` decisions
/// (`too_hard`, `watch`, `researching`, `archived`) into protected `workbench/research_store/inbox_triage.json`.
pub fn triage_inbox_signal(
    paths: &WorkspacePaths,
    conn: &Connection,
    signal_id: &str,
    status: SignalStatus,
    updated_at_ms: u64,
) -> Result<bool> {
    if !table_exists_in_conn(conn, "signal_inbox")? {
        return Ok(false);
    }
    let changed = conn.execute(
        "UPDATE signal_inbox SET status = ?, updated_at_ms = ? WHERE signal_id = ?",
        params![status.as_str(), updated_at_ms, signal_id],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    let row_opt: Option<SignalInboxRow> = conn
        .query_row(
            "SELECT signal_id, kind, score, primary_ticker, tickers_json,
                    title, summary, evidence_json, status, event_id,
                    created_at_ms, updated_at_ms
             FROM signal_inbox
             WHERE signal_id = ?
             LIMIT 1",
            [signal_id],
            read_signal_inbox_row,
        )
        .optional()
        .context("failed to read triaged signal_inbox row for durable sync")?;
    if let Some(row) = row_opt {
        with_store_write_lock(paths, || {
            let mut map = load_inbox_triage_map(paths)?;
            if row.status == SignalStatus::Unread {
                if map.remove(signal_id).is_some() {
                    save_inbox_triage_map(paths, &map)?;
                }
            } else {
                map.insert(row.signal_id.clone(), row);
                save_inbox_triage_map(paths, &map)?;
            }
            Ok(())
        })?;
    }
    Ok(true)
}

/// Restores durable user-triaged `signal_inbox` rows (`too_hard`, `watch`, `archived`, etc.)
/// into a freshly reopened/rebuilt DuckDB `signal_inbox` table.
pub fn restore_triaged_inbox_signals(paths: &WorkspacePaths, conn: &Connection) -> Result<usize> {
    if !table_exists_in_conn(conn, "signal_inbox")? {
        return Ok(0);
    }
    let map = load_inbox_triage_map(paths)?;
    if map.is_empty() {
        return Ok(0);
    }
    let mut restored = 0usize;
    let mut stmt = conn.prepare(
        "INSERT OR REPLACE INTO signal_inbox (
            signal_id, kind, score, primary_ticker, tickers_json,
            title, summary, evidence_json, status, event_id,
            created_at_ms, updated_at_ms
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?;
    for row in map.values() {
        let existing_status: Option<String> = conn
            .query_row(
                "SELECT status FROM signal_inbox WHERE signal_id = ? LIMIT 1",
                [&row.signal_id],
                |r| r.get(0),
            )
            .optional()?;
        if existing_status
            .as_deref()
            .is_some_and(|s| !s.eq_ignore_ascii_case("unread"))
        {
            continue;
        }
        let tickers_json = serde_json::to_string(&row.tickers)?;
        let evidence_json = serde_json::to_string(&row.evidence)?;
        stmt.execute(params![
            row.signal_id,
            row.kind.as_str(),
            row.score,
            row.primary_ticker,
            tickers_json,
            row.title,
            row.summary,
            evidence_json,
            row.status.as_str(),
            row.event_id,
            row.created_at_ms,
            row.updated_at_ms,
        ])?;
        restored += 1;
    }
    Ok(restored)
}

/// Called on `LakeDb::open`: migrates any legacy DuckDB rows into `workbench/research_store/`
/// and restores durable user-triaged `signal_inbox` rows into the reopened DuckDB table.
pub fn sync_on_lake_open(paths: &WorkspacePaths, conn: &Connection) -> Result<()> {
    migrate_from_conn(paths, conn)?;
    restore_triaged_inbox_signals(paths, conn)?;
    Ok(())
}

fn usage_entry_from_briefing(b: &CircleBriefing) -> Option<BriefingSummaryUsageEntry> {
    let has_summary = b
        .executive_summary
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let cost = normalize_usd_cost(b.summary_cost_usd);
    if !has_summary && b.summary_tokens_used == 0 && cost <= Decimal::ZERO {
        return None;
    }
    Some(BriefingSummaryUsageEntry {
        entry_id: format!("{}@{}", b.briefing_id, b.generated_at_ms),
        briefing_id: b.briefing_id.clone(),
        period: b.period,
        period_key: b.period_key.clone(),
        recorded_at_ms: b.generated_at_ms,
        tokens_used: b.summary_tokens_used,
        cost_usd: cost,
    })
}

fn table_row_count(conn: &Connection, table_name: &str) -> Result<u64> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = ?",
        [table_name],
        |r| r.get(0),
    )?;
    if exists <= 0 {
        return Ok(0);
    }
    let sql = format!("SELECT COUNT(*) FROM {table_name}");
    let count: i64 = conn.query_row(&sql, [], |r| r.get(0))?;
    Ok(u64::try_from(count.max(0)).unwrap_or(0))
}

/// Migrates any unmigrated legacy rows from `m3.duckdb` (`research_runs`, `signal_triage`,
/// `circle_briefings`) into protected `workbench/research_store/` without overwriting newer
/// durable records already present there.
pub fn migrate_from_conn(paths: &WorkspacePaths, conn: &Connection) -> Result<MigrationSummary> {
    // Fast-path check before acquiring the write lock when all legacy tables are absent or empty.
    let has_legacy = table_row_count(conn, "research_runs")? > 0
        || table_row_count(conn, "signal_triage")? > 0
        || table_row_count(conn, "circle_briefings")? > 0
        || table_row_count(conn, "signal_inbox")? > 0;
    if !has_legacy {
        return Ok(MigrationSummary::default());
    }
    with_store_write_lock(paths, || migrate_from_conn_unlocked(paths, conn))
}

fn migrate_from_conn_unlocked(
    paths: &WorkspacePaths,
    conn: &Connection,
) -> Result<MigrationSummary> {
    let mut summary = MigrationSummary::default();

    if table_row_count(conn, "research_runs")? > 0 {
        let legacy = crate::lake_l2::read_legacy_research_runs_from_conn(conn)?;
        if !legacy.is_empty() {
            let mut map = load_research_runs_map(paths)?;
            for row in legacy {
                if !map.contains_key(&row.run_id) {
                    map.insert(row.run_id.clone(), row);
                    summary.research_runs_migrated += 1;
                }
            }
            if summary.research_runs_migrated > 0 {
                save_research_runs_map(paths, &map)?;
            }
        }
    }

    if table_row_count(conn, "signal_triage")? > 0 {
        let legacy = proactive::list_signal_triages(conn, None, None, usize::MAX)?;
        if !legacy.is_empty() {
            let mut map = load_signal_triages_map(paths)?;
            for record in legacy {
                if !map.contains_key(&record.signal_id) {
                    map.insert(record.signal_id.clone(), record);
                    summary.signal_triages_migrated += 1;
                }
            }
            if summary.signal_triages_migrated > 0 {
                save_signal_triages_map(paths, &map)?;
            }
        }
    }

    if table_row_count(conn, "circle_briefings")? > 0 {
        let legacy = proactive::list_circle_briefings(conn, None, usize::MAX)?;
        if !legacy.is_empty() {
            let mut map = load_circle_briefings_map(paths)?;
            let mut usage_map = load_briefing_usage_map(paths)?;
            let mut usage_added = 0usize;
            for briefing in legacy {
                if let Some(entry) = usage_entry_from_briefing(&briefing)
                    && !usage_map.contains_key(&entry.entry_id)
                {
                    usage_map.insert(entry.entry_id.clone(), entry);
                    usage_added += 1;
                }
                if !map.contains_key(&briefing.briefing_id) {
                    map.insert(briefing.briefing_id.clone(), briefing);
                    summary.circle_briefings_migrated += 1;
                }
            }
            if summary.circle_briefings_migrated > 0 {
                save_circle_briefings_map(paths, &map)?;
            }
            if usage_added > 0 {
                save_briefing_usage_map(paths, &usage_map)?;
            }
        }
    }

    if table_row_count(conn, "signal_inbox")? > 0 {
        let legacy = read_triaged_inbox_rows_from_conn(conn)?;
        if !legacy.is_empty() {
            let mut map = load_inbox_triage_map(paths)?;
            for row in legacy {
                if !map.contains_key(&row.signal_id) {
                    map.insert(row.signal_id.clone(), row);
                    summary.inbox_triages_migrated += 1;
                }
            }
            if summary.inbox_triages_migrated > 0 {
                save_inbox_triage_map(paths, &map)?;
            }
        }
    }

    Ok(summary)
}

/// Exports any unmigrated durable rows from `m3.duckdb` into `workbench/research_store/`
/// before deleting the DuckDB cache. Fails and refuses deletion if `m3.duckdb` exists
/// but cannot be opened or migrated cleanly (e.g. corrupt DB).
pub fn export_before_duckdb_cleanup(paths: &WorkspacePaths) -> Result<MigrationSummary> {
    let db_path = paths.lake_db_path();
    match fs::symlink_metadata(&db_path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(MigrationSummary::default());
        }
        Err(err) => {
            return Err(err).with_context(|| {
                format!(
                    "refusing to clean DuckDB lakehouse: failed to inspect {}",
                    db_path.display()
                )
            });
        }
        Ok(_) => {}
    }

    let db = LakeDb::open_read_only_if_exists(paths)
        .context("refusing to clean DuckDB lakehouse: failed to open m3.duckdb to export durable research records")?;
    let Some(db) = db else {
        return Ok(MigrationSummary::default());
    };
    let summary = migrate_from_conn(paths, &db.conn).context(
        "refusing to clean DuckDB lakehouse: failed to migrate durable research records from m3.duckdb",
    )?;
    drop(db);
    Ok(summary)
}

fn merged_research_runs(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
) -> Result<BTreeMap<String, ResearchRunRow>> {
    let mut map = load_research_runs_map(paths)?;
    if let Some(conn) = legacy_conn
        && table_row_count(conn, "research_runs")? > 0
    {
        for row in crate::lake_l2::read_legacy_research_runs_from_conn(conn)? {
            map.entry(row.run_id.clone()).or_insert(row);
        }
    }
    Ok(map)
}

fn merged_signal_triages(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
) -> Result<BTreeMap<String, SignalTriageRecord>> {
    let mut map = load_signal_triages_map(paths)?;
    if let Some(conn) = legacy_conn
        && table_row_count(conn, "signal_triage")? > 0
    {
        for rec in proactive::list_signal_triages(conn, None, None, usize::MAX)? {
            map.entry(rec.signal_id.clone()).or_insert(rec);
        }
    }
    Ok(map)
}

fn merged_circle_briefings(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
) -> Result<BTreeMap<String, CircleBriefing>> {
    let mut map = load_circle_briefings_map(paths)?;
    if let Some(conn) = legacy_conn
        && table_row_count(conn, "circle_briefings")? > 0
    {
        for b in proactive::list_circle_briefings(conn, None, usize::MAX)? {
            map.entry(b.briefing_id.clone()).or_insert(b);
        }
    }
    Ok(map)
}

fn merged_briefing_usage(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
) -> Result<BTreeMap<String, BriefingSummaryUsageEntry>> {
    let mut usage = load_briefing_usage_map(paths)?;
    for b in merged_circle_briefings(paths, legacy_conn)?.values() {
        if let Some(entry) = usage_entry_from_briefing(b) {
            usage.entry(entry.entry_id.clone()).or_insert(entry);
        }
    }
    Ok(usage)
}

/// Inserts or replaces a durable [`ResearchRunRow`] in `workbench/research_store/research_runs.json`.
pub fn insert_research_run(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    row: &ResearchRunRow,
) -> Result<()> {
    with_store_write_lock(paths, || {
        if let Some(conn) = legacy_conn {
            migrate_from_conn_unlocked(paths, conn)?;
        }
        let mut map = load_research_runs_map(paths)?;
        let mut normalized = row.clone();
        normalized.ticker = normalized.ticker.trim().to_ascii_uppercase();
        normalized.cost_usd = normalized.cost_usd.normalize();
        map.insert(normalized.run_id.clone(), normalized);
        save_research_runs_map(paths, &map)
    })
}

/// Updates an existing durable [`ResearchRunRow`] with final execution metrics and outcome.
#[allow(clippy::too_many_arguments)]
pub fn finish_research_run(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    run_id: &str,
    status: ResearchRunStatus,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: Decimal,
    finished_at_ms: u64,
    error: Option<&str>,
    memo_path: Option<&str>,
    perspectives_json: &str,
    citations_json: &str,
) -> Result<bool> {
    with_store_write_lock(paths, || {
        if let Some(conn) = legacy_conn {
            migrate_from_conn_unlocked(paths, conn)?;
        }
        let mut map = load_research_runs_map(paths)?;
        let Some(existing) = map.get_mut(run_id) else {
            return Ok(false);
        };
        existing.status = status;
        existing.input_tokens = input_tokens;
        existing.output_tokens = output_tokens;
        existing.cost_usd = cost_usd.normalize();
        existing.finished_at_ms = Some(finished_at_ms);
        existing.error = error.map(ToOwned::to_owned);
        existing.memo_path = memo_path.map(ToOwned::to_owned);
        existing.perspectives_json = perspectives_json.to_owned();
        existing.citations_json = citations_json.to_owned();
        save_research_runs_map(paths, &map)?;
        Ok(true)
    })
}

/// Marks stale `running` rows in the durable store as `failed`.
pub fn reclaim_stale_running_runs(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    now_ms: u64,
    stale_after_ms: u64,
) -> Result<usize> {
    with_store_write_lock(paths, || {
        if let Some(conn) = legacy_conn {
            migrate_from_conn_unlocked(paths, conn)?;
        }
        if now_ms < stale_after_ms {
            return Ok(0);
        }
        let mut map = load_research_runs_map(paths)?;
        let note = "Interrupted before completion (stale running run reclaimed).";
        let cutoff_ms = now_ms.saturating_sub(stale_after_ms);
        let mut updated = 0usize;

        for row in map.values_mut() {
            if row.status != ResearchRunStatus::Running {
                continue;
            }
            if stale_after_ms == 0 || row.started_at_ms <= cutoff_ms {
                row.status = ResearchRunStatus::Failed;
                row.finished_at_ms = Some(now_ms);
                if row.error.as_deref().map(str::trim).unwrap_or("").is_empty() {
                    row.error = Some(note.to_owned());
                }
                updated += 1;
            }
        }

        if updated > 0 {
            save_research_runs_map(paths, &map)?;
        }
        Ok(updated)
    })
}

/// Lists durable [`ResearchRunRow`] records newest-first, optionally filtered by ticker.
pub fn list_research_runs(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    ticker: Option<&str>,
    limit: usize,
) -> Result<Vec<ResearchRunRow>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let filter_upper = ticker
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);
    let map = merged_research_runs(paths, legacy_conn)?;
    let mut rows: Vec<ResearchRunRow> = map
        .into_values()
        .filter(|row| {
            filter_upper
                .as_deref()
                .is_none_or(|sym| row.ticker.trim().eq_ignore_ascii_case(sym))
        })
        .collect();
    rows.sort_by(|a, b| {
        b.started_at_ms
            .cmp(&a.started_at_ms)
            .then_with(|| b.run_id.cmp(&a.run_id))
    });
    rows.truncate(limit);
    Ok(rows)
}

/// Aggregates monthly UTC token/cost consumption and rolling 7-day auto-triggered run count.
pub fn monthly_budget_usage(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    as_of_ms: u64,
) -> Result<MonthlyBudgetUsage> {
    let (month_utc, month_start_ms, next_month_start_ms) = utc_month_bounds_ms(as_of_ms);
    let mut usage = MonthlyBudgetUsage {
        month_utc,
        total_runs: 0,
        completed_runs: 0,
        blocked_runs: 0,
        failed_runs: 0,
        total_input_tokens: 0,
        total_output_tokens: 0,
        total_cost_usd: Decimal::ZERO,
        weekly_auto_runs: 0,
    };

    let map = merged_research_runs(paths, legacy_conn)?;
    let week_start_ms = as_of_ms.saturating_sub(7 * 86_400_000);

    for row in map.values() {
        if row.started_at_ms >= month_start_ms && row.started_at_ms < next_month_start_ms {
            usage.total_runs += 1;
            match row.status {
                ResearchRunStatus::Completed => usage.completed_runs += 1,
                ResearchRunStatus::BlockedBudget => usage.blocked_runs += 1,
                ResearchRunStatus::Failed => usage.failed_runs += 1,
                ResearchRunStatus::Running => {}
            }
            usage.total_input_tokens = usage.total_input_tokens.saturating_add(row.input_tokens);
            usage.total_output_tokens = usage.total_output_tokens.saturating_add(row.output_tokens);
            usage.total_cost_usd += row.cost_usd.max(Decimal::ZERO);
        }

        if row.started_at_ms >= week_start_ms
            && row.started_at_ms <= as_of_ms
            && row.trigger.eq_ignore_ascii_case("auto")
            && row.status != ResearchRunStatus::BlockedBudget
        {
            usage.weekly_auto_runs += 1;
        }
    }
    usage.total_cost_usd = usage.total_cost_usd.normalize();
    Ok(usage)
}

/// Inserts or replaces a durable [`SignalTriageRecord`].
pub fn upsert_signal_triage(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    record: &SignalTriageRecord,
) -> Result<()> {
    with_store_write_lock(paths, || {
        if let Some(conn) = legacy_conn {
            migrate_from_conn_unlocked(paths, conn)?;
        }
        let mut map = load_signal_triages_map(paths)?;
        let mut normalized = record.clone();
        normalized.ticker = normalized.ticker.trim().to_ascii_uppercase();
        normalized.cost_usd = normalize_usd_cost(normalized.cost_usd);
        map.insert(normalized.signal_id.clone(), normalized);
        save_signal_triages_map(paths, &map)
    })
}

/// Lists durable [`SignalTriageRecord`] entries newest-first, optionally filtered by ticker or verdict.
pub fn list_signal_triages(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    ticker_opt: Option<&str>,
    verdict_opt: Option<TriageVerdict>,
    limit: usize,
) -> Result<Vec<SignalTriageRecord>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let filter_upper = ticker_opt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);
    let map = merged_signal_triages(paths, legacy_conn)?;
    let mut rows: Vec<SignalTriageRecord> = map
        .into_values()
        .filter(|rec| {
            filter_upper
                .as_deref()
                .is_none_or(|sym| rec.ticker.trim().eq_ignore_ascii_case(sym))
                && verdict_opt.is_none_or(|v| rec.verdict == v)
        })
        .collect();
    rows.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| a.signal_id.cmp(&b.signal_id))
    });
    rows.truncate(limit);
    Ok(rows)
}

/// Fetches a single durable [`SignalTriageRecord`] by `signal_id`.
pub fn get_signal_triage(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    signal_id: &str,
) -> Result<Option<SignalTriageRecord>> {
    let map = merged_signal_triages(paths, legacy_conn)?;
    Ok(map.get(signal_id).cloned())
}

/// Counts non-dry-run L1.5 triage evaluations recorded at or after `since_ms`.
pub fn count_triages_since(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    since_ms: u64,
) -> Result<usize> {
    let map = merged_signal_triages(paths, legacy_conn)?;
    Ok(map
        .values()
        .filter(|rec| {
            rec.created_at_ms >= since_ms
                && !matches!(
                    rec.model_used.trim().to_ascii_lowercase().as_str(),
                    "dry_run" | "deterministic"
                )
        })
        .count())
}

/// Inserts or replaces a durable [`CircleBriefing`], appending any LLM summary call
/// to the immutable `briefing_usage.json` ledger so later refreshes without a summary
/// never erase daily summary counts or monthly token/USD usage.
pub fn upsert_circle_briefing(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    briefing: &CircleBriefing,
) -> Result<()> {
    with_store_write_lock(paths, || {
        if let Some(conn) = legacy_conn {
            migrate_from_conn_unlocked(paths, conn)?;
        }
        let mut map = load_circle_briefings_map(paths)?;
        let mut normalized = briefing.clone();
        normalized.summary_cost_usd = normalize_usd_cost(normalized.summary_cost_usd);
        if let Some(entry) = usage_entry_from_briefing(&normalized) {
            let mut usage = load_briefing_usage_map(paths)?;
            if usage.get(&entry.entry_id) != Some(&entry) || !briefing_usage_path(paths).exists() {
                usage.insert(entry.entry_id.clone(), entry);
                save_briefing_usage_map(paths, &usage)?;
            }
        }
        map.insert(normalized.briefing_id.clone(), normalized);
        save_circle_briefings_map(paths, &map)
    })
}

/// Lists durable [`CircleBriefing`] records newest-first, optionally filtered by period.
pub fn list_circle_briefings(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    period_opt: Option<BriefingPeriod>,
    limit: usize,
) -> Result<Vec<CircleBriefing>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let map = merged_circle_briefings(paths, legacy_conn)?;
    let mut rows: Vec<CircleBriefing> = map
        .into_values()
        .filter(|b| period_opt.is_none_or(|p| b.period == p))
        .collect();
    rows.sort_by(|a, b| {
        b.generated_at_ms
            .cmp(&a.generated_at_ms)
            .then_with(|| b.briefing_id.cmp(&a.briefing_id))
    });
    rows.truncate(limit);
    Ok(rows)
}

/// Returns the most recent durable [`CircleBriefing`], optionally filtered by period.
pub fn latest_circle_briefing(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    period_opt: Option<BriefingPeriod>,
) -> Result<Option<CircleBriefing>> {
    let mut items = list_circle_briefings(paths, legacy_conn, period_opt, 1)?;
    Ok(items.pop())
}

/// Counts LLM-generated briefing executive summaries recorded at or after `since_ms`
/// from the append-only briefing usage ledger.
pub fn count_briefing_summaries_since(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    since_ms: u64,
) -> Result<usize> {
    let usage = merged_briefing_usage(paths, legacy_conn)?;
    Ok(usage
        .values()
        .filter(|entry| entry.recorded_at_ms >= since_ms)
        .count())
}

/// Sums proactive tokens and USD cost across `signal_triage` and the append-only
/// briefing usage ledger since `month_start_ms`.
pub fn monthly_proactive_usage(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    month_start_ms: u64,
) -> Result<(u64, Decimal)> {
    let mut total_tokens = 0u64;
    let mut total_cost = Decimal::ZERO;

    for rec in merged_signal_triages(paths, legacy_conn)?.values() {
        if rec.created_at_ms >= month_start_ms {
            total_tokens = total_tokens.saturating_add(rec.tokens_used);
            if rec.cost_usd > Decimal::ZERO {
                total_cost += rec.cost_usd;
            }
        }
    }

    for entry in merged_briefing_usage(paths, legacy_conn)?.values() {
        if entry.recorded_at_ms >= month_start_ms {
            total_tokens = total_tokens.saturating_add(entry.tokens_used);
            if entry.cost_usd > Decimal::ZERO {
                total_cost += entry.cost_usd;
            }
        }
    }

    Ok((total_tokens, normalize_usd_cost(total_cost)))
}

/// Loads recent durable briefings (up to 24) and signal triages (up to 200) without DuckDB.
pub fn load_proactive_snapshot(
    paths: &WorkspacePaths,
) -> (Vec<CircleBriefing>, Vec<SignalTriageRecord>) {
    let briefings = list_circle_briefings(paths, None, None, 24).unwrap_or_default();
    let triages = list_signal_triages(paths, None, None, None, 200).unwrap_or_default();
    (briefings, triages)
}

/// Retained durable startup state loaded when `m3.duckdb` is absent after cache cleanup.
pub struct StartupDurableSnapshot {
    pub budget_report: Option<crate::lake_l2::BudgetStatusReport>,
    pub briefings: Vec<CircleBriefing>,
    pub signal_triages: Vec<SignalTriageRecord>,
    pub inbox_summary: Option<L1Summary>,
    pub inbox_signals: Vec<SignalInboxRow>,
}

/// Loads all retained durable startup state when `m3.duckdb` is absent after cleanup.
pub fn load_startup_durable_snapshot(paths: &WorkspacePaths) -> StartupDurableSnapshot {
    let budget_report = crate::lake_l2::load_budget_status_report(paths).ok();
    let (briefings, signal_triages) = load_proactive_snapshot(paths);
    let (sum, inbox_signals) = list_triaged_inbox_filtered(paths, None, None, 500);
    let inbox_summary = (!inbox_signals.is_empty()).then_some(sum);
    StartupDurableSnapshot {
        budget_report,
        briefings,
        signal_triages,
        inbox_summary,
        inbox_signals,
    }
}

/// Loads durable research runs for a ticker and budget status when `m3.duckdb` is absent.
pub fn load_research_desk_fallback(
    paths: &WorkspacePaths,
    ticker: &str,
    limit: usize,
) -> (
    Vec<ResearchRunRow>,
    Option<crate::lake_l2::BudgetStatusReport>,
) {
    let runs = list_research_runs(paths, None, Some(ticker), limit).unwrap_or_default();
    let budget = crate::lake_l2::load_budget_status_report(paths).ok();
    (runs, budget)
}

/// Counts active and stale `running` research runs (merging legacy DuckDB rows if `db` is open).
pub fn count_running_and_stale_runs(
    paths: &WorkspacePaths,
    db: Option<&LakeDb>,
    limit: usize,
    now_ms: u64,
    stale_after_ms: u64,
) -> (usize, usize) {
    let runs = match db {
        Some(db) => db.list_research_runs(None, limit).unwrap_or_default(),
        None => list_research_runs(paths, None, None, limit).unwrap_or_default(),
    };
    let running = runs
        .iter()
        .filter(|r| r.status == ResearchRunStatus::Running)
        .count();
    let stale = runs
        .iter()
        .filter(|r| {
            r.status == ResearchRunStatus::Running
                && now_ms.saturating_sub(r.started_at_ms) >= stale_after_ms
        })
        .count();
    (running, stale)
}

/// Lists durable user-triaged `signal_inbox` rows newest-first (up to `limit`).
pub fn list_triaged_inbox_signals(paths: &WorkspacePaths, limit: usize) -> Vec<SignalInboxRow> {
    list_triaged_inbox_filtered(paths, None, None, limit).1
}

/// Lists durable user-triaged `signal_inbox` rows with optional status/kind filters and summary,
/// used when `m3.duckdb` is absent after cache cleanup.
pub fn list_triaged_inbox_filtered(
    paths: &WorkspacePaths,
    status: Option<SignalStatus>,
    kind: Option<SignalKind>,
    limit: usize,
) -> (L1Summary, Vec<SignalInboxRow>) {
    let map = load_inbox_triage_map(paths).unwrap_or_default();
    let summary = L1Summary {
        total_signals: map.len(),
        ..L1Summary::default()
    };
    if limit == 0 {
        return (summary, Vec::new());
    }
    let mut rows: Vec<SignalInboxRow> = map
        .into_values()
        .filter(|s| status.is_none_or(|st| s.status == st) && kind.is_none_or(|k| s.kind == k))
        .collect();
    rows.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
            .then_with(|| a.signal_id.cmp(&b.signal_id))
    });
    rows.truncate(limit);
    (summary, rows)
}

/// Builds Alan's read-only `/mnt/m3/briefings/latest.json` and `/mnt/m3/events/recent.json`
/// payloads, falling back to protected `workbench/research_store/` when `m3.duckdb` is absent.
pub fn load_alan_mount_briefing_and_events(
    paths: &WorkspacePaths,
    cap: usize,
) -> (serde_json::Value, serde_json::Value) {
    use serde_json::{Value, json};

    let format_briefing = |res: Result<Option<CircleBriefing>>| match res {
        Ok(Some(b)) => json!({ "available": true, "briefing": b }),
        Ok(None) => json!({
            "available": false,
            "briefing": Value::Null,
            "note": "No persisted circle briefing found yet.",
        }),
        Err(err) => json!({
            "available": false,
            "briefing": Value::Null,
            "note": format!("Failed to read latest briefing: {err}"),
        }),
    };

    match LakeDb::open_read_only_if_exists(paths) {
        Ok(Some(db)) => {
            let briefing_json = format_briefing(db.latest_circle_briefing(None));
            let signals = db.list_inbox_signals(None, None, cap).unwrap_or_default();
            let triages = db.list_signal_triages(None, None, cap).unwrap_or_default();
            let events_json = json!({
                "available": true,
                "cap": cap,
                "count": signals.len(),
                "signals": signals,
                "triage_count": triages.len(),
                "triages": triages,
            });
            (briefing_json, events_json)
        }
        Ok(None) => {
            let briefing_json = format_briefing(latest_circle_briefing(paths, None, None));
            let signals = list_triaged_inbox_signals(paths, cap);
            let triages = list_signal_triages(paths, None, None, None, cap).unwrap_or_default();
            let events_json = json!({
                "available": !signals.is_empty() || !triages.is_empty(),
                "cap": cap,
                "count": signals.len(),
                "signals": signals,
                "triage_count": triages.len(),
                "triages": triages,
            });
            (briefing_json, events_json)
        }
        Err(err) => (
            json!({
                "available": false,
                "briefing": Value::Null,
                "note": format!("Lake database unavailable: {err}"),
            }),
            json!({
                "available": false,
                "cap": cap,
                "count": 0,
                "signals": [],
                "triage_count": 0,
                "triages": [],
                "note": format!("Lake database unavailable: {err}"),
            }),
        ),
    }
}

/// Loads briefing context and recent signal/triage counts for Alan's briefing preamble,
/// falling back to protected `workbench/research_store/` when `m3.duckdb` is absent.
pub fn load_alan_briefing_context(
    paths: &WorkspacePaths,
    target_id: &str,
    cap: usize,
) -> (Option<CircleBriefing>, usize, usize) {
    if let Ok(Some(db)) = LakeDb::open_read_only_if_exists(paths) {
        let briefing_opt = if target_id.eq_ignore_ascii_case("latest") {
            db.latest_circle_briefing(None).ok().flatten()
        } else {
            db.list_circle_briefings(None, 25).ok().and_then(|list| {
                list.into_iter()
                    .find(|b| b.briefing_id == target_id || b.period_key == target_id)
            })
        };
        let signals_count = db
            .list_inbox_signals(None, None, cap)
            .map(|v| v.len())
            .unwrap_or(0);
        let triages_count = db
            .list_signal_triages(None, None, cap)
            .map(|v| v.len())
            .unwrap_or(0);
        return (briefing_opt, signals_count, triages_count);
    }

    let briefing_opt = if target_id.eq_ignore_ascii_case("latest") {
        latest_circle_briefing(paths, None, None).ok().flatten()
    } else {
        list_circle_briefings(paths, None, None, 25)
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|b| b.briefing_id == target_id || b.period_key == target_id)
            })
    };
    let signals_count = list_triaged_inbox_signals(paths, cap).len();
    let triages_count = list_signal_triages(paths, None, None, None, cap)
        .map(|v| v.len())
        .unwrap_or(0);
    (briefing_opt, signals_count, triages_count)
}

/// Loads durable research runs and budget status when `m3.duckdb` does not exist,
/// opportunistically reclaiming stale `running` entries.
pub fn load_research_status_standalone(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    limit: usize,
    stale_after_ms: u64,
) -> Result<(
    Vec<ResearchRunRow>,
    crate::lake_l2::BudgetStatusReport,
    usize,
)> {
    let reclaimed =
        reclaim_stale_running_runs(paths, None, store::now_ms(), stale_after_ms).unwrap_or(0);
    let runs = list_research_runs(paths, None, ticker, limit)?;
    let budget = crate::lake_l2::fallback_budget_status_report(paths)?;
    Ok((runs, budget, reclaimed))
}

/// Lists durable triages and counts today's non-dry-run evaluations without DuckDB.
pub fn list_triages_and_today_count_standalone(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    verdict: Option<TriageVerdict>,
    limit: usize,
    now_ms: u64,
) -> Result<(Vec<SignalTriageRecord>, usize)> {
    let triages = list_signal_triages(paths, None, ticker, verdict, limit)?;
    let today = count_triages_since(paths, None, proactive::utc_day_start_ms(now_ms))?;
    Ok((triages, today))
}

/// Workspace-level research status loader that works with or without `m3.duckdb`.
pub fn load_research_status_for_workspace(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    limit: usize,
    stale_after_ms: u64,
) -> Result<(
    Vec<ResearchRunRow>,
    crate::lake_l2::BudgetStatusReport,
    usize,
)> {
    if paths.lake_db_path().exists() {
        match LakeDb::open(paths) {
            Ok(db) => {
                let reclaimed = db
                    .reclaim_stale_running_runs(store::now_ms(), stale_after_ms)
                    .unwrap_or(0);
                let runs = db.list_research_runs(ticker, limit)?;
                let budget = db.budget_status_report(paths)?;
                return Ok((runs, budget, reclaimed));
            }
            Err(_) => {
                if let Some(db) = LakeDb::open_read_only_if_exists(paths)? {
                    let runs = db.list_research_runs(ticker, limit)?;
                    let budget = db.budget_status_report(paths)?;
                    return Ok((runs, budget, 0));
                }
            }
        }
    }
    load_research_status_standalone(paths, ticker, limit, stale_after_ms)
}

/// Workspace-level latest briefing lookup (merges legacy DuckDB rows if present).
pub fn latest_circle_briefing_for_workspace(
    paths: &WorkspacePaths,
    period: Option<BriefingPeriod>,
) -> Result<Option<CircleBriefing>> {
    match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => db.latest_circle_briefing(period),
        None => latest_circle_briefing(paths, None, period),
    }
}

/// Workspace-level briefing list (merges legacy DuckDB rows if present).
pub fn list_circle_briefings_for_workspace(
    paths: &WorkspacePaths,
    period: Option<BriefingPeriod>,
    limit: usize,
) -> Result<Vec<CircleBriefing>> {
    match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => db.list_circle_briefings(period, limit),
        None => list_circle_briefings(paths, None, period, limit),
    }
}

/// Workspace-level triage list and daily count (merges legacy DuckDB rows if present).
pub fn list_triages_for_workspace(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    verdict: Option<TriageVerdict>,
    limit: usize,
    now_ms: u64,
) -> Result<(Vec<SignalTriageRecord>, usize)> {
    match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => Ok((
            db.list_signal_triages(ticker, verdict, limit)?,
            db.count_triages_today(now_ms)?,
        )),
        None => list_triages_and_today_count_standalone(paths, ticker, verdict, limit, now_ms),
    }
}

impl LakeDb {
    /// Inserts or replaces an L1.5 Circle Filing Watchdog triage record.
    pub fn upsert_signal_triage(&self, record: &SignalTriageRecord) -> Result<()> {
        upsert_signal_triage(&self.paths, Some(&self.conn), record)
    }

    /// Lists persisted L1.5 triage records newest-first, optionally filtered by ticker or verdict.
    pub fn list_signal_triages(
        &self,
        ticker: Option<&str>,
        verdict: Option<TriageVerdict>,
        limit: usize,
    ) -> Result<Vec<SignalTriageRecord>> {
        list_signal_triages(&self.paths, Some(&self.conn), ticker, verdict, limit)
    }

    /// Fetches a single persisted L1.5 triage record by `signal_id`.
    pub fn get_signal_triage(&self, signal_id: &str) -> Result<Option<SignalTriageRecord>> {
        get_signal_triage(&self.paths, Some(&self.conn), signal_id)
    }

    /// Inserts or replaces a calm daily/weekly [`CircleBriefing`].
    pub fn upsert_circle_briefing(&self, briefing: &CircleBriefing) -> Result<()> {
        upsert_circle_briefing(&self.paths, Some(&self.conn), briefing)
    }

    /// Lists persisted calm briefings newest-first, optionally filtered by period.
    pub fn list_circle_briefings(
        &self,
        period: Option<BriefingPeriod>,
        limit: usize,
    ) -> Result<Vec<CircleBriefing>> {
        list_circle_briefings(&self.paths, Some(&self.conn), period, limit)
    }

    /// Returns the most recent persisted calm briefing, optionally filtered by period.
    pub fn latest_circle_briefing(
        &self,
        period: Option<BriefingPeriod>,
    ) -> Result<Option<CircleBriefing>> {
        latest_circle_briefing(&self.paths, Some(&self.conn), period)
    }

    /// Counts non-dry-run L1.5 triage evaluations recorded during the UTC day containing `now_ms`.
    pub fn count_triages_today(&self, now_ms: u64) -> Result<usize> {
        let start = proactive::utc_day_start_ms(now_ms);
        count_triages_since(&self.paths, Some(&self.conn), start)
    }

    /// Counts LLM-generated briefing summaries recorded during the UTC day containing `now_ms`.
    pub fn count_briefing_summaries_today(&self, now_ms: u64) -> Result<usize> {
        let start = proactive::utc_day_start_ms(now_ms);
        count_briefing_summaries_since(&self.paths, Some(&self.conn), start)
    }

    /// Sums proactive Alan tokens and USD cost since `month_start_ms`.
    pub fn monthly_proactive_usage(&self, month_start_ms: u64) -> Result<(u64, Decimal)> {
        monthly_proactive_usage(&self.paths, Some(&self.conn), month_start_ms)
    }

    /// Sums combined AI tokens and USD cost across L2 Deep Research and Proactive Alan for the UTC
    /// month starting at `month_start_ms`.
    pub fn monthly_total_ai_usage(&self, month_start_ms: u64) -> Result<(u64, Decimal)> {
        let research = self.monthly_budget_usage(month_start_ms)?;
        let (proactive_tokens, proactive_usd) = self.monthly_proactive_usage(month_start_ms)?;
        let total_tokens = research
            .total_input_tokens
            .saturating_add(research.total_output_tokens)
            .saturating_add(proactive_tokens);
        let total_usd = (research.total_cost_usd + proactive_usd).normalize();
        Ok((total_tokens, total_usd))
    }
}

fn utc_month_bounds_ms(as_of_ms: u64) -> (String, u64, u64) {
    let clamped = i64::try_from(as_of_ms).unwrap_or(i64::MAX);
    let Some(dt) = Utc.timestamp_millis_opt(clamped).single() else {
        return ("1970-01".to_owned(), 0, 2_678_400_000);
    };
    let year = dt.year();
    let month = dt.month();
    let month_utc = format!("{year:04}-{month:02}");

    let start_date = NaiveDate::from_ymd_opt(year, month, 1);
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next_date = NaiveDate::from_ymd_opt(next_year, next_month, 1);

    let start_ms = start_date
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|ndt| Utc.from_utc_datetime(&ndt).timestamp_millis().max(0) as u64)
        .unwrap_or(0);
    let next_ms = next_date
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|ndt| Utc.from_utc_datetime(&ndt).timestamp_millis().max(0) as u64)
        .unwrap_or_else(|| start_ms.saturating_add(31 * 86_400_000));

    (month_utc, start_ms, next_ms)
}

#[cfg(test)]
#[path = "durable_research_tests.rs"]
mod tests;

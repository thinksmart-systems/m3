//! Protected durable storage for L2 research runs, L1.5 signal triage records,
//! and calm circle briefings under `workbench/research_store/`.
//!
//! Separates durable user/AI research history and token/USD usage from the
//! rebuildable `m3.duckdb` + `lake/parquet/` analytical cache, and transparently
//! backfills any legacy rows stored inside `m3.duckdb`.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use duckdb::Connection;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::lake::LakeDb;
use crate::lake_l2::{MonthlyBudgetUsage, ResearchRunRow, ResearchRunStatus};
use crate::proactive::{self, BriefingPeriod, CircleBriefing, SignalTriageRecord, TriageVerdict};
use crate::store::{self, WorkspacePaths};

const DURABLE_RESEARCH_SCHEMA_VERSION: u32 = 1;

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

/// Counts of legacy rows backfilled from `m3.duckdb` into `workbench/research_store/`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationSummary {
    pub research_runs_migrated: usize,
    pub signal_triages_migrated: usize,
    pub circle_briefings_migrated: usize,
}

impl MigrationSummary {
    pub fn total_migrated(&self) -> usize {
        self.research_runs_migrated + self.signal_triages_migrated + self.circle_briefings_migrated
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
    if let Some(conn) = legacy_conn {
        migrate_from_conn(paths, conn)?;
    }
    let mut map = load_research_runs_map(paths)?;
    let mut normalized = row.clone();
    normalized.ticker = normalized.ticker.trim().to_ascii_uppercase();
    normalized.cost_usd = normalized.cost_usd.normalize();
    map.insert(normalized.run_id.clone(), normalized);
    save_research_runs_map(paths, &map)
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
    if let Some(conn) = legacy_conn {
        migrate_from_conn(paths, conn)?;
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
}

/// Marks stale `running` rows in the durable store as `failed`.
pub fn reclaim_stale_running_runs(
    paths: &WorkspacePaths,
    legacy_conn: Option<&Connection>,
    now_ms: u64,
    stale_after_ms: u64,
) -> Result<usize> {
    if let Some(conn) = legacy_conn {
        migrate_from_conn(paths, conn)?;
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
    if let Some(conn) = legacy_conn {
        migrate_from_conn(paths, conn)?;
    }
    let mut map = load_signal_triages_map(paths)?;
    let mut normalized = record.clone();
    normalized.ticker = normalized.ticker.trim().to_ascii_uppercase();
    normalized.cost_usd = normalize_usd_cost(normalized.cost_usd);
    map.insert(normalized.signal_id.clone(), normalized);
    save_signal_triages_map(paths, &map)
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
    if let Some(conn) = legacy_conn {
        migrate_from_conn(paths, conn)?;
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
mod tests {
    use super::*;
    use crate::UiLang;
    use crate::lake_l2::load_budget_status_report;
    use crate::proactive::{TriageQuote, WatchdogHitItem};
    use crate::storage::{StorageCategory, clean_storage_category};

    fn temp_paths(tag: &str) -> WorkspacePaths {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "m3_durable_research_{tag}_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("workbench")).unwrap();
        WorkspacePaths::from_root(root)
    }

    #[test]
    fn research_runs_triage_briefings_and_notes_survive_duckdb_cleanup_and_rebuild() {
        let paths = temp_paths("survive_cleanup");
        let now = store::now_ms();
        let month_start = proactive::utc_month_start_ms(now);

        let memo_path = paths.workbench_dir.join("memos/COST.md");
        fs::create_dir_all(memo_path.parent().unwrap()).unwrap();
        fs::write(
            &memo_path,
            "# COST\n\n## Human Notes\nMembership moat intact.\n",
        )
        .unwrap();

        let db = LakeDb::open(&paths).unwrap();
        fs::write(paths.lake_parquet_dir().join("universe.parquet"), b"pq").unwrap();

        let run = ResearchRunRow {
            run_id: "run-cost-1".to_owned(),
            ticker: "COST".to_owned(),
            trigger: "auto".to_owned(),
            focus: Some("Renewal rate".to_owned()),
            model: "claude-sonnet".to_owned(),
            input_tokens: 12_000,
            output_tokens: 3_000,
            cost_usd: Decimal::new(18, 2),
            started_at_ms: now,
            finished_at_ms: Some(now + 4_000),
            status: ResearchRunStatus::Completed,
            error: None,
            memo_path: Some("workbench/memos/COST.md".to_owned()),
            perspectives_json: "[{\"perspective\":\"moat\"}]".to_owned(),
            citations_json: "[{\"source\":\"10-K\"}]".to_owned(),
        };
        db.insert_research_run(&run).unwrap();

        let quote = TriageQuote {
            section: "Item 1A Risk Factors".to_owned(),
            filing_date: Some("2026-10-01".to_owned()),
            quote: "Renewal rates in US & Canada remained 92.9%.".to_owned(),
            source_url: "https://www.sec.gov/Archives/edgar/data/909832/cost-10k.htm".to_owned(),
        };
        let triage = SignalTriageRecord {
            signal_id: "sig-cost-1".to_owned(),
            ticker: "COST".to_owned(),
            verdict: TriageVerdict::FalsificationAlert,
            headline: "Renewal rate dip watch".to_owned(),
            rationale: "Check international renewal trend.".to_owned(),
            matched_metrics: vec!["renewal_rate".to_owned()],
            suggested_metrics: vec!["fee_income".to_owned()],
            quotes: vec![quote.clone()],
            fallback_no_metrics_warning: false,
            model_used: "gpt-5.4".to_owned(),
            tokens_used: 900,
            cost_usd: Decimal::new(5, 2),
            created_at_ms: now,
        };
        db.upsert_signal_triage(&triage).unwrap();

        let briefing = CircleBriefing {
            briefing_id: "brief-daily-2026".to_owned(),
            period: BriefingPeriod::Daily,
            period_key: "2026-11-15".to_owned(),
            generated_at_ms: now,
            lang: UiLang::En,
            is_quiet: false,
            headline: "1 Watchdog Alert".to_owned(),
            executive_summary: Some("COST renewal rate requires verification.".to_owned()),
            summary_tokens_used: 350,
            summary_cost_usd: Decimal::new(2, 2),
            strike_radar: vec![],
            filing_deltas: vec![],
            watchdog_hits: vec![WatchdogHitItem {
                signal_id: triage.signal_id.clone(),
                ticker: "COST".to_owned(),
                verdict: TriageVerdict::FalsificationAlert,
                headline: triage.headline.clone(),
                rationale: triage.rationale.clone(),
                fallback_no_metrics_warning: false,
                quotes: vec![quote],
                created_at_ms: now,
            }],
        };
        db.upsert_circle_briefing(&briefing).unwrap();
        drop(db);

        // Clean DuckDbLakehouse (removes m3.duckdb* and lake/parquet/).
        let freed = clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
        assert!(freed > 0);
        assert!(!paths.lake_db_path().exists());
        assert!(!paths.lake_parquet_dir().exists());

        // Even before reopening DuckDB, standalone durable reads & budget totals stay intact.
        let standalone_budget = load_budget_status_report(&paths).unwrap();
        assert_eq!(standalone_budget.usage.total_runs, 1);
        assert_eq!(standalone_budget.usage.total_input_tokens, 12_000);
        assert_eq!(standalone_budget.usage.total_output_tokens, 3_000);
        assert_eq!(standalone_budget.usage.total_cost_usd, Decimal::new(18, 2));
        assert_eq!(
            list_signal_triages(&paths, None, Some("COST"), None, 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            latest_circle_briefing(&paths, None, Some(BriefingPeriod::Daily))
                .unwrap()
                .map(|b| b.briefing_id),
            Some("brief-daily-2026".to_owned())
        );

        // Reopen/rebuild LakeDb and verify every record, quote, summary, note, and usage total.
        let rebuilt = LakeDb::open(&paths).unwrap();
        let runs = rebuilt.list_research_runs(Some("COST"), 10).unwrap();
        assert_eq!(runs, vec![run]);

        let saved_triage = rebuilt.get_signal_triage("sig-cost-1").unwrap().unwrap();
        assert_eq!(saved_triage, triage);

        let saved_briefing = rebuilt
            .latest_circle_briefing(Some(BriefingPeriod::Daily))
            .unwrap()
            .unwrap();
        assert_eq!(saved_briefing, briefing);

        let (total_tokens, total_usd) = rebuilt.monthly_total_ai_usage(month_start).unwrap();
        assert_eq!(total_tokens, 12_000 + 3_000 + 900 + 350);
        assert_eq!(total_usd, Decimal::new(25, 2));

        assert_eq!(
            fs::read_to_string(&memo_path).unwrap(),
            "# COST\n\n## Human Notes\nMembership moat intact.\n"
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
    }

    #[test]
    fn legacy_duckdb_rows_are_exported_before_cleanup_and_corrupt_db_refuses_delete() {
        let paths = temp_paths("legacy_migration");
        let now = store::now_ms();

        // Populate ONLY legacy DuckDB tables directly (simulating a pre-P0-02 workspace).
        let db = LakeDb::open(&paths).unwrap();
        db.ensure_l2_schema().unwrap();
        proactive::ensure_proactive_schema(&db.conn).unwrap();
        db.conn
            .execute(
                "INSERT INTO research_runs (
                    run_id, ticker, trigger, focus, model, input_tokens, output_tokens,
                    cost_usd, started_at_ms, finished_at_ms, status, error, memo_path,
                    perspectives_json, citations_json
                 ) VALUES ('legacy-run-1', 'AAPL', 'manual', 'Ecosystem', 'legacy-model', 5000, 1500,
                           '0.12', ?, ?, 'completed', NULL, 'workbench/memos/AAPL.md', '[]', '[]')",
                duckdb::params![i64::try_from(now).unwrap(), i64::try_from(now + 1000).unwrap()],
            )
            .unwrap();
        let legacy_triage = SignalTriageRecord {
            signal_id: "legacy-sig-1".to_owned(),
            ticker: "AAPL".to_owned(),
            verdict: TriageVerdict::Material,
            headline: "Services margin expanded".to_owned(),
            rationale: "Gross margin rose 140 bps.".to_owned(),
            matched_metrics: vec!["gross_margin".to_owned()],
            suggested_metrics: vec![],
            quotes: vec![TriageQuote {
                section: "MD&A".to_owned(),
                filing_date: Some("2026-10-30".to_owned()),
                quote: "Services gross margin reached 74.1%.".to_owned(),
                source_url: "https://www.sec.gov/aapl".to_owned(),
            }],
            fallback_no_metrics_warning: false,
            model_used: "legacy-model".to_owned(),
            tokens_used: 400,
            cost_usd: Decimal::new(3, 2),
            created_at_ms: now,
        };
        proactive::upsert_signal_triage(&db.conn, &legacy_triage).unwrap();
        let legacy_briefing = CircleBriefing {
            briefing_id: "legacy-brief-1".to_owned(),
            period: BriefingPeriod::Weekly,
            period_key: "2026-W46".to_owned(),
            generated_at_ms: now,
            lang: UiLang::Zh,
            is_quiet: false,
            headline: "1 项能力圈公告".to_owned(),
            executive_summary: Some("苹果服务毛利率继续改善。".to_owned()),
            summary_tokens_used: 250,
            summary_cost_usd: Decimal::new(1, 2),
            strike_radar: vec![],
            filing_deltas: vec![],
            watchdog_hits: vec![],
        };
        proactive::upsert_circle_briefing(&db.conn, &legacy_briefing).unwrap();
        drop(db);

        assert!(!research_store_dir(&paths).exists());

        // Cleaning DuckDbLakehouse migrates all 3 legacy tables BEFORE deleting m3.duckdb.
        clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
        assert!(!paths.lake_db_path().exists());
        assert!(research_runs_path(&paths).exists());
        assert!(signal_triage_path(&paths).exists());
        assert!(circle_briefings_path(&paths).exists());

        // Reopen fresh LakeDb and confirm all legacy records survived intact.
        let rebuilt = LakeDb::open(&paths).unwrap();
        let runs = rebuilt.list_research_runs(Some("AAPL"), 10).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run_id, "legacy-run-1");
        assert_eq!(runs[0].cost_usd, Decimal::new(12, 2));
        assert_eq!(
            rebuilt.get_signal_triage("legacy-sig-1").unwrap(),
            Some(legacy_triage)
        );
        assert_eq!(
            rebuilt
                .latest_circle_briefing(Some(BriefingPeriod::Weekly))
                .unwrap(),
            Some(legacy_briefing)
        );
        drop(rebuilt);

        // Corrupt m3.duckdb must refuse deletion and keep original DB + parquet files intact.
        fs::create_dir_all(paths.lake_parquet_dir()).unwrap();
        fs::write(paths.lake_parquet_dir().join("keep.parquet"), b"keep").unwrap();
        fs::write(paths.lake_db_path(), b"corrupt-duckdb-bytes").unwrap();
        let err =
            clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap_err();
        assert!(err.to_string().contains("refusing to clean DuckDB"));
        assert_eq!(
            fs::read(paths.lake_db_path()).unwrap(),
            b"corrupt-duckdb-bytes"
        );
        assert!(paths.lake_parquet_dir().join("keep.parquet").exists());

        let _ = fs::remove_dir_all(&paths.repo_root);
    }

    #[tokio::test]
    async fn same_day_daily_briefing_refresh_three_times_enforces_daily_cap_and_preserves_usage() {
        use alan_llm::{GenerationResponse, MockLlmProvider, TokenUsage};
        use alan_os_host::embed::{LlmClient, LlmSource};

        let paths = temp_paths("daily_refresh_3x");
        let now = store::now_ms();
        let month_start = proactive::utc_month_start_ms(now);

        let mut cfg = crate::budget::load_budget_config(&paths).unwrap();
        cfg.daily_briefing_summary_quota = 1;
        crate::budget::save_budget_config(&paths, &cfg).unwrap();

        let wl = crate::model::WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "SPY".to_owned(),
            default_target_return_pct: Decimal::new(15, 0),
            companies: vec![crate::model::CompanyEntry {
                ticker: "COST".to_owned(),
                name: "Costco Wholesale".to_owned(),
                bucket: crate::model::Bucket::Core,
                source: crate::model::DataSource::SecEdgar,
                cik: Some("0000909832".to_owned()),
                currency: "USD".to_owned(),
                circle: "Retail".to_owned(),
                too_hard_reason: None,
                assumptions: crate::model::ValuationAssumptions {
                    multiple_low: Decimal::from(15),
                    multiple_high: Decimal::from(20),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(8),
                    strike_price_override: None,
                },
            }],
        };
        store::write_json_atomic(&paths.watchlist_path(), &wl).unwrap();

        let lake = LakeDb::open(&paths).unwrap();
        // Seed one non-quiet triage hit so Daily briefings are active (non-quiet).
        lake.upsert_signal_triage(&SignalTriageRecord {
            signal_id: "sig-daily-cap-1".to_owned(),
            ticker: "COST".to_owned(),
            verdict: TriageVerdict::Material,
            headline: "Membership fee update".to_owned(),
            rationale: "Pricing power confirmed.".to_owned(),
            matched_metrics: vec!["renewal_rate".to_owned()],
            suggested_metrics: vec![],
            quotes: vec![],
            fallback_no_metrics_warning: false,
            model_used: "dry_run".to_owned(),
            tokens_used: 0,
            cost_usd: Decimal::ZERO,
            created_at_ms: now,
        })
        .unwrap();

        let mk_resp = |text: &str| GenerationResponse {
            content: text.to_owned(),
            thinking: None,
            thinking_signature: None,
            redacted_thinking: Vec::new(),
            tool_calls: Vec::new(),
            usage: Some(TokenUsage {
                prompt_tokens: 1_000,
                cached_prompt_tokens: None,
                cache_creation_tokens: None,
                completion_tokens: 200,
                total_tokens: 1_200,
                reasoning_tokens: None,
                cost_usd: None,
            }),
            finish_reason: Some("stop".to_owned()),
            provider_response_id: None,
            provider_response_status: None,
            warnings: Vec::new(),
        };

        // Refresh #1: consumes the 1/day quota and records tokens/USD in briefing_usage.json.
        let p1 = MockLlmProvider::new().with_response(mk_resp("First daily summary."));
        let b1 = proactive::generate_and_save_briefing_with_llm(
            &paths,
            &lake,
            BriefingPeriod::Daily,
            UiLang::En,
            true,
            Some(LlmSource::Client(LlmClient::new(p1))),
        )
        .await
        .unwrap();
        assert!(!b1.is_quiet);
        assert!(b1.executive_summary.is_some());
        assert!(b1.summary_tokens_used > 0);
        let first_tokens = b1.summary_tokens_used;
        let first_cost = b1.summary_cost_usd;
        assert_eq!(lake.count_briefing_summaries_today(now).unwrap(), 1);

        // Refresh #2 (same Daily period & briefing_id): quota-blocked, writes executive_summary=None
        // to circle_briefings.json without erasing briefing_usage.json.
        let p2 = MockLlmProvider::new().with_response(mk_resp("Must NOT be called on refresh #2."));
        let b2 = proactive::generate_and_save_briefing_with_llm(
            &paths,
            &lake,
            BriefingPeriod::Daily,
            UiLang::En,
            true,
            Some(LlmSource::Client(LlmClient::new(p2))),
        )
        .await
        .unwrap();
        assert!(!b2.is_quiet);
        assert!(b2.executive_summary.is_none());
        assert_eq!(b2.summary_tokens_used, 0);
        assert_eq!(lake.count_briefing_summaries_today(now).unwrap(), 1);

        // Refresh #3 (same Daily period & briefing_id): MUST still be blocked (max 1 LLM call/day).
        let p3 = MockLlmProvider::new().with_response(mk_resp("Must NOT be called on refresh #3."));
        let b3 = proactive::generate_and_save_briefing_with_llm(
            &paths,
            &lake,
            BriefingPeriod::Daily,
            UiLang::En,
            true,
            Some(LlmSource::Client(LlmClient::new(p3))),
        )
        .await
        .unwrap();
        assert!(!b3.is_quiet);
        assert!(b3.executive_summary.is_none());
        assert_eq!(b3.summary_tokens_used, 0);
        assert_eq!(lake.count_briefing_summaries_today(now).unwrap(), 1);

        let (pro_tokens, pro_cost) = lake.monthly_proactive_usage(month_start).unwrap();
        assert_eq!(pro_tokens, first_tokens);
        assert_eq!(pro_cost, first_cost);
        drop(lake);

        // Clean DuckDbLakehouse, rebuild, and verify daily count & monthly usage remain intact.
        clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
        assert!(!paths.lake_db_path().exists());
        assert!(briefing_usage_path(&paths).exists());

        let rebuilt = LakeDb::open(&paths).unwrap();
        assert_eq!(rebuilt.count_briefing_summaries_today(now).unwrap(), 1);
        let (rebuilt_tokens, rebuilt_cost) = rebuilt.monthly_proactive_usage(month_start).unwrap();
        assert_eq!(rebuilt_tokens, first_tokens);
        assert_eq!(rebuilt_cost, first_cost);

        let _ = fs::remove_dir_all(&paths.repo_root);
    }
}

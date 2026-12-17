//! Proactive Alan core: L1.5 Circle Filing Watchdog (`signal_triage`) and
//! Calm Daily/Weekly Briefings (`circle_briefings`).
//!
//! Enforces strict human-sovereignty and cost invariants:
//! - Q2: L1.5 Watchdog strictly evaluates Circle `Bucket::Watch` + `Bucket::Core` (`WATCH + IN`) ONLY;
//!   `OUT`, `TOO HARD`, and non-Circle Discovery signals remain at 0 LLM tokens.
//! - Q3: `Noise` verdicts never delete or archive signals (`signal_inbox.status` stays untouched);
//!   `FalsificationAlert` never auto-triggers 4-lens Deep Research. Missing `falsification_metrics`
//!   falls back to `Dossier.premortem` + deterministic warnings with `fallback_no_metrics_warning = true`.
//! - Q5: Deterministic 3-part Briefing skeleton (Strike Radar, Filing & Red-Flag Delta, Watchdog Hits).
//!   Quiet periods (`is_quiet == true`) take 0 LLM tokens and surface the quiet headline.
//! - Q9: Proactive LLM runs enforce both daily quotas and monthly USD/token hard ceilings, degrading
//!   cleanly to 0-token deterministic operation when no Alan connection is configured.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use duckdb::{Connection, OptionalExt, ToSql, params, params_from_iter};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::alan_client::{M3AlanBackend, M3WorkstreamKind, run_m3_single_turn};
use crate::alan_companion::{InferenceStatus, SourceText, TextStatus, model_object};
use crate::alan_connection;
use crate::budget;
use crate::i18n::UiLang;
use crate::lake::LakeDb;
use crate::lake_l1::{SignalEvidence, SignalInboxRow, SignalKind};
use crate::model::{Bucket, Dossier, MungerReport, serde_decimal, serde_decimal_opt};
use crate::store::{self, WorkspacePaths};

const PROACTIVE_SESSION_TIMEOUT_SECS: u64 = 60;
const STRIKE_RADAR_MAX_DISTANCE_PCT: i64 = 15;
const DAILY_LOOKBACK_MS: u64 = 24 * 3_600_000;
const WEEKLY_LOOKBACK_MS: u64 = 7 * 86_400_000;

/// DuckDB DDL for Project M3 v0.6.0 proactive watchdog and calm briefing tables.
pub const PROACTIVE_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS signal_triage (
    signal_id TEXT PRIMARY KEY,
    ticker TEXT NOT NULL,
    verdict TEXT NOT NULL,
    headline TEXT NOT NULL,
    rationale TEXT NOT NULL,
    matched_metrics_json TEXT NOT NULL,
    suggested_metrics_json TEXT NOT NULL,
    quotes_json TEXT NOT NULL,
    fallback_no_metrics_warning BOOLEAN NOT NULL,
    model_used TEXT NOT NULL,
    tokens_used UBIGINT NOT NULL,
    cost_usd DECIMAL(18, 6) NOT NULL,
    created_at_ms UBIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS circle_briefings (
    briefing_id TEXT PRIMARY KEY,
    period TEXT NOT NULL,
    period_key TEXT NOT NULL,
    generated_at_ms UBIGINT NOT NULL,
    is_quiet BOOLEAN NOT NULL,
    headline TEXT NOT NULL,
    executive_summary TEXT,
    summary_tokens_used UBIGINT NOT NULL,
    summary_cost_usd DECIMAL(18, 6) NOT NULL,
    payload_json TEXT NOT NULL
);
";

/// L1.5 Circle Filing Watchdog triage classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriageVerdict {
    Noise,
    Material,
    FalsificationAlert,
    NeedsVerification,
}

impl TriageVerdict {
    pub fn priority(self) -> u8 {
        match self {
            Self::FalsificationAlert => 2,
            Self::Material => 1,
            Self::Noise | Self::NeedsVerification => 0,
        }
    }

    /// Canonical lowercase storage key.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NeedsVerification => "needs_verification",
            Self::Noise => "noise",
            Self::Material => "material",
            Self::FalsificationAlert => "falsification_alert",
        }
    }
}

impl fmt::Display for TriageVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TriageVerdict {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "needs_verification" => Ok(Self::NeedsVerification),
            "noise" => Ok(Self::Noise),
            "material" => Ok(Self::Material),
            "falsification_alert" | "falsification" | "alert" => Ok(Self::FalsificationAlert),
            other => anyhow::bail!(
                "unknown triage verdict '{other}'; expected noise|material|falsification_alert|needs_verification"
            ),
        }
    }
}

/// Legacy quotes have no verification metadata and require review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriageQuote {
    #[serde(default)]
    pub ticker: String,
    #[serde(default)]
    pub status: TextStatus,
    pub section: String,
    #[serde(default)]
    pub filing_date: Option<String>,
    pub quote: String,
    #[serde(default)]
    pub source_url: String,
}

/// Persisted L1.5 triage evaluation stored in DuckDB `signal_triage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalTriageRecord {
    pub signal_id: String,
    pub ticker: String,
    pub verdict: TriageVerdict,
    #[serde(default)]
    pub inference: InferenceStatus,
    pub headline: String,
    pub rationale: String,
    #[serde(default)]
    pub matched_metrics: Vec<String>,
    #[serde(default)]
    pub suggested_metrics: Vec<String>,
    #[serde(default)]
    pub quotes: Vec<TriageQuote>,
    pub fallback_no_metrics_warning: bool,
    pub model_used: String,
    pub tokens_used: u64,
    #[serde(with = "serde_decimal")]
    pub cost_usd: Decimal,
    pub created_at_ms: u64,
}

/// Batch summary returned by [`run_l15_circle_triage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriageRunSummary {
    pub evaluated: usize,
    pub skipped_outside_circle: usize,
    pub skipped_already_triaged: usize,
    pub skipped_budget_or_quota: usize,
    pub skipped_no_connection: usize,
    pub dry_run: bool,
    #[serde(default)]
    pub needs_verification_count: usize,
    pub noise_count: usize,
    pub material_count: usize,
    pub falsification_alert_count: usize,
    pub tokens_used: u64,
    #[serde(with = "serde_decimal")]
    pub cost_usd: Decimal,
    pub budget_reason: Option<String>,
    pub records: Vec<SignalTriageRecord>,
}

/// Cadence of a generated [`CircleBriefing`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BriefingPeriod {
    Daily,
    Weekly,
}

impl BriefingPeriod {
    /// Canonical lowercase storage key.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }
}

impl fmt::Display for BriefingPeriod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BriefingPeriod {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "daily" | "day" | "d" => Ok(Self::Daily),
            "weekly" | "week" | "w" => Ok(Self::Weekly),
            other => anyhow::bail!("unknown briefing period '{other}'; expected daily|weekly"),
        }
    }
}

/// Part 1 of a calm briefing: Circle `WATCH + IN` company in Strike Zone or <= 15% above Strike.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrikeRadarItem {
    pub ticker: String,
    pub name: String,
    pub bucket: Bucket,
    pub currency: String,
    #[serde(default, with = "serde_decimal_opt")]
    pub latest_price: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strike_price: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub distance_to_strike_pct: Option<Decimal>,
    pub status: crate::model::StrikeZoneStatus,
    pub in_strike_zone: bool,
}

/// Part 2 of a calm briefing: recent SEC filing or Red-Flag delta for a Circle `WATCH + IN` company.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilingDeltaItem {
    pub ticker: String,
    pub event_type: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub filing_date: Option<String>,
    #[serde(default)]
    pub url: String,
    pub occurred_at_ms: u64,
    pub is_red_flag: bool,
}

/// Part 3 of a calm briefing: non-noise Alan L1.5 Watchdog finding (`Material` or `FalsificationAlert`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchdogHitItem {
    pub signal_id: String,
    pub ticker: String,
    pub verdict: TriageVerdict,
    #[serde(default)]
    pub inference: InferenceStatus,
    pub headline: String,
    pub rationale: String,
    pub fallback_no_metrics_warning: bool,
    #[serde(default)]
    pub quotes: Vec<TriageQuote>,
    pub created_at_ms: u64,
}

/// Calm daily/weekly briefing persisted in DuckDB `circle_briefings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CircleBriefing {
    pub briefing_id: String,
    pub period: BriefingPeriod,
    pub period_key: String,
    pub generated_at_ms: u64,
    pub lang: UiLang,
    pub is_quiet: bool,
    /// Unresolved Circle triages, including those predating the reporting window.
    #[serde(default)]
    pub pending_verification_count: usize,
    pub headline: String,
    pub executive_summary: Option<String>,
    pub summary_tokens_used: u64,
    #[serde(with = "serde_decimal")]
    pub summary_cost_usd: Decimal,
    pub strike_radar: Vec<StrikeRadarItem>,
    pub filing_deltas: Vec<FilingDeltaItem>,
    pub watchdog_hits: Vec<WatchdogHitItem>,
}

/// Creates additive `signal_triage` and `circle_briefings` tables idempotently.
pub fn ensure_proactive_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(PROACTIVE_SCHEMA_SQL)
        .context("failed to initialize proactive DuckDB tables")?;
    migrate_legacy_double_cost_column(conn, "signal_triage", "cost_usd")?;
    migrate_legacy_double_cost_column(conn, "circle_briefings", "summary_cost_usd")?;
    Ok(())
}

fn migrate_legacy_double_cost_column(
    conn: &Connection,
    table_name: &str,
    column_name: &str,
) -> Result<()> {
    let data_type: Option<String> = conn
        .query_row(
            "SELECT data_type
             FROM information_schema.columns
             WHERE table_name = ? AND column_name = ?",
            [table_name, column_name],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(dt) = data_type
        && dt.eq_ignore_ascii_case("DOUBLE")
    {
        conn.execute(
            &format!("ALTER TABLE {table_name} ALTER COLUMN {column_name} TYPE DECIMAL(18, 6)"),
            [],
        )
        .with_context(|| {
            format!("failed to migrate {table_name}.{column_name} from DOUBLE to DECIMAL(18, 6)")
        })?;
    }
    Ok(())
}

fn table_exists(conn: &Connection, table_name: &str) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = ?",
        [table_name],
        |r| r.get(0),
    )?;
    Ok(count > 0)
}

/// Returns `true` when both `signal_triage` and `circle_briefings` tables exist.
pub fn has_proactive_tables(conn: &Connection) -> Result<bool> {
    Ok(table_exists(conn, "signal_triage")? && table_exists(conn, "circle_briefings")?)
}

fn normalize_usd_cost(value: Decimal) -> Decimal {
    if value <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    value.round_dp(6).normalize()
}

/// Inserts or replaces a [`SignalTriageRecord`] into `signal_triage`.
pub fn upsert_signal_triage(conn: &Connection, record: &SignalTriageRecord) -> Result<()> {
    if !table_exists(conn, "signal_triage")? {
        ensure_proactive_schema(conn)?;
    }
    let matched_json = serde_json::to_string(&record.matched_metrics)?;
    let suggested_json = serde_json::to_string(&record.suggested_metrics)?;
    let quotes_json = serde_json::to_string(&record.quotes)?;
    let cost_usd = normalize_usd_cost(record.cost_usd);

    conn.execute(
        "INSERT OR REPLACE INTO signal_triage (
            signal_id, ticker, verdict, headline, rationale,
            matched_metrics_json, suggested_metrics_json, quotes_json,
            fallback_no_metrics_warning, model_used, tokens_used, cost_usd, created_at_ms
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            record.signal_id,
            record.ticker.trim().to_ascii_uppercase(),
            record.verdict.as_str(),
            record.headline,
            record.rationale,
            matched_json,
            suggested_json,
            quotes_json,
            record.fallback_no_metrics_warning,
            record.model_used,
            record.tokens_used,
            cost_usd,
            record.created_at_ms,
        ],
    )
    .with_context(|| format!("failed to upsert signal_triage {}", record.signal_id))?;
    Ok(())
}

/// Lists persisted `signal_triage` records newest-first, optionally filtered by ticker or verdict.
pub fn list_signal_triages(
    conn: &Connection,
    ticker_opt: Option<&str>,
    verdict_opt: Option<TriageVerdict>,
    limit: usize,
) -> Result<Vec<SignalTriageRecord>> {
    if limit == 0 || !table_exists(conn, "signal_triage")? {
        return Ok(Vec::new());
    }
    let mut clauses: Vec<&str> = Vec::new();
    let mut owned_params: Vec<Box<dyn ToSql>> = Vec::new();
    if let Some(t) = ticker_opt.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("UPPER(ticker) = UPPER(?)");
        owned_params.push(Box::new(t.to_owned()));
    }
    if let Some(v) = verdict_opt {
        clauses.push("LOWER(verdict) = ?");
        owned_params.push(Box::new(v.as_str().to_owned()));
    }
    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    owned_params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));

    let sql = format!(
        "SELECT signal_id, ticker, verdict, headline, rationale,
                matched_metrics_json, suggested_metrics_json, quotes_json,
                fallback_no_metrics_warning, model_used, tokens_used,
                CAST(cost_usd AS DECIMAL(18, 6)), created_at_ms
         FROM signal_triage
         {where_sql}
         ORDER BY created_at_ms DESC, signal_id ASC
         LIMIT ?"
    );
    let mut stmt = conn.prepare(&sql)?;
    let refs = owned_params.iter().map(|b| b.as_ref());
    let rows = stmt.query_map(params_from_iter(refs), read_signal_triage_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .context("failed to list signal_triage records")
}

/// Looks up one persisted triage record by `signal_id`.
pub fn get_signal_triage(conn: &Connection, signal_id: &str) -> Result<Option<SignalTriageRecord>> {
    if !table_exists(conn, "signal_triage")? {
        return Ok(None);
    }
    conn.query_row(
        "SELECT signal_id, ticker, verdict, headline, rationale,
                matched_metrics_json, suggested_metrics_json, quotes_json,
                fallback_no_metrics_warning, model_used, tokens_used,
                CAST(cost_usd AS DECIMAL(18, 6)), created_at_ms
         FROM signal_triage
         WHERE signal_id = ?
         LIMIT 1",
        [signal_id],
        read_signal_triage_row,
    )
    .optional()
    .context("failed to query signal_triage by signal_id")
}

/// Counts LLM triage evaluations recorded at or after `since_ms` (excluding zero-LLM dry runs).
pub fn count_triages_since(conn: &Connection, since_ms: u64) -> Result<usize> {
    if !table_exists(conn, "signal_triage")? {
        return Ok(0);
    }
    let count: i64 = conn.query_row(
        "SELECT COUNT(*)
         FROM signal_triage
         WHERE created_at_ms >= ?
           AND LOWER(model_used) NOT IN ('dry_run', 'deterministic')",
        [since_ms],
        |r| r.get(0),
    )?;
    Ok(usize::try_from(count.max(0)).unwrap_or(0))
}

/// Sums proactive tokens and USD cost across `signal_triage` and `circle_briefings` since `month_start_ms`.
pub fn monthly_proactive_usage(conn: &Connection, month_start_ms: u64) -> Result<(u64, Decimal)> {
    let mut total_tokens = 0u64;
    let mut total_cost = Decimal::ZERO;

    if table_exists(conn, "signal_triage")? {
        let (tok_sum, usd_sum): (Option<i128>, Option<Decimal>) = conn.query_row(
            "SELECT COALESCE(SUM(CAST(tokens_used AS HUGEINT)), 0),
                    COALESCE(SUM(CAST(cost_usd AS DECIMAL(18, 6))), CAST(0 AS DECIMAL(18, 6)))
             FROM signal_triage
             WHERE created_at_ms >= ?",
            [month_start_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let tok_u64 = tok_sum
            .and_then(|v| u64::try_from(v.max(0)).ok())
            .unwrap_or(0);
        total_tokens = total_tokens.saturating_add(tok_u64);
        if let Some(usd) = usd_sum
            && usd > Decimal::ZERO
        {
            total_cost += usd;
        }
    }

    if table_exists(conn, "circle_briefings")? {
        let (tok_sum, usd_sum): (Option<i128>, Option<Decimal>) = conn.query_row(
            "SELECT COALESCE(SUM(CAST(summary_tokens_used AS HUGEINT)), 0),
                    COALESCE(SUM(CAST(summary_cost_usd AS DECIMAL(18, 6))), CAST(0 AS DECIMAL(18, 6)))
             FROM circle_briefings
             WHERE generated_at_ms >= ?",
            [month_start_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let tok_u64 = tok_sum
            .and_then(|v| u64::try_from(v.max(0)).ok())
            .unwrap_or(0);
        total_tokens = total_tokens.saturating_add(tok_u64);
        if let Some(usd) = usd_sum
            && usd > Decimal::ZERO
        {
            total_cost += usd;
        }
    }

    Ok((total_tokens, normalize_usd_cost(total_cost)))
}

/// Inserts or replaces a [`CircleBriefing`] into `circle_briefings`.
pub fn upsert_circle_briefing(conn: &Connection, briefing: &CircleBriefing) -> Result<()> {
    if !table_exists(conn, "circle_briefings")? {
        ensure_proactive_schema(conn)?;
    }
    let payload_json = serde_json::to_string(briefing)?;
    let summary_cost_usd = normalize_usd_cost(briefing.summary_cost_usd);

    conn.execute(
        "INSERT OR REPLACE INTO circle_briefings (
            briefing_id, period, period_key, generated_at_ms, is_quiet,
            headline, executive_summary, summary_tokens_used, summary_cost_usd, payload_json
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            briefing.briefing_id,
            briefing.period.as_str(),
            briefing.period_key,
            briefing.generated_at_ms,
            briefing.is_quiet,
            briefing.headline,
            briefing.executive_summary,
            briefing.summary_tokens_used,
            summary_cost_usd,
            payload_json,
        ],
    )
    .with_context(|| format!("failed to upsert circle_briefing {}", briefing.briefing_id))?;
    Ok(())
}

/// Lists persisted [`CircleBriefing`] records newest-first, optionally filtered by period.
pub fn list_circle_briefings(
    conn: &Connection,
    period_opt: Option<BriefingPeriod>,
    limit: usize,
) -> Result<Vec<CircleBriefing>> {
    if limit == 0 || !table_exists(conn, "circle_briefings")? {
        return Ok(Vec::new());
    }
    let mut owned_params: Vec<Box<dyn ToSql>> = Vec::new();
    let where_sql = if let Some(period) = period_opt {
        owned_params.push(Box::new(period.as_str().to_owned()));
        "WHERE LOWER(period) = ?"
    } else {
        ""
    };
    owned_params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));

    let sql = format!(
        "SELECT briefing_id, period, period_key, generated_at_ms, is_quiet,
                headline, executive_summary, summary_tokens_used,
                CAST(summary_cost_usd AS DECIMAL(18, 6)), payload_json
         FROM circle_briefings
         {where_sql}
         ORDER BY generated_at_ms DESC, briefing_id DESC
         LIMIT ?"
    );
    let mut stmt = conn.prepare(&sql)?;
    let refs = owned_params.iter().map(|b| b.as_ref());
    let rows = stmt.query_map(params_from_iter(refs), read_circle_briefing_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .context("failed to list circle_briefings")
}

/// Returns the most recent persisted [`CircleBriefing`], optionally filtered by period.
pub fn latest_circle_briefing(
    conn: &Connection,
    period_opt: Option<BriefingPeriod>,
) -> Result<Option<CircleBriefing>> {
    let mut items = list_circle_briefings(conn, period_opt, 1)?;
    Ok(items.pop())
}

/// Counts LLM-generated briefing executive summaries recorded at or after `since_ms`.
pub fn count_briefing_summaries_since(conn: &Connection, since_ms: u64) -> Result<usize> {
    if !table_exists(conn, "circle_briefings")? {
        return Ok(0);
    }
    let count: i64 = conn.query_row(
        "SELECT COUNT(*)
         FROM circle_briefings
         WHERE generated_at_ms >= ?
           AND executive_summary IS NOT NULL
           AND TRIM(executive_summary) != ''",
        [since_ms],
        |r| r.get(0),
    )?;
    Ok(usize::try_from(count.max(0)).unwrap_or(0))
}

fn read_signal_triage_row(row: &duckdb::Row<'_>) -> duckdb::Result<SignalTriageRecord> {
    let signal_id: String = row.get(0)?;
    let ticker: String = row.get(1)?;
    let verdict_raw: String = row.get(2)?;
    let headline: String = row.get(3)?;
    let rationale: String = row.get(4)?;
    let matched_json: String = row.get(5)?;
    let suggested_json: String = row.get(6)?;
    let quotes_json: String = row.get(7)?;
    let fallback_no_metrics_warning: bool = row.get(8)?;
    let model_used: String = row.get(9)?;
    let tokens_used: u64 = row.get(10)?;
    let cost_usd: Decimal = row.get(11)?;
    let created_at_ms: u64 = row.get(12)?;

    Ok(SignalTriageRecord {
        signal_id,
        ticker,
        verdict: TriageVerdict::from_str(&verdict_raw).unwrap_or(TriageVerdict::NeedsVerification),
        inference: InferenceStatus::UnverifiedInference,
        headline,
        rationale,
        matched_metrics: serde_json::from_str(&matched_json).unwrap_or_default(),
        suggested_metrics: serde_json::from_str(&suggested_json).unwrap_or_default(),
        quotes: serde_json::from_str(&quotes_json).unwrap_or_default(),
        fallback_no_metrics_warning,
        model_used,
        tokens_used,
        cost_usd: normalize_usd_cost(cost_usd),
        created_at_ms,
    })
}

fn read_circle_briefing_row(row: &duckdb::Row<'_>) -> duckdb::Result<CircleBriefing> {
    let briefing_id: String = row.get(0)?;
    let period_raw: String = row.get(1)?;
    let period_key: String = row.get(2)?;
    let generated_at_ms: u64 = row.get(3)?;
    let is_quiet: bool = row.get(4)?;
    let headline: String = row.get(5)?;
    let executive_summary: Option<String> = row.get(6)?;
    let summary_tokens_used: u64 = row.get(7)?;
    let summary_cost_usd: Decimal = row.get(8)?;
    let payload_json: String = row.get(9)?;

    if let Ok(mut parsed) = serde_json::from_str::<CircleBriefing>(&payload_json) {
        parsed.briefing_id = briefing_id;
        parsed.period = BriefingPeriod::from_str(&period_raw).unwrap_or(parsed.period);
        parsed.period_key = period_key;
        parsed.generated_at_ms = generated_at_ms;
        parsed.is_quiet = is_quiet;
        parsed.headline = headline;
        parsed.executive_summary = executive_summary;
        parsed.summary_tokens_used = summary_tokens_used;
        parsed.summary_cost_usd = normalize_usd_cost(summary_cost_usd);
        return Ok(parsed);
    }

    Ok(CircleBriefing {
        briefing_id,
        period: BriefingPeriod::from_str(&period_raw).unwrap_or(BriefingPeriod::Daily),
        period_key,
        generated_at_ms,
        lang: UiLang::Zh,
        is_quiet,
        pending_verification_count: 0,
        headline,
        executive_summary,
        summary_tokens_used,
        summary_cost_usd: normalize_usd_cost(summary_cost_usd),
        strike_radar: Vec::new(),
        filing_deltas: Vec::new(),
        watchdog_hits: Vec::new(),
    })
}

/// Q2 invariant: L1.5 proactive Watchdog ONLY watches `Bucket::Watch` and `Bucket::Core` (`WATCH + IN`).
/// `OUT`, `TOO HARD`, and non-Circle Discovery companies stay at 0 LLM tokens.
pub fn is_proactive_triage_eligible(bucket: Option<Bucket>) -> bool {
    matches!(bucket, Some(Bucket::Watch | Bucket::Core))
}

// Signals can include another issuer's disclosures and generated warning/event summaries.
fn approved_evidence(signal: &SignalInboxRow) -> impl Iterator<Item = &SignalEvidence> {
    signal.evidence.iter().take(5).filter(|ev| {
        ev.ticker.eq_ignore_ascii_case(signal.primary_ticker.trim())
            && ev
                .chunk_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty())
            && ev
                .filing_date
                .as_deref()
                .is_some_and(|d| d.parse::<NaiveDate>().is_ok())
            && !ev.section.trim().is_empty()
            && !ev.quote.trim().is_empty()
    })
}

/// Composes the L1.5 Circle Filing Watchdog triage prompt for a single signal.
///
/// Returns `(prompt, fallback_no_metrics_warning)` per Q3: when
/// `Dossier.human_judgment.falsification_metrics` is empty, falls back to `Dossier.premortem` +
/// deterministic report warnings and sets `fallback_no_metrics_warning = true`.
pub fn compose_l15_triage_prompt(
    signal: &SignalInboxRow,
    dossier: Option<&Dossier>,
    report: Option<&MungerReport>,
) -> (String, bool) {
    let ticker = signal.primary_ticker.trim().to_ascii_uppercase();
    let human_metrics: Vec<String> = dossier
        .map(|d| {
            d.human_judgment()
                .falsification_metrics
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let fallback_no_metrics_warning = human_metrics.is_empty();

    let metrics_block = if !fallback_no_metrics_warning {
        let lines: Vec<String> = human_metrics
            .iter()
            .enumerate()
            .map(|(i, m)| format!("  {}. {}", i + 1, m))
            .collect();
        format!(
            "人类设定的核心证伪指标 (falsification_metrics):\n{}",
            lines.join("\n")
        )
    } else {
        let premortem_lines: Vec<String> = dossier
            .map(|d| {
                d.premortem
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .enumerate()
                    .map(|(i, item)| format!("  - [Premortem {}] {}", i + 1, item))
                    .collect()
            })
            .unwrap_or_default();
        let warning_lines: Vec<String> = report
            .map(|r| {
                r.warnings
                    .iter()
                    .map(|w| {
                        format!(
                            "  - [{:?}:{}] {} — {}",
                            w.severity, w.code, w.title, w.detail
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut parts = vec![
            "注意：该标的尚未设定人类 `falsification_metrics`，已回退至 `premortem` 与确定性财报预警作为初筛锚点，请在 `suggested_metrics` 中建议 1–3 条可量化检验的证伪指标。".to_owned(),
        ];
        if premortem_lines.is_empty() {
            parts.push("Pre-mortem 摘要: （暂无）".to_owned());
        } else {
            parts.push(format!("Pre-mortem 摘要:\n{}", premortem_lines.join("\n")));
        }
        if !warning_lines.is_empty() {
            parts.push(format!("确定性财务预警:\n{}", warning_lines.join("\n")));
        }
        parts.join("\n")
    };

    let report_summary = if let Some(rep) = report {
        let val = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref());
        let price = rep
            .price
            .as_ref()
            .map(|p| format!("{} {}", rep.currency, p.price.round_dp(2).normalize()))
            .unwrap_or_else(|| "—".to_owned());
        let strike = val
            .and_then(|v| v.strike_price)
            .map(|s| format!("{} {}", rep.currency, s.round_dp(2).normalize()))
            .unwrap_or_else(|| "—".to_owned());
        let dist = val
            .and_then(|v| v.distance_to_strike_pct)
            .map(|d| format!("{:.2}%", d))
            .unwrap_or_else(|| "—".to_owned());
        let roic = rep
            .roic_5y_avg_pct
            .map(|v| format!("{:.2}%", v))
            .unwrap_or_else(|| "—".to_owned());
        format!(
            "确定性底表快照: 篮子={} | 现价={price} | 击球价={strike} | 距击球={dist} | 5Y ROIC={roic} | 预警数={}",
            rep.bucket.code(),
            rep.warnings.len()
        )
    } else {
        "确定性底表快照: （暂无计算报告）".to_owned()
    };

    let evidence_block = approved_evidence(signal)
        .map(|ev| {
            serde_json::json!({"ticker": ev.ticker, "section": ev.section,
            "filing_date": ev.filing_date, "source_url": ev.source_url, "quote": ev.quote})
        })
        .collect::<Vec<_>>();

    let prompt = format!(
        "你是 Project-M3 的 Alan L1.5 能力圈公告守望者 (Watchdog)。\n\
         严禁调用任何外部或湖仓工具；严禁心算或篡改财务数字；严禁给出买卖建议或删除任何信号。\n\
         请严格根据以下信号、原文切片与证伪锚点，判断该事件是否对 {ticker} 构成噪音 (`noise`)、实质基本面变化 (`material`) 或触发核心逻辑证伪警报 (`falsification_alert`)。\n\n\
         [待初筛信号]\n\
         - signal_id: {}\n\
         - kind: {}\n\
         - ticker: {ticker}\n\
         - title: {}\n\
         - summary: {}\n\n\
         {report_summary}\n\n\
         {metrics_block}\n\n\
         可引用的原文切片：{}\n\n\
         仅引用上述切片，逐字复制出处与连续原文；转述标记 paraphrase=true，无引用请返回空数组。\n\
         请仅输出一个合法 JSON 对象（不要加多余解释），字段格式如下：\n\
         {{\n\
           \"verdict\": \"noise | material | falsification_alert\",\n\
           \"headline\": \"一句话客观结论\",\n\
           \"rationale\": \"结合原文引文与证伪锚点的简明理由\",\n\
           \"matched_metrics\": [\"命中的证伪指标或预警条目\"],\n\
           \"suggested_metrics\": [\"建议补充到档案的可检验证伪指标\"],\n\
           \"quotes\": [{{\"ticker\": \"{ticker}\", \"paraphrase\": false, \"section\": \"...\", \"filing_date\": \"...\", \"quote\": \"原文逐字摘录\", \"source_url\": \"...\"}}]\n\
         }}",
        signal.signal_id,
        signal.kind.as_str(),
        signal.title,
        signal.summary,
        serde_json::Value::Array(evidence_block),
    );

    (prompt, fallback_no_metrics_warning)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawTriageJson<'a> {
    verdict: Option<TriageVerdict>,
    headline: String,
    rationale: String,
    matched_metrics: Vec<String>,
    suggested_metrics: Vec<String>,
    #[serde(borrow)]
    quotes: Vec<&'a serde_json::value::RawValue>,
}

// The model can declare a paraphrase, never its own verification status.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawQuote {
    ticker: String,
    section: String,
    filing_date: Option<String>,
    quote: String,
    source_url: String,
    paraphrase: bool,
}

impl RawQuote {
    fn check(self, signal: &SignalInboxRow) -> TriageQuote {
        let status = approved_evidence(signal)
            .filter(|ev| ev.section == self.section && ev.source_url == self.source_url)
            .map(|ev| {
                SourceText {
                    ticker: &ev.ticker,
                    period: ev.filing_date.as_deref().unwrap_or_default(),
                    text: &ev.quote,
                }
                .check(
                    &self.ticker,
                    self.filing_date.as_deref().unwrap_or_default(),
                    &self.quote,
                    self.paraphrase,
                )
            })
            .find(|status| *status != TextStatus::NeedsVerification)
            .unwrap_or_default();
        TriageQuote {
            ticker: self.ticker,
            status,
            section: self.section,
            filing_date: self.filing_date,
            quote: self.quote,
            source_url: self.source_url,
        }
    }
}

/// Parses Alan's L1.5 triage response into a [`SignalTriageRecord`], never panicking on malformed output.
pub fn parse_l15_triage_response(
    raw: &str,
    signal: &SignalInboxRow,
    fallback_no_metrics_warning: bool,
    model_used: &str,
    tokens_used: u64,
    cost_usd: Decimal,
    created_at_ms: u64,
) -> SignalTriageRecord {
    let ticker = signal.primary_ticker.trim().to_ascii_uppercase();
    let raw = raw.trim();
    let json = raw
        .strip_prefix("```json")
        .or_else(|| raw.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(raw);
    let (parsed, quotes) = model_object::<RawTriageJson>(json)
        .and_then(|parsed| {
            let quotes = parsed
                .quotes
                .iter()
                .map(|q| model_object::<RawQuote>(q.get()))
                .collect::<Option<Vec<_>>>()?;
            Some((parsed, quotes))
        })
        .unwrap_or_default();
    let summary = |text: &str, fallback: &str| match text.trim() {
        "" => fallback.to_owned(),
        text => text.to_owned(),
    };
    SignalTriageRecord {
        signal_id: signal.signal_id.clone(),
        ticker,
        verdict: parsed.verdict.unwrap_or(TriageVerdict::NeedsVerification),
        inference: InferenceStatus::UnverifiedInference,
        headline: summary(&parsed.headline, &signal.title),
        rationale: summary(&parsed.rationale, &signal.summary),
        matched_metrics: clean_string_list(parsed.matched_metrics),
        suggested_metrics: clean_string_list(parsed.suggested_metrics),
        quotes: quotes.into_iter().map(|q| q.check(signal)).collect(),
        fallback_no_metrics_warning,
        model_used: model_used.to_owned(),
        tokens_used,
        cost_usd: cost_usd.normalize(),
        created_at_ms,
    }
}

fn clean_string_list(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// Synchronous wrapper for [`run_l15_circle_triage`] for CLI and blocking callers.
pub fn run_l15_circle_triage_blocking(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    limit: usize,
    dry_run: bool,
) -> Result<TriageRunSummary> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build tokio runtime for L1.5 circle triage")?;
    rt.block_on(run_l15_circle_triage(paths, lake, limit, dry_run))
}

/// Runs L1.5 Circle Filing Watchdog triage across eligible `WATCH + IN` signals.
///
/// Enforces Q2 (`WATCH + IN` only), Q3 (non-destructive on `signal_inbox` and never auto-triggers
/// Deep Research), and Q9 (daily triage quota + monthly USD/token hard ceilings + clean 0-token
/// degradation when Alan is unconfigured).
pub async fn run_l15_circle_triage(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    limit: usize,
    dry_run: bool,
) -> Result<TriageRunSummary> {
    run_l15_circle_triage_with_backend(paths, lake, limit, dry_run, None).await
}

/// Testable L1.5 Circle Filing Watchdog entrypoint accepting an explicit [`M3AlanBackend`].
pub async fn run_l15_circle_triage_with_backend(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    limit: usize,
    dry_run: bool,
    backend_override: Option<(M3AlanBackend, String)>,
) -> Result<TriageRunSummary> {
    ensure_proactive_schema(&lake.conn)?;

    let mut summary = TriageRunSummary {
        evaluated: 0,
        skipped_outside_circle: 0,
        skipped_already_triaged: 0,
        skipped_budget_or_quota: 0,
        skipped_no_connection: 0,
        dry_run,
        needs_verification_count: 0,
        noise_count: 0,
        material_count: 0,
        falsification_alert_count: 0,
        tokens_used: 0,
        cost_usd: Decimal::ZERO,
        budget_reason: None,
        records: Vec::new(),
    };

    if limit == 0 {
        return Ok(summary);
    }

    let bucket_by_ticker = load_watchlist_bucket_map(paths)?;
    if bucket_by_ticker.is_empty() {
        return Ok(summary);
    }

    let signals = lake.list_inbox_signals(None, None, 500)?;
    let mut pending_signals: Vec<SignalInboxRow> = Vec::new();

    for sig in signals {
        let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
        let bucket = bucket_by_ticker.get(&ticker).copied();
        if !is_proactive_triage_eligible(bucket) {
            summary.skipped_outside_circle += 1;
            continue;
        }
        if lake.get_signal_triage(&sig.signal_id)?.is_some() {
            summary.skipped_already_triaged += 1;
            continue;
        }
        pending_signals.push(sig);
    }

    if pending_signals.is_empty() {
        return Ok(summary);
    }

    let budget_cfg = budget::load_budget_config(paths)?;

    if dry_run {
        for sig in pending_signals.into_iter().take(limit) {
            let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
            let dossier = store::load_dossier(paths, &ticker).ok().flatten();
            let report = store::load_or_recompute_ticker(paths, &ticker).ok();
            let (prompt, fallback_warning) =
                compose_l15_triage_prompt(&sig, dossier.as_ref(), report.as_ref());
            let record = SignalTriageRecord {
                signal_id: sig.signal_id,
                ticker,
                verdict: if sig.kind == SignalKind::RedFlag {
                    TriageVerdict::Material
                } else {
                    TriageVerdict::Noise
                },
                headline: format!("[dry-run] {}", sig.title),
                rationale: truncate_chars(&prompt, 240),
                matched_metrics: Vec::new(),
                suggested_metrics: Vec::new(),
                inference: InferenceStatus::UnverifiedInference,
                quotes: Vec::new(),
                fallback_no_metrics_warning: fallback_warning,
                model_used: "dry_run".to_owned(),
                tokens_used: 0,
                cost_usd: Decimal::ZERO,
                created_at_ms: store::now_ms(),
            };
            tally_record(&mut summary, &record);
        }
        return Ok(summary);
    }

    let (backend, model_used) = match backend_override {
        Some(pair) => pair,
        None => match resolve_ready_alan_model()? {
            Some(model_name) => (M3AlanBackend::Live, model_name),
            None => {
                summary.skipped_no_connection = pending_signals.len().min(limit);
                return Ok(summary);
            }
        },
    };

    for (idx, sig) in pending_signals.iter().enumerate() {
        if summary.evaluated >= limit {
            break;
        }

        let now_ms = store::now_ms();
        let (monthly_tokens, monthly_usd) = combined_monthly_usage(lake, now_ms)?;
        let triages_today = lake.count_triages_today(now_ms)?;
        let gate = budget::evaluate_proactive_triage_gate(
            &budget_cfg,
            monthly_tokens,
            monthly_usd,
            triages_today,
        );
        if !gate.allowed {
            let remaining = pending_signals
                .len()
                .saturating_sub(idx)
                .min(limit - summary.evaluated);
            summary.skipped_budget_or_quota += remaining;
            summary.budget_reason = gate.reason;
            break;
        }

        let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
        let dossier = store::load_dossier(paths, &ticker).ok().flatten();
        let report = store::load_or_recompute_ticker(paths, &ticker).ok();
        let (prompt, fallback_warning) =
            compose_l15_triage_prompt(sig, dossier.as_ref(), report.as_ref());

        let sys_prompt = "你是 Project-M3 的 Alan L1.5 能力圈公告守望者。\
                          严禁调用任何工具，严禁心算或篡改财务数字，仅输出一段严格合法的 JSON 对象。";
        let (raw_text, in_tokens, out_tokens) =
            run_single_alan_turn(paths, &backend, sys_prompt, prompt).await?;
        let total_tokens = in_tokens.saturating_add(out_tokens);
        let cost_usd = budget::estimate_cost_usd(&budget_cfg, in_tokens, out_tokens);
        let record = parse_l15_triage_response(
            &raw_text,
            sig,
            fallback_warning,
            &model_used,
            total_tokens,
            cost_usd,
            store::now_ms(),
        );
        lake.upsert_signal_triage(&record)?;
        tally_record(&mut summary, &record);
    }

    Ok(summary)
}

fn tally_record(summary: &mut TriageRunSummary, record: &SignalTriageRecord) {
    summary.evaluated += 1;
    summary.tokens_used = summary.tokens_used.saturating_add(record.tokens_used);
    summary.cost_usd = (summary.cost_usd + record.cost_usd).normalize();
    match record.verdict {
        TriageVerdict::NeedsVerification => summary.needs_verification_count += 1,
        TriageVerdict::Noise => summary.noise_count += 1,
        TriageVerdict::Material => summary.material_count += 1,
        TriageVerdict::FalsificationAlert => summary.falsification_alert_count += 1,
    }
    summary.records.push(record.clone());
}

/// Builds the deterministic 3-part Calm Briefing skeleton (0 LLM tokens).
///
/// 1. Strike Radar: Circle `WATCH + IN` companies in Strike Zone or `<= 15%` above Strike.
/// 2. Filing & Red-Flag Delta: recent events & Red-Flag signals within the period window for `WATCH + IN`.
/// 3. Alan L1.5 Watchdog Hits: non-noise `Material` / `FalsificationAlert` triage results in the window.
pub fn build_deterministic_briefing(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    period: BriefingPeriod,
    lang: UiLang,
) -> Result<CircleBriefing> {
    let now_ms = store::now_ms();
    let window_ms = match period {
        BriefingPeriod::Daily => DAILY_LOOKBACK_MS,
        BriefingPeriod::Weekly => WEEKLY_LOOKBACK_MS,
    };
    let window_start_ms = now_ms.saturating_sub(window_ms);
    let period_key = period_key_for(period, now_ms);
    let briefing_id = format!("briefing-{}-{period_key}", period.as_str());

    let bucket_by_ticker = load_watchlist_bucket_map(paths)?;

    // Part 1: Strike Radar (`WATCH + IN`, Strike Zone or <= 15% above Strike).
    let mut strike_radar: Vec<StrikeRadarItem> = Vec::new();
    if paths.watchlist_path().exists() {
        let reports = store::load_or_compute_reports(paths)?;
        let max_dist = Decimal::from(STRIKE_RADAR_MAX_DISTANCE_PCT);
        for rep in reports {
            if !is_proactive_triage_eligible(Some(rep.bucket)) {
                continue;
            }
            let val = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref());
            let Some(val) = val else {
                continue;
            };
            if val.strike_price.is_none() {
                continue;
            }
            let Some(dist) = val.distance_to_strike_pct else {
                continue;
            };
            if dist <= max_dist {
                strike_radar.push(StrikeRadarItem {
                    ticker: rep.ticker,
                    name: rep.name,
                    bucket: rep.bucket,
                    currency: rep.currency,
                    latest_price: rep.price.as_ref().map(|p| p.price),
                    strike_price: val.strike_price,
                    distance_to_strike_pct: Some(dist),
                    status: rep.status,
                    in_strike_zone: rep.bucket == Bucket::Core && dist <= Decimal::ZERO,
                });
            }
        }
    }
    strike_radar.sort_by(|a, b| {
        a.distance_to_strike_pct
            .cmp(&b.distance_to_strike_pct)
            .then_with(|| a.ticker.cmp(&b.ticker))
    });

    // Part 2: Filing & Red-Flag Delta (`WATCH + IN` within lookback window).
    let mut filing_deltas: Vec<FilingDeltaItem> = Vec::new();
    let mut seen_delta_keys: HashSet<String> = HashSet::new();

    for ev in lake.list_events(None, None, false, 200)? {
        if ev.occurred_at_ms < window_start_ms {
            continue;
        }
        let Some(raw_ticker) = ev.ticker.as_deref() else {
            continue;
        };
        let ticker = raw_ticker.trim().to_ascii_uppercase();
        if !is_proactive_triage_eligible(bucket_by_ticker.get(&ticker).copied()) {
            continue;
        }
        let is_red_flag = ev.event_type.to_ascii_lowercase().contains("red_flag");
        let dedup_key = format!("ev:{}", ev.event_id);
        if seen_delta_keys.insert(dedup_key) {
            filing_deltas.push(FilingDeltaItem {
                ticker,
                event_type: ev.event_type,
                title: ev.title,
                summary: ev.summary,
                filing_date: ev.filing_date,
                url: ev.url,
                occurred_at_ms: ev.occurred_at_ms,
                is_red_flag,
            });
        }
    }

    for sig in lake.list_inbox_signals(None, Some(SignalKind::RedFlag), 100)? {
        if sig.updated_at_ms < window_start_ms {
            continue;
        }
        let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
        if !is_proactive_triage_eligible(bucket_by_ticker.get(&ticker).copied()) {
            continue;
        }
        let dedup_key = format!("rf:{}", sig.signal_id);
        if seen_delta_keys.insert(dedup_key) {
            let url = sig
                .evidence
                .first()
                .map(|ev| ev.source_url.clone())
                .unwrap_or_default();
            let filing_date = sig.evidence.first().and_then(|ev| ev.filing_date.clone());
            filing_deltas.push(FilingDeltaItem {
                ticker,
                event_type: "red_flag".to_owned(),
                title: sig.title,
                summary: sig.summary,
                filing_date,
                url,
                occurred_at_ms: sig.updated_at_ms,
                is_red_flag: true,
            });
        }
    }
    filing_deltas.sort_by(|a, b| {
        b.is_red_flag
            .cmp(&a.is_red_flag)
            .then_with(|| b.occurred_at_ms.cmp(&a.occurred_at_ms))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });

    // A pending check stays open until its verdict changes, regardless of age or display limits.
    let mut pending_verification_count = 0;
    let mut watchdog_hits = Vec::new();
    for rec in lake.list_signal_triages(None, None, usize::MAX)? {
        let ticker = rec.ticker.trim().to_ascii_uppercase();
        if !is_proactive_triage_eligible(bucket_by_ticker.get(&ticker).copied()) {
            continue;
        }
        match rec.verdict {
            TriageVerdict::NeedsVerification => pending_verification_count += 1,
            TriageVerdict::Material | TriageVerdict::FalsificationAlert
                if rec.created_at_ms >= window_start_ms && watchdog_hits.len() < 200 =>
            {
                watchdog_hits.push(WatchdogHitItem {
                    signal_id: rec.signal_id,
                    ticker,
                    verdict: rec.verdict,
                    inference: rec.inference,
                    headline: rec.headline,
                    rationale: rec.rationale,
                    fallback_no_metrics_warning: rec.fallback_no_metrics_warning,
                    quotes: rec.quotes,
                    created_at_ms: rec.created_at_ms,
                });
            }
            _ => {}
        }
    }
    watchdog_hits.sort_by(|a, b| {
        b.verdict
            .priority()
            .cmp(&a.verdict.priority())
            .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });

    let (radar, deltas, hits) = (strike_radar.len(), filing_deltas.len(), watchdog_hits.len());
    let is_quiet = pending_verification_count == 0 && radar == 0 && deltas == 0 && hits == 0;
    let headline = if is_quiet {
        lang.t("无球可挥 · 耐心等待", "No Fat Pitches · Stay Patient")
            .to_owned()
    } else {
        let title = match period {
            BriefingPeriod::Daily => lang.t("能力圈每日简报", "Circle Daily Briefing"),
            BriefingPeriod::Weekly => lang.t("能力圈每周简报", "Circle Weekly Briefing"),
        };
        let pending = match pending_verification_count {
            0 => String::new(),
            n => format!(" · {} ({n})", lang.t("待核查", "Pending verification")),
        };
        match lang {
            UiLang::Zh => format!(
                "{title}{pending} · 击球雷达 {radar} · 公告与预警异动 {deltas} · Watchdog 命中 {hits}"
            ),
            UiLang::En => format!(
                "{title}{pending} · {radar} Strike Radar · {deltas} Filing Deltas · {hits} Watchdog Hits"
            ),
        }
    };

    Ok(CircleBriefing {
        briefing_id,
        period,
        period_key,
        generated_at_ms: now_ms,
        lang,
        is_quiet,
        pending_verification_count,
        headline,
        executive_summary: None,
        summary_tokens_used: 0,
        summary_cost_usd: Decimal::ZERO,
        strike_radar,
        filing_deltas,
        watchdog_hits,
    })
}

/// Synchronous wrapper for [`generate_and_save_briefing`] for CLI and blocking callers.
pub fn generate_and_save_briefing_blocking(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    period: BriefingPeriod,
    lang: UiLang,
    allow_llm_summary: bool,
) -> Result<CircleBriefing> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build tokio runtime for circle briefing")?;
    rt.block_on(generate_and_save_briefing(
        paths,
        lake,
        period,
        lang,
        allow_llm_summary,
    ))
}

/// Generates a deterministic 3-part briefing, optionally adds at most 1 lightweight Alan
/// Munger-style executive summary for complete, non-quiet checks, and persists the result to `circle_briefings`.
pub async fn generate_and_save_briefing(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    period: BriefingPeriod,
    lang: UiLang,
    allow_llm_summary: bool,
) -> Result<CircleBriefing> {
    generate_and_save_briefing_with_backend(paths, lake, period, lang, allow_llm_summary, None)
        .await
}

/// Testable briefing generator accepting an explicit [`M3AlanBackend`].
pub async fn generate_and_save_briefing_with_backend(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    period: BriefingPeriod,
    lang: UiLang,
    allow_llm_summary: bool,
    backend_override: Option<M3AlanBackend>,
) -> Result<CircleBriefing> {
    ensure_proactive_schema(&lake.conn)?;
    let mut briefing = build_deterministic_briefing(paths, lake, period, lang)?;

    if allow_llm_summary && !briefing.is_quiet && briefing.pending_verification_count == 0 {
        let backend_opt = match backend_override {
            Some(b) => Some(b),
            None => resolve_ready_alan_model()?.map(|_| M3AlanBackend::Live),
        };

        if let Some(backend) = backend_opt {
            let now_ms = briefing.generated_at_ms;
            let budget_cfg = budget::load_budget_config(paths)?;
            let (monthly_tokens, monthly_usd) = combined_monthly_usage(lake, now_ms)?;
            let summaries_today = lake.count_briefing_summaries_today(now_ms)?;
            let gate = budget::evaluate_briefing_summary_gate(
                &budget_cfg,
                monthly_tokens,
                monthly_usd,
                summaries_today,
            );

            if gate.allowed {
                let sys_prompt = match lang {
                    UiLang::Zh => {
                        "你是 Project-M3 的 Alan（查理·芒格派研究幕僚）。严禁调用工具，严禁自行编造或改写任何数字；请用不超过 160 字给出冷静、克制的执行摘要。"
                    }
                    UiLang::En => {
                        "You are Alan, Project-M3's Charlie Munger-style research aide. Never call tools and never invent or alter numbers; write a calm, concise executive summary under 140 words."
                    }
                };
                let user_prompt = compose_briefing_summary_prompt(&briefing, lang);
                let turn_res = run_single_alan_turn(paths, &backend, sys_prompt, user_prompt).await;
                if let Ok((raw_summary, in_tok, out_tok)) = turn_res {
                    let trimmed = raw_summary.trim();
                    if !trimmed.is_empty() {
                        briefing.executive_summary = Some(trimmed.to_owned());
                        briefing.summary_tokens_used = in_tok.saturating_add(out_tok);
                        briefing.summary_cost_usd =
                            budget::estimate_cost_usd(&budget_cfg, in_tok, out_tok);
                    }
                }
            }
        }
    }

    lake.upsert_circle_briefing(&briefing)?;
    Ok(briefing)
}

fn compose_briefing_summary_prompt(briefing: &CircleBriefing, lang: UiLang) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "Period: {} ({})",
        briefing.period.as_str(),
        briefing.period_key
    ));
    if !briefing.strike_radar.is_empty() {
        lines.push("Strike Radar:".to_owned());
        for item in briefing.strike_radar.iter().take(10) {
            let price = item
                .latest_price
                .map(|p| format!("{} {}", item.currency, p.round_dp(2).normalize()))
                .unwrap_or_else(|| "—".to_owned());
            let strike = item
                .strike_price
                .map(|s| format!("{} {}", item.currency, s.round_dp(2).normalize()))
                .unwrap_or_else(|| "—".to_owned());
            let dist = item
                .distance_to_strike_pct
                .map(|d| format!("{:.2}%", d))
                .unwrap_or_else(|| "—".to_owned());
            lines.push(format!(
                "- {} [{}]: price={price}, strike={strike}, distance={dist}, in_zone={}",
                item.ticker,
                item.bucket.code(),
                item.in_strike_zone
            ));
        }
    }
    if !briefing.filing_deltas.is_empty() {
        lines.push("Filing & Red-Flag Delta:".to_owned());
        for item in briefing.filing_deltas.iter().take(10) {
            lines.push(format!(
                "- {} [{}]: {} — {}",
                item.ticker,
                item.event_type,
                item.title,
                truncate_chars(&item.summary, 140)
            ));
        }
    }
    if !briefing.watchdog_hits.is_empty() {
        lines.push("Alan L1.5 Watchdog Hits (unverified inferences):".to_owned());
        for hit in briefing.watchdog_hits.iter().take(10) {
            lines.push(format!(
                "- {} [{}]: {} — {}",
                hit.ticker,
                hit.verdict.as_str(),
                hit.headline,
                truncate_chars(&hit.rationale, 160)
            ));
        }
    }

    let instruction = match lang {
        UiLang::Zh => {
            "请基于以上确定性简报骨架，输出一段查理·芒格风格的冷静执行摘要（先关注证伪风险，再看击球价边界，不要给出买卖指令）。"
        }
        UiLang::En => {
            "Based strictly on the deterministic briefing facts above, write a calm Charlie Munger-style executive summary highlighting falsification risks first, then strike-price discipline, with no buy/sell advice."
        }
    };

    format!("{instruction}\n\n{}", lines.join("\n"))
}

async fn run_single_alan_turn(
    paths: &WorkspacePaths,
    backend: &M3AlanBackend,
    system_prompt: &str,
    user_prompt: String,
) -> Result<(String, u64, u64)> {
    let outcome = run_m3_single_turn(
        paths,
        backend,
        M3WorkstreamKind::ProactiveWatchdog,
        system_prompt,
        &user_prompt,
        Duration::from_secs(PROACTIVE_SESSION_TIMEOUT_SECS),
        |_| {},
    )
    .await?;
    if !outcome.completed {
        let msg = outcome
            .error
            .unwrap_or_else(|| "proactive Alan turn did not complete".to_owned());
        anyhow::bail!("{msg}");
    }
    Ok((outcome.prose, outcome.input_tokens, outcome.output_tokens))
}

fn resolve_ready_alan_model() -> Result<Option<String>> {
    let status = match alan_connection::list_alan_connection_status() {
        Ok(st) => st,
        Err(_) => return Ok(None),
    };
    let Some(active) = status.active_profile() else {
        return Ok(None);
    };
    if !active.has_secret {
        return Ok(None);
    }
    let model = active
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(&active.provider)
        .to_owned();
    Ok(Some(model))
}

fn load_watchlist_bucket_map(paths: &WorkspacePaths) -> Result<HashMap<String, Bucket>> {
    if !paths.watchlist_path().exists() {
        return Ok(HashMap::new());
    }
    let wl = store::load_watchlist(paths)?;
    let mut map = HashMap::with_capacity(wl.companies.len());
    for company in wl.companies {
        let ticker = company.ticker.trim().to_ascii_uppercase();
        if !ticker.is_empty() {
            map.insert(ticker, company.bucket);
        }
    }
    Ok(map)
}

pub(crate) fn combined_monthly_usage(lake: &LakeDb, now_ms: u64) -> Result<(u64, Decimal)> {
    let base = lake.monthly_budget_usage(now_ms)?;
    let (proactive_tokens, proactive_usd) =
        lake.monthly_proactive_usage(utc_month_start_ms(now_ms))?;
    let total_tokens = base
        .total_input_tokens
        .saturating_add(base.total_output_tokens)
        .saturating_add(proactive_tokens);
    let total_usd = base.total_cost_usd.saturating_add(proactive_usd);
    Ok((total_tokens, total_usd.normalize()))
}

/// Returns the UTC start-of-day timestamp in milliseconds for `now_ms`.
pub fn utc_day_start_ms(now_ms: u64) -> u64 {
    let clamped = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let Some(dt) = Utc.timestamp_millis_opt(clamped).single() else {
        return 0;
    };
    NaiveDate::from_ymd_opt(dt.year(), dt.month(), dt.day())
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|ndt| Utc.from_utc_datetime(&ndt).timestamp_millis().max(0) as u64)
        .unwrap_or(0)
}

/// Returns the UTC start-of-month timestamp in milliseconds for `now_ms`.
pub fn utc_month_start_ms(now_ms: u64) -> u64 {
    let clamped = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let Some(dt) = Utc.timestamp_millis_opt(clamped).single() else {
        return 0;
    };
    NaiveDate::from_ymd_opt(dt.year(), dt.month(), 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|ndt| Utc.from_utc_datetime(&ndt).timestamp_millis().max(0) as u64)
        .unwrap_or(0)
}

fn period_key_for(period: BriefingPeriod, now_ms: u64) -> String {
    let clamped = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let Some(dt) = Utc.timestamp_millis_opt(clamped).single() else {
        return store::civil_today_iso();
    };
    match period {
        BriefingPeriod::Daily => dt.format("%Y-%m-%d").to_string(),
        BriefingPeriod::Weekly => {
            let iso = dt.iso_week();
            format!("{:04}-W{:02}", iso.year(), iso.week())
        }
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alan_client::M3MockReply;
    use crate::budget::BudgetConfig;
    use crate::lake_l1::{LakeEventRow, SignalEvidence, SignalStatus};
    use crate::model::{
        AnnualFinancials, CompanyEntry, DataSource, DecisionJournal, FieldProvenance,
        HumanJudgment, Latticework, PriceSnapshot, RawCompanyFactsSummary, ValuationAssumptions,
        WatchlistFile,
    };
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Mutex;

    struct TempWorkspace {
        root: PathBuf,
        paths: WorkspacePaths,
    }

    impl TempWorkspace {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let root = std::env::temp_dir().join(format!(
                "m3_proactive_test_{tag}_{}_{}",
                std::process::id(),
                nanos
            ));
            let _ = fs::remove_dir_all(&root);
            let paths = WorkspacePaths::from_root(root.clone());
            fs::create_dir_all(&paths.workbench_dir).unwrap();
            fs::create_dir_all(paths.workbench_dir.join("dossiers")).unwrap();
            fs::create_dir_all(paths.data_dir.join("raw/sec")).unwrap();
            fs::create_dir_all(paths.data_dir.join("raw/prices")).unwrap();
            fs::create_dir_all(paths.data_dir.join("computed")).unwrap();
            Self { root, paths }
        }
    }

    impl Drop for TempWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn sample_company(ticker: &str, bucket: Bucket, cik: &str) -> CompanyEntry {
        CompanyEntry {
            ticker: ticker.to_owned(),
            name: format!("{ticker} Corp."),
            bucket,
            source: DataSource::SecEdgar,
            cik: Some(cik.to_owned()),
            currency: "USD".to_owned(),
            circle: "Software".to_owned(),
            too_hard_reason: (bucket == Bucket::TooHard).then(|| "Unclear".to_owned()),
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(15),
                multiple_high: Decimal::from(20),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
        }
    }

    fn seed_financials_and_price(paths: &WorkspacePaths, ticker: &str, cik: &str, price_val: i64) {
        let facts = RawCompanyFactsSummary {
            schema_version: crate::edgar::SEC_FACTS_SCHEMA_VERSION,
            extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
            ticker: ticker.to_owned(),
            entity_name: format!("{ticker} Corp."),
            cik: cik.to_owned(),
            source_url: format!("https://data.sec.gov/api/xbrl/companyfacts/CIK{cik}.json"),
            raw_sha256: format!("sha-{ticker}"),
            fetched_at_ms: 1_700_000_000_000,
            annuals: vec![AnnualFinancials {
                fiscal_year: 2025,
                period_end: "2025-12-31".to_owned(),
                filed: Some("2026-02-15".to_owned()),
                revenue: Decimal::from(1_000_000_000i64),
                gross_profit: Decimal::from(750_000_000i64),
                ebit: Decimal::from(300_000_000i64),
                tax_expense: Decimal::from(60_000_000i64),
                pretax_income: Decimal::from(300_000_000i64),
                ocf: Decimal::from(320_000_000i64),
                capex: Decimal::from(20_000_000i64),
                sbc: Decimal::from(20_000_000i64),
                buybacks: Decimal::from(50_000_000i64),
                cash_and_st: Some(Decimal::from(200_000_000i64)),
                total_debt: Decimal::from(50_000_000i64),
                equity: Decimal::from(800_000_000i64),
                diluted_shares: Decimal::from(100_000_000i64),
                ending_shares: Decimal::from(100_000_000i64),
                provenance: vec![FieldProvenance {
                    field: "ocf".to_owned(),
                    source_tag: "us-gaap:NetCashProvidedByUsedInOperatingActivities".to_owned(),
                    filed: Some("2026-02-15".to_owned()),
                    period_end: "2025-12-31".to_owned(),
                    note: None,
                }],
            }],
            ttm: None,
            manual_note: None,
        };
        store::write_json_atomic(&paths.sec_facts_summary_path(ticker), &facts).unwrap();
        let price = PriceSnapshot {
            schema_version: 1,
            symbol: ticker.to_owned(),
            price: Decimal::from(price_val),
            previous_close: Some(Decimal::from(price_val)),
            currency: "USD".to_owned(),
            exchange: "NASDAQ".to_owned(),
            market_time_ms: Some(store::now_ms()),
            fetched_at_ms: store::now_ms(),
            source_url: "https://example.com/quote".to_owned(),
        };
        store::write_json_atomic(&paths.price_path(ticker), &price).unwrap();
    }

    fn seed_watchlist_and_journal(paths: &WorkspacePaths, companies: Vec<CompanyEntry>) {
        let wl = WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".to_owned(),
            default_target_return_pct: Decimal::from(10),
            companies,
        };
        store::save_watchlist(paths, &wl).unwrap();
        let journal = DecisionJournal {
            schema_version: 1,
            account_note: "test".to_owned(),
            currency: "USD".to_owned(),
            starting_cash: Decimal::from(100_000),
            cash_balance: Decimal::from(100_000),
            benchmark_symbol: "^GSPC".to_owned(),
            benchmark_start_price: None,
            positions: Vec::new(),
            entries: Vec::new(),
        };
        store::save_journal(paths, &journal).unwrap();
    }

    fn mock_sequence_backend(responses: Vec<&'static str>) -> M3AlanBackend {
        let queue = Mutex::new(std::collections::VecDeque::from(responses));
        M3AlanBackend::mock_fn(move |_| {
            let text = queue
                .lock()
                .ok()
                .and_then(|mut q| q.pop_front())
                .unwrap_or_default();
            Ok(M3MockReply {
                text: text.to_owned(),
                input_tokens: 100,
                output_tokens: 40,
                ..Default::default()
            })
        })
    }

    fn sample_signal(signal_id: &str, ticker: &str, kind: SignalKind) -> SignalInboxRow {
        let now = store::now_ms();
        SignalInboxRow {
            signal_id: signal_id.to_owned(),
            kind,
            score: 85.0,
            primary_ticker: ticker.to_owned(),
            tickers: vec![ticker.to_owned()],
            title: format!("{ticker} filed 8-K Item 5.02"),
            summary: "Executive transition and margin guidance update.".to_owned(),
            evidence: vec![SignalEvidence {
                chunk_id: Some("chk-1".to_owned()),
                ticker: ticker.to_owned(),
                doc_type: "8-K".to_owned(),
                section: "item_5_02".to_owned(),
                filing_date: Some("2026-11-25".to_owned()),
                title: "Item 5.02".to_owned(),
                quote: "CFO resigned effective immediately; gross margin declined 450 bps."
                    .to_owned(),
                source_url: "https://www.sec.gov/Archives/edgar/data/1/8k.htm".to_owned(),
                similarity: 0.92,
            }],
            status: SignalStatus::Unread,
            event_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        }
    }

    #[test]
    fn schema_and_crud_roundtrip_on_in_memory_duckdb() {
        let conn = Connection::open_in_memory().unwrap();
        assert!(!has_proactive_tables(&conn).unwrap());
        ensure_proactive_schema(&conn).unwrap();
        ensure_proactive_schema(&conn).unwrap();
        assert!(has_proactive_tables(&conn).unwrap());

        let now = 1_795_000_000_000u64;
        let rec = SignalTriageRecord {
            signal_id: "sig-1".to_owned(),
            ticker: "aapl".to_owned(),
            verdict: TriageVerdict::FalsificationAlert,
            inference: Default::default(),
            headline: "Services margin hit".to_owned(),
            rationale: "Matched metric".to_owned(),
            matched_metrics: vec!["Services gross margin < 68%".to_owned()],
            suggested_metrics: vec![],
            quotes: vec![TriageQuote {
                section: "item_7".to_owned(),
                filing_date: Some("2026-11-01".to_owned()),
                quote: "Services gross margin fell to 66.5%.".to_owned(),
                source_url: "https://sec.gov/aapl".to_owned(),
                ..Default::default()
            }],
            fallback_no_metrics_warning: false,
            model_used: "gpt-5.4".to_owned(),
            tokens_used: 1_200,
            cost_usd: Decimal::new(12, 3),
            created_at_ms: now,
        };
        upsert_signal_triage(&conn, &rec).unwrap();

        let fetched = get_signal_triage(&conn, "sig-1").unwrap().unwrap();
        assert_eq!(fetched.ticker, "AAPL");
        assert_eq!(fetched.verdict, TriageVerdict::FalsificationAlert);
        assert_eq!(fetched.cost_usd, Decimal::new(12, 3));
        assert_eq!(
            list_signal_triages(
                &conn,
                Some("AAPL"),
                Some(TriageVerdict::FalsificationAlert),
                10
            )
            .unwrap()
            .len(),
            1
        );
        assert_eq!(count_triages_since(&conn, now - 1000).unwrap(), 1);

        let briefing = CircleBriefing {
            briefing_id: "briefing-daily-2026-11-26".to_owned(),
            period: BriefingPeriod::Daily,
            period_key: "2026-11-26".to_owned(),
            generated_at_ms: now,
            lang: UiLang::En,
            is_quiet: false,
            pending_verification_count: 0,
            headline: "Circle Daily Briefing".to_owned(),
            executive_summary: Some("Watch AAPL margin trend.".to_owned()),
            summary_tokens_used: 300,
            summary_cost_usd: Decimal::new(3, 3),
            strike_radar: vec![],
            filing_deltas: vec![],
            watchdog_hits: vec![],
        };
        upsert_circle_briefing(&conn, &briefing).unwrap();
        let latest = latest_circle_briefing(&conn, Some(BriefingPeriod::Daily))
            .unwrap()
            .unwrap();
        assert_eq!(latest.briefing_id, briefing.briefing_id);
        assert_eq!(
            count_briefing_summaries_since(&conn, now - 1000).unwrap(),
            1
        );

        let (tok, usd) = monthly_proactive_usage(&conn, now - 10_000).unwrap();
        assert_eq!(tok, 1_500);
        assert_eq!(usd, Decimal::new(15, 3));
    }

    #[test]
    fn eligibility_and_prompt_fallback_respect_q2_and_q3() {
        assert!(is_proactive_triage_eligible(Some(Bucket::Watch)));
        assert!(is_proactive_triage_eligible(Some(Bucket::Core)));
        assert!(!is_proactive_triage_eligible(Some(Bucket::Out)));
        assert!(!is_proactive_triage_eligible(Some(Bucket::TooHard)));
        assert!(!is_proactive_triage_eligible(None));

        let sig = sample_signal("sig-q3", "VRSN", SignalKind::RedFlag);
        let mut dossier = Dossier::from_draft_and_preserved_judgment(
            1,
            "VRSN".to_owned(),
            "VeriSign".to_owned(),
            "2026-11-20".to_owned(),
            "manual".to_owned(),
            "Registry".to_owned(),
            Latticework {
                microeconomics: "Monopoly".to_owned(),
                ecology: "ICANN".to_owned(),
                psychology_incentives: "Buybacks".to_owned(),
                capital_allocation: "Clean".to_owned(),
            },
            vec!["ICANN removes .com price cap renewal".to_owned()],
            vec![],
            HumanJudgment::pending(),
        );
        let (prompt_fb, warn_fb) = compose_l15_triage_prompt(&sig, Some(&dossier), None);
        assert!(warn_fb && prompt_fb.contains("ICANN removes .com price cap renewal"));
        let c = crate::domain_types::HumanJudgmentConfirmation::with_falsification_metrics(
            dossier.human_judgment(),
            vec![".com domain base shrinks > 2% YoY".to_owned()],
            "2026-11-20",
        );
        dossier.apply_human_judgment(&c.unwrap());
        let (prompt_ok, warn_ok) = compose_l15_triage_prompt(&sig, Some(&dossier), None);
        assert!(!warn_ok && prompt_ok.contains(".com domain base shrinks > 2% YoY"));
    }

    #[test]
    fn parse_l15_triage_response_handles_fenced_json_and_malformed_text() {
        let sig = sample_signal("sig-parse", "MCO", SignalKind::Strike);
        let fenced = "```json\n{\n  \"verdict\": \"noise\",\n  \"headline\": \"Routine 8-K\",\n  \"rationale\": \"Director re-election only.\",\n  \"matched_metrics\": [],\n  \"suggested_metrics\": [\"Issuance volume < -15%\"],\n  \"quotes\": []\n}\n```";
        let rec = parse_l15_triage_response(
            fenced,
            &sig,
            true,
            "gpt-5.4",
            140,
            Decimal::new(2, 3),
            1_795_000_000_000,
        );
        assert_eq!(rec.verdict, TriageVerdict::Noise);
        assert_eq!(rec.headline, "Routine 8-K");
        assert!(rec.fallback_no_metrics_warning);
        assert!(rec.quotes.is_empty());

        for broken in [
            "Potential falsification_alert: gross margin fell sharply.",
            r#"{"headline":"material"}"#,
            r#"{"verdict":"noise","quotes":[["MCO","item_5_02","2026-11-25","CFO"]]}"#,
            r#"{"verdict":"noise","quotes":[{"status":"verbatim_verified","quote":"fake"}]}"#,
        ] {
            let rec = parse_l15_triage_response(broken, &sig, false, "mock", 100, Decimal::ZERO, 1);
            assert_eq!(rec.verdict, TriageVerdict::NeedsVerification);
            assert!(rec.quotes.is_empty());
        }
    }

    #[test]
    fn filing_match_verifies_only_the_text_and_never_the_inference() -> Result<()> {
        use TextStatus::*;
        use serde_json::json;
        let mut sig = sample_signal("sig-citations", "MCO", SignalKind::RedFlag);
        let mut prior = sig.evidence[0].clone();
        prior.filing_date = Some("2025-11-25".into());
        prior.quote = "CFO was appointed".into();
        sig.evidence.push(prior);
        let cite = |ticker, date, quote, paraphrase| {
            json!({
                "ticker":ticker, "section":"item_5_02", "filing_date":date,
                "source_url":sig.evidence[0].source_url, "quote":quote, "paraphrase":paraphrase
            })
        };
        let date = "2026-11-25";
        let exact = "CFO resigned effective immediately";
        let raw = json!({"verdict":"material","rationale":"The CFO kept the job.","quotes":[
            cite("MCO", date, exact, false),
            cite("OTHER", date, exact, false),
            cite("MCO", "2025-11-25", exact, false),
            cite("MCO", date, "CFO was appointed", false),
            cite("MCO", date, "CFO resigned immediately", false),
            cite("MCO", date, "CFO resigned effective tomorrow", false),
            cite("MCO", date, "The CFO left", true),
        ]});
        let parse = |sig: &SignalInboxRow| {
            parse_l15_triage_response(&raw.to_string(), sig, false, "mock", 1, Decimal::ZERO, 1)
        };
        let rec = parse(&sig);
        assert_eq!(rec.inference, InferenceStatus::UnverifiedInference);
        assert_eq!(rec.quotes[0].status, VerbatimVerified);
        assert!(
            rec.quotes[1..6]
                .iter()
                .all(|q| q.status == NeedsVerification)
        );
        assert_eq!(rec.quotes[6].status, Paraphrase);
        let conn = Connection::open_in_memory()?;
        upsert_signal_triage(&conn, &rec)?;
        assert_eq!(get_signal_triage(&conn, &sig.signal_id)?, Some(rec));
        let mut summary = sig.clone();
        summary.evidence[0].chunk_id = None;
        assert_eq!(parse(&summary).quotes[0].status, NeedsVerification);
        sig.evidence[0].ticker = "OTHER".into();
        assert_eq!(parse(&sig).quotes[0].status, NeedsVerification);
        let (prompt, _) = compose_l15_triage_prompt(&sig, None, None);
        assert!(!prompt.contains(exact));
        Ok(())
    }

    #[tokio::test]
    async fn run_l15_circle_triage_enforces_q2_q3_and_q9_quotas() {
        let ws = TempWorkspace::new("triage_e2e");
        seed_watchlist_and_journal(
            &ws.paths,
            vec![
                sample_company("COST", Bucket::Core, "0000909832"),
                sample_company("VRSN", Bucket::Watch, "0001014473"),
                sample_company("INTC", Bucket::TooHard, "0000050863"),
            ],
        );

        let lake = LakeDb::open(&ws.paths).unwrap();
        lake.ensure_l1_schema(&ws.paths).unwrap();
        lake.ensure_l2_schema().unwrap();
        ensure_proactive_schema(&lake.conn).unwrap();

        let signals = vec![
            sample_signal("sig-cost", "COST", SignalKind::RedFlag),
            sample_signal("sig-vrsn", "VRSN", SignalKind::Strike),
            sample_signal("sig-intc", "INTC", SignalKind::RedFlag),
            sample_signal("sig-nvda", "NVDA", SignalKind::Discovery),
        ];
        lake.upsert_signals(&signals).unwrap();

        let backend = mock_sequence_backend(vec![
            r#"{"verdict":"noise","headline":"Routine filing","rationale":"No thesis impact","matched_metrics":[],"suggested_metrics":["Renewal rate < 90%"],"quotes":[]}"#,
            r#"{"verdict":"falsification_alert","headline":"Margin thesis alert","rationale":"Gross margin dropped 450 bps","matched_metrics":["Premortem"],"suggested_metrics":[],"quotes":[]}"#,
        ]);

        let summary = run_l15_circle_triage_with_backend(
            &ws.paths,
            &lake,
            10,
            false,
            Some((backend, "mock-model".to_owned())),
        )
        .await
        .unwrap();

        // Only COST (Core/IN) and VRSN (Watch) are evaluated; INTC (TooHard) and NVDA (non-Circle) stay at 0 LLM tokens.
        assert_eq!(summary.evaluated, 2);
        assert_eq!(summary.skipped_outside_circle, 2);
        assert_eq!(summary.noise_count, 1);
        assert_eq!(summary.falsification_alert_count, 1);
        assert!(summary.tokens_used > 0);

        // Q3: Noise verdict NEVER deletes/archives signals, and FalsificationAlert NEVER triggers Deep Research.
        let inbox_after = lake.list_inbox_signals(None, None, 20).unwrap();
        assert_eq!(inbox_after.len(), 4);
        assert!(
            inbox_after
                .iter()
                .all(|row| row.status == SignalStatus::Unread)
        );
        assert!(lake.list_research_runs(None, 10).unwrap().is_empty());

        // Re-running skips already-triaged signals.
        let rerun = run_l15_circle_triage_with_backend(
            &ws.paths,
            &lake,
            10,
            false,
            Some((mock_sequence_backend(vec![]), "mock-model".to_owned())),
        )
        .await
        .unwrap();
        assert_eq!(rerun.evaluated, 0);
        assert_eq!(rerun.skipped_already_triaged, 2);
        assert_eq!(rerun.tokens_used, 0);

        // Daily quota blocking enforces 0 additional LLM tokens.
        lake.upsert_signals(&[sample_signal("sig-cost-2", "COST", SignalKind::RedFlag)])
            .unwrap();
        let tight_cfg = BudgetConfig {
            daily_triage_quota: 2,
            ..BudgetConfig::default()
        };
        budget::save_budget_config(&ws.paths, &tight_cfg).unwrap();
        let blocked = run_l15_circle_triage_with_backend(
            &ws.paths,
            &lake,
            10,
            false,
            Some((mock_sequence_backend(vec![]), "mock-model".to_owned())),
        )
        .await
        .unwrap();
        assert_eq!(blocked.evaluated, 0);
        assert_eq!(blocked.skipped_budget_or_quota, 1);
        assert!(blocked.budget_reason.is_some());
    }

    fn quiet_circle(tag: &str) -> Result<(TempWorkspace, LakeDb)> {
        let ws = TempWorkspace::new(tag);
        seed_watchlist_and_journal(
            &ws.paths,
            vec![sample_company("COST", Bucket::Core, "0000909832")],
        );
        seed_financials_and_price(&ws.paths, "COST", "0000909832", 500);
        let lake = LakeDb::open(&ws.paths)?;
        lake.ensure_l1_schema(&ws.paths)?;
        ensure_proactive_schema(&lake.conn)?;
        Ok((ws, lake))
    }

    fn discovery_triage(sig: &SignalInboxRow, raw: &str) -> SignalTriageRecord {
        parse_l15_triage_response(raw, sig, false, "mock", 1, Decimal::ZERO, store::now_ms())
    }

    #[tokio::test]
    async fn pending_discovery_blocks_quiet_briefing_until_resolved() -> Result<()> {
        let (ws, lake) = quiet_circle("pending")?;
        let sig = sample_signal("pending", "COST", SignalKind::Discovery);
        lake.upsert_signals(std::slice::from_ref(&sig))?;
        let mut rec = discovery_triage(&sig, "broken");
        assert_eq!(rec.verdict, TriageVerdict::NeedsVerification);
        lake.upsert_signal_triage(&rec)?;
        let (period, lang) = (BriefingPeriod::Daily, UiLang::En);
        let build = || {
            let backend = Some(mock_sequence_backend(vec!["No Fat Pitches · Stay Patient"]));
            generate_and_save_briefing_with_backend(&ws.paths, &lake, period, lang, true, backend)
        };
        let b = build().await?;
        assert!(
            b.strike_radar.is_empty() && b.filing_deltas.is_empty() && b.watchdog_hits.is_empty()
        );
        assert!(!b.is_quiet);
        assert_eq!(b.pending_verification_count, 1);
        assert!(b.headline.contains("Pending verification (1)"));
        assert!(b.executive_summary.is_none());
        assert!(!b.headline.contains("No Fat Pitches"));
        rec.created_at_ms = 1;
        lake.upsert_signal_triage(&rec)?;
        assert!(!build().await?.is_quiet);
        lake.upsert_signal_triage(&discovery_triage(&sig, r#"{"verdict":"noise"}"#))?;
        let resolved = build().await?;
        assert_eq!(resolved.pending_verification_count, 0);
        assert!(resolved.is_quiet);
        Ok(())
    }

    #[tokio::test]
    async fn calm_briefing_quiet_uses_zero_tokens_and_active_summarizes_once() {
        let (ws, lake) = quiet_circle("briefing_e2e").unwrap();
        let generate = |period, lang, reply| {
            let backend = Some(mock_sequence_backend(vec![reply]));
            generate_and_save_briefing_with_backend(&ws.paths, &lake, period, lang, true, backend)
        };
        let quiet_briefing = generate(BriefingPeriod::Daily, UiLang::En, "unexpected")
            .await
            .unwrap();
        assert!(quiet_briefing.is_quiet);
        assert_eq!(quiet_briefing.headline, "No Fat Pitches · Stay Patient");
        assert!(quiet_briefing.executive_summary.is_none());
        assert_eq!(quiet_briefing.summary_tokens_used, 0);

        // Now move COST into Strike Zone ($15/share) + add recent filing event + Watchdog Material hit.
        seed_financials_and_price(&ws.paths, "COST", "0000909832", 15);
        let now = store::now_ms();
        lake.upsert_events(&[LakeEventRow {
            event_id: "ev-cost-8k".to_owned(),
            source: "sec".to_owned(),
            cik: Some("0000909832".to_owned()),
            ticker: Some("COST".to_owned()),
            event_type: "8-K".to_owned(),
            occurred_at_ms: now,
            filing_date: Some("2026-11-26".to_owned()),
            title: "COST 8-K".to_owned(),
            summary: "Membership fee adjustment disclosed.".to_owned(),
            url: "https://sec.gov/cost-8k".to_owned(),
            metadata_json: "{}".to_owned(),
            processed_mask: 0,
        }])
        .unwrap();
        let sig = sample_signal("sig-cost-mat", "COST", SignalKind::Discovery);
        let rec = discovery_triage(&sig, r#"{"verdict":"material"}"#);
        upsert_signal_triage(&lake.conn, &rec).unwrap();

        let reply = "COST entered the strike zone with an 8-K fee disclosure.";
        let active_briefing = generate(BriefingPeriod::Daily, UiLang::En, reply)
            .await
            .unwrap();
        assert!(!active_briefing.is_quiet);
        assert_eq!(active_briefing.strike_radar.len(), 1);
        assert!(active_briefing.strike_radar[0].in_strike_zone);
        assert_eq!(active_briefing.filing_deltas.len(), 1);
        assert_eq!(active_briefing.watchdog_hits.len(), 1);
        assert!(active_briefing.executive_summary.is_some());
        assert!(active_briefing.summary_tokens_used > 0);
        assert_eq!(lake.count_briefing_summaries_today(now).unwrap(), 1);

        // Second run same day hits daily_briefing_summary_quota = 1 and uses 0 extra LLM tokens.
        let quota_limited = generate(BriefingPeriod::Weekly, UiLang::Zh, "unexpected")
            .await
            .unwrap();
        assert!(!quota_limited.is_quiet);
        assert!(quota_limited.executive_summary.is_none());
        assert_eq!(quota_limited.summary_tokens_used, 0);

        // Moving COST to WATCH at the same discount keeps it in strike_radar as a Watchlist
        // Discount, while `in_strike_zone` MUST become false (only IN / Bucket::Core qualifies).
        seed_watchlist_and_journal(
            &ws.paths,
            vec![sample_company("COST", Bucket::Watch, "0000909832")],
        );
        let watch_briefing =
            generate_and_save_briefing(&ws.paths, &lake, BriefingPeriod::Daily, UiLang::En, false)
                .await
                .unwrap();
        assert_eq!(watch_briefing.strike_radar.len(), 1);
        assert_eq!(watch_briefing.strike_radar[0].bucket, Bucket::Watch);
        assert!(!watch_briefing.strike_radar[0].in_strike_zone);
    }
}

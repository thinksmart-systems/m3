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

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use anyhow::Result;
use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::alan_client::{M3AlanBackend, M3WorkstreamKind, run_m3_single_turn};
use crate::alan_companion::{InferenceStatus, TextStatus};
use crate::alan_connection;
use crate::i18n::UiLang;
use crate::lake::LakeDb;
use crate::model::{Bucket, serde_decimal, serde_decimal_opt};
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

mod briefing;
mod storage;
#[cfg(test)]
mod tests;
mod triage;

pub use briefing::{
    build_deterministic_briefing, generate_and_save_briefing, generate_and_save_briefing_blocking,
    generate_and_save_briefing_with_backend,
};
pub use storage::{
    count_briefing_summaries_since, count_triages_since, ensure_proactive_schema,
    get_signal_triage, has_proactive_tables, latest_circle_briefing, list_circle_briefings,
    list_signal_triages, monthly_proactive_usage, upsert_circle_briefing, upsert_signal_triage,
};
pub use triage::{
    compose_l15_triage_prompt, is_proactive_triage_eligible, parse_l15_triage_response,
    run_l15_circle_triage, run_l15_circle_triage_blocking, run_l15_circle_triage_with_backend,
};

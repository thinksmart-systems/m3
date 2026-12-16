//! Per-company, per-source, per-period check coverage ledger for P4 "Today" (`workbench/today_coverage.json`).
//!
//! Global sync timestamps cannot prove that every scoped company was checked. This module
//! persists per-`(ticker, source)` coverage entries atomically under protected `workbench/`
//! with cross-process file locking and symlink guards so `TodayQuietState::AllQuietVerified`
//! is earned honestly only when every scoped company has fresh `Complete` coverage.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::domain_types::Ticker;
use crate::store::{WorkspacePaths, now_ms, read_json, write_json_atomic};

/// Current schema version for persisted `workbench/today_coverage.json`.
pub const TODAY_COVERAGE_SCHEMA_VERSION: u32 = 1;
/// Protected filename under `workbench/` storing durable per-company check coverage.
pub const TODAY_COVERAGE_FILENAME: &str = "today_coverage.json";

static TODAY_COVERAGE_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();

/// Data source whose check coverage is tracked per company.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageSource {
    SecFilingEvents,
    DailyPrice,
}

impl CoverageSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SecFilingEvents => "sec_filing_events",
            Self::DailyPrice => "daily_price",
        }
    }
}

impl fmt::Display for CoverageSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CoverageSource {
    type Err = anyhow::Error;

    fn from_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sec_filing_events" | "sec-filing-events" | "filings" => Ok(Self::SecFilingEvents),
            "daily_price" | "daily-price" | "price" => Ok(Self::DailyPrice),
            other => {
                bail!("invalid coverage source `{other}`; expected sec_filing_events|daily_price")
            }
        }
    }
}

/// Outcome of checking a single `(ticker, source)` through a given date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompanyCoverageStatus {
    Complete,
    PartialFailure { reason: String },
}

/// Durable coverage record for one `(ticker, source)` pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanySourceCoverage {
    pub ticker: String,
    pub source: CoverageSource,
    /// Calendar date (`YYYY-MM-DD`) through which this source was checked.
    pub checked_through_date: String,
    /// Wall-clock timestamp (epoch ms) when this check completed.
    pub checked_at_ms: u64,
    pub status: CompanyCoverageStatus,
    /// Wall-clock timestamp (epoch ms) of the last `Complete` check for this `(ticker, source)`.
    /// Preserved across subsequent `PartialFailure` recordings so retry/offline errors never erase
    /// the last verified timestamp.
    #[serde(default)]
    pub last_success_ms: Option<u64>,
    /// Calendar date (`YYYY-MM-DD`) of the last `Complete` check for this `(ticker, source)`.
    #[serde(default)]
    pub last_success_through_date: Option<String>,
}

impl CompanySourceCoverage {
    /// Constructs a coverage entry; `record_company_coverage` populates or preserves
    /// `last_success_ms` and `last_success_through_date` atomically under the coverage lock.
    pub fn new(
        ticker: impl Into<String>,
        source: CoverageSource,
        checked_through_date: impl Into<String>,
        checked_at_ms: u64,
        status: CompanyCoverageStatus,
    ) -> Self {
        Self {
            ticker: ticker.into(),
            source,
            checked_through_date: checked_through_date.into(),
            checked_at_ms,
            status,
            last_success_ms: None,
            last_success_through_date: None,
        }
    }
}

/// Durable per-company, per-source coverage ledger persisted at `workbench/today_coverage.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodayCoverageLedger {
    pub schema_version: u32,
    #[serde(default)]
    pub entries: BTreeMap<String, CompanySourceCoverage>,
}

impl Default for TodayCoverageLedger {
    fn default() -> Self {
        Self {
            schema_version: TODAY_COVERAGE_SCHEMA_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

/// Exact missing, stale, or failed coverage gap for a single `(ticker, source)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyCoverageGap {
    pub ticker: String,
    pub source: CoverageSource,
    pub reason: String,
}

/// Structured per-company coverage summary surfaced in [`super::TodayReviewQueue`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CompanyCoverageSummary {
    pub checked_tickers: Vec<String>,
    pub missing_or_failed_tickers: Vec<CompanyCoverageGap>,
}

/// Returns the protected path `workbench/today_coverage.json`.
pub fn today_coverage_path(paths: &WorkspacePaths) -> PathBuf {
    paths.workbench_dir.join(TODAY_COVERAGE_FILENAME)
}

fn coverage_key(ticker: &str, source: CoverageSource) -> String {
    format!("{ticker}:{}", source.as_str())
}

fn ensure_not_symlink(path: &std::path::Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink(),
                "refusing to access symlinked coverage path `{}`",
                path.display()
            );
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("inspect `{}`", path.display())),
    }
}

fn with_coverage_lock<T>(paths: &WorkspacePaths, op: impl FnOnce() -> Result<T>) -> Result<T> {
    let _guard = TODAY_COVERAGE_MUTEX
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure_not_symlink(&paths.workbench_dir)?;
    fs::create_dir_all(&paths.workbench_dir)
        .with_context(|| format!("create workbench dir `{}`", paths.workbench_dir.display()))?;
    let lock_path = paths.workbench_dir.join(".today_coverage.lock");
    ensure_not_symlink(&lock_path)?;
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open coverage lock `{}`", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("lock coverage ledger `{}`", lock_path.display()))?;
    let res = op();
    let _ = lock_file.unlock();
    res
}

/// Loads the durable per-company coverage ledger strictly read-only.
pub fn load_company_coverage(paths: &WorkspacePaths) -> Result<TodayCoverageLedger> {
    let path = today_coverage_path(paths);
    ensure_not_symlink(&paths.workbench_dir)?;
    ensure_not_symlink(&path)?;
    if !path.exists() {
        return Ok(TodayCoverageLedger::default());
    }
    let ledger: TodayCoverageLedger = read_json(&path)?;
    ensure!(
        ledger.schema_version == TODAY_COVERAGE_SCHEMA_VERSION,
        "unsupported today_coverage schema_version {} in `{}` (expected {})",
        ledger.schema_version,
        path.display(),
        TODAY_COVERAGE_SCHEMA_VERSION
    );
    Ok(ledger)
}

/// Records or updates one `(ticker, source)` coverage entry atomically under
/// `workbench/today_coverage.json`.
pub fn record_company_coverage(
    paths: &WorkspacePaths,
    mut entry: CompanySourceCoverage,
) -> Result<CompanySourceCoverage> {
    let canonical = Ticker::parse(&entry.ticker).map_err(anyhow::Error::from)?;
    entry.ticker = canonical.as_str().to_owned();

    let date_trimmed = entry.checked_through_date.trim();
    NaiveDate::parse_from_str(date_trimmed, "%Y-%m-%d").with_context(|| {
        format!("invalid checked_through_date `{date_trimmed}`; expected YYYY-MM-DD")
    })?;
    entry.checked_through_date = date_trimmed.to_owned();

    if entry.checked_at_ms == 0 {
        entry.checked_at_ms = now_ms();
    }
    if let CompanyCoverageStatus::PartialFailure { ref mut reason } = entry.status {
        let trimmed = reason.trim().to_owned();
        ensure!(
            !trimmed.is_empty(),
            "partial_failure coverage status requires a non-empty reason"
        );
        *reason = trimmed;
    }

    with_coverage_lock(paths, || {
        let mut ledger = load_company_coverage(paths)?;
        let key = coverage_key(&entry.ticker, entry.source);
        match &entry.status {
            CompanyCoverageStatus::Complete => {
                entry.last_success_ms = Some(entry.checked_at_ms);
                entry.last_success_through_date = Some(entry.checked_through_date.clone());
            }
            CompanyCoverageStatus::PartialFailure { .. } => {
                let prior = ledger.entries.get(&key);
                entry.last_success_ms = prior.and_then(|p| {
                    p.last_success_ms.or_else(|| {
                        (p.status == CompanyCoverageStatus::Complete).then_some(p.checked_at_ms)
                    })
                });
                entry.last_success_through_date = prior.and_then(|p| {
                    p.last_success_through_date.clone().or_else(|| {
                        (p.status == CompanyCoverageStatus::Complete)
                            .then(|| p.checked_through_date.clone())
                    })
                });
            }
        }
        ledger.entries.insert(key, entry.clone());
        let path = today_coverage_path(paths);
        write_json_atomic(&path, &ledger)?;
        Ok(entry)
    })
}

/// Evaluates per-company, per-source coverage for all `scoped_tickers` against `ledger`.
///
/// Every scoped ticker requires fresh `Complete` `SecFilingEvents` coverage; tickers in
/// `active_plan_tickers` additionally require fresh `Complete` `DailyPrice` coverage.
/// Returns `(summary, latest_sec_ms, latest_price_ms)`.
pub(super) fn evaluate_company_coverage(
    ledger: &TodayCoverageLedger,
    scoped_tickers: &BTreeSet<String>,
    active_plan_tickers: &BTreeSet<String>,
    now_ms_val: u64,
    stale_after_ms: u64,
) -> (CompanyCoverageSummary, Option<u64>, Option<u64>) {
    let mut checked_tickers = Vec::new();
    let mut missing_or_failed_tickers = Vec::new();
    let mut latest_sec_ms: Option<u64> = None;
    let mut latest_price_ms: Option<u64> = None;

    for ticker in scoped_tickers {
        let mut required_sources = vec![CoverageSource::SecFilingEvents];
        if active_plan_tickers.contains(ticker) {
            required_sources.push(CoverageSource::DailyPrice);
        }

        let mut ticker_complete = true;
        for source in required_sources {
            let key = coverage_key(ticker, source);
            match ledger.entries.get(&key) {
                None => {
                    ticker_complete = false;
                    missing_or_failed_tickers.push(CompanyCoverageGap {
                        ticker: ticker.clone(),
                        source,
                        reason: format!("{} not yet checked", source.as_str()),
                    });
                }
                Some(entry) => match &entry.status {
                    CompanyCoverageStatus::PartialFailure { reason } => {
                        ticker_complete = false;
                        missing_or_failed_tickers.push(CompanyCoverageGap {
                            ticker: ticker.clone(),
                            source,
                            reason: reason.clone(),
                        });
                    }
                    CompanyCoverageStatus::Complete => {
                        let age = now_ms_val.saturating_sub(entry.checked_at_ms);
                        let period_gap = period_staleness_reason(
                            &entry.checked_through_date,
                            now_ms_val,
                            stale_after_ms,
                        );
                        if age > stale_after_ms {
                            ticker_complete = false;
                            missing_or_failed_tickers.push(CompanyCoverageGap {
                                ticker: ticker.clone(),
                                source,
                                reason: format!(
                                    "{} check through {} is stale",
                                    source.as_str(),
                                    entry.checked_through_date
                                ),
                            });
                        } else if let Some(period_reason) = period_gap {
                            ticker_complete = false;
                            missing_or_failed_tickers.push(CompanyCoverageGap {
                                ticker: ticker.clone(),
                                source,
                                reason: format!("{} {period_reason}", source.as_str()),
                            });
                        } else {
                            match source {
                                CoverageSource::SecFilingEvents => {
                                    latest_sec_ms =
                                        Some(latest_sec_ms.map_or(entry.checked_at_ms, |m| {
                                            m.max(entry.checked_at_ms)
                                        }));
                                }
                                CoverageSource::DailyPrice => {
                                    latest_price_ms =
                                        Some(latest_price_ms.map_or(entry.checked_at_ms, |m| {
                                            m.max(entry.checked_at_ms)
                                        }));
                                }
                            }
                        }
                    }
                },
            }
        }

        if ticker_complete {
            checked_tickers.push(ticker.clone());
        }
    }

    (
        CompanyCoverageSummary {
            checked_tickers,
            missing_or_failed_tickers,
        },
        latest_sec_ms,
        latest_price_ms,
    )
}

/// Formats an epoch millisecond timestamp as a UTC `YYYY-MM-DD` coverage date string.
pub fn coverage_date_for_ms(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "1970-01-01".to_owned())
}

fn period_staleness_reason(
    checked_through_date: &str,
    now_ms_val: u64,
    stale_after_ms: u64,
) -> Option<String> {
    let Ok(through) = NaiveDate::parse_from_str(checked_through_date.trim(), "%Y-%m-%d") else {
        return Some(format!(
            "has invalid checked_through_date `{checked_through_date}`"
        ));
    };
    let now_i64 = i64::try_from(now_ms_val).ok()?;
    let now_utc = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now_i64)?;
    let review_date = now_utc.date_naive();
    let max_lag_days = i64::try_from((stale_after_ms / 86_400_000).max(1)).unwrap_or(7);
    let lag_days = review_date.signed_duration_since(through).num_days();
    if lag_days > max_lag_days {
        return Some(format!(
            "checked_through_date {through} lags review date {review_date} by {lag_days}d (max {max_lag_days}d)"
        ));
    }
    None
}

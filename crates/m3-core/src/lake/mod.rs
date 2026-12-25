mod parquet;
mod query;
mod quotes_watchlist;
mod row_codec;
mod schema;
mod sec_replace;
pub mod types;
mod universe_exact;

#[cfg(test)]
mod tests;

pub use types::*;

pub(crate) use quotes_watchlist::reconcile_preserved_warnings_json;
pub(crate) use row_codec::{escape_sql_literal, read_universe_row, round_for_sql};
use universe_exact::{UniverseExactDecimals, decode_universe_exact_bytes, encode_universe_exact};

use crate::{model::ValuationAssumptions, store::WorkspacePaths};
use anyhow::{Context, Result};
use duckdb::{AccessMode, Config, Connection, OptionalExt, params};
use std::fs;

pub(crate) fn valuation_assumptions_digest(a: &ValuationAssumptions) -> String {
    let ov = a
        .strike_price_override
        .map(|d| d.normalize().to_string())
        .unwrap_or_default();
    let canonical = format!(
        "{}|{}|{}|{}|{}",
        a.multiple_low.normalize(),
        a.multiple_high.normalize(),
        a.target_return_pct.normalize(),
        a.expected_growth_pct.normalize(),
        ov
    );
    crate::edgar::hex_digest(canonical.as_bytes())
}

pub(crate) fn is_issuer_coverage_regression(
    prev_years: usize,
    prev_has_ttm: bool,
    prev_latest_filing_end: Option<&str>,
    new_years: usize,
    new_has_ttm: bool,
    new_latest_filing_end: Option<&str>,
) -> bool {
    if prev_years == 0 {
        return false;
    }
    if new_years == 0 || new_years < prev_years {
        return true;
    }
    if let (Some(prev_end), Some(new_end)) = (prev_latest_filing_end, new_latest_filing_end)
        && new_end < prev_end
    {
        return true;
    }
    if prev_has_ttm
        && !new_has_ttm
        && let (Some(prev_end), Some(new_end)) = (prev_latest_filing_end, new_latest_filing_end)
        && new_end <= prev_end
    {
        return true;
    }
    if prev_has_ttm && !new_has_ttm && new_latest_filing_end.is_none() {
        return true;
    }
    false
}

pub(super) fn strike_freshness_bounds(as_of_ms: u64) -> (String, u64, u64) {
    let as_of_secs = (as_of_ms / 1000) as i64;
    let cutoff_secs = as_of_secs - (STRIKE_SIGNAL_MAX_AGE_DAYS + 1) * 86_400;
    let cutoff_date = crate::market::civil_iso_from_unix_secs(cutoff_secs);
    let cutoff_mkt_ms = as_of_ms.saturating_sub((STRIKE_SIGNAL_MAX_AGE_DAYS as u64) * 86_400_000);
    let max_mkt_ms = as_of_ms.saturating_add(STRIKE_SIGNAL_MAX_FUTURE_SKEW_MS);
    (cutoff_date, cutoff_mkt_ms, max_mkt_ms)
}

pub(super) fn strike_zone_fresh_sql_predicate() -> &'static str {
    "in_price_pool = TRUE
     AND latest_price IS NOT NULL
     AND strike_price IS NOT NULL
     AND distance_to_strike_pct IS NOT NULL
     AND distance_to_strike_pct <= ?
     AND quote_market_time_ms IS NOT NULL
     AND quote_market_time_ms >= ?
     AND quote_market_time_ms <= ?
     AND EXISTS (
         SELECT 1 FROM prices_daily pd
         WHERE UPPER(pd.symbol) = UPPER(universe_snapshot.ticker)
           AND pd.market_time_ms = universe_snapshot.quote_market_time_ms
           AND pd.trade_date >= ?
           AND pd.market_time_ms >= ?
           AND pd.market_time_ms <= ?
     )"
}

pub(crate) struct ReadSnapshotTx<'a> {
    conn: &'a Connection,
}

impl<'a> ReadSnapshotTx<'a> {
    pub(crate) fn begin(conn: &'a Connection) -> Result<Self> {
        conn.execute_batch("BEGIN TRANSACTION;")?;
        Ok(Self { conn })
    }
}

impl Drop for ReadSnapshotTx<'_> {
    fn drop(&mut self) {
        let _ = self.conn.execute_batch("ROLLBACK;");
    }
}

pub struct LakeDb {
    pub(crate) conn: Connection,
    pub(crate) paths: WorkspacePaths,
}

pub(crate) const UNIVERSE_SELECT_COLS: &str = "
    ticker, cik, name, exchange, sic, sic_description, is_financial,
    latest_filing_end, years_of_data, quality_score, in_price_pool, in_watchlist,
    bucket_opt, latest_price, strike_price, distance_to_strike_pct,
    strict_fcf_yield_pct, roic_5y_avg_pct, roic_5y_stddev_pct,
    gross_margin_5y_avg_pct, gross_margin_5y_stddev_pct, share_change_3y_pct,
    sbc_to_ocf_pct, net_debt_to_oe, strict_owner_earnings,
    warnings_count, warnings_json, raw_sha256, exact_decimals_json
";

/// Stable error code emitted when `m3.duckdb` cannot be opened due to a cross-process write lock.
pub const DUCKDB_LOCKED_ERROR_CODE: &str = "DUCKDB_LOCKED";

const DUCKDB_LOCK_RETRY_BACKOFF_MS: [u64; 4] = [50, 150, 300, 500];

/// Structured error returned when `m3.duckdb` remains locked after bounded backoff retries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuckDbLockError {
    pub path: std::path::PathBuf,
    pub detail: String,
}

impl DuckDbLockError {
    /// Stable error code (`DUCKDB_LOCKED`).
    pub const fn code(&self) -> &'static str {
        DUCKDB_LOCKED_ERROR_CODE
    }

    /// Actionable remediation for CLI / MCP callers encountering DuckDB write-lock contention.
    pub fn remediation(&self) -> String {
        "Another process (such as M3.app or an active `m3 universe sync`) holds the exclusive DuckDB write lock on m3.duckdb. Retry shortly or wait for the concurrent writer to finish.".to_owned()
    }
}

impl std::fmt::Display for DuckDbLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: m3.duckdb at {} is locked by another process ({}). Remediation: {}",
            self.code(),
            self.path.display(),
            self.detail,
            self.remediation()
        )
    }
}

impl std::error::Error for DuckDbLockError {}

/// Returns `true` when a DuckDB open error string indicates cross-process file lock contention.
pub fn is_duckdb_lock_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("conflicting lock is held")
        || lower.contains("could not set lock on file")
        || lower.contains("io error: could not set lock")
}

fn open_connection_with_lock_retry(
    db_path: &std::path::Path,
    read_only: bool,
) -> Result<Connection> {
    let mut attempt = 0usize;
    loop {
        let mut cfg = Config::default().with("threads", "2")?;
        if read_only {
            cfg = cfg.access_mode(AccessMode::ReadOnly)?;
        }
        match Connection::open_with_flags(db_path, cfg) {
            Ok(conn) => return Ok(conn),
            Err(err) => {
                let detail = err.to_string();
                if is_duckdb_lock_error(&detail) {
                    if let Some(&delay_ms) = DUCKDB_LOCK_RETRY_BACKOFF_MS.get(attempt) {
                        attempt += 1;
                        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                        continue;
                    }
                    return Err(anyhow::Error::new(DuckDbLockError {
                        path: db_path.to_path_buf(),
                        detail,
                    }));
                }
                let mode = if read_only { " read-only" } else { "" };
                return Err(err).with_context(|| {
                    format!("failed to open DuckDB{mode} at {}", db_path.display())
                });
            }
        }
    }
}

impl LakeDb {
    #[tracing::instrument(skip(paths))]
    pub fn open(paths: &WorkspacePaths) -> Result<Self> {
        let db_path = paths.lake_db_path();
        if let Ok(meta) = std::fs::symlink_metadata(&db_path)
            && meta.file_type().is_symlink()
            && !db_path.exists()
        {
            anyhow::bail!(
                "refusing to open or create DuckDB through dangling symlink at {}",
                db_path.display()
            );
        }
        fs::create_dir_all(paths.lake_dir())?;
        fs::create_dir_all(paths.lake_parquet_dir())?;
        fs::create_dir_all(paths.lake_raw_sec_dir())?;
        let conn = open_connection_with_lock_retry(&db_path, false)?;
        let db = Self {
            conn,
            paths: paths.clone(),
        };
        db.ensure_schema(paths)?;
        crate::durable_research::sync_on_lake_open(paths, &db.conn)?;
        Ok(db)
    }

    pub fn open_read_only_if_exists(paths: &WorkspacePaths) -> Result<Option<Self>> {
        let db_path = paths.lake_db_path();
        match std::fs::symlink_metadata(&db_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() && !db_path.exists() {
                    anyhow::bail!(
                        "refusing to open DuckDB through dangling symlink at {}",
                        db_path.display()
                    );
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("failed to inspect DuckDB at {}", db_path.display()));
            }
        }
        let conn = open_connection_with_lock_retry(&db_path, true)?;
        Ok(Some(Self {
            conn,
            paths: paths.clone(),
        }))
    }

    /// Opens an existing `m3.duckdb` with an exclusive read-write handle (without creating one if
    /// missing) so cache cleanup refuses to unlink files while another process holds a live handle.
    pub(crate) fn open_exclusive_for_cleanup(paths: &WorkspacePaths) -> Result<Option<Self>> {
        let db_path = paths.lake_db_path();
        match std::fs::symlink_metadata(&db_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() && !db_path.exists() {
                    anyhow::bail!(
                        "refusing to clean DuckDB through dangling symlink at {}",
                        db_path.display()
                    );
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("failed to inspect DuckDB at {}", db_path.display()));
            }
        }
        let conn = open_connection_with_lock_retry(&db_path, false)?;
        Ok(Some(Self {
            conn,
            paths: paths.clone(),
        }))
    }

    pub(crate) fn open_existing_for_pre_sync(paths: &WorkspacePaths) -> Result<Option<Self>> {
        let Some(ro_db) = Self::open_read_only_if_exists(paths)? else {
            return Ok(None);
        };
        if ro_db.needs_schema_migration()? {
            drop(ro_db);
            let db_path = paths.lake_db_path();
            anyhow::ensure!(
                db_path.exists(),
                "existing DuckDB lakehouse {} disappeared before schema migration",
                db_path.display()
            );
            return Ok(Some(Self::open(paths)?));
        }
        Ok(Some(ro_db))
    }

    pub fn read_watermark(&self, source_key: &str) -> Result<Option<SyncWatermark>> {
        let mut stmt = self.conn.prepare(
            "SELECT source_key, cursor, etag, last_modified, synced_at_ms
             FROM sync_watermarks
             WHERE source_key = ?",
        )?;
        stmt.query_row([source_key], |row| {
            Ok(SyncWatermark {
                source_key: row.get(0)?,
                cursor: row.get(1)?,
                etag: row.get(2)?,
                last_modified: row.get(3)?,
                synced_at_ms: row.get(4)?,
            })
        })
        .optional()
        .context("failed to read sync_watermark")
    }

    pub fn write_watermark(&self, wm: &SyncWatermark) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO sync_watermarks
                 (source_key, cursor, etag, last_modified, synced_at_ms)
                 VALUES (?, ?, ?, ?, ?)",
                params![
                    wm.source_key,
                    wm.cursor,
                    wm.etag,
                    wm.last_modified,
                    wm.synced_at_ms
                ],
            )
            .with_context(|| format!("failed to write sync_watermark '{}'", wm.source_key))?;
        Ok(())
    }

    pub(crate) fn read_sec_input_generation(&self) -> Result<Option<String>> {
        match self
            .conn
            .query_row(
                "SELECT cursor FROM sync_watermarks WHERE source_key = ?",
                [WM_SEC_INPUT_GEN],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .context("read sec_input_generation watermark")?
        {
            None => Ok(None),
            Some(None) => {
                anyhow::bail!("committed DuckDB sec_input_generation watermark row has NULL cursor")
            }
            Some(Some(raw)) => {
                let trimmed = raw.trim();
                anyhow::ensure!(
                    !trimmed.is_empty(),
                    "committed DuckDB sec_input_generation watermark row has blank cursor"
                );
                Ok(Some(trimmed.to_owned()))
            }
        }
    }

    pub(crate) fn lookup_company_ticker_by_cik(&self, cik: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT ticker FROM companies WHERE cik = ? AND is_active = TRUE LIMIT 1",
                [cik],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|opt| {
                opt.map(|t| t.trim().to_ascii_uppercase())
                    .filter(|t| !t.is_empty())
            })
            .context("lookup canonical ticker by cik in DuckDB")
    }
}

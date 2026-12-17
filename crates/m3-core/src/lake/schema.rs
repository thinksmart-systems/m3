use super::{
    LakeDb, escape_sql_literal,
    row_codec::{money_dec, opt_money_dec},
};
use crate::store::WorkspacePaths;
use anyhow::{Context, Result};
use duckdb::{OptionalExt, params};
use rust_decimal::Decimal;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

impl LakeDb {
    pub(crate) fn needs_schema_migration(&self) -> Result<bool> {
        let required_tables = [
            "sync_watermarks",
            "companies",
            "facts_annual",
            "facts_ttm",
            "prices_daily",
            "universe_snapshot",
        ];
        let mut table_stmt = self
            .conn
            .prepare("SELECT table_name FROM information_schema.tables")?;
        let existing_tables: HashSet<String> = table_stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<HashSet<String>, _>>()?;
        if required_tables
            .iter()
            .any(|t| !existing_tables.contains(*t))
        {
            return Ok(true);
        }

        let required_cols: [(&str, &[&str]); 2] = [
            (
                "facts_ttm",
                &[
                    "exact_decimals_json",
                    "latest_quarter_label",
                    "latest_quarter_ocf",
                    "latest_quarter_capex",
                ],
            ),
            (
                "universe_snapshot",
                &[
                    "exact_decimals_json",
                    "quote_market_time_ms",
                    "extractor_version",
                    "assumptions_digest",
                    "quote_fetched_at_ms",
                    "assumptions_rev",
                ],
            ),
        ];
        let mut col_stmt = self
            .conn
            .prepare("SELECT column_name FROM information_schema.columns WHERE table_name = ?")?;
        for (table, cols) in required_cols {
            let existing_cols: HashSet<String> = col_stmt
                .query_map([table], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<HashSet<String>, _>>()?;
            if cols.iter().any(|c| !existing_cols.contains(*c)) {
                return Ok(true);
            }
        }
        if !crate::proactive::has_proactive_tables(&self.conn)? {
            return Ok(true);
        }
        Ok(false)
    }

    pub fn ensure_schema(&self, paths: &WorkspacePaths) -> Result<()> {
        self.conn
            .execute_batch(
                "
            CREATE TABLE IF NOT EXISTS sync_watermarks (
                source_key VARCHAR PRIMARY KEY,
                cursor VARCHAR,
                etag VARCHAR,
                last_modified VARCHAR,
                synced_at_ms UBIGINT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS companies (
                cik VARCHAR PRIMARY KEY,
                ticker VARCHAR NOT NULL,
                name VARCHAR NOT NULL,
                exchange VARCHAR NOT NULL,
                sic INTEGER,
                sic_description VARCHAR,
                is_financial BOOLEAN NOT NULL,
                is_active BOOLEAN NOT NULL
            );

            CREATE TABLE IF NOT EXISTS facts_annual (
                cik VARCHAR NOT NULL,
                ticker VARCHAR NOT NULL,
                fiscal_year INTEGER NOT NULL,
                label VARCHAR NOT NULL,
                period_end VARCHAR NOT NULL,
                filed VARCHAR,
                revenue DECIMAL(38, 6) NOT NULL,
                gross_profit DECIMAL(38, 6) NOT NULL,
                gross_margin_pct DECIMAL(38, 10),
                ebit DECIMAL(38, 6) NOT NULL,
                nopat DECIMAL(38, 6),
                invested_capital DECIMAL(38, 6),
                roic_pct DECIMAL(38, 10),
                roic_note VARCHAR,
                roic_total_capital_pct DECIMAL(38, 10),
                ocf DECIMAL(38, 6) NOT NULL,
                capex DECIMAL(38, 6) NOT NULL,
                fcf DECIMAL(38, 6) NOT NULL,
                sbc DECIMAL(38, 6),
                strict_owner_earnings DECIMAL(38, 6),
                sbc_to_ocf_pct DECIMAL(38, 10),
                buybacks DECIMAL(38, 6),
                cash_and_st DECIMAL(38, 6),
                total_debt DECIMAL(38, 6),
                net_debt DECIMAL(38, 6),
                equity DECIMAL(38, 6) NOT NULL,
                diluted_shares DECIMAL(38, 6) NOT NULL,
                ending_shares DECIMAL(38, 6) NOT NULL,
                raw_sha256 VARCHAR NOT NULL,
                provenance_json VARCHAR NOT NULL,
                exact_decimals_json VARCHAR NOT NULL,
                PRIMARY KEY (cik, fiscal_year, period_end)
            );

            CREATE TABLE IF NOT EXISTS facts_ttm (
                cik VARCHAR PRIMARY KEY,
                ticker VARCHAR NOT NULL,
                label VARCHAR NOT NULL,
                period_end VARCHAR NOT NULL,
                revenue DECIMAL(38, 6) NOT NULL,
                gross_profit DECIMAL(38, 6) NOT NULL,
                gross_margin_pct DECIMAL(38, 10),
                ebit DECIMAL(38, 6) NOT NULL,
                nopat DECIMAL(38, 6),
                invested_capital DECIMAL(38, 6),
                roic_pct DECIMAL(38, 10),
                roic_note VARCHAR,
                roic_total_capital_pct DECIMAL(38, 10),
                ocf DECIMAL(38, 6) NOT NULL,
                capex DECIMAL(38, 6) NOT NULL,
                fcf DECIMAL(38, 6) NOT NULL,
                sbc DECIMAL(38, 6),
                strict_owner_earnings DECIMAL(38, 6),
                sbc_to_ocf_pct DECIMAL(38, 10),
                buybacks DECIMAL(38, 6),
                cash_and_st DECIMAL(38, 6),
                total_debt DECIMAL(38, 6),
                net_debt DECIMAL(38, 6),
                equity DECIMAL(38, 6) NOT NULL,
                diluted_shares DECIMAL(38, 6) NOT NULL,
                ytd_period_label VARCHAR NOT NULL,
                ytd_start VARCHAR NOT NULL,
                ytd_end VARCHAR NOT NULL,
                ytd_revenue DECIMAL(38, 6),
                ytd_ocf DECIMAL(38, 6),
                ytd_capex DECIMAL(38, 6),
                ytd_sbc DECIMAL(38, 6),
                ytd_buybacks DECIMAL(38, 6),
                raw_sha256 VARCHAR NOT NULL,
                provenance_json VARCHAR NOT NULL,
                exact_decimals_json VARCHAR NOT NULL,
                latest_quarter_label VARCHAR,
                latest_quarter_ocf DECIMAL(38, 6),
                latest_quarter_capex DECIMAL(38, 6)
            );

            ALTER TABLE facts_ttm ADD COLUMN IF NOT EXISTS exact_decimals_json VARCHAR DEFAULT '';
            ALTER TABLE facts_ttm ADD COLUMN IF NOT EXISTS latest_quarter_label VARCHAR;
            ALTER TABLE facts_ttm ADD COLUMN IF NOT EXISTS latest_quarter_ocf DECIMAL(38, 6);
            ALTER TABLE facts_ttm ADD COLUMN IF NOT EXISTS latest_quarter_capex DECIMAL(38, 6);

            CREATE TABLE IF NOT EXISTS prices_daily (
                symbol VARCHAR NOT NULL,
                trade_date VARCHAR NOT NULL,
                price DECIMAL(38, 6) NOT NULL,
                previous_close DECIMAL(38, 6),
                currency VARCHAR NOT NULL,
                exchange VARCHAR NOT NULL,
                market_time_ms UBIGINT,
                fetched_at_ms UBIGINT NOT NULL,
                source_url VARCHAR NOT NULL,
                PRIMARY KEY (symbol, trade_date)
            );

            CREATE TABLE IF NOT EXISTS universe_snapshot (
                ticker VARCHAR NOT NULL,
                cik VARCHAR PRIMARY KEY,
                name VARCHAR NOT NULL,
                exchange VARCHAR NOT NULL,
                sic INTEGER,
                sic_description VARCHAR,
                is_financial BOOLEAN NOT NULL,
                latest_filing_end VARCHAR,
                years_of_data INTEGER NOT NULL,
                quality_score DECIMAL(38, 6) NOT NULL,
                in_price_pool BOOLEAN NOT NULL,
                in_watchlist BOOLEAN NOT NULL,
                bucket_opt VARCHAR,
                latest_price DECIMAL(38, 6),
                strike_price DECIMAL(38, 6),
                distance_to_strike_pct DECIMAL(38, 10),
                strict_fcf_yield_pct DECIMAL(38, 10),
                roic_5y_avg_pct DECIMAL(38, 10),
                roic_5y_stddev_pct DECIMAL(38, 10),
                gross_margin_5y_avg_pct DECIMAL(38, 10),
                gross_margin_5y_stddev_pct DECIMAL(38, 10),
                share_change_3y_pct DECIMAL(38, 10),
                sbc_to_ocf_pct DECIMAL(38, 10),
                net_debt_to_oe DECIMAL(38, 10),
                strict_owner_earnings DECIMAL(38, 6),
                warnings_count INTEGER NOT NULL,
                warnings_json VARCHAR NOT NULL,
                raw_sha256 VARCHAR,
                exact_decimals_json VARCHAR NOT NULL,
                quote_market_time_ms UBIGINT,
                extractor_version INTEGER,
                assumptions_digest VARCHAR,
                quote_fetched_at_ms UBIGINT,
                assumptions_rev UBIGINT
            );
            ",
            )
            .context("failed to initialize DuckDB schema")?;

        self.migrate_nullable_columns()?;
        self.reconcile_prices_daily_trade_dates()?;
        self.refresh_parquet_views(paths)?;
        self.ensure_l1_schema(paths)?;
        self.ensure_l2_schema()?;
        crate::proactive::ensure_proactive_schema(&self.conn)?;
        Ok(())
    }

    pub(super) fn refresh_parquet_views(&self, paths: &WorkspacePaths) -> Result<()> {
        let parquet_dir = paths.lake_parquet_dir();
        let manifest_files: HashMap<String, PathBuf> = Self::read_parquet_manifest(paths)
            .ok()
            .flatten()
            .map(|m| {
                m.files
                    .into_iter()
                    .filter_map(|e| {
                        let rel = if !e.rel_path.is_empty() {
                            parquet_dir.join(&e.rel_path)
                        } else if !m.generation_dir.is_empty() {
                            parquet_dir.join(&m.generation_dir).join(&e.file)
                        } else {
                            parquet_dir.join(&e.file)
                        };
                        rel.exists().then_some((e.file, rel))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let pairs = [
            ("v_companies", "companies.parquet", "companies"),
            ("v_facts_annual", "facts_annual.parquet", "facts_annual"),
            ("v_facts_ttm", "facts_ttm.parquet", "facts_ttm"),
            ("v_prices_daily", "prices_daily.parquet", "prices_daily"),
        ];
        for (view, file_name, table) in pairs {
            let candidate = manifest_files
                .get(file_name)
                .cloned()
                .unwrap_or_else(|| parquet_dir.join(file_name));
            let sql = if candidate.exists() {
                let escaped = escape_sql_literal(&candidate.to_string_lossy());
                format!("CREATE OR REPLACE VIEW {view} AS SELECT * FROM read_parquet('{escaped}');")
            } else {
                format!("CREATE OR REPLACE VIEW {view} AS SELECT * FROM {table};")
            };
            self.conn
                .execute_batch(&sql)
                .with_context(|| format!("failed to refresh view {view}"))?;
        }
        Ok(())
    }

    fn migrate_nullable_columns(&self) -> Result<()> {
        let targets: [(&str, &[&str]); 2] = [
            (
                "facts_annual",
                &[
                    "nopat",
                    "invested_capital",
                    "sbc",
                    "strict_owner_earnings",
                    "buybacks",
                    "cash_and_st",
                    "total_debt",
                    "net_debt",
                ],
            ),
            (
                "facts_ttm",
                &[
                    "nopat",
                    "invested_capital",
                    "sbc",
                    "strict_owner_earnings",
                    "buybacks",
                    "cash_and_st",
                    "total_debt",
                    "net_debt",
                    "ytd_revenue",
                    "ytd_ocf",
                    "ytd_capex",
                    "ytd_sbc",
                    "ytd_buybacks",
                ],
            ),
        ];
        for (table, cols) in targets {
            let mut stmt = self.conn.prepare(
                "SELECT column_name
                 FROM information_schema.columns
                 WHERE table_name = ? AND is_nullable = 'NO'",
            )?;
            let not_null_cols: HashSet<String> = stmt
                .query_map([table], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<HashSet<String>, _>>()?;
            for col in cols {
                if not_null_cols.contains(*col) {
                    self.conn
                        .execute_batch(&format!(
                            "ALTER TABLE {table} ALTER COLUMN {col} DROP NOT NULL;"
                        ))
                        .with_context(|| format!("drop NOT NULL on {table}.{col}"))?;
                }
            }
        }
        self.conn
            .execute_batch(
                "ALTER TABLE universe_snapshot ADD COLUMN IF NOT EXISTS quote_market_time_ms UBIGINT;
                 ALTER TABLE universe_snapshot ADD COLUMN IF NOT EXISTS extractor_version INTEGER;
                 ALTER TABLE universe_snapshot ADD COLUMN IF NOT EXISTS assumptions_digest VARCHAR;
                 ALTER TABLE universe_snapshot ADD COLUMN IF NOT EXISTS quote_fetched_at_ms UBIGINT;
                 ALTER TABLE universe_snapshot ADD COLUMN IF NOT EXISTS assumptions_rev UBIGINT;",
            )
            .context("add universe_snapshot migration columns")?;
        Ok(())
    }

    fn reconcile_prices_daily_trade_dates(&self) -> Result<()> {
        struct StoredPriceRow {
            symbol: String,
            trade_date: String,
            price: Decimal,
            previous_close: Option<Decimal>,
            currency: String,
            exchange: String,
            market_time_ms: u64,
            fetched_at_ms: u64,
            source_url: String,
        }

        let mut affected_originals: Vec<(String, String)> = Vec::new();
        let mut staged_winners: HashMap<(String, String), StoredPriceRow> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT symbol, trade_date, price, previous_close, currency, exchange, market_time_ms, fetched_at_ms, source_url
                 FROM prices_daily
                 WHERE market_time_ms IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(StoredPriceRow {
                    symbol: row.get(0)?,
                    trade_date: row.get(1)?,
                    price: row.get(2)?,
                    previous_close: row.get(3)?,
                    currency: row.get(4)?,
                    exchange: row.get(5)?,
                    market_time_ms: row.get(6)?,
                    fetched_at_ms: row.get(7)?,
                    source_url: row.get(8)?,
                })
            })?;
            for r in rows {
                let row = r?;
                if let Some(canonical_date) = crate::market::trade_date_from_symbol_and_market_time(
                    &row.symbol,
                    Some(row.market_time_ms),
                ) && canonical_date != row.trade_date
                {
                    affected_originals.push((row.symbol.clone(), row.trade_date.clone()));
                    let key = (row.symbol.clone(), canonical_date);
                    match staged_winners.get(&key) {
                        Some(prev)
                            if (prev.market_time_ms, prev.fetched_at_ms)
                                > (row.market_time_ms, row.fetched_at_ms) => {}
                        _ => {
                            staged_winners.insert(key, row);
                        }
                    }
                }
            }
        }
        if affected_originals.is_empty() {
            return Ok(());
        }

        self.conn.execute_batch("BEGIN TRANSACTION;")?;
        let res = (|| -> Result<()> {
            let mut del_stmt = self
                .conn
                .prepare("DELETE FROM prices_daily WHERE symbol = ? AND trade_date = ?")?;
            for (symbol, orig_date) in &affected_originals {
                del_stmt.execute(params![symbol, orig_date])?;
            }

            let mut existing_stmt = self.conn.prepare(
                "SELECT market_time_ms, fetched_at_ms
                 FROM prices_daily
                 WHERE symbol = ? AND trade_date = ?",
            )?;
            let mut upsert_stmt = self.conn.prepare(
                "INSERT OR REPLACE INTO prices_daily
                 (symbol, trade_date, price, previous_close, currency, exchange, market_time_ms, fetched_at_ms, source_url)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?;
            for ((symbol, canonical_date), row) in staged_winners {
                let existing: Option<(Option<u64>, u64)> = existing_stmt
                    .query_row(params![symbol, canonical_date], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })
                    .optional()?;
                let keep_incoming = match existing {
                    Some((ex_mkt, ex_fetch)) => {
                        (row.market_time_ms, row.fetched_at_ms) >= (ex_mkt.unwrap_or(0), ex_fetch)
                    }
                    None => true,
                };
                if keep_incoming {
                    upsert_stmt.execute(params![
                        symbol,
                        canonical_date,
                        money_dec(row.price),
                        opt_money_dec(row.previous_close),
                        row.currency,
                        row.exchange,
                        row.market_time_ms,
                        row.fetched_at_ms,
                        row.source_url
                    ])?;
                }
            }
            Ok(())
        })();
        match res {
            Ok(()) => {
                self.conn.execute_batch("COMMIT;")?;
                Ok(())
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK;");
                Err(err)
            }
        }
    }
}

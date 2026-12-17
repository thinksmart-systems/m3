use super::{
    LakeAnnualRow, LakeDb, LakePriceDailyRow, PriceSyncCommit, QuoteSnapshotUpdate, SyncWatermark,
    TtmExactDecimals, UNIVERSE_SELECT_COLS, UniverseExactDecimals, UniverseRow, WM_ASSUMPTIONS_REV,
    WM_SEC_GENERATION, decode_universe_exact_bytes, encode_universe_exact,
    row_codec::{
        annual_to_metric_row, bucket_to_str, money_dec, opt_money_dec, opt_ratio_dec,
        read_annual_row, read_ttm_metric_row, read_universe_row,
    },
    valuation_assumptions_digest,
};
use crate::{
    calculator,
    model::{AnnualMetricRow, Bucket, FieldProvenance, ValuationAssumptions, WarningFlag},
    store::{self, WorkspacePaths},
};
use anyhow::{Context, Result, ensure};
use duckdb::{Connection, OptionalExt, params};
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};

impl LakeDb {
    pub fn refresh_watchlist_flags(&self, paths: &WorkspacePaths) -> Result<()> {
        if !paths.watchlist_path().exists() {
            return Ok(());
        }
        let wl = store::load_watchlist(paths).with_context(|| {
            format!(
                "load watchlist at {} (refusing to wipe watchlist flags on unreadable file)",
                paths.watchlist_path().display()
            )
        })?;
        self.conn.execute_batch("BEGIN TRANSACTION;")?;
        let res = refresh_watchlist_flags_on_conn(&self.conn, &wl);
        match res {
            Ok(_) => {
                self.conn.execute_batch("COMMIT;")?;
                Ok(())
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK;");
                Err(err)
            }
        }
    }

    pub(crate) fn reconcile_watchlist_and_pool(
        &mut self,
        wl: &crate::model::WatchlistFile,
        prices_top: usize,
        as_of_ms: u64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        reconcile_watchlist_and_pool_on_conn(&tx, wl, prices_top, as_of_ms)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn sync_watchlist_and_upsert_prices(
        &mut self,
        paths: &WorkspacePaths,
        fetched_watchlist: Option<&crate::model::WatchlistFile>,
        prices_top: usize,
        commit: &PriceSyncCommit<'_>,
    ) -> Result<()> {
        let disk_watchlist = if paths.watchlist_path().exists() {
            Some(store::load_watchlist(paths).with_context(|| {
                format!(
                    "load watchlist at {} during atomic price commit",
                    paths.watchlist_path().display()
                )
            })?)
        } else {
            None
        };
        let tx = self.conn.transaction()?;
        let mut effective_revs = commit.expected_assumptions_revs.clone();
        if let Some(ref wl) = disk_watchlist {
            let bumped =
                reconcile_watchlist_and_pool_on_conn(&tx, wl, prices_top, store::now_ms())?;
            if fetched_watchlist == Some(wl) {
                for (cik, new_rev) in bumped {
                    effective_revs.insert(cik, new_rev);
                }
            } else if !bumped.is_empty() {
                let mut live_digests: HashMap<String, String> = HashMap::new();
                {
                    let mut stmt = tx
                        .prepare("SELECT cik, assumptions_digest FROM universe_snapshot WHERE assumptions_digest IS NOT NULL")?;
                    let rows = stmt
                        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                    for r in rows {
                        let (cik, dig) = r?;
                        live_digests.insert(cik, dig);
                    }
                }
                for (cik, new_rev) in bumped {
                    if let (Some(live_dig), Some(exp_dig)) = (
                        live_digests.get(&cik),
                        commit.expected_assumptions_digests.get(&cik),
                    ) && live_dig == exp_dig
                    {
                        effective_revs.insert(cik, new_rev);
                    }
                }
            }
        } else {
            let empty_wl = empty_watchlist_file();
            reconcile_watchlist_and_pool_on_conn(&tx, &empty_wl, prices_top, store::now_ms())?;
        }
        upsert_prices_and_update_snapshot_on_conn(
            &tx,
            commit.prices,
            commit.updated_rows,
            commit.expected_assumptions_digests,
            &effective_revs,
            commit.watermarks,
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_prices_and_update_snapshot(
        &mut self,
        prices: &[LakePriceDailyRow],
        updated_rows: &[QuoteSnapshotUpdate],
        watermarks: &[SyncWatermark],
    ) -> Result<()> {
        let empty = HashMap::new();
        self.upsert_prices_and_update_snapshot_with_assumptions(
            prices,
            updated_rows,
            &empty,
            watermarks,
        )
    }

    pub fn upsert_prices_and_update_snapshot_with_assumptions(
        &mut self,
        prices: &[LakePriceDailyRow],
        updated_rows: &[QuoteSnapshotUpdate],
        expected_assumptions_digests: &HashMap<String, String>,
        watermarks: &[SyncWatermark],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        upsert_prices_and_update_snapshot_on_conn(
            &tx,
            prices,
            updated_rows,
            expected_assumptions_digests,
            &HashMap::new(),
            watermarks,
        )?;
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn sync_price_pool_flags(&mut self, pool_ciks: &HashSet<String>) -> Result<()> {
        self.sync_price_pool_flags_checked(pool_ciks, None)
    }

    pub(crate) fn sync_price_pool_flags_checked(
        &mut self,
        pool_ciks: &HashSet<String>,
        expected_sec_gen: Option<Option<(u64, u64)>>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        if let Some(expected_gen) = expected_sec_gen {
            let live_gen = read_sec_generation_on_conn(&tx)?;
            ensure!(
                live_gen == expected_gen,
                "SEC lakehouse generation advanced concurrently from {expected_gen:?} to {live_gen:?}; aborting stale price pool update"
            );
        }
        sync_price_pool_flags_on_conn(&tx, pool_ciks)?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn empty_watchlist_file() -> crate::model::WatchlistFile {
    crate::model::WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".to_owned(),
        default_target_return_pct: Decimal::from(10),
        companies: Vec::new(),
    }
}

pub(super) fn is_valid_quote_candidate(
    ticker: &str,
    price: Decimal,
    mkt_ms: Option<u64>,
    fetch_ms: Option<u64>,
    as_of_ms: u64,
) -> bool {
    let Some(mkt) = mkt_ms else {
        return false;
    };
    if price <= Decimal::ZERO {
        return false;
    }
    let snap = crate::model::PriceSnapshot {
        schema_version: 1,
        symbol: ticker.to_owned(),
        price,
        previous_close: None,
        currency: "USD".to_owned(),
        exchange: String::new(),
        market_time_ms: Some(mkt),
        fetched_at_ms: fetch_ms.unwrap_or(mkt),
        source_url: String::new(),
    };
    crate::market::validate_quote_session(&snap, as_of_ms).is_ok()
}

pub(super) fn load_all_universe_rows_on_conn(conn: &Connection) -> Result<Vec<UniverseRow>> {
    let sql = format!(
        "SELECT {UNIVERSE_SELECT_COLS} FROM universe_snapshot ORDER BY quality_score DESC, ticker ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], read_universe_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub(super) fn sync_price_pool_flags_on_conn(
    conn: &Connection,
    pool_ciks: &HashSet<String>,
) -> Result<()> {
    conn.execute("UPDATE universe_snapshot SET in_price_pool = FALSE", [])?;
    let mut stmt =
        conn.prepare("UPDATE universe_snapshot SET in_price_pool = TRUE WHERE cik = ?")?;
    for cik in pool_ciks {
        stmt.execute([cik])?;
    }

    // Clear stale quote fields on former pool members so strike screening never surfaces stale quotes.
    let mut stale_rows: Vec<(String, Option<Decimal>, String)> = Vec::new();
    {
        let mut select_stale = conn.prepare(
            "SELECT cik, strike_price, exact_decimals_json
             FROM universe_snapshot
             WHERE in_price_pool = FALSE
               AND (latest_price IS NOT NULL
                 OR distance_to_strike_pct IS NOT NULL
                 OR strict_fcf_yield_pct IS NOT NULL
                 OR quote_market_time_ms IS NOT NULL
                 OR quote_fetched_at_ms IS NOT NULL)",
        )?;
        let rows = select_stale.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        for r in rows {
            stale_rows.push(r?);
        }
    }
    if !stale_rows.is_empty() {
        let mut clear_stmt = conn.prepare(
            "UPDATE universe_snapshot
             SET latest_price = NULL,
                 distance_to_strike_pct = NULL,
                 strict_fcf_yield_pct = NULL,
                 quote_market_time_ms = NULL,
                 quote_fetched_at_ms = NULL,
                 exact_decimals_json = ?
             WHERE cik = ?",
        )?;
        for (cik, strike_sql, exact_json) in stale_rows {
            let strike_val = decode_universe_exact_bytes(exact_json.as_bytes())
                .and_then(|ex| ex.strike_price)
                .or(strike_sql);
            let patched =
                patch_universe_quote_exact(&exact_json, None, strike_val, None, None, None)?;
            clear_stmt.execute(params![patched, cik])?;
        }
    }
    Ok(())
}

pub(super) fn reconcile_watchlist_and_pool_on_conn(
    conn: &Connection,
    wl: &crate::model::WatchlistFile,
    prices_top: usize,
    as_of_ms: u64,
) -> Result<HashMap<String, u64>> {
    let bumped = refresh_watchlist_flags_on_conn(conn, wl)?;
    let mut rows = load_all_universe_rows_on_conn(conn)?;
    crate::universe::assign_scheme1_quality_pool(&mut rows, prices_top, as_of_ms);
    let pool_ciks: HashSet<String> = rows
        .into_iter()
        .filter(|r| r.in_price_pool)
        .map(|r| r.cik)
        .collect();
    sync_price_pool_flags_on_conn(conn, &pool_ciks)?;
    Ok(bumped)
}

pub(super) fn default_valuation_assumptions() -> ValuationAssumptions {
    ValuationAssumptions {
        multiple_low: Decimal::from(18),
        multiple_high: Decimal::from(22),
        target_return_pct: Decimal::from(10),
        expected_growth_pct: Decimal::from(8),
        strike_price_override: None,
    }
}

pub(super) fn read_sec_generation_on_conn(conn: &Connection) -> Result<Option<(u64, u64)>> {
    let row: Option<(Option<String>, u64)> = conn
        .query_row(
            "SELECT cursor, synced_at_ms FROM sync_watermarks WHERE source_key = ?",
            [WM_SEC_GENERATION],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((cursor_opt, synced_at_ms)) = row else {
        return Ok(None);
    };
    let seq = cursor_opt
        .as_deref()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Ok(Some((seq, synced_at_ms)))
}

pub(super) fn read_assumptions_revision_on_conn(conn: &Connection) -> Result<u64> {
    let cursor_opt: Option<Option<String>> = conn
        .query_row(
            "SELECT cursor FROM sync_watermarks WHERE source_key = ?",
            [WM_ASSUMPTIONS_REV],
            |r| r.get(0),
        )
        .optional()?;
    Ok(cursor_opt
        .flatten()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0))
}

pub(super) fn write_assumptions_revision_on_conn(
    conn: &Connection,
    rev: u64,
    synced_at_ms: u64,
) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO sync_watermarks
         (source_key, cursor, etag, last_modified, synced_at_ms)
         VALUES (?, ?, NULL, NULL, ?)",
        params![WM_ASSUMPTIONS_REV, rev.to_string(), synced_at_ms],
    )?;
    Ok(())
}

pub(super) fn get_annual_rows_by_cik_on_conn(
    conn: &Connection,
    cik: &str,
) -> Result<Vec<LakeAnnualRow>> {
    let mut stmt = conn.prepare(
        "SELECT
            cik, ticker, fiscal_year, label, period_end, filed,
            revenue, gross_profit, gross_margin_pct, ebit, nopat, invested_capital,
            roic_pct, roic_note, roic_total_capital_pct, ocf, capex, fcf, sbc,
            strict_owner_earnings, sbc_to_ocf_pct, buybacks, cash_and_st, total_debt,
            net_debt, equity, diluted_shares, ending_shares, raw_sha256,
            provenance_json, exact_decimals_json
         FROM facts_annual
         WHERE cik = ?
         ORDER BY fiscal_year ASC, period_end ASC",
    )?;
    let rows = stmt.query_map([cik], read_annual_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub(super) struct RetainedRebuildTarget<'a> {
    pub(super) cik: &'a str,
    pub(super) ticker: &'a str,
    pub(super) name: &'a str,
    pub(super) exchange: &'a str,
    pub(super) sic: Option<u32>,
    pub(super) sic_description: Option<&'a str>,
    pub(super) in_price_pool: bool,
    pub(super) wl_entry: Option<&'a crate::model::CompanyEntry>,
    pub(super) cached_price: Option<&'a crate::model::PriceSnapshot>,
    pub(super) is_non_common_listing: bool,
    pub(super) now_ms: u64,
}

pub(super) fn rebuild_universe_row_from_retained_conn(
    conn: &Connection,
    target: &RetainedRebuildTarget<'_>,
) -> Result<Option<UniverseRow>> {
    let annuals = get_annual_rows_by_cik_on_conn(conn, target.cik)?;
    if annuals.is_empty() {
        return Ok(None);
    }
    let annual_bases: Vec<calculator::AnnualReportBasis> = annuals
        .iter()
        .map(|a| {
            let provenance: Vec<FieldProvenance> =
                serde_json::from_str(&a.provenance_json).unwrap_or_default();
            let ending_shares = a.ending_shares;
            calculator::AnnualReportBasis {
                row: annual_to_metric_row(a.clone()),
                ending_shares,
                provenance,
            }
        })
        .collect();

    let mut ttm_stmt = conn.prepare(
        "SELECT
            cik, label, period_end,
            revenue, gross_profit, gross_margin_pct, ebit, nopat, invested_capital,
            roic_pct, roic_note, roic_total_capital_pct, ocf, capex, fcf, sbc,
            strict_owner_earnings, sbc_to_ocf_pct, buybacks, cash_and_st, total_debt,
            net_debt, equity, diluted_shares, exact_decimals_json, provenance_json,
            ytd_period_label, ytd_start, ytd_end, ytd_revenue, ytd_ocf, ytd_capex,
            ytd_sbc, ytd_buybacks, raw_sha256,
            latest_quarter_label, latest_quarter_ocf, latest_quarter_capex
         FROM facts_ttm
         WHERE cik = ?",
    )?;
    let mut ttm_raw_sha: Option<String> = None;
    let ttm_basis: Option<calculator::TtmReportBasis> = ttm_stmt
        .query_row([target.cik], |row| {
            let (_, metric, provenance_json) = read_ttm_metric_row(row)?;
            let provenance: Vec<FieldProvenance> =
                serde_json::from_str(&provenance_json).unwrap_or_default();
            let exact_json: String = row.get(24)?;
            let exact_opt: Option<TtmExactDecimals> = (!exact_json.is_empty())
                .then(|| serde_json::from_str(&exact_json).ok())
                .flatten();
            let sql_ytd_revenue: Option<Decimal> = row.get(29)?;
            let sql_ytd_ocf: Option<Decimal> = row.get(30)?;
            let sql_ytd_capex: Option<Decimal> = row.get(31)?;
            let sql_ytd_sbc: Option<Decimal> = row.get(32)?;
            let sql_ytd_buybacks: Option<Decimal> = row.get(33)?;
            let sql_q_label: Option<String> = row.get(35)?;
            let sql_q_ocf: Option<Decimal> = row.get(36)?;
            let sql_q_capex: Option<Decimal> = row.get(37)?;
            let ytd = crate::model::YtdPeriodFinancials {
                period_label: row.get(26)?,
                start: row.get(27)?,
                end: row.get(28)?,
                filed: None,
                revenue: exact_opt
                    .as_ref()
                    .and_then(|ex| ex.ytd_revenue)
                    .or(sql_ytd_revenue),
                ocf: exact_opt.as_ref().and_then(|ex| ex.ytd_ocf).or(sql_ytd_ocf),
                capex: exact_opt
                    .as_ref()
                    .and_then(|ex| ex.ytd_capex)
                    .or(sql_ytd_capex),
                sbc: exact_opt.as_ref().and_then(|ex| ex.ytd_sbc).or(sql_ytd_sbc),
                buybacks: exact_opt
                    .as_ref()
                    .and_then(|ex| ex.ytd_buybacks)
                    .or(sql_ytd_buybacks),
                latest_quarter_label: exact_opt
                    .as_ref()
                    .and_then(|ex| ex.latest_quarter_label.clone())
                    .or(sql_q_label),
                latest_quarter_ocf: exact_opt
                    .as_ref()
                    .and_then(|ex| ex.latest_quarter_ocf)
                    .or(sql_q_ocf),
                latest_quarter_capex: exact_opt
                    .as_ref()
                    .and_then(|ex| ex.latest_quarter_capex)
                    .or(sql_q_capex),
                latest_quarter_sbc: None,
                latest_quarter_buybacks: None,
            };
            let sha: String = row.get(34)?;
            Ok((
                calculator::TtmReportBasis {
                    row: metric,
                    ending_shares: None,
                    provenance,
                    latest_ytd: ytd,
                },
                sha,
            ))
        })
        .optional()?
        .map(|(basis, sha)| {
            ttm_raw_sha = Some(sha);
            basis
        });

    let raw_sha256 = ttm_raw_sha.or_else(|| annuals.last().map(|a| a.raw_sha256.clone()));
    let inputs = calculator::MetricReportInputs {
        raw_sha256,
        annuals: annual_bases,
        ttm: ttm_basis,
    };

    let company = match target.wl_entry {
        Some(wl) => {
            let mut c = wl.clone();
            c.ticker = target.ticker.to_owned();
            c.name = target.name.to_owned();
            c.cik = Some(target.cik.to_owned());
            c
        }
        None => crate::model::CompanyEntry {
            ticker: target.ticker.to_owned(),
            name: target.name.to_owned(),
            bucket: Bucket::Watch,
            source: crate::model::DataSource::SecEdgar,
            cik: Some(target.cik.to_owned()),
            currency: "USD".to_owned(),
            circle: "US Equity".to_owned(),
            too_hard_reason: None,
            assumptions: default_valuation_assumptions(),
        },
    };
    let report = calculator::build_report_from_metrics(
        &company,
        &inputs,
        target.cached_price,
        target.now_ms,
    );
    let latest_prov: &[FieldProvenance] = inputs
        .ttm
        .as_ref()
        .map(|t| t.provenance.as_slice())
        .or_else(|| inputs.annuals.last().map(|a| a.provenance.as_slice()))
        .unwrap_or(&[]);
    let listed = crate::universe::ListedCompany {
        cik: target.cik.to_owned(),
        ticker: target.ticker.to_owned(),
        name: target.name.to_owned(),
        exchange: target.exchange.to_owned(),
        is_non_common_listing: target.is_non_common_listing,
    };
    let sic_info = (target.sic.is_some() || target.sic_description.is_some()).then(|| {
        crate::universe::SicInfo {
            sic: target.sic,
            sic_description: target.sic_description.map(str::to_owned),
        }
    });
    let mut row = crate::universe::build_parsed_universe_row_with_latest_prov(
        &listed,
        sic_info.as_ref(),
        target.wl_entry,
        latest_prov,
        &report,
        target.now_ms,
    );
    row.in_price_pool = target.in_price_pool;
    Ok(Some(row))
}

pub(super) fn load_latest_valuation_basis_on_conn(
    conn: &Connection,
) -> Result<HashMap<String, (&'static str, AnnualMetricRow, calculator::ValuationGuards)>> {
    let mut map: HashMap<String, (&'static str, AnnualMetricRow, calculator::ValuationGuards)> =
        HashMap::new();

    let mut ann_stmt = conn.prepare(
        "SELECT
            cik, ticker, fiscal_year, label, period_end, filed,
            revenue, gross_profit, gross_margin_pct, ebit, nopat, invested_capital,
            roic_pct, roic_note, roic_total_capital_pct, ocf, capex, fcf, sbc,
            strict_owner_earnings, sbc_to_ocf_pct, buybacks, cash_and_st, total_debt,
            net_debt, equity, diluted_shares, ending_shares, raw_sha256,
            provenance_json, exact_decimals_json
         FROM facts_annual
         QUALIFY ROW_NUMBER() OVER (PARTITION BY cik ORDER BY fiscal_year DESC, period_end DESC) = 1",
    )?;
    let ann_rows = ann_stmt.query_map([], read_annual_row)?;
    for r in ann_rows {
        let a = r?;
        let prov: Vec<FieldProvenance> =
            serde_json::from_str(&a.provenance_json).unwrap_or_default();
        let ending = a.ending_shares;
        let cik = a.cik.clone();
        let ticker = a.ticker.clone();
        let metric = annual_to_metric_row(a);
        let mut guards =
            calculator::guards_from_provenance(&ticker, &prov, metric.diluted_shares, Some(ending));
        guards.cash_available &= metric.cash_and_st.is_some();
        map.insert(cik, ("FY", metric, guards));
    }

    let mut ttm_stmt = conn.prepare(
        "SELECT
            cik, label, period_end,
            revenue, gross_profit, gross_margin_pct, ebit, nopat, invested_capital,
            roic_pct, roic_note, roic_total_capital_pct, ocf, capex, fcf, sbc,
            strict_owner_earnings, sbc_to_ocf_pct, buybacks, cash_and_st, total_debt,
            net_debt, equity, diluted_shares, exact_decimals_json, provenance_json, ticker
         FROM facts_ttm",
    )?;
    let ttm_rows = ttm_stmt.query_map([], |row| {
        let (cik, metric, prov_json) = read_ttm_metric_row(row)?;
        let ticker: String = row.get(26)?;
        Ok((cik, ticker, metric, prov_json))
    })?;
    for r in ttm_rows {
        let (cik, ticker, metric, prov_json) = r?;
        let prov: Vec<FieldProvenance> = serde_json::from_str(&prov_json).unwrap_or_default();
        let mut guards =
            calculator::guards_from_provenance(&ticker, &prov, metric.diluted_shares, None);
        guards.cash_available &= metric.cash_and_st.is_some();
        map.insert(cik, ("TTM", metric, guards));
    }

    Ok(map)
}

pub(super) fn recompute_valuation_fields_for_row(
    ticker: &str,
    basis_opt: Option<&(&'static str, AnnualMetricRow, calculator::ValuationGuards)>,
    latest_price: Option<Decimal>,
    quote_market_time_ms: Option<u64>,
    assumptions: &ValuationAssumptions,
    suppress_per_share: bool,
) -> (Option<Decimal>, Option<Decimal>, Option<Decimal>) {
    if suppress_per_share {
        return (None, None, None);
    }
    let Some((basis_label, metric, guards)) = basis_opt else {
        return (None, None, None);
    };
    let snap_opt = latest_price
        .zip(quote_market_time_ms)
        .map(|(price, mkt_ms)| crate::model::PriceSnapshot {
            schema_version: 1,
            symbol: ticker.to_owned(),
            price,
            previous_close: None,
            currency: "USD".to_owned(),
            exchange: String::new(),
            market_time_ms: Some(mkt_ms),
            fetched_at_ms: mkt_ms,
            source_url: String::new(),
        });
    let val =
        calculator::compute_valuation(basis_label, metric, snap_opt.as_ref(), assumptions, *guards);
    (
        val.strike_price,
        val.distance_to_strike_pct,
        val.strict_fcf_yield_mcap_pct,
    )
}

pub(super) fn refresh_watchlist_flags_on_conn(
    conn: &Connection,
    wl: &crate::model::WatchlistFile,
) -> Result<HashMap<String, u64>> {
    let default_assump = default_valuation_assumptions();
    let default_digest = valuation_assumptions_digest(&default_assump);
    let mut wl_by_cik: HashMap<String, (&crate::model::CompanyEntry, String)> = HashMap::new();
    let mut wl_by_ticker: HashMap<String, (&crate::model::CompanyEntry, String)> = HashMap::new();
    for co in &wl.companies {
        let dig = valuation_assumptions_digest(&co.assumptions);
        if let Some(cik) = co
            .cik
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|c| crate::edgar::normalize_cik(c).ok())
            && (!crate::calculator::is_supplemental_security_ticker(&co.ticker, "")
                || !wl_by_cik.contains_key(&cik))
        {
            wl_by_cik.insert(cik, (co, dig.clone()));
        }
        wl_by_ticker.insert(co.ticker.trim().to_ascii_uppercase(), (co, dig));
    }

    struct LiveWlState {
        cik: String,
        ticker: String,
        in_watchlist: bool,
        bucket_opt: Option<String>,
        assumptions_digest: Option<String>,
        assumptions_rev: u64,
        latest_price: Option<Decimal>,
        quote_market_time_ms: Option<u64>,
        warnings_json: String,
        exact_decimals_json: String,
    }
    let mut current_rows = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT cik, ticker, in_watchlist, bucket_opt, assumptions_digest,
                    COALESCE(assumptions_rev, 0), latest_price, quote_market_time_ms,
                    warnings_json, exact_decimals_json
             FROM universe_snapshot",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(LiveWlState {
                cik: row.get(0)?,
                ticker: row.get(1)?,
                in_watchlist: row.get(2)?,
                bucket_opt: row.get(3)?,
                assumptions_digest: row.get(4)?,
                assumptions_rev: row.get(5)?,
                latest_price: row.get(6)?,
                quote_market_time_ms: row.get(7)?,
                warnings_json: row.get(8)?,
                exact_decimals_json: row.get(9)?,
            })
        })?;
        for r in rows {
            current_rows.push(r?);
        }
    }

    let cur_rev = read_assumptions_revision_on_conn(conn)?;
    let next_rev = cur_rev + 1;
    let mut any_assumptions_changed = false;
    let mut needs_basis_load = false;
    struct WatchlistSyncTarget<'a> {
        row: LiveWlState,
        in_watchlist: bool,
        bucket: Option<&'static str>,
        assumptions: &'a ValuationAssumptions,
        digest: String,
        digest_changed: bool,
    }
    let mut targets: Vec<WatchlistSyncTarget<'_>> = Vec::with_capacity(current_rows.len());

    for row in current_rows {
        let matched = wl_by_ticker
            .get(&row.ticker.to_ascii_uppercase())
            .or_else(|| {
                wl_by_cik.get(&row.cik).filter(|(co, _)| {
                    !crate::calculator::is_supplemental_security_ticker(&co.ticker, &row.ticker)
                })
            });
        let (target_in_wl, target_bucket, target_assump, target_digest) =
            if let Some((co, dig)) = matched {
                (
                    true,
                    Some(bucket_to_str(co.bucket)),
                    &co.assumptions,
                    dig.clone(),
                )
            } else {
                (false, None, &default_assump, default_digest.clone())
            };
        let digest_changed = row.assumptions_digest.as_deref() != Some(target_digest.as_str());
        if digest_changed {
            needs_basis_load = true;
            any_assumptions_changed = true;
        }
        let meta_changed = row.in_watchlist != target_in_wl
            || row.bucket_opt.as_deref() != target_bucket
            || row.assumptions_rev == 0
            || digest_changed;
        if meta_changed {
            targets.push(WatchlistSyncTarget {
                row,
                in_watchlist: target_in_wl,
                bucket: target_bucket,
                assumptions: target_assump,
                digest: target_digest,
                digest_changed,
            });
        }
    }

    let basis_map_opt = if needs_basis_load {
        Some(load_latest_valuation_basis_on_conn(conn)?)
    } else {
        None
    };

    let mut bumped_revs: HashMap<String, u64> = HashMap::new();
    let mut upd_full = conn.prepare(
        "UPDATE universe_snapshot
         SET in_watchlist = ?,
             bucket_opt = ?,
             assumptions_digest = ?,
             assumptions_rev = ?,
             strike_price = ?,
             distance_to_strike_pct = ?,
             strict_fcf_yield_pct = ?,
             exact_decimals_json = ?
         WHERE cik = ?",
    )?;
    let mut upd_flags_only = conn.prepare(
        "UPDATE universe_snapshot
         SET in_watchlist = ?,
             bucket_opt = ?,
             assumptions_digest = COALESCE(assumptions_digest, ?),
             assumptions_rev = CASE WHEN COALESCE(assumptions_rev, 0) = 0 THEN ? ELSE assumptions_rev END
         WHERE cik = ?",
    )?;

    let init_rev = cur_rev.max(1);
    for t in targets {
        if t.digest_changed {
            let exact_opt = decode_universe_exact_bytes(t.row.exact_decimals_json.as_bytes());
            let live_price = exact_opt
                .as_ref()
                .and_then(|ex| ex.latest_price)
                .or(t.row.latest_price);
            let live_mkt = exact_opt
                .as_ref()
                .and_then(|ex| ex.quote_market_time_ms)
                .or(t.row.quote_market_time_ms);
            let suppress_per_share = t.row.warnings_json.contains("\"SHARE_BASIS_MISMATCH\"")
                || crate::calculator::is_share_basis_mismatched(&t.row.ticker, false);
            let basis_opt = basis_map_opt.as_ref().and_then(|m| m.get(&t.row.cik));
            let (next_strike, next_dist, next_yield) = recompute_valuation_fields_for_row(
                &t.row.ticker,
                basis_opt,
                live_price,
                live_mkt,
                t.assumptions,
                suppress_per_share,
            );
            let patched_exact = patch_universe_quote_exact(
                &t.row.exact_decimals_json,
                live_price,
                next_strike,
                next_dist,
                next_yield,
                live_mkt,
            )?;
            upd_full.execute(params![
                t.in_watchlist,
                t.bucket,
                t.digest,
                next_rev,
                opt_money_dec(next_strike),
                opt_ratio_dec(next_dist),
                opt_ratio_dec(next_yield),
                patched_exact,
                t.row.cik
            ])?;
            bumped_revs.insert(t.row.cik, next_rev);
        } else {
            upd_flags_only.execute(params![
                t.in_watchlist,
                t.bucket,
                t.digest,
                init_rev,
                t.row.cik
            ])?;
        }
    }

    if any_assumptions_changed {
        write_assumptions_revision_on_conn(conn, next_rev, store::now_ms())?;
    } else if cur_rev == 0 {
        write_assumptions_revision_on_conn(conn, init_rev, store::now_ms())?;
    }
    Ok(bumped_revs)
}

pub(super) fn upsert_prices_daily_on_conn(
    tx: &Connection,
    prices: &[LakePriceDailyRow],
) -> Result<()> {
    if prices.is_empty() {
        return Ok(());
    }
    let mut latest_existing_stmt = tx.prepare(
        "SELECT COALESCE(market_time_ms, 0), fetched_at_ms
         FROM prices_daily
         WHERE UPPER(symbol) = UPPER(?)
         ORDER BY COALESCE(market_time_ms, 0) DESC, fetched_at_ms DESC, trade_date DESC
         LIMIT 1",
    )?;
    let mut exact_date_stmt = tx.prepare(
        "SELECT market_time_ms, fetched_at_ms
         FROM prices_daily
         WHERE symbol = ? AND trade_date = ?",
    )?;
    let mut stale_date_stmt = tx.prepare(
        "DELETE FROM prices_daily
         WHERE symbol = ? AND market_time_ms IS NOT NULL AND market_time_ms = ? AND trade_date != ?",
    )?;
    let mut price_stmt = tx.prepare(
        "INSERT OR REPLACE INTO prices_daily
         (symbol, trade_date, price, previous_close, currency, exchange, market_time_ms, fetched_at_ms, source_url)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?;

    for p in prices {
        let incoming_ts = (p.market_time_ms.unwrap_or(0), p.fetched_at_ms);
        let latest_existing: (u64, u64) = latest_existing_stmt
            .query_row([&p.symbol], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?
            .unwrap_or((0, 0));
        if p.market_time_ms.is_none() && latest_existing.0 > 0 {
            continue;
        }

        let existing_on_date: Option<(Option<u64>, u64)> = exact_date_stmt
            .query_row(params![p.symbol, p.trade_date], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        if let Some((ex_mkt, ex_fetch)) = existing_on_date
            && incoming_ts < (ex_mkt.unwrap_or(0), ex_fetch)
        {
            continue;
        }

        if let Some(mkt_ms) = p.market_time_ms {
            stale_date_stmt.execute(params![p.symbol, mkt_ms, p.trade_date])?;
        }
        price_stmt.execute(params![
            p.symbol,
            p.trade_date,
            money_dec(p.price),
            opt_money_dec(p.previous_close),
            p.currency,
            p.exchange,
            p.market_time_ms,
            p.fetched_at_ms,
            p.source_url
        ])?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn upsert_prices_and_update_snapshot_on_conn(
    tx: &Connection,
    prices: &[LakePriceDailyRow],
    updated_rows: &[QuoteSnapshotUpdate],
    expected_assumptions_digests: &HashMap<String, String>,
    expected_assumptions_revs: &HashMap<String, u64>,
    watermarks: &[SyncWatermark],
) -> Result<()> {
    upsert_prices_daily_on_conn(tx, prices)?;
    {
        let mut read_live_stmt = tx.prepare(
            "SELECT raw_sha256, exact_decimals_json, ticker, in_price_pool, latest_filing_end,
                    quote_market_time_ms, warnings_json, quote_fetched_at_ms, assumptions_digest,
                    assumptions_rev
             FROM universe_snapshot
             WHERE cik = ?",
        )?;
        let mut read_basis_stmt = tx.prepare(
            "SELECT COALESCE(
                (SELECT period_end FROM facts_ttm WHERE cik = ?),
                (SELECT period_end FROM facts_annual WHERE cik = ? ORDER BY fiscal_year DESC, period_end DESC LIMIT 1)
             )",
        )?;
        let mut read_latest_quote_stmt = tx.prepare(
            "SELECT COALESCE(market_time_ms, 0), fetched_at_ms
             FROM prices_daily
             WHERE UPPER(symbol) = UPPER(?)
             ORDER BY COALESCE(market_time_ms, 0) DESC, fetched_at_ms DESC, trade_date DESC
             LIMIT 1",
        )?;
        let mut snap_stmt = tx.prepare(
            "UPDATE universe_snapshot
             SET latest_price = ?,
                 strike_price = ?,
                 distance_to_strike_pct = ?,
                 strict_fcf_yield_pct = ?,
                 quote_market_time_ms = ?,
                 quote_fetched_at_ms = ?,
                 exact_decimals_json = ?
             WHERE cik = ?",
        )?;
        for u in updated_rows {
            if u.latest_price.is_some() && u.quote_market_time_ms.is_none() {
                continue;
            }
            struct LiveSnapshotGuardRow {
                raw_sha256: Option<String>,
                exact_decimals_json: String,
                ticker: String,
                in_price_pool: bool,
                latest_filing_end: Option<String>,
                quote_market_time_ms: Option<u64>,
                warnings_json: String,
                quote_fetched_at_ms: Option<u64>,
                assumptions_digest: Option<String>,
                assumptions_rev: Option<u64>,
            }
            let live_opt: Option<LiveSnapshotGuardRow> = read_live_stmt
                .query_row([&u.cik], |row| {
                    Ok(LiveSnapshotGuardRow {
                        raw_sha256: row.get(0)?,
                        exact_decimals_json: row.get(1)?,
                        ticker: row.get(2)?,
                        in_price_pool: row.get(3)?,
                        latest_filing_end: row.get(4)?,
                        quote_market_time_ms: row.get(5)?,
                        warnings_json: row.get(6)?,
                        quote_fetched_at_ms: row.get(7)?,
                        assumptions_digest: row.get(8)?,
                        assumptions_rev: row.get(9)?,
                    })
                })
                .optional()?;
            let Some(LiveSnapshotGuardRow {
                raw_sha256: live_sha,
                exact_decimals_json: live_exact_json,
                ticker: live_ticker,
                in_price_pool: live_in_price_pool,
                latest_filing_end: live_filing_end,
                quote_market_time_ms: live_quote_mkt_ms,
                warnings_json: live_warnings_json,
                quote_fetched_at_ms: live_quote_fetch_ms,
                assumptions_digest: live_assumptions_digest,
                assumptions_rev: live_assumptions_rev,
            }) = live_opt
            else {
                continue;
            };
            if !live_in_price_pool {
                continue;
            }
            if u.expected_ticker.trim().is_empty()
                || !live_ticker.eq_ignore_ascii_case(u.expected_ticker.trim())
            {
                continue;
            }
            let live_fetch_ms = live_quote_fetch_ms.unwrap_or(0);
            if let (Some(u_mkt), Some(live_mkt)) = (u.quote_market_time_ms, live_quote_mkt_ms)
                && (u_mkt, u.quote_fetched_at_ms) < (live_mkt, live_fetch_ms)
            {
                continue;
            }
            let latest_stored_ts: (u64, u64) = read_latest_quote_stmt
                .query_row([&live_ticker], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?
                .unwrap_or((0, 0));
            if latest_stored_ts > (0, 0)
                && (u.quote_market_time_ms.unwrap_or(0), u.quote_fetched_at_ms) < latest_stored_ts
            {
                continue;
            }
            if live_sha != u.expected_raw_sha256 {
                continue;
            }
            if u.expected_latest_filing_end.is_some()
                && live_filing_end != u.expected_latest_filing_end
            {
                continue;
            }
            if u.expected_basis_period_end.is_some() {
                let live_basis_end: Option<String> = read_basis_stmt
                    .query_row(params![u.cik, u.cik], |row| row.get(0))
                    .optional()?
                    .flatten();
                if live_basis_end != u.expected_basis_period_end {
                    continue;
                }
            }
            if let Some(exp) = expected_assumptions_digests.get(&u.cik)
                && live_assumptions_digest.as_deref() != Some(exp.as_str())
            {
                continue;
            }
            if let Some(&exp_rev) = expected_assumptions_revs.get(&u.cik)
                && exp_rev > 0
                && live_assumptions_rev != Some(exp_rev)
            {
                continue;
            }

            let suppress_per_share = live_warnings_json.contains("\"SHARE_BASIS_MISMATCH\"")
                || crate::calculator::is_share_basis_mismatched(&live_ticker, false);
            let strike_out = (!suppress_per_share).then_some(u.strike_price).flatten();
            let dist_out = (!suppress_per_share)
                .then_some(u.distance_to_strike_pct)
                .flatten();
            let yield_out = (!suppress_per_share)
                .then_some(u.strict_fcf_yield_pct)
                .flatten();

            let persisted_quote_mkt_ms = u.latest_price.and(u.quote_market_time_ms);
            let persisted_quote_fetch_ms = u.latest_price.map(|_| u.quote_fetched_at_ms);
            let patched_exact_json = patch_universe_quote_exact(
                &live_exact_json,
                u.latest_price,
                strike_out,
                dist_out,
                yield_out,
                persisted_quote_mkt_ms,
            )?;
            snap_stmt.execute(params![
                opt_money_dec(u.latest_price),
                opt_money_dec(strike_out),
                opt_ratio_dec(dist_out),
                opt_ratio_dec(yield_out),
                persisted_quote_mkt_ms,
                persisted_quote_fetch_ms,
                patched_exact_json,
                u.cik
            ])?;
        }
    }
    if !watermarks.is_empty() {
        let mut read_wm_stmt =
            tx.prepare("SELECT cursor, synced_at_ms FROM sync_watermarks WHERE source_key = ?")?;
        let mut wm_stmt = tx.prepare(
            "INSERT OR REPLACE INTO sync_watermarks
             (source_key, cursor, etag, last_modified, synced_at_ms)
             VALUES (?, ?, ?, ?, ?)",
        )?;
        for wm in watermarks {
            let existing: Option<(Option<String>, u64)> = read_wm_stmt
                .query_row([&wm.source_key], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?;
            if let Some((ex_cursor, ex_ms)) = existing {
                let regresses = match (ex_cursor.as_deref(), wm.cursor.as_deref()) {
                    (Some(ec), Some(nc)) => nc < ec || (nc == ec && wm.synced_at_ms < ex_ms),
                    (Some(_), None) => true,
                    _ => wm.synced_at_ms < ex_ms,
                };
                if regresses {
                    continue;
                }
            }
            wm_stmt.execute(params![
                wm.source_key,
                wm.cursor,
                wm.etag,
                wm.last_modified,
                wm.synced_at_ms
            ])?;
        }
    }
    Ok(())
}

pub(crate) fn reconcile_preserved_warnings_json(
    prev_warnings_json: &str,
    incoming_warnings_json: &str,
    ticker: &str,
    ticker_unchanged: bool,
    sic_missing: bool,
) -> (usize, String, bool) {
    let mut warnings: Vec<WarningFlag> =
        serde_json::from_str(prev_warnings_json).unwrap_or_default();
    let incoming: Vec<WarningFlag> =
        serde_json::from_str(incoming_warnings_json).unwrap_or_default();
    let incoming_mismatch_flag = incoming
        .iter()
        .find(|w| w.code == "SHARE_BASIS_MISMATCH")
        .cloned();
    let has_mismatch = incoming_mismatch_flag.is_some()
        || crate::calculator::is_share_basis_mismatched(ticker, false);
    if has_mismatch {
        let replacement = incoming_mismatch_flag.unwrap_or_else(|| WarningFlag {
            code: "SHARE_BASIS_MISMATCH".to_owned(),
            severity: crate::model::WarningSeverity::Amber,
            title: "股本口径与报价类别不一致".to_owned(),
            detail: format!(
                "{ticker} 属于非普通股或与财报稀释股本口径不一致（如 BRK-B），已抑制每股估值"
            ),
        });
        warnings.retain(|w| w.code != "SHARE_BASIS_MISMATCH");
        warnings.push(replacement);
    } else if !ticker_unchanged {
        warnings.retain(|w| w.code != "SHARE_BASIS_MISMATCH");
    }

    if sic_missing {
        if !warnings.iter().any(|w| w.code == "UNCLASSIFIED_SIC")
            && let Some(flag) = incoming
                .iter()
                .find(|w| w.code == "UNCLASSIFIED_SIC")
                .cloned()
        {
            warnings.push(flag);
        }
    } else {
        warnings.retain(|w| w.code != "UNCLASSIFIED_SIC");
    }

    let final_mismatch = warnings.iter().any(|w| w.code == "SHARE_BASIS_MISMATCH");
    let count = warnings.len();
    let json = serde_json::to_string(&warnings).unwrap_or_else(|_| "[]".to_owned());
    (count, json, final_mismatch)
}

pub(super) fn patch_universe_quote_exact(
    existing_json: &str,
    latest_price: Option<Decimal>,
    strike_price: Option<Decimal>,
    distance_to_strike_pct: Option<Decimal>,
    strict_fcf_yield_pct: Option<Decimal>,
    quote_market_time_ms: Option<u64>,
) -> Result<String> {
    if existing_json.trim().is_empty() {
        return Ok(String::new());
    }
    let mut exact: UniverseExactDecimals = decode_universe_exact_bytes(existing_json.as_bytes())
        .context("parse live UniverseExactDecimals")?;
    exact.latest_price = latest_price;
    exact.strike_price = strike_price;
    exact.distance_to_strike_pct = distance_to_strike_pct;
    exact.strict_fcf_yield_pct = strict_fcf_yield_pct;
    exact.quote_market_time_ms = quote_market_time_ms;
    Ok(encode_universe_exact(&exact))
}

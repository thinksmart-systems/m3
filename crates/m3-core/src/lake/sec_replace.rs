use super::{
    AnnualExactDecimals, LakeAnnualRow, LakeCompanyRow, LakeDb, LakePriceDailyRow, LakeTtmRow,
    SEC_LAKE_EXTRACTOR_VERSION_NUM, SecGenerationExpectations, SecSnapshotMeta, SyncWatermark,
    TtmExactDecimals, UniverseRow, WM_SEC_EXTRACTOR_VERSION, WM_SEC_GENERATION,
    decode_universe_exact_bytes, encode_universe_exact, is_issuer_coverage_regression,
    quotes_watchlist::{
        RetainedRebuildTarget, default_valuation_assumptions, empty_watchlist_file,
        is_valid_quote_candidate, load_all_universe_rows_on_conn,
        load_latest_valuation_basis_on_conn, read_assumptions_revision_on_conn,
        read_sec_generation_on_conn, rebuild_universe_row_from_retained_conn,
        recompute_valuation_fields_for_row, reconcile_preserved_warnings_json,
        reconcile_watchlist_and_pool_on_conn, refresh_watchlist_flags_on_conn,
        sync_price_pool_flags_on_conn, upsert_prices_daily_on_conn,
        write_assumptions_revision_on_conn,
    },
    row_codec::{bucket_to_str, money_dec, opt_money_dec, opt_ratio_dec, serialize_universe_exact},
    valuation_assumptions_digest,
};
use crate::{
    calculator,
    model::{Bucket, FieldProvenance},
    store,
};
use anyhow::{Result, ensure};
use duckdb::{OptionalExt, params};
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};

impl LakeDb {
    pub fn replace_sec_lake_data(
        &mut self,
        companies: &[LakeCompanyRow],
        annuals: &[LakeAnnualRow],
        ttms: &[LakeTtmRow],
        snapshot: &[UniverseRow],
    ) -> Result<()> {
        let empty_meta = HashMap::new();
        let empty_quotes = HashMap::new();
        let exp = SecGenerationExpectations {
            expected_prev_sec_gen: None,
            expected_prev_assumptions_rev: None,
            batch_synced_at_ms: 0,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_quotes,
        };
        self.replace_sec_lake_data_inner(
            companies,
            annuals,
            ttms,
            snapshot,
            &empty_meta,
            &[],
            &exp,
            false,
            false,
            |_| Ok(()),
        )
    }

    #[cfg(test)]
    pub(crate) fn replace_sec_lake_data_with_watermarks(
        &mut self,
        companies: &[LakeCompanyRow],
        annuals: &[LakeAnnualRow],
        ttms: &[LakeTtmRow],
        snapshot: &[UniverseRow],
        watermarks: &[SyncWatermark],
    ) -> Result<()> {
        let empty_meta = HashMap::new();
        let empty_quotes = HashMap::new();
        let exp = SecGenerationExpectations {
            expected_prev_sec_gen: None,
            expected_prev_assumptions_rev: None,
            batch_synced_at_ms: 0,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_quotes,
        };
        self.replace_sec_lake_data_inner(
            companies,
            annuals,
            ttms,
            snapshot,
            &empty_meta,
            watermarks,
            &exp,
            false,
            true,
            |_| Ok(()),
        )
    }

    #[allow(dead_code)]
    pub(crate) fn replace_sec_lake_data_with_quotes_and_watermarks(
        &mut self,
        companies: &[LakeCompanyRow],
        annuals: &[LakeAnnualRow],
        ttms: &[LakeTtmRow],
        snapshot: &[UniverseRow],
        quote_times_by_cik: &HashMap<String, u64>,
        watermarks: &[SyncWatermark],
    ) -> Result<()> {
        let meta: HashMap<String, SecSnapshotMeta> = quote_times_by_cik
            .iter()
            .map(|(cik, &ms)| {
                (
                    cik.clone(),
                    SecSnapshotMeta {
                        quote_market_time_ms: Some(ms),
                        quote_fetched_at_ms: None,
                        assumptions_digest: None,
                        assumptions: None,
                        extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
                        quality_score_override: None,
                    },
                )
            })
            .collect();
        let empty_quotes = HashMap::new();
        let exp = SecGenerationExpectations {
            expected_prev_sec_gen: None,
            expected_prev_assumptions_rev: None,
            batch_synced_at_ms: 0,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_quotes,
        };
        self.replace_sec_lake_data_inner(
            companies,
            annuals,
            ttms,
            snapshot,
            &meta,
            watermarks,
            &exp,
            false,
            true,
            |_| Ok(()),
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn replace_sec_lake_data_with_meta_and_commit_hook<F>(
        &mut self,
        companies: &[LakeCompanyRow],
        annuals: &[LakeAnnualRow],
        ttms: &[LakeTtmRow],
        snapshot: &[UniverseRow],
        snapshot_meta_by_cik: &HashMap<String, SecSnapshotMeta>,
        watermarks: &[SyncWatermark],
        pre_commit: F,
    ) -> Result<()>
    where
        F: FnOnce() -> Result<()>,
    {
        let empty_quotes = HashMap::new();
        let exp = SecGenerationExpectations {
            expected_prev_sec_gen: None,
            expected_prev_assumptions_rev: None,
            batch_synced_at_ms: 0,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_quotes,
        };
        self.replace_sec_lake_data_inner(
            companies,
            annuals,
            ttms,
            snapshot,
            snapshot_meta_by_cik,
            watermarks,
            &exp,
            false,
            true,
            |_| pre_commit(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn replace_sec_lake_generation_with_meta_and_commit_hook<F>(
        &mut self,
        companies: &[LakeCompanyRow],
        annuals: &[LakeAnnualRow],
        ttms: &[LakeTtmRow],
        snapshot: &[UniverseRow],
        snapshot_meta_by_cik: &HashMap<String, SecSnapshotMeta>,
        watermarks: &[SyncWatermark],
        expectations: &SecGenerationExpectations<'_>,
        pre_commit: F,
    ) -> Result<()>
    where
        F: FnOnce(&HashMap<String, Vec<Option<String>>>) -> Result<()>,
    {
        self.replace_sec_lake_data_inner(
            companies,
            annuals,
            ttms,
            snapshot,
            snapshot_meta_by_cik,
            watermarks,
            expectations,
            true,
            true,
            pre_commit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn replace_sec_lake_data_inner<F>(
        &mut self,
        companies: &[LakeCompanyRow],
        annuals: &[LakeAnnualRow],
        ttms: &[LakeTtmRow],
        snapshot: &[UniverseRow],
        snapshot_meta_by_cik: &HashMap<String, SecSnapshotMeta>,
        watermarks: &[SyncWatermark],
        expectations: &SecGenerationExpectations<'_>,
        enforce_batch_time: bool,
        require_companies: bool,
        pre_commit: F,
    ) -> Result<()>
    where
        F: FnOnce(&HashMap<String, Vec<Option<String>>>) -> Result<()>,
    {
        ensure!(
            !snapshot.is_empty() && (!require_companies || !companies.is_empty()),
            "refusing to replace SEC lakehouse tables with an empty companies/snapshot batch"
        );
        for c in companies {
            ensure!(!c.cik.trim().is_empty(), "empty CIK in staged companies");
        }
        for u in snapshot {
            ensure!(!u.cik.trim().is_empty(), "empty CIK in staged snapshot");
        }

        let tx = self.conn.transaction()?;
        let live_sec_gen = read_sec_generation_on_conn(&tx)?;
        if let Some(expected_gen) = expectations.expected_prev_sec_gen {
            ensure!(
                live_sec_gen == expected_gen,
                "SEC lakehouse generation advanced concurrently from {expected_gen:?} to {live_sec_gen:?}; aborting stale SEC sync"
            );
        }
        if enforce_batch_time && let Some((_, live_ms)) = live_sec_gen {
            ensure!(
                expectations.batch_synced_at_ms >= live_ms,
                "refusing to overwrite newer SEC lakehouse generation ({live_ms}) with older sync ({})",
                expectations.batch_synced_at_ms
            );
        }
        let live_assumptions_rev = read_assumptions_revision_on_conn(&tx)?;
        if let Some(exp_rev) = expectations.expected_prev_assumptions_rev {
            ensure!(
                live_assumptions_rev == exp_rev,
                "assumptions revision advanced concurrently from {exp_rev} to {live_assumptions_rev}; aborting stale SEC commit"
            );
        }
        if !watermarks.is_empty() {
            let mut read_wm_stmt = tx
                .prepare("SELECT cursor, synced_at_ms FROM sync_watermarks WHERE source_key = ?")?;
            for wm in watermarks {
                let existing: Option<(Option<String>, u64)> = read_wm_stmt
                    .query_row([&wm.source_key], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()?;
                if let Some((ex_cursor, ex_ms)) = existing {
                    ensure!(
                        wm.synced_at_ms >= ex_ms,
                        "refusing to overwrite newer SEC watermark {} ({ex_ms}) with older sync ({})",
                        wm.source_key,
                        wm.synced_at_ms
                    );
                    if wm.source_key == WM_SEC_EXTRACTOR_VERSION
                        && let (Some(ec), Some(nc)) = (
                            ex_cursor.as_deref().and_then(|s| s.parse::<u32>().ok()),
                            wm.cursor.as_deref().and_then(|s| s.parse::<u32>().ok()),
                        )
                    {
                        ensure!(
                            nc >= ec,
                            "refusing to downgrade SEC extractor watermark cursor {ec} -> {nc}"
                        );
                    }
                }
            }
        }

        let quote_as_of_ms = if expectations.batch_synced_at_ms > 0 {
            expectations.batch_synced_at_ms
        } else {
            store::now_ms()
        };

        struct LiveDbQuoteState {
            ticker: String,
            latest_price: Decimal,
            quote_market_time_ms: Option<u64>,
            quote_fetched_at_ms: Option<u64>,
        }
        let mut live_quotes_by_cik: HashMap<String, LiveDbQuoteState> = HashMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT cik, ticker, latest_price, quote_market_time_ms, quote_fetched_at_ms, exact_decimals_json
                 FROM universe_snapshot
                 WHERE latest_price IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<Decimal>>(2)?,
                    r.get::<_, Option<u64>>(3)?,
                    r.get::<_, Option<u64>>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })?;
            for r in rows {
                let (cik, ticker, sql_price, mkt_ms, fetch_ms, exact_json) = r?;
                let exact_opt = decode_universe_exact_bytes(exact_json.as_bytes());
                let price_opt = exact_opt
                    .as_ref()
                    .and_then(|ex| ex.latest_price)
                    .or(sql_price);
                let eff_mkt = exact_opt
                    .as_ref()
                    .and_then(|ex| ex.quote_market_time_ms)
                    .or(mkt_ms);
                if let Some(price) = price_opt
                    && is_valid_quote_candidate(&ticker, price, eff_mkt, fetch_ms, quote_as_of_ms)
                {
                    live_quotes_by_cik.insert(
                        cik,
                        LiveDbQuoteState {
                            ticker,
                            latest_price: price,
                            quote_market_time_ms: eff_mkt,
                            quote_fetched_at_ms: fetch_ms,
                        },
                    );
                }
            }
        }

        let mut live_annual_ends: HashMap<String, Vec<String>> = HashMap::new();
        {
            let mut stmt =
                tx.prepare("SELECT cik, period_end FROM facts_annual ORDER BY cik, period_end")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for r in rows {
                let (cik, period_end) = r?;
                live_annual_ends.entry(cik).or_default().push(period_end);
            }
        }
        let mut live_ttm_ends: HashMap<String, String> = HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT cik, period_end FROM facts_ttm")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for r in rows {
                let (cik, period_end) = r?;
                live_ttm_ends.insert(cik, period_end);
            }
        }
        let mut live_prev_coverage: HashMap<String, (usize, Option<String>, bool, Option<String>)> =
            HashMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT u.cik, u.years_of_data, u.latest_filing_end, u.raw_sha256,
                        EXISTS(SELECT 1 FROM facts_ttm t WHERE t.cik = u.cik)
                 FROM universe_snapshot u
                 WHERE u.years_of_data > 0",
            )?;
            let rows = stmt.query_map([], |r| {
                let cik: String = r.get(0)?;
                let yrs_i32: i32 = r.get(1)?;
                let end: Option<String> = r.get(2)?;
                let raw_sha: Option<String> = r.get(3)?;
                let has_ttm: bool = r.get(4)?;
                Ok((
                    cik,
                    usize::try_from(yrs_i32.max(0)).unwrap_or(0),
                    end,
                    raw_sha,
                    has_ttm,
                ))
            })?;
            for r in rows {
                let (cik, yrs, end, raw_sha, has_ttm) = r?;
                live_prev_coverage.insert(cik, (yrs, end, has_ttm, raw_sha));
            }
        }
        let mut live_fact_sha: HashMap<String, String> = HashMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT cik, raw_sha256 FROM facts_annual
                 QUALIFY ROW_NUMBER() OVER (PARTITION BY cik ORDER BY fiscal_year DESC, period_end DESC) = 1",
            )?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for r in rows {
                let (cik, sha) = r?;
                live_fact_sha.insert(cik, sha);
            }
        }

        let mut new_annual_ends_by_cik: HashMap<&str, Vec<String>> = HashMap::new();
        for a in annuals {
            new_annual_ends_by_cik
                .entry(a.cik.as_str())
                .or_default()
                .push(a.period_end.clone());
        }
        let mut new_ttm_end_by_cik: HashMap<&str, &str> = HashMap::new();
        for t in ttms {
            new_ttm_end_by_cik.insert(t.cik.as_str(), t.period_end.as_str());
        }
        let ttm_ciks_in_batch: HashSet<&str> = new_ttm_end_by_cik.keys().copied().collect();

        // Preserve previously verified facts for any incoming issuer whose replacement failed/skipped
        // OR regressed in annual period keys, TTM presence/date, or latest filing end date.
        let mut preserved_ciks: HashSet<String> = HashSet::new();
        let mut fallback_preserved_sha: HashMap<String, Option<String>> = HashMap::new();
        for u in snapshot {
            let is_unparsed = u.years_of_data == 0 && u.raw_sha256.is_none();
            let regressed_from_annuals = live_annual_ends.get(&u.cik).is_some_and(|prev_ends| {
                let new_ends = new_annual_ends_by_cik
                    .get(u.cik.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                crate::edgar::is_annual_period_coverage_regression(
                    prev_ends,
                    live_ttm_ends.get(&u.cik).map(String::as_str),
                    new_ends,
                    new_ttm_end_by_cik.get(u.cik.as_str()).copied(),
                    u.latest_filing_end.as_deref(),
                )
            });
            let regressed_from_snap = live_prev_coverage.get(&u.cik).is_some_and(
                |(prev_years, prev_end, prev_has_ttm, _)| {
                    is_unparsed
                        || is_issuer_coverage_regression(
                            *prev_years,
                            *prev_has_ttm,
                            prev_end.as_deref(),
                            u.years_of_data,
                            ttm_ciks_in_batch.contains(u.cik.as_str()),
                            u.latest_filing_end.as_deref(),
                        )
                },
            );
            if (is_unparsed
                && (live_prev_coverage.contains_key(&u.cik)
                    || live_annual_ends.contains_key(&u.cik)))
                || regressed_from_annuals
                || regressed_from_snap
            {
                let sha = live_prev_coverage
                    .get(&u.cik)
                    .and_then(|(_, _, _, s)| s.clone())
                    .or_else(|| live_fact_sha.get(&u.cik).cloned());
                preserved_ciks.insert(u.cik.clone());
                fallback_preserved_sha.insert(u.cik.clone(), sha);
            }
        }

        let cur_assumptions_rev = read_assumptions_revision_on_conn(&tx)?.max(1);
        let next_sec_gen = live_sec_gen.map_or(1, |(g, _)| g + 1);
        let sec_gen_ms = if enforce_batch_time {
            expectations.batch_synced_at_ms
        } else {
            store::now_ms()
        };

        // Build _incoming_ciks and _preserve_ciks so inactive issuers retain companies(is_active=FALSE),
        // facts_annual, and facts_ttm while universe_snapshot mirrors the active listed universe.
        tx.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS _incoming_ciks (cik VARCHAR PRIMARY KEY);
             DELETE FROM _incoming_ciks;
             CREATE TEMP TABLE IF NOT EXISTS _preserve_ciks (cik VARCHAR PRIMARY KEY);
             DELETE FROM _preserve_ciks;",
        )?;
        let mut incoming_ciks: HashSet<&str> =
            HashSet::with_capacity(companies.len() + snapshot.len());
        {
            let mut ins_in = tx.prepare("INSERT OR IGNORE INTO _incoming_ciks (cik) VALUES (?)")?;
            for c in companies {
                incoming_ciks.insert(c.cik.as_str());
                ins_in.execute([&c.cik])?;
            }
            for u in snapshot {
                incoming_ciks.insert(u.cik.as_str());
                ins_in.execute([&u.cik])?;
            }
            let mut ins_pres = tx.prepare("INSERT INTO _preserve_ciks (cik) VALUES (?)")?;
            for cik in &preserved_ciks {
                ins_pres.execute([cik])?;
            }
        }
        if !companies.is_empty() {
            let prev_active_count: usize = tx
                .query_row(
                    "SELECT COUNT(*) FROM companies WHERE is_active = TRUE",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if prev_active_count >= 10 {
                let retained_active: usize = tx.query_row(
                    "SELECT COUNT(*) FROM companies
                     WHERE is_active = TRUE
                       AND cik IN (SELECT cik FROM _incoming_ciks)",
                    [],
                    |r| r.get(0),
                )?;
                ensure!(
                    retained_active * 100 >= prev_active_count * 85,
                    "SEC lakehouse replacement retained only {retained_active}/{prev_active_count} active companies (<85%); refusing mass deactivation"
                );
            }
        }
        tx.execute_batch(
            "UPDATE companies SET is_active = FALSE WHERE cik NOT IN (SELECT cik FROM _incoming_ciks);
             DELETE FROM companies WHERE cik IN (SELECT cik FROM _incoming_ciks);
             DELETE FROM facts_annual WHERE cik IN (SELECT cik FROM _incoming_ciks) AND cik NOT IN (SELECT cik FROM _preserve_ciks);
             DELETE FROM facts_ttm WHERE cik IN (SELECT cik FROM _incoming_ciks) AND cik NOT IN (SELECT cik FROM _preserve_ciks);
             DELETE FROM universe_snapshot WHERE cik NOT IN (SELECT cik FROM _preserve_ciks);",
        )?;

        {
            let mut app = tx.appender("companies")?;
            let mut seen_ciks = HashSet::with_capacity(companies.len());
            for c in companies {
                if !seen_ciks.insert(c.cik.as_str()) {
                    continue;
                }
                let sic_i32 = c.sic.and_then(|s| i32::try_from(s).ok());
                app.append_row(params![
                    c.cik,
                    c.ticker,
                    c.name,
                    c.exchange,
                    sic_i32,
                    c.sic_description,
                    c.is_financial,
                    c.is_active
                ])?;
            }
            app.flush()?;
        }

        {
            let mut app = tx.appender("facts_annual")?;
            let mut seen_keys = HashSet::with_capacity(annuals.len());
            for a in annuals {
                if !incoming_ciks.contains(a.cik.as_str()) || preserved_ciks.contains(&a.cik) {
                    continue;
                }
                if !seen_keys.insert((a.cik.as_str(), a.fiscal_year, a.period_end.as_str())) {
                    continue;
                }
                let (tax_absent, sbc_absent, buybacks_absent, debt_absent, cash_absent) =
                    if a.provenance_json.contains("\"absent\"") {
                        let prov: Vec<FieldProvenance> =
                            serde_json::from_str(&a.provenance_json).unwrap_or_default();
                        (
                            calculator::has_absent_provenance(&prov, &["tax_expense"]),
                            calculator::has_absent_provenance(&prov, &["sbc"]),
                            calculator::has_absent_provenance(&prov, &["buybacks"]),
                            calculator::has_absent_provenance(&prov, &["total_debt"]),
                            calculator::has_absent_provenance(&prov, &["cash_and_st"]),
                        )
                    } else {
                        (false, false, false, false, false)
                    };
                let roic_avail = !tax_absent && !debt_absent && !cash_absent;
                let tot_cap_roic_avail = !tax_absent && !debt_absent;
                let nopat = (!tax_absent).then_some(a.nopat).flatten();
                let invested_capital = (!debt_absent && !cash_absent)
                    .then_some(a.invested_capital)
                    .flatten();
                let roic_pct = roic_avail.then_some(a.roic_pct).flatten();
                let roic_total_capital_pct = tot_cap_roic_avail
                    .then_some(a.roic_total_capital_pct)
                    .flatten();
                let sbc = (!sbc_absent).then_some(a.sbc).flatten();
                let strict_owner_earnings =
                    (!sbc_absent).then_some(a.strict_owner_earnings).flatten();
                let sbc_to_ocf_pct = (!sbc_absent).then_some(a.sbc_to_ocf_pct).flatten();
                let buybacks = (!buybacks_absent).then_some(a.buybacks).flatten();
                let cash_and_st = (!cash_absent).then_some(a.cash_and_st).flatten();
                let total_debt = (!debt_absent).then_some(a.total_debt).flatten();
                let net_debt = (!debt_absent && !cash_absent)
                    .then_some(a.net_debt)
                    .flatten();
                let exact = AnnualExactDecimals {
                    revenue: a.revenue,
                    gross_profit: a.gross_profit,
                    gross_margin_pct: a.gross_margin_pct,
                    ebit: a.ebit,
                    nopat,
                    invested_capital,
                    roic_pct,
                    roic_total_capital_pct,
                    ocf: a.ocf,
                    capex: a.capex,
                    fcf: a.fcf,
                    sbc,
                    strict_owner_earnings,
                    sbc_to_ocf_pct,
                    buybacks,
                    cash_and_st,
                    total_debt,
                    net_debt,
                    equity: a.equity,
                    diluted_shares: a.diluted_shares,
                    ending_shares: a.ending_shares,
                };
                let exact_json = serde_json::to_string(&exact)?;
                app.append_row(params![
                    a.cik,
                    a.ticker,
                    a.fiscal_year,
                    a.label,
                    a.period_end,
                    a.filed,
                    money_dec(a.revenue),
                    money_dec(a.gross_profit),
                    opt_ratio_dec(a.gross_margin_pct),
                    money_dec(a.ebit),
                    opt_money_dec(nopat),
                    opt_money_dec(invested_capital),
                    opt_ratio_dec(roic_pct),
                    a.roic_note,
                    opt_ratio_dec(roic_total_capital_pct),
                    money_dec(a.ocf),
                    money_dec(a.capex),
                    money_dec(a.fcf),
                    opt_money_dec(sbc),
                    opt_money_dec(strict_owner_earnings),
                    opt_ratio_dec(sbc_to_ocf_pct),
                    opt_money_dec(buybacks),
                    opt_money_dec(cash_and_st),
                    opt_money_dec(total_debt),
                    opt_money_dec(net_debt),
                    money_dec(a.equity),
                    money_dec(a.diluted_shares),
                    money_dec(a.ending_shares),
                    a.raw_sha256,
                    a.provenance_json,
                    exact_json
                ])?;
            }
            app.flush()?;
        }

        {
            let mut app = tx.appender("facts_ttm")?;
            let mut seen_ttm = HashSet::with_capacity(ttms.len());
            for t in ttms {
                if !incoming_ciks.contains(t.cik.as_str()) || preserved_ciks.contains(&t.cik) {
                    continue;
                }
                if !seen_ttm.insert(t.cik.as_str()) {
                    continue;
                }
                let ttm_cash_absent = t.cash_and_st.is_none()
                    || (t.provenance_json.contains("\"absent\"")
                        && serde_json::from_str::<Vec<FieldProvenance>>(&t.provenance_json)
                            .ok()
                            .is_some_and(|prov| {
                                calculator::has_absent_provenance(
                                    &prov,
                                    &["ttm_cash_and_st", "cash_and_st"],
                                )
                            }));
                let cash_and_st = (!ttm_cash_absent).then_some(t.cash_and_st).flatten();
                let invested_capital = (!ttm_cash_absent).then_some(t.invested_capital).flatten();
                let roic_pct = (!ttm_cash_absent).then_some(t.roic_pct).flatten();
                let net_debt = (!ttm_cash_absent).then_some(t.net_debt).flatten();
                let exact_ttm = TtmExactDecimals {
                    revenue: t.revenue,
                    gross_profit: t.gross_profit,
                    gross_margin_pct: t.gross_margin_pct,
                    ebit: t.ebit,
                    nopat: t.nopat,
                    invested_capital,
                    roic_pct,
                    roic_total_capital_pct: t.roic_total_capital_pct,
                    ocf: t.ocf,
                    capex: t.capex,
                    fcf: t.fcf,
                    sbc: t.sbc,
                    strict_owner_earnings: t.strict_owner_earnings,
                    sbc_to_ocf_pct: t.sbc_to_ocf_pct,
                    buybacks: t.buybacks,
                    cash_and_st,
                    total_debt: t.total_debt,
                    net_debt,
                    equity: t.equity,
                    diluted_shares: t.diluted_shares,
                    ytd_revenue: t.ytd_revenue,
                    ytd_ocf: t.ytd_ocf,
                    ytd_capex: t.ytd_capex,
                    ytd_sbc: t.ytd_sbc,
                    ytd_buybacks: t.ytd_buybacks,
                    latest_quarter_label: t.latest_quarter_label.clone(),
                    latest_quarter_ocf: t.latest_quarter_ocf,
                    latest_quarter_capex: t.latest_quarter_capex,
                };
                let exact_json = serde_json::to_string(&exact_ttm)?;
                app.append_row(params![
                    t.cik,
                    t.ticker,
                    t.label,
                    t.period_end,
                    money_dec(t.revenue),
                    money_dec(t.gross_profit),
                    opt_ratio_dec(t.gross_margin_pct),
                    money_dec(t.ebit),
                    opt_money_dec(t.nopat),
                    opt_money_dec(invested_capital),
                    opt_ratio_dec(roic_pct),
                    t.roic_note,
                    opt_ratio_dec(t.roic_total_capital_pct),
                    money_dec(t.ocf),
                    money_dec(t.capex),
                    money_dec(t.fcf),
                    opt_money_dec(t.sbc),
                    opt_money_dec(t.strict_owner_earnings),
                    opt_ratio_dec(t.sbc_to_ocf_pct),
                    opt_money_dec(t.buybacks),
                    opt_money_dec(cash_and_st),
                    opt_money_dec(t.total_debt),
                    opt_money_dec(net_debt),
                    money_dec(t.equity),
                    money_dec(t.diluted_shares),
                    t.ytd_period_label,
                    t.ytd_start,
                    t.ytd_end,
                    opt_money_dec(t.ytd_revenue),
                    opt_money_dec(t.ytd_ocf),
                    opt_money_dec(t.ytd_capex),
                    opt_money_dec(t.ytd_sbc),
                    opt_money_dec(t.ytd_buybacks),
                    t.raw_sha256,
                    t.provenance_json,
                    exact_json,
                    t.latest_quarter_label,
                    opt_money_dec(t.latest_quarter_ocf),
                    opt_money_dec(t.latest_quarter_capex)
                ])?;
            }
            app.flush()?;
        }

        let mut actual_preserved_with_shas: HashMap<String, Vec<Option<String>>> = HashMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT cik, raw_sha256
                 FROM (
                     SELECT cik, raw_sha256 FROM facts_annual
                     WHERE cik IN (SELECT cik FROM _preserve_ciks)
                        OR cik NOT IN (SELECT cik FROM _incoming_ciks)
                     UNION ALL
                     SELECT cik, raw_sha256 FROM facts_ttm
                     WHERE cik IN (SELECT cik FROM _preserve_ciks)
                        OR cik NOT IN (SELECT cik FROM _incoming_ciks)
                 )",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?;
            for r in rows {
                let (cik, sha_opt) = r?;
                let norm = sha_opt.and_then(|s| {
                    let t = s.trim();
                    (!t.is_empty()).then(|| t.to_owned())
                });
                let entry = actual_preserved_with_shas.entry(cik).or_default();
                if !entry.contains(&norm) {
                    entry.push(norm);
                }
            }
        }
        for cik in &preserved_ciks {
            let entry = actual_preserved_with_shas.entry(cik.clone()).or_default();
            if entry.is_empty() {
                let fb = fallback_preserved_sha.get(cik).cloned().flatten();
                entry.push(fb);
            }
        }

        let validate_staged_quotes = expectations.batch_synced_at_ms > 0;
        let pick_winning_quote = |u: &UniverseRow,
                                  meta_opt: Option<&SecSnapshotMeta>,
                                  allow_live_db: bool,
                                  prev_live: Option<(Decimal, Option<u64>, Option<u64>)>,
                                  has_mismatch: bool|
         -> (
            Option<Decimal>,
            Option<u64>,
            Option<u64>,
            bool,
            Option<&crate::model::PriceSnapshot>,
        ) {
            if !u.in_price_pool || has_mismatch {
                return (None, None, None, false, None);
            }
            let staged_price = u.latest_price;
            let staged_mkt =
                staged_price.and_then(|_| meta_opt.and_then(|m| m.quote_market_time_ms));
            let staged_fetch =
                staged_price.and_then(|_| meta_opt.and_then(|m| m.quote_fetched_at_ms));
            let staged_valid = match staged_price {
                Some(sp) if validate_staged_quotes => is_valid_quote_candidate(
                    &u.ticker,
                    sp,
                    staged_mkt,
                    staged_fetch,
                    quote_as_of_ms,
                ),
                _ => true,
            };
            let (mut best_price, mut best_mkt, mut best_fetch, mut changed_vs_staged) =
                if staged_valid {
                    (staged_price, staged_mkt, staged_fetch, false)
                } else {
                    (None, None, None, staged_price.is_some())
                };

            let mut consider = |cand_p: Decimal, cand_mkt: Option<u64>, cand_fetch: Option<u64>| {
                if !is_valid_quote_candidate(
                    &u.ticker,
                    cand_p,
                    cand_mkt,
                    cand_fetch,
                    quote_as_of_ms,
                ) {
                    return;
                }
                let is_better = match best_price {
                    None => true,
                    Some(_) => {
                        (cand_mkt.unwrap_or(0), cand_fetch.unwrap_or(0))
                            > (best_mkt.unwrap_or(0), best_fetch.unwrap_or(0))
                    }
                };
                if is_better {
                    best_price = Some(cand_p);
                    best_mkt = cand_mkt;
                    best_fetch = cand_fetch;
                    changed_vs_staged = true;
                }
            };

            let disk_cand = expectations
                .refreshed_disk_quotes
                .get(&u.cik)
                .filter(|dp| dp.symbol.eq_ignore_ascii_case(&u.ticker));
            if let Some(dp) = disk_cand {
                consider(dp.price, dp.market_time_ms, Some(dp.fetched_at_ms));
            }
            if allow_live_db {
                if let Some((lp, lm, lf)) = prev_live {
                    consider(lp, lm, lf);
                } else if let Some(lq) = live_quotes_by_cik.get(&u.cik)
                    && lq.ticker.eq_ignore_ascii_case(&u.ticker)
                {
                    consider(
                        lq.latest_price,
                        lq.quote_market_time_ms,
                        lq.quote_fetched_at_ms,
                    );
                }
            }
            let adopted_disk = disk_cand.filter(|dp| {
                best_price == Some(dp.price)
                    && best_mkt == dp.market_time_ms
                    && best_fetch == Some(dp.fetched_at_ms)
            });
            (
                best_price,
                best_mkt,
                best_fetch,
                changed_vs_staged,
                adopted_disk,
            )
        };

        let needs_basis_for_fresh = snapshot.iter().any(|u| {
            !preserved_ciks.contains(&u.cik)
                && u.in_price_pool
                && !u.warnings_json.contains("\"SHARE_BASIS_MISMATCH\"")
                && !crate::calculator::is_share_basis_mismatched(&u.ticker, false)
                && pick_winning_quote(u, snapshot_meta_by_cik.get(&u.cik), true, None, false).3
        });
        let basis_map_shared = if needs_basis_for_fresh || !preserved_ciks.is_empty() {
            Some(load_latest_valuation_basis_on_conn(&tx)?)
        } else {
            None
        };
        let default_assump = default_valuation_assumptions();
        let mut adopted_disk_prices: Vec<LakePriceDailyRow> = Vec::new();
        let mut push_adopted_disk_price = |dp: &crate::model::PriceSnapshot| {
            if crate::market::validate_quote_session(dp, quote_as_of_ms).is_ok()
                && let Some(trade_date) = crate::market::trade_date_from_snapshot(dp)
            {
                adopted_disk_prices.push(LakePriceDailyRow {
                    symbol: dp.symbol.clone(),
                    trade_date,
                    price: dp.price,
                    previous_close: dp.previous_close,
                    currency: dp.currency.clone(),
                    exchange: dp.exchange.clone(),
                    market_time_ms: dp.market_time_ms,
                    fetched_at_ms: dp.fetched_at_ms,
                    source_url: dp.source_url.clone(),
                });
            }
        };

        {
            let mut app = tx.appender("universe_snapshot")?;
            let mut seen_snap = HashSet::with_capacity(snapshot.len());
            let mut preserved_updates: Vec<&UniverseRow> = Vec::new();
            for u in snapshot {
                if preserved_ciks.contains(&u.cik) {
                    preserved_updates.push(u);
                    continue;
                }
                if !seen_snap.insert(u.cik.as_str()) {
                    continue;
                }
                let meta_opt = snapshot_meta_by_cik.get(&u.cik);
                let has_mismatch = u.warnings_json.contains("\"SHARE_BASIS_MISMATCH\"")
                    || crate::calculator::is_share_basis_mismatched(&u.ticker, false);
                let (best_price, quote_mkt_ms, quote_fetch_ms, quote_upgraded, adopted_disk) =
                    pick_winning_quote(u, meta_opt, true, None, has_mismatch);
                if let Some(dp) = adopted_disk {
                    push_adopted_disk_price(dp);
                }
                let mut u_owned;
                let row_ref = if quote_upgraded {
                    u_owned = u.clone();
                    u_owned.latest_price = best_price;
                    let assump = meta_opt
                        .and_then(|m| m.assumptions.as_ref())
                        .unwrap_or(&default_assump);
                    let (strike, dist, yld) = recompute_valuation_fields_for_row(
                        &u_owned.ticker,
                        basis_map_shared.as_ref().and_then(|m| m.get(&u_owned.cik)),
                        best_price,
                        quote_mkt_ms,
                        assump,
                        has_mismatch,
                    );
                    u_owned.strike_price = strike;
                    u_owned.distance_to_strike_pct = dist;
                    u_owned.strict_fcf_yield_pct = yld;
                    &u_owned
                } else {
                    u
                };
                let assumptions_dig = meta_opt.and_then(|m| m.assumptions_digest.clone());
                let ext_ver = if row_ref.years_of_data > 0 && row_ref.raw_sha256.is_some() {
                    meta_opt.map_or(SEC_LAKE_EXTRACTOR_VERSION_NUM, |m| {
                        if m.extractor_version == 0 {
                            SEC_LAKE_EXTRACTOR_VERSION_NUM
                        } else {
                            m.extractor_version
                        }
                    })
                } else {
                    0
                };
                let ext_ver_i32 = i32::try_from(ext_ver).unwrap_or(i32::MAX);
                let exact_json = serialize_universe_exact(row_ref, quote_mkt_ms)?;
                let sic_i32 = row_ref.sic.and_then(|s| i32::try_from(s).ok());
                let years_i32 = i32::try_from(row_ref.years_of_data).unwrap_or(i32::MAX);
                let warn_i32 = i32::try_from(row_ref.warnings_count).unwrap_or(i32::MAX);
                let bucket_str = row_ref.bucket_opt.map(bucket_to_str);
                app.append_row(params![
                    row_ref.ticker,
                    row_ref.cik,
                    row_ref.name,
                    row_ref.exchange,
                    sic_i32,
                    row_ref.sic_description,
                    row_ref.is_financial,
                    row_ref.latest_filing_end,
                    years_i32,
                    money_dec(row_ref.quality_score),
                    row_ref.in_price_pool,
                    row_ref.in_watchlist,
                    bucket_str,
                    opt_money_dec(row_ref.latest_price),
                    opt_money_dec(row_ref.strike_price),
                    opt_ratio_dec(row_ref.distance_to_strike_pct),
                    opt_ratio_dec(row_ref.strict_fcf_yield_pct),
                    opt_ratio_dec(row_ref.roic_5y_avg_pct),
                    opt_ratio_dec(row_ref.roic_5y_stddev_pct),
                    opt_ratio_dec(row_ref.gross_margin_5y_avg_pct),
                    opt_ratio_dec(row_ref.gross_margin_5y_stddev_pct),
                    opt_ratio_dec(row_ref.share_change_3y_pct),
                    opt_ratio_dec(row_ref.sbc_to_ocf_pct),
                    opt_ratio_dec(row_ref.net_debt_to_oe),
                    opt_money_dec(row_ref.strict_owner_earnings),
                    warn_i32,
                    row_ref.warnings_json,
                    row_ref.raw_sha256,
                    exact_json,
                    quote_mkt_ms,
                    ext_ver_i32,
                    assumptions_dig,
                    quote_fetch_ms,
                    cur_assumptions_rev
                ])?;
            }
            app.flush()?;
            drop(app);
            if !preserved_updates.is_empty() {
                let mut read_prev_q = tx.prepare(
                    "SELECT ticker, strike_price, exact_decimals_json, quality_score, warnings_json,
                            assumptions_digest, COALESCE(assumptions_rev, 0), latest_price,
                            quote_market_time_ms, quote_fetched_at_ms
                     FROM universe_snapshot
                     WHERE cik = ?",
                )?;
                let mut upd = tx.prepare(
                    "UPDATE universe_snapshot
                     SET ticker = ?,
                         name = ?,
                         exchange = ?,
                         sic = ?,
                         sic_description = ?,
                         is_financial = ?,
                         in_price_pool = ?,
                         in_watchlist = ?,
                         bucket_opt = ?,
                         quality_score = ?,
                         warnings_count = ?,
                         warnings_json = ?,
                         assumptions_digest = COALESCE(?, assumptions_digest),
                         assumptions_rev = ?,
                         latest_price = ?,
                         strike_price = ?,
                         distance_to_strike_pct = ?,
                         strict_fcf_yield_pct = ?,
                         quote_market_time_ms = ?,
                         quote_fetched_at_ms = ?,
                         exact_decimals_json = ?
                     WHERE cik = ?",
                )?;
                let mut ins_relist = tx.prepare(
                    "INSERT INTO universe_snapshot (
                        ticker, cik, name, exchange, sic, sic_description, is_financial,
                        latest_filing_end, years_of_data, quality_score, in_price_pool, in_watchlist,
                        bucket_opt, latest_price, strike_price, distance_to_strike_pct,
                        strict_fcf_yield_pct, roic_5y_avg_pct, roic_5y_stddev_pct,
                        gross_margin_5y_avg_pct, gross_margin_5y_stddev_pct, share_change_3y_pct,
                        sbc_to_ocf_pct, net_debt_to_oe, strict_owner_earnings, warnings_count,
                        warnings_json, raw_sha256, exact_decimals_json, quote_market_time_ms,
                        extractor_version, assumptions_digest, quote_fetched_at_ms, assumptions_rev
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )?;
                let mut upd_ann_ticker =
                    tx.prepare("UPDATE facts_annual SET ticker = ? WHERE cik = ?")?;
                let mut upd_ttm_ticker =
                    tx.prepare("UPDATE facts_ttm SET ticker = ? WHERE cik = ?")?;
                let mut assumptions_rev_bumped = false;
                let bumped_assumptions_rev = cur_assumptions_rev + 1;
                struct PreservedPrevRow {
                    ticker: String,
                    strike_price: Option<Decimal>,
                    exact_decimals_json: String,
                    quality_score: Decimal,
                    warnings_json: String,
                    assumptions_digest: Option<String>,
                    assumptions_rev: u64,
                    latest_price: Option<Decimal>,
                    quote_market_time_ms: Option<u64>,
                    quote_fetched_at_ms: Option<u64>,
                }
                for u in preserved_updates {
                    let meta_opt = snapshot_meta_by_cik.get(&u.cik);
                    let prev_q: Option<PreservedPrevRow> = read_prev_q
                        .query_row([&u.cik], |row| {
                            Ok(PreservedPrevRow {
                                ticker: row.get(0)?,
                                strike_price: row.get(1)?,
                                exact_decimals_json: row.get(2)?,
                                quality_score: row.get(3)?,
                                warnings_json: row.get(4)?,
                                assumptions_digest: row.get(5)?,
                                assumptions_rev: row.get(6)?,
                                latest_price: row.get(7)?,
                                quote_market_time_ms: row.get(8)?,
                                quote_fetched_at_ms: row.get(9)?,
                            })
                        })
                        .optional()?;

                    let Some(prev) = prev_q else {
                        // Relisted issuer returning with partial/regressed data while retained facts survive:
                        // rebuild its full universe_snapshot row from retained facts_annual/facts_ttm and insert.
                        let is_non_common_listing =
                            u.warnings_json.contains("\"SHARE_BASIS_MISMATCH\"")
                                || crate::calculator::is_share_basis_mismatched(&u.ticker, false);
                        let (best_price, quote_mkt_ms, quote_fetch_ms, _, adopted_disk) =
                            pick_winning_quote(u, meta_opt, false, None, is_non_common_listing);
                        if let Some(dp) = adopted_disk {
                            push_adopted_disk_price(dp);
                        }
                        let price_snap_opt = best_price.map(|p| crate::model::PriceSnapshot {
                            schema_version: 1,
                            symbol: u.ticker.clone(),
                            price: p,
                            previous_close: None,
                            currency: "USD".to_owned(),
                            exchange: u.exchange.clone(),
                            market_time_ms: quote_mkt_ms,
                            fetched_at_ms: quote_fetch_ms.or(quote_mkt_ms).unwrap_or(sec_gen_ms),
                            source_url: String::new(),
                        });
                        let assump_for_relist = meta_opt
                            .and_then(|m| m.assumptions.as_ref())
                            .unwrap_or(&default_assump)
                            .clone();
                        let wl_entry_opt = u.in_watchlist.then(|| crate::model::CompanyEntry {
                            ticker: u.ticker.clone(),
                            name: u.name.clone(),
                            bucket: u.bucket_opt.unwrap_or(Bucket::Watch),
                            source: crate::model::DataSource::SecEdgar,
                            cik: Some(u.cik.clone()),
                            currency: "USD".to_owned(),
                            circle: "US Equity".to_owned(),
                            too_hard_reason: None,
                            assumptions: assump_for_relist.clone(),
                        });
                        let target = RetainedRebuildTarget {
                            cik: &u.cik,
                            ticker: &u.ticker,
                            name: &u.name,
                            exchange: &u.exchange,
                            sic: u.sic,
                            sic_description: u.sic_description.as_deref(),
                            in_price_pool: u.in_price_pool,
                            wl_entry: wl_entry_opt.as_ref(),
                            cached_price: price_snap_opt.as_ref(),
                            is_non_common_listing,
                            now_ms: sec_gen_ms,
                        };
                        let mut rebuilt = rebuild_universe_row_from_retained_conn(&tx, &target)?
                            .unwrap_or_else(|| u.clone());
                        rebuilt.in_price_pool = u.in_price_pool;
                        rebuilt.in_watchlist = u.in_watchlist;
                        rebuilt.bucket_opt = u.bucket_opt;
                        if rebuilt.is_financial {
                            rebuilt.quality_score = Decimal::ZERO;
                        }
                        let exact_json = serialize_universe_exact(&rebuilt, quote_mkt_ms)?;
                        let sic_i32 = rebuilt.sic.and_then(|s| i32::try_from(s).ok());
                        let years_i32 = i32::try_from(rebuilt.years_of_data).unwrap_or(i32::MAX);
                        let warn_i32 = i32::try_from(rebuilt.warnings_count).unwrap_or(i32::MAX);
                        let bucket_str = rebuilt.bucket_opt.map(bucket_to_str);
                        let ext_ver = meta_opt.map_or(0, |m| m.extractor_version);
                        let ext_ver_i32 = i32::try_from(ext_ver).unwrap_or(i32::MAX);
                        let dig = meta_opt
                            .and_then(|m| m.assumptions_digest.clone())
                            .unwrap_or_else(|| valuation_assumptions_digest(&default_assump));
                        ins_relist.execute(params![
                            rebuilt.ticker,
                            rebuilt.cik,
                            rebuilt.name,
                            rebuilt.exchange,
                            sic_i32,
                            rebuilt.sic_description,
                            rebuilt.is_financial,
                            rebuilt.latest_filing_end,
                            years_i32,
                            money_dec(rebuilt.quality_score),
                            rebuilt.in_price_pool,
                            rebuilt.in_watchlist,
                            bucket_str,
                            opt_money_dec(rebuilt.latest_price),
                            opt_money_dec(rebuilt.strike_price),
                            opt_ratio_dec(rebuilt.distance_to_strike_pct),
                            opt_ratio_dec(rebuilt.strict_fcf_yield_pct),
                            opt_ratio_dec(rebuilt.roic_5y_avg_pct),
                            opt_ratio_dec(rebuilt.roic_5y_stddev_pct),
                            opt_ratio_dec(rebuilt.gross_margin_5y_avg_pct),
                            opt_ratio_dec(rebuilt.gross_margin_5y_stddev_pct),
                            opt_ratio_dec(rebuilt.share_change_3y_pct),
                            opt_ratio_dec(rebuilt.sbc_to_ocf_pct),
                            opt_ratio_dec(rebuilt.net_debt_to_oe),
                            opt_money_dec(rebuilt.strict_owner_earnings),
                            warn_i32,
                            rebuilt.warnings_json,
                            rebuilt.raw_sha256,
                            exact_json,
                            quote_mkt_ms,
                            ext_ver_i32,
                            dig,
                            quote_fetch_ms,
                            cur_assumptions_rev
                        ])?;
                        upd_ann_ticker.execute(params![rebuilt.ticker, rebuilt.cik])?;
                        upd_ttm_ticker.execute(params![rebuilt.ticker, rebuilt.cik])?;
                        continue;
                    };

                    let sic_i32 = u.sic.and_then(|s| i32::try_from(s).ok());
                    let bucket_str = u.bucket_opt.map(bucket_to_str);
                    let ticker_unchanged = prev.ticker.eq_ignore_ascii_case(&u.ticker);
                    let merged_quality = if u.is_financial {
                        Decimal::ZERO
                    } else if let Some(q) = meta_opt.and_then(|m| m.quality_score_override) {
                        q
                    } else if u.quality_score > Decimal::ZERO {
                        u.quality_score
                    } else {
                        prev.quality_score
                    };
                    let (merged_warn_cnt, merged_warn_json, has_share_mismatch) =
                        reconcile_preserved_warnings_json(
                            &prev.warnings_json,
                            &u.warnings_json,
                            &u.ticker,
                            ticker_unchanged,
                            u.sic.is_none(),
                        );
                    let next_dig = meta_opt.and_then(|m| m.assumptions_digest.as_deref());
                    let assumptions_changed = match (next_dig, prev.assumptions_digest.as_deref()) {
                        (Some(nd), Some(pd)) => nd != pd,
                        (Some(_), None) => true,
                        _ => false,
                    };
                    let next_row_rev = if assumptions_changed {
                        assumptions_rev_bumped = true;
                        bumped_assumptions_rev
                    } else if prev.assumptions_rev > 0 {
                        prev.assumptions_rev
                    } else {
                        cur_assumptions_rev
                    };
                    let keep_quote = u.in_price_pool && ticker_unchanged && !has_share_mismatch;
                    let keep_strike = ticker_unchanged && !has_share_mismatch;
                    let prev_exact_opt =
                        decode_universe_exact_bytes(prev.exact_decimals_json.as_bytes());
                    let raw_prev_pair = prev_exact_opt
                        .as_ref()
                        .and_then(|ex| ex.latest_price)
                        .or(prev.latest_price)
                        .map(|lp| {
                            let lm = prev_exact_opt
                                .as_ref()
                                .and_then(|ex| ex.quote_market_time_ms)
                                .or(prev.quote_market_time_ms);
                            (lp, lm, prev.quote_fetched_at_ms)
                        });
                    let prev_live_pair = raw_prev_pair.filter(|(lp, lm, lf)| {
                        is_valid_quote_candidate(&u.ticker, *lp, *lm, *lf, quote_as_of_ms)
                    });
                    let (win_price, win_mkt_ms, win_fetch_ms, _, adopted_disk) = if keep_quote {
                        pick_winning_quote(u, meta_opt, true, prev_live_pair, has_share_mismatch)
                    } else {
                        (None, None, None, false, None)
                    };
                    if let Some(dp) = adopted_disk {
                        push_adopted_disk_price(dp);
                    }
                    let quote_differs_from_prev = if keep_quote {
                        match (win_price, raw_prev_pair) {
                            (Some(wp), Some((pp, pm, pf))) => {
                                wp != pp || win_mkt_ms != pm || win_fetch_ms != pf
                            }
                            (Some(_), None) | (None, Some(_)) => true,
                            (None, None) => false,
                        }
                    } else {
                        raw_prev_pair.is_some()
                    };
                    let (next_strike, next_dist, next_yield) = if !keep_strike {
                        (None, None, None)
                    } else if assumptions_changed || quote_differs_from_prev {
                        let assump = meta_opt
                            .and_then(|m| m.assumptions.as_ref())
                            .unwrap_or(&default_assump);
                        recompute_valuation_fields_for_row(
                            &u.ticker,
                            basis_map_shared.as_ref().and_then(|m| m.get(&u.cik)),
                            win_price,
                            win_mkt_ms,
                            assump,
                            false,
                        )
                    } else if keep_quote {
                        (
                            prev_exact_opt
                                .as_ref()
                                .and_then(|ex| ex.strike_price)
                                .or(prev.strike_price),
                            prev_exact_opt
                                .as_ref()
                                .and_then(|ex| ex.distance_to_strike_pct),
                            prev_exact_opt
                                .as_ref()
                                .and_then(|ex| ex.strict_fcf_yield_pct),
                        )
                    } else {
                        (
                            prev_exact_opt
                                .as_ref()
                                .and_then(|ex| ex.strike_price)
                                .or(prev.strike_price),
                            None,
                            None,
                        )
                    };
                    let next_exact_json = if let Some(mut ex) = prev_exact_opt {
                        ex.quality_score = merged_quality;
                        ex.latest_price = win_price;
                        ex.quote_market_time_ms = win_mkt_ms;
                        ex.strike_price = next_strike;
                        ex.distance_to_strike_pct = next_dist;
                        ex.strict_fcf_yield_pct = next_yield;
                        encode_universe_exact(&ex)
                    } else {
                        String::new()
                    };
                    let warn_i32 = i32::try_from(merged_warn_cnt).unwrap_or(i32::MAX);
                    upd.execute(params![
                        u.ticker,
                        u.name,
                        u.exchange,
                        sic_i32,
                        u.sic_description,
                        u.is_financial,
                        u.in_price_pool,
                        u.in_watchlist,
                        bucket_str,
                        money_dec(merged_quality),
                        warn_i32,
                        merged_warn_json,
                        next_dig,
                        next_row_rev,
                        opt_money_dec(win_price),
                        opt_money_dec(next_strike),
                        opt_ratio_dec(next_dist),
                        opt_ratio_dec(next_yield),
                        win_mkt_ms,
                        win_fetch_ms,
                        next_exact_json,
                        u.cik
                    ])?;
                    if !ticker_unchanged {
                        upd_ann_ticker.execute(params![u.ticker, u.cik])?;
                        upd_ttm_ticker.execute(params![u.ticker, u.cik])?;
                    }
                }
                if assumptions_rev_bumped {
                    write_assumptions_revision_on_conn(&tx, bumped_assumptions_rev, sec_gen_ms)?;
                }
            }
        }

        if !adopted_disk_prices.is_empty() {
            upsert_prices_daily_on_conn(&tx, &adopted_disk_prices)?;
        }

        if let Some(wl_opt) = expectations.post_parse_watchlist {
            let empty_wl = empty_watchlist_file();
            let wl_ref = wl_opt.unwrap_or(&empty_wl);
            if let Some(top_n) = expectations.recompute_prices_top {
                reconcile_watchlist_and_pool_on_conn(&tx, wl_ref, top_n, quote_as_of_ms)?;
            } else {
                refresh_watchlist_flags_on_conn(&tx, wl_ref)?;
                let mut live_rows = load_all_universe_rows_on_conn(&tx)?;
                let fallback_top = live_rows
                    .iter()
                    .filter(|r| r.in_price_pool && !r.in_watchlist)
                    .count();
                crate::universe::assign_scheme1_quality_pool(
                    &mut live_rows,
                    fallback_top,
                    quote_as_of_ms,
                );
                let pool_ciks: HashSet<String> = live_rows
                    .into_iter()
                    .filter(|r| r.in_price_pool)
                    .map(|r| r.cik)
                    .collect();
                sync_price_pool_flags_on_conn(&tx, &pool_ciks)?;
            }
        }

        if read_assumptions_revision_on_conn(&tx)? == 0 {
            write_assumptions_revision_on_conn(&tx, cur_assumptions_rev, sec_gen_ms)?;
        }

        let mut wm_stmt = tx.prepare(
            "INSERT OR REPLACE INTO sync_watermarks
             (source_key, cursor, etag, last_modified, synced_at_ms)
             VALUES (?, ?, ?, ?, ?)",
        )?;
        for wm in watermarks {
            wm_stmt.execute(params![
                wm.source_key,
                wm.cursor,
                wm.etag,
                wm.last_modified,
                wm.synced_at_ms
            ])?;
        }
        wm_stmt.execute(params![
            WM_SEC_GENERATION,
            format!("{next_sec_gen:020}"),
            Option::<String>::None,
            Option::<String>::None,
            sec_gen_ms
        ])?;
        drop(wm_stmt);

        pre_commit(&actual_preserved_with_shas)?;
        tx.commit()?;
        let _ = self.conn.execute_batch("CHECKPOINT;");
        Ok(())
    }
}

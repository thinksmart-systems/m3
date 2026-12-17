use super::{
    AssumptionsStateMap, LakeAnnualRow, LakeDb, PeerComparison, PrevSecLakeSnapshot,
    ReadSnapshotTx, SEC_LAKE_EXTRACTOR_VERSION, SEC_LAKE_EXTRACTOR_VERSION_NUM,
    UNIVERSE_SELECT_COLS, UniverseDrawerDetails, UniverseFilter, UniverseRow, UniverseSummary,
    UniverseViewSnapshot, WM_SEC_EXTRACTOR_VERSION,
    quotes_watchlist::{
        RetainedRebuildTarget, get_annual_rows_by_cik_on_conn, load_all_universe_rows_on_conn,
        load_latest_valuation_basis_on_conn, read_assumptions_revision_on_conn,
        read_sec_generation_on_conn, rebuild_universe_row_from_retained_conn,
    },
    row_codec::{
        cmp_opt_desc, compute_exact_percentile, is_sql_primary_clamped, read_universe_row,
        round_for_sql, row_matches_exact_filter, rows_might_tie_on_sql_primary, sort_universe_rows,
        sql_primary_tie_filter, universe_primary_sort_sql, universe_sort_sql,
    },
    strike_freshness_bounds, strike_zone_fresh_sql_predicate,
};
use crate::{calculator, model::AnnualMetricRow, store};
use anyhow::{Context, Result, ensure};
use duckdb::{OptionalExt, ToSql, params, params_from_iter};
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};

impl LakeDb {
    pub fn screen_universe(&self, filter: &UniverseFilter) -> Result<Vec<UniverseRow>> {
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        self.screen_universe_inner(filter, store::now_ms())
    }

    pub(super) fn screen_universe_inner(
        &self,
        filter: &UniverseFilter,
        as_of_ms: u64,
    ) -> Result<Vec<UniverseRow>> {
        if filter.limit == 0 {
            return Ok(Vec::new());
        }

        let mut clauses: Vec<String> = Vec::new();
        let mut owned_params: Vec<Box<dyn ToSql>> = Vec::new();
        // Widen coarse SQL bounds slightly so SQL rounding never drops boundary rows
        // that pass exact Decimal refinement in Rust before LIMIT is applied.
        let eps = Decimal::new(1, 9);
        let has_eps_range_filter = filter.strike_zone_only
            || filter.positive_strict_oe_only
            || filter.min_roic_5y.is_some()
            || filter.max_sbc_to_ocf.is_some()
            || filter.max_share_change_3y.is_some()
            || filter.max_net_debt_to_oe.is_some();

        if filter.exclude_financials {
            clauses.push("is_financial = FALSE".to_owned());
        }
        if filter.positive_strict_oe_only {
            clauses.push(
                "strict_owner_earnings IS NOT NULL AND strict_owner_earnings >= -0.000001"
                    .to_owned(),
            );
        }
        if filter.in_price_pool_only {
            clauses.push("in_price_pool = TRUE".to_owned());
        }
        if filter.strike_zone_only {
            let (cutoff_date, cutoff_mkt_ms, max_mkt_ms) = strike_freshness_bounds(as_of_ms);
            clauses.push(strike_zone_fresh_sql_predicate().to_owned());
            owned_params.push(Box::new(round_for_sql(eps, 10)));
            owned_params.push(Box::new(cutoff_mkt_ms));
            owned_params.push(Box::new(max_mkt_ms));
            owned_params.push(Box::new(cutoff_date));
            owned_params.push(Box::new(cutoff_mkt_ms));
            owned_params.push(Box::new(max_mkt_ms));
        }
        if let Some(min_years) = filter.min_years_of_data {
            let min_y_i32 = i32::try_from(min_years).unwrap_or(i32::MAX);
            clauses.push("years_of_data >= ?".to_owned());
            owned_params.push(Box::new(min_y_i32));
        }
        if let Some(min_roic) = filter.min_roic_5y {
            clauses.push("roic_5y_avg_pct IS NOT NULL AND roic_5y_avg_pct >= ?".to_owned());
            owned_params.push(Box::new(round_for_sql(min_roic - eps, 10)));
        }
        if let Some(max_sbc) = filter.max_sbc_to_ocf {
            clauses.push("sbc_to_ocf_pct IS NOT NULL AND sbc_to_ocf_pct <= ?".to_owned());
            owned_params.push(Box::new(round_for_sql(max_sbc + eps, 10)));
        }
        if let Some(max_share) = filter.max_share_change_3y {
            clauses.push("share_change_3y_pct IS NOT NULL AND share_change_3y_pct <= ?".to_owned());
            owned_params.push(Box::new(round_for_sql(max_share + eps, 10)));
        }
        if let Some(max_nd) = filter.max_net_debt_to_oe {
            clauses.push("net_debt_to_oe IS NOT NULL AND net_debt_to_oe <= ?".to_owned());
            owned_params.push(Box::new(round_for_sql(max_nd + eps, 10)));
        }
        if let Some(q) = filter
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let needle = q.to_ascii_lowercase();
            clauses.push(
                "(CONTAINS(LOWER(ticker), ?)
                  OR CONTAINS(LOWER(name), ?)
                  OR CONTAINS(LOWER(cik), ?)
                  OR CONTAINS(LOWER(exchange), ?)
                  OR CONTAINS(LOWER(COALESCE(sic_description, '')), ?)
                  OR CONTAINS(COALESCE(CAST(sic AS VARCHAR), ''), ?))"
                    .to_owned(),
            );
            for _ in 0..6 {
                owned_params.push(Box::new(needle.clone()));
            }
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };

        if filter.limit == 0 {
            return Ok(Vec::new());
        }
        let mut out = if !has_eps_range_filter {
            let order_sql = universe_sort_sql(filter.sort_by, filter.sort_asc);
            let sql_limit = i64::try_from(filter.limit.saturating_add(1)).unwrap_or(i64::MAX);
            let mut fast_params: Vec<Box<dyn ToSql>> = owned_params;
            fast_params.push(Box::new(sql_limit));
            let fast_sql = format!(
                "SELECT {UNIVERSE_SELECT_COLS} FROM universe_snapshot {where_sql} ORDER BY {order_sql} LIMIT ?"
            );
            let mut stmt = self.conn.prepare(&fast_sql)?;
            let refs = fast_params.iter().map(|b| b.as_ref());
            let rows = stmt.query_map(params_from_iter(refs), read_universe_row)?;
            let mut initial = Vec::with_capacity(filter.limit.min(8_192));
            for row in rows {
                let r = row?;
                if row_matches_exact_filter(&r, filter) {
                    initial.push(r);
                }
            }
            if initial.len() > filter.limit
                && let (Some(boundary), Some(next_row)) =
                    (initial.get(filter.limit - 1), initial.get(filter.limit))
                && rows_might_tie_on_sql_primary(boundary, next_row, filter.sort_by)
            {
                let any_clamped = initial
                    .iter()
                    .any(|r| is_sql_primary_clamped(r, filter.sort_by));
                let _ = fast_params.pop();
                if !any_clamped {
                    let first_tie_idx = initial[..filter.limit]
                        .iter()
                        .position(|r| rows_might_tie_on_sql_primary(r, boundary, filter.sort_by))
                        .unwrap_or(filter.limit);
                    let (tie_pred, tie_param_opt) =
                        sql_primary_tie_filter(boundary, filter.sort_by);
                    let tie_where_sql = if clauses.is_empty() {
                        format!("WHERE {tie_pred}")
                    } else {
                        format!("{where_sql} AND {tie_pred}")
                    };
                    if let Some(tie_param) = tie_param_opt {
                        fast_params.push(tie_param);
                    }
                    let tie_sql = format!(
                        "SELECT {UNIVERSE_SELECT_COLS} FROM universe_snapshot {tie_where_sql}"
                    );
                    let mut tie_stmt = self.conn.prepare(&tie_sql)?;
                    let tie_refs = fast_params.iter().map(|b| b.as_ref());
                    let tie_rows =
                        tie_stmt.query_map(params_from_iter(tie_refs), read_universe_row)?;
                    initial.truncate(first_tie_idx);
                    for row in tie_rows {
                        let r = row?;
                        if row_matches_exact_filter(&r, filter) {
                            initial.push(r);
                        }
                    }
                    initial
                } else {
                    let primary_sql = universe_primary_sort_sql(filter.sort_by, filter.sort_asc);
                    fast_params.push(Box::new(i64::try_from(filter.limit).unwrap_or(i64::MAX)));
                    let tie_sql = format!(
                        "SELECT {UNIVERSE_SELECT_COLS} FROM universe_snapshot {where_sql}
                         QUALIFY RANK() OVER (ORDER BY {primary_sql}) <= ?
                         ORDER BY {order_sql}"
                    );
                    let mut tie_stmt = self.conn.prepare(&tie_sql)?;
                    let tie_refs = fast_params.iter().map(|b| b.as_ref());
                    let tie_rows =
                        tie_stmt.query_map(params_from_iter(tie_refs), read_universe_row)?;
                    let mut expanded = Vec::new();
                    for row in tie_rows {
                        let r = row?;
                        if row_matches_exact_filter(&r, filter) {
                            expanded.push(r);
                        }
                    }
                    expanded
                }
            } else {
                initial
            }
        } else {
            let full_sql =
                format!("SELECT {UNIVERSE_SELECT_COLS} FROM universe_snapshot {where_sql}");
            let mut stmt = self.conn.prepare(&full_sql)?;
            let refs = owned_params.iter().map(|b| b.as_ref());
            let rows = stmt.query_map(params_from_iter(refs), read_universe_row)?;
            let mut matched = Vec::new();
            for row in rows {
                let r = row?;
                if row_matches_exact_filter(&r, filter) {
                    matched.push(r);
                }
            }
            matched
        };
        sort_universe_rows(&mut out, filter.sort_by, filter.sort_asc);
        out.truncate(filter.limit);
        Ok(out)
    }

    #[tracing::instrument(skip(self), fields(ticker = %ticker, limit))]
    pub fn query_peers(&self, ticker: &str, limit: usize) -> Result<PeerComparison> {
        let upper = ticker.trim().to_ascii_uppercase();
        ensure!(!upper.is_empty(), "ticker must not be empty");
        let _tx = ReadSnapshotTx::begin(&self.conn)?;

        let target_sql = format!(
            "SELECT {UNIVERSE_SELECT_COLS}
             FROM universe_snapshot
             WHERE UPPER(ticker) = ?
             ORDER BY years_of_data DESC, quality_score DESC
             LIMIT 1"
        );
        let target = self
            .conn
            .query_row(&target_sql, [&upper], read_universe_row)
            .optional()?
            .with_context(|| format!("ticker {upper} not found in universe_snapshot"))?;

        self.query_peers_for_target(target, limit)
    }

    fn query_peers_by_cik_inner(&self, cik: &str, limit: usize) -> Result<Option<PeerComparison>> {
        let target_sql = format!(
            "SELECT {UNIVERSE_SELECT_COLS}
             FROM universe_snapshot
             WHERE cik = ?"
        );
        let Some(target) = self
            .conn
            .query_row(&target_sql, [cik], read_universe_row)
            .optional()?
        else {
            return Ok(None);
        };
        Ok(Some(self.query_peers_for_target(target, limit)?))
    }

    fn query_peers_for_target(&self, target: UniverseRow, limit: usize) -> Result<PeerComparison> {
        let (extra_where, extra_params, sic_group) = self.select_peer_cohort(&target)?;

        let cohort_sql = format!(
            "SELECT {UNIVERSE_SELECT_COLS}
             FROM universe_snapshot
             WHERE years_of_data > 0 AND is_financial = ? AND cik != ? {extra_where}"
        );
        let mut cohort_params: Vec<Box<dyn ToSql>> =
            vec![Box::new(target.is_financial), Box::new(target.cik.clone())];
        for p in &extra_params {
            cohort_params.push(Box::new(*p));
        }
        let mut stmt = self.conn.prepare(&cohort_sql)?;
        let rows = stmt.query_map(
            params_from_iter(cohort_params.iter().map(|b| b.as_ref())),
            read_universe_row,
        )?;
        let mut cohort = Vec::new();
        for r in rows {
            cohort.push(r?);
        }
        let peer_count = cohort.len();

        let roic_percentile = compute_exact_percentile(
            target.roic_5y_avg_pct,
            cohort.iter().filter_map(|r| r.roic_5y_avg_pct),
        );
        let gross_margin_percentile = compute_exact_percentile(
            target.gross_margin_5y_avg_pct,
            cohort.iter().filter_map(|r| r.gross_margin_5y_avg_pct),
        );
        let strict_fcf_yield_percentile = compute_exact_percentile(
            target.strict_fcf_yield_pct,
            cohort.iter().filter_map(|r| r.strict_fcf_yield_pct),
        );

        cohort.sort_by(|a, b| {
            b.quality_score
                .cmp(&a.quality_score)
                .then_with(|| cmp_opt_desc(a.roic_5y_avg_pct, b.roic_5y_avg_pct))
                .then_with(|| a.ticker.cmp(&b.ticker))
        });
        cohort.truncate(limit);

        Ok(PeerComparison {
            target,
            sic_group,
            peer_count,
            roic_percentile,
            gross_margin_percentile,
            strict_fcf_yield_percentile,
            top_peers: cohort,
        })
    }

    fn select_peer_cohort(&self, target: &UniverseRow) -> Result<(String, Vec<i32>, String)> {
        if let Some(sic) = target.sic {
            let sic_i32 = i32::try_from(sic).unwrap_or(0);
            let exact_count: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM universe_snapshot
                 WHERE years_of_data > 0 AND is_financial = ? AND cik != ? AND sic = ?",
                params![target.is_financial, target.cik, sic_i32],
                |row| row.get(0),
            )?;
            if exact_count >= 3 {
                let label = match target.sic_description.as_deref().map(str::trim) {
                    Some(desc) if !desc.is_empty() => format!("SIC {sic} · {desc}"),
                    _ => format!("SIC {sic}"),
                };
                return Ok(("AND sic = ?".to_owned(), vec![sic_i32], label));
            }

            let major = sic_i32 / 100;
            let lo = major * 100;
            let hi = lo + 99;
            let major_count: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM universe_snapshot
                 WHERE years_of_data > 0 AND is_financial = ? AND cik != ? AND sic BETWEEN ? AND ?",
                params![target.is_financial, target.cik, lo, hi],
                |row| row.get(0),
            )?;
            if major_count >= 3 {
                return Ok((
                    "AND sic BETWEEN ? AND ?".to_owned(),
                    vec![lo, hi],
                    format!("SIC {major:02}xx (expanded from {sic})"),
                ));
            }
        }

        let fallback_label = if target.is_financial {
            "All Financials".to_owned()
        } else {
            "All Non-Financials".to_owned()
        };
        Ok((String::new(), Vec::new(), fallback_label))
    }

    pub fn universe_summary(&self) -> Result<UniverseSummary> {
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        self.universe_summary_inner(store::now_ms())
    }

    pub(super) fn universe_summary_inner(&self, as_of_ms: u64) -> Result<UniverseSummary> {
        Ok(self.universe_summary_with_strike_ciks_inner(as_of_ms)?.0)
    }

    fn universe_summary_with_strike_ciks_inner(
        &self,
        as_of_ms: u64,
    ) -> Result<(UniverseSummary, HashSet<String>)> {
        let (total, parsed, non_fin, pool, priced): (i64, i64, i64, i64, i64) =
            self.conn.query_row(
                "SELECT
                    COUNT(*),
                    COUNT(*) FILTER (WHERE years_of_data > 0),
                    COUNT(*) FILTER (WHERE is_financial = FALSE),
                    COUNT(*) FILTER (WHERE in_price_pool = TRUE),
                    COUNT(*) FILTER (WHERE latest_price IS NOT NULL)
                 FROM universe_snapshot",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )?;

        let eps = Decimal::new(1, 6);
        let (cutoff_date, cutoff_mkt_ms, max_mkt_ms) = strike_freshness_bounds(as_of_ms);
        let strike_sql = format!(
            "SELECT {UNIVERSE_SELECT_COLS} FROM universe_snapshot WHERE {}",
            strike_zone_fresh_sql_predicate()
        );
        let mut strike_stmt = self.conn.prepare(&strike_sql)?;
        let strike_rows = strike_stmt.query_map(
            params![
                round_for_sql(eps, 10),
                cutoff_mkt_ms,
                max_mkt_ms,
                cutoff_date,
                cutoff_mkt_ms,
                max_mkt_ms
            ],
            read_universe_row,
        )?;
        let mut strike_zone_ciks = HashSet::new();
        for row_res in strike_rows {
            let row = row_res?;
            if row
                .distance_to_strike_pct
                .is_some_and(|d| d <= Decimal::ZERO)
            {
                strike_zone_ciks.insert(row.cik);
            }
        }

        let last_sec_sync_ms: Option<u64> = self
            .conn
            .query_row(
                "SELECT MAX(synced_at_ms) FROM sync_watermarks
                 WHERE source_key IN ('sec_companyfacts_zip', 'sec_sync')",
                [],
                |row| row.get(0),
            )
            .optional()?
            .flatten();

        let last_price_sync_ms: Option<u64> = self
            .conn
            .query_row(
                "SELECT MAX(synced_at_ms) FROM sync_watermarks
                 WHERE source_key = 'yahoo_prices'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .flatten();

        let to_usize = |v: i64| usize::try_from(v.max(0)).unwrap_or(0);
        let summary = UniverseSummary {
            total_companies: to_usize(total),
            parsed_financial_companies: to_usize(parsed),
            non_financial_companies: to_usize(non_fin),
            quality_pool_count: to_usize(pool),
            priced_count: to_usize(priced),
            strike_zone_count: strike_zone_ciks.len(),
            last_sec_sync_ms,
            last_price_sync_ms,
        };
        Ok((summary, strike_zone_ciks))
    }

    #[cfg(test)]
    pub fn get_annual_rows(&self, ticker: &str) -> Result<Vec<LakeAnnualRow>> {
        let upper = ticker.trim().to_ascii_uppercase();
        ensure!(!upper.is_empty(), "ticker must not be empty");
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let mut stmt = self.conn.prepare(
            "SELECT
                cik, ticker, fiscal_year, label, period_end, filed,
                revenue, gross_profit, gross_margin_pct, ebit, nopat, invested_capital,
                roic_pct, roic_note, roic_total_capital_pct, ocf, capex, fcf, sbc,
                strict_owner_earnings, sbc_to_ocf_pct, buybacks, cash_and_st, total_debt,
                net_debt, equity, diluted_shares, ending_shares, raw_sha256,
                provenance_json, exact_decimals_json
             FROM facts_annual
             WHERE UPPER(ticker) = ?
             ORDER BY fiscal_year ASC, period_end ASC",
        )?;
        let rows = stmt.query_map([&upper], super::row_codec::read_annual_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn get_annual_rows_by_cik_inner(&self, cik: &str) -> Result<Vec<LakeAnnualRow>> {
        get_annual_rows_by_cik_on_conn(&self.conn, cik)
    }

    pub fn load_universe_snapshot(
        &self,
        filter: &UniverseFilter,
        selected_cik: Option<&str>,
        peer_limit: usize,
    ) -> Result<UniverseViewSnapshot> {
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let as_of_ms = store::now_ms();
        let (summary, strike_zone_ciks) = self.universe_summary_with_strike_ciks_inner(as_of_ms)?;
        let rows = self.screen_universe_inner(filter, as_of_ms)?;
        let target_cik = selected_cik
            .filter(|cik| rows.iter().any(|r| r.cik == *cik))
            .or_else(|| rows.first().map(|r| r.cik.as_str()));
        let selected_details = match target_cik {
            Some(cik) => self.load_drawer_details_by_cik_inner(cik, peer_limit)?,
            None => None,
        };
        Ok(UniverseViewSnapshot {
            summary,
            rows,
            selected_details,
            strike_zone_ciks,
        })
    }

    pub fn load_drawer_details_by_ticker(
        &self,
        ticker: &str,
        peer_limit: usize,
    ) -> Result<Option<UniverseDrawerDetails>> {
        let trimmed = ticker.trim();
        if trimmed.is_empty() || !self.table_exists("universe_snapshot")? {
            return Ok(None);
        }
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let Some(cik) = self
            .conn
            .query_row(
                "SELECT cik
                 FROM universe_snapshot
                 WHERE UPPER(ticker) = UPPER(?)
                 ORDER BY in_watchlist DESC, quality_score DESC, cik ASC
                 LIMIT 1",
                [trimmed],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        self.load_drawer_details_by_cik_inner(&cik, peer_limit)
    }

    pub fn load_drawer_details_by_cik(
        &self,
        cik: &str,
        peer_limit: usize,
    ) -> Result<Option<UniverseDrawerDetails>> {
        let trimmed = cik.trim();
        ensure!(!trimmed.is_empty(), "cik must not be empty");
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        self.load_drawer_details_by_cik_inner(trimmed, peer_limit)
    }

    fn load_drawer_details_by_cik_inner(
        &self,
        cik: &str,
        peer_limit: usize,
    ) -> Result<Option<UniverseDrawerDetails>> {
        let row_sql = format!("SELECT {UNIVERSE_SELECT_COLS} FROM universe_snapshot WHERE cik = ?");
        let Some(row) = self
            .conn
            .query_row(&row_sql, [cik], read_universe_row)
            .optional()?
        else {
            return Ok(None);
        };
        let annuals = self.get_annual_rows_by_cik_inner(cik)?;
        let peers = self.query_peers_by_cik_inner(cik, peer_limit)?;
        Ok(Some(UniverseDrawerDetails {
            row,
            annuals,
            peers,
        }))
    }

    pub fn load_universe_rows_by_tickers(&self, tickers: &[String]) -> Result<Vec<UniverseRow>> {
        let mut norm_tickers: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for raw in tickers {
            let up = raw.trim().to_ascii_uppercase();
            if !up.is_empty() && seen.insert(up.clone()) {
                norm_tickers.push(up);
            }
        }
        if norm_tickers.is_empty() || !self.table_exists("universe_snapshot")? {
            return Ok(Vec::new());
        }
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let placeholders = vec!["?"; norm_tickers.len()].join(", ");
        let sql = format!(
            "SELECT {UNIVERSE_SELECT_COLS}
             FROM universe_snapshot
             WHERE UPPER(ticker) IN ({placeholders})
             ORDER BY in_watchlist DESC, quality_score DESC, cik ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let params: Vec<Box<dyn ToSql>> = norm_tickers
            .iter()
            .map(|t| Box::new(t.clone()) as Box<dyn ToSql>)
            .collect();
        let refs = params.iter().map(|b| b.as_ref());
        let rows = stmt.query_map(params_from_iter(refs), read_universe_row)?;
        let mut by_ticker: HashMap<String, UniverseRow> = HashMap::new();
        for r in rows {
            let row = r?;
            let key = row.ticker.to_ascii_uppercase();
            by_ticker.entry(key).or_insert(row);
        }
        let mut ordered = Vec::with_capacity(by_ticker.len());
        for t in norm_tickers {
            if let Some(row) = by_ticker.remove(&t) {
                ordered.push(row);
            }
        }
        Ok(ordered)
    }

    pub fn load_universe_rows_by_sic(&self, sic: u32, limit: usize) -> Result<Vec<UniverseRow>> {
        if limit == 0 || !self.table_exists("universe_snapshot")? {
            return Ok(Vec::new());
        }
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let sql_limit = i64::try_from(limit).unwrap_or(10);
        let sql = format!(
            "SELECT {UNIVERSE_SELECT_COLS}
             FROM universe_snapshot
             WHERE sic = ?
             ORDER BY quality_score DESC, ticker ASC
             LIMIT ?"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![i64::from(sic), sql_limit], read_universe_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn search_universe_top_tickers(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<UniverseRow>> {
        let trimmed = query.trim();
        if trimmed.is_empty() || limit == 0 || !self.table_exists("universe_snapshot")? {
            return Ok(Vec::new());
        }
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let pattern = format!("%{}%", trimmed.to_ascii_lowercase());
        let sql_limit = i64::try_from(limit).unwrap_or(10);
        let sql = format!(
            "SELECT {UNIVERSE_SELECT_COLS}
             FROM universe_snapshot
             WHERE LOWER(ticker) LIKE ?
                OR LOWER(name) LIKE ?
                OR LOWER(COALESCE(sic_description, '')) LIKE ?
             ORDER BY
                CASE WHEN UPPER(ticker) = UPPER(?) THEN 0 ELSE 1 END ASC,
                quality_score DESC,
                ticker ASC
             LIMIT ?"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![pattern, pattern, pattern, trimmed, sql_limit],
            read_universe_row,
        )?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn count_sec_10k_chunks_by_ticker(
        &self,
        tickers: &[String],
    ) -> Result<HashMap<String, usize>> {
        let norm: Vec<String> = tickers
            .iter()
            .map(|t| t.trim().to_ascii_uppercase())
            .filter(|t| !t.is_empty())
            .collect();
        if norm.is_empty() || !self.table_exists("doc_chunks")? {
            return Ok(HashMap::new());
        }
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let placeholders = vec!["?"; norm.len()].join(", ");
        let sql = format!(
            "SELECT UPPER(ticker), COUNT(*)
             FROM doc_chunks
             WHERE UPPER(ticker) IN ({placeholders})
               AND doc_type = 'sec_10k'
             GROUP BY UPPER(ticker)"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let params: Vec<Box<dyn ToSql>> = norm
            .iter()
            .map(|t| Box::new(t.clone()) as Box<dyn ToSql>)
            .collect();
        let refs = params.iter().map(|b| b.as_ref());
        let rows = stmt.query_map(params_from_iter(refs), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut out = HashMap::new();
        for r in rows {
            let (t, cnt) = r?;
            out.insert(t, usize::try_from(cnt.max(0)).unwrap_or(0));
        }
        Ok(out)
    }

    pub(crate) fn load_previous_sec_snapshot(&self) -> Result<PrevSecLakeSnapshot> {
        let mut all_ciks = HashSet::new();
        let mut parsed_ciks = HashSet::new();
        let mut classified_sic_ciks = HashSet::new();
        let mut sic_map = HashMap::new();
        let mut parsed_rows = HashMap::new();
        let mut ttm_ciks = HashSet::new();
        let mut extractor_versions = HashMap::new();
        let mut annual_period_ends: HashMap<String, Vec<String>> = HashMap::new();
        let mut ttm_period_ends: HashMap<String, String> = HashMap::new();

        {
            let mut ann_stmt = self
                .conn
                .prepare("SELECT cik, period_end FROM facts_annual ORDER BY cik, period_end")?;
            let ann_rows =
                ann_stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for r in ann_rows {
                let (cik, period_end) = r?;
                annual_period_ends.entry(cik).or_default().push(period_end);
            }
        }
        {
            let mut ttm_stmt = self.conn.prepare("SELECT cik, period_end FROM facts_ttm")?;
            let ttm_rows =
                ttm_stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for r in ttm_rows {
                let (cik, period_end) = r?;
                ttm_ciks.insert(cik.clone());
                ttm_period_ends.insert(cik, period_end);
            }
        }
        {
            let mut ext_stmt = self.conn.prepare(
                "SELECT cik, COALESCE(extractor_version, 0) FROM universe_snapshot WHERE years_of_data > 0",
            )?;
            let ext_rows = ext_stmt.query_map([], |r| {
                let cik: String = r.get(0)?;
                let v: i32 = r.get(1)?;
                Ok((cik, u32::try_from(v.max(0)).unwrap_or(0)))
            })?;
            for r in ext_rows {
                let (cik, ver) = r?;
                extractor_versions.insert(cik, ver);
            }
        }

        let sql = format!("SELECT {UNIVERSE_SELECT_COLS} FROM universe_snapshot");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], read_universe_row)?;
        for r in rows {
            let row = r?;
            all_ciks.insert(row.cik.clone());
            if row.sic.is_some() || row.sic_description.is_some() {
                if row.sic.is_some() {
                    classified_sic_ciks.insert(row.cik.clone());
                }
                sic_map.insert(row.cik.clone(), (row.sic, row.sic_description.clone()));
            }
            if row.years_of_data > 0 {
                parsed_ciks.insert(row.cik.clone());
                parsed_rows.insert(row.cik.clone(), row);
            }
        }
        // Rebuild snapshot rows for inactive/delisted issuers whose retained facts survive in DuckDB
        // so relisting in a subsequent sync preserves Scheme 1 scoring even if the incoming parse is partial.
        let now_ms = store::now_ms();
        let mut inactive_stmt = self.conn.prepare(
            "SELECT cik, ticker, name, exchange, sic, sic_description
             FROM companies
             WHERE cik NOT IN (SELECT cik FROM universe_snapshot)
               AND EXISTS (SELECT 1 FROM facts_annual a WHERE a.cik = companies.cik)",
        )?;
        let inactive_rows = inactive_stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<i32>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        for r in inactive_rows {
            let (cik, ticker, name, exchange, sic_i32, sic_description) = r?;
            let sic = sic_i32.and_then(|v| u32::try_from(v).ok());
            if sic.is_some() || sic_description.is_some() {
                if sic.is_some() {
                    classified_sic_ciks.insert(cik.clone());
                }
                sic_map
                    .entry(cik.clone())
                    .or_insert((sic, sic_description.clone()));
            }
            if let std::collections::hash_map::Entry::Vacant(e) = parsed_rows.entry(cik.clone()) {
                let target = RetainedRebuildTarget {
                    cik: &cik,
                    ticker: &ticker,
                    name: &name,
                    exchange: &exchange,
                    sic,
                    sic_description: sic_description.as_deref(),
                    in_price_pool: false,
                    wl_entry: None,
                    cached_price: None,
                    is_non_common_listing: false,
                    now_ms,
                };
                if let Some(rebuilt) = rebuild_universe_row_from_retained_conn(&self.conn, &target)?
                    && rebuilt.years_of_data > 0
                {
                    // Inactive retained issuers stay out of parsed_ciks so delistings do not
                    // inflate the active parsed shrinkage denominator, while parsed_rows keeps relist history.
                    e.insert(rebuilt);
                }
            }
        }
        Ok(PrevSecLakeSnapshot {
            all_ciks,
            parsed_ciks,
            ttm_ciks,
            classified_sic_ciks,
            sic_map,
            parsed_rows,
            extractor_versions,
            annual_period_ends,
            ttm_period_ends,
        })
    }

    pub(crate) fn read_sec_generation(&self) -> Result<Option<(u64, u64)>> {
        read_sec_generation_on_conn(&self.conn)
    }

    pub(crate) fn load_assumptions_state(&self) -> Result<(u64, AssumptionsStateMap)> {
        let rev = read_assumptions_revision_on_conn(&self.conn)?;
        let mut map = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT cik, assumptions_digest, COALESCE(assumptions_rev, 0) FROM universe_snapshot",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, u64>(2)?,
            ))
        })?;
        for r in rows {
            let (cik, dig_opt, row_rev) = r?;
            if let Some(dig) = dig_opt {
                map.insert(cik, (dig, row_rev));
            }
        }
        Ok((rev, map))
    }

    #[cfg(test)]
    pub(crate) fn load_parsed_and_classified_ciks(
        &self,
    ) -> Result<(HashSet<String>, HashSet<String>)> {
        let snap = self.load_previous_sec_snapshot()?;
        Ok((snap.parsed_ciks, snap.classified_sic_ciks))
    }

    pub(crate) fn has_missing_exact_decimals(&self) -> Result<bool> {
        let target_ver = i32::try_from(SEC_LAKE_EXTRACTOR_VERSION_NUM).unwrap_or(i32::MAX);
        self.conn
            .query_row(
                "SELECT NOT EXISTS(
                    SELECT 1 FROM sync_watermarks
                    WHERE source_key = ? AND cursor = ?
                 ) OR EXISTS(
                    SELECT 1 FROM universe_snapshot
                    WHERE years_of_data > 0 AND COALESCE(extractor_version, 0) < ?
                 ) OR EXISTS(
                    SELECT 1 FROM facts_ttm
                    WHERE exact_decimals_json IS NULL OR exact_decimals_json = ''
                       OR NOT CONTAINS(provenance_json, '\"field\":\"ytd_buybacks\"')
                       OR (provenance_json LIKE '%\"field\":\"ttm_sbc\",\"source_tag\":\"absent\"%' AND strict_owner_earnings IS NOT NULL)
                       OR (provenance_json LIKE '%\"field\":\"ttm_buybacks\",\"source_tag\":\"absent\"%' AND buybacks IS NOT NULL)
                       OR (provenance_json LIKE '%\"field\":\"ytd_buybacks\",\"source_tag\":\"absent\"%' AND ytd_buybacks IS NOT NULL)
                       OR (provenance_json LIKE '%\"field\":\"ttm_total_debt\",\"source_tag\":\"absent\"%' AND (total_debt IS NOT NULL OR net_debt IS NOT NULL OR invested_capital IS NOT NULL))
                       OR (provenance_json LIKE '%\"field\":\"ttm_cash_and_st\",\"source_tag\":\"absent\"%' AND (cash_and_st IS NOT NULL OR net_debt IS NOT NULL OR invested_capital IS NOT NULL))
                       OR (provenance_json LIKE '%\"field\":\"ttm_tax_expense\",\"source_tag\":\"absent\"%' AND nopat IS NOT NULL)
                 ) OR EXISTS(
                    SELECT 1 FROM facts_annual
                    WHERE (provenance_json LIKE '%\"field\":\"sbc\",\"source_tag\":\"absent\"%' AND strict_owner_earnings IS NOT NULL)
                       OR (provenance_json LIKE '%\"field\":\"buybacks\",\"source_tag\":\"absent\"%' AND buybacks IS NOT NULL)
                       OR (provenance_json LIKE '%\"field\":\"total_debt\",\"source_tag\":\"absent\"%' AND (total_debt IS NOT NULL OR net_debt IS NOT NULL OR invested_capital IS NOT NULL))
                       OR (provenance_json LIKE '%\"field\":\"cash_and_st\",\"source_tag\":\"absent\"%' AND (cash_and_st IS NOT NULL OR net_debt IS NOT NULL OR invested_capital IS NOT NULL))
                       OR (provenance_json LIKE '%\"field\":\"tax_expense\",\"source_tag\":\"absent\"%' AND nopat IS NOT NULL)
                 ) OR EXISTS(
                    SELECT 1 FROM universe_snapshot
                    WHERE exact_decimals_json IS NULL OR exact_decimals_json = ''
                       OR (latest_price IS NOT NULL AND quote_market_time_ms IS NULL)
                 )",
                params![WM_SEC_EXTRACTOR_VERSION, SEC_LAKE_EXTRACTOR_VERSION, target_ver],
                |row| row.get(0),
            )
            .context("check missing exact_decimals_json or extractor version")
    }
    pub(crate) fn load_all_universe_rows(&self) -> Result<Vec<UniverseRow>> {
        load_all_universe_rows_on_conn(&self.conn)
    }

    pub(crate) fn load_latest_valuation_basis(
        &self,
    ) -> Result<HashMap<String, (&'static str, AnnualMetricRow, calculator::ValuationGuards)>> {
        load_latest_valuation_basis_on_conn(&self.conn)
    }
}

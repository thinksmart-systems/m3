use super::parse::{is_filing_stale, row_has_share_basis_mismatch};
use super::*;

#[allow(dead_code)]
pub fn compute_quality_score(row: &UniverseRow, report: &MungerReport) -> Decimal {
    compute_quality_score_with_warnings(row, report, &report.warnings)
}

pub(super) fn compute_quality_score_with_warnings(
    row: &UniverseRow,
    report: &MungerReport,
    warnings: &[crate::model::WarningFlag],
) -> Decimal {
    if row.is_financial
        || row.years_of_data < 5
        || warnings.iter().any(|w| w.code == "NON_CONSECUTIVE_5Y")
    {
        return Decimal::ZERO;
    }

    let mut score = Decimal::ZERO;

    // 1. Data history (15 pts; strictly requires >= 5 valid fiscal years)
    score += Decimal::from(15);

    // 2. Positive strict owner earnings (0..15)
    let positive_oe = row
        .strict_owner_earnings
        .is_some_and(|oe| oe > Decimal::ZERO);
    if positive_oe {
        score += Decimal::from(15);
    }

    // 3. 5Y ROIC average (0..25)
    if let Some(roic) = row.roic_5y_avg_pct
        && roic > Decimal::ZERO
    {
        let roic_pts = if roic >= Decimal::from(30) {
            Decimal::from(25)
        } else if roic >= Decimal::from(20) {
            Decimal::from(20) + ((roic - Decimal::from(20)) / Decimal::from(2))
        } else if roic >= Decimal::from(15) {
            Decimal::from(15) + (roic - Decimal::from(15))
        } else if roic >= Decimal::from(10) {
            Decimal::from(8) + ((roic - Decimal::from(10)) * Decimal::new(14, 1))
        } else {
            (roic * Decimal::new(8, 1)).min(Decimal::from(8))
        };
        score += roic_pts;
    } else if positive_oe {
        // Negative invested capital (e.g. high buybacks or net cash) while earning positive OE:
        // check total capital ROIC as modest secondary quality signal (unavailable when tax_expense is absent).
        let latest_tot_roic = report
            .ttm_row
            .as_ref()
            .or_else(|| report.annual_rows.last())
            .and_then(|r| r.roic_total_capital_pct);
        if let Some(tot) = latest_tot_roic
            && tot >= Decimal::from(15)
        {
            score += Decimal::from(14);
        }
    }

    // 4. ROIC stability (0..10)
    if let (Some(avg), Some(std)) = (row.roic_5y_avg_pct, row.roic_5y_stddev_pct)
        && avg > Decimal::ZERO
    {
        score += if std <= Decimal::from(3) {
            Decimal::from(10)
        } else if std <= Decimal::from(8) {
            Decimal::from(7)
        } else if std <= Decimal::from(15) {
            Decimal::from(4)
        } else {
            Decimal::ONE
        };
    }

    // 5. Gross margin stability (0..10)
    if let Some(gm_std) = row.gross_margin_5y_stddev_pct {
        score += if gm_std <= Decimal::new(15, 1) {
            Decimal::from(10)
        } else if gm_std <= Decimal::from(3) {
            Decimal::from(7)
        } else if gm_std <= Decimal::from(5) {
            Decimal::from(4)
        } else {
            Decimal::ZERO
        };
    }

    // 6. 3Y share dilution / buyback discipline (0..10)
    if let Some(sh3) = row.share_change_3y_pct {
        score += if sh3 <= Decimal::ZERO {
            Decimal::from(10)
        } else if sh3 <= Decimal::from(2) {
            Decimal::from(7)
        } else if sh3 <= Decimal::from(5) {
            Decimal::from(3)
        } else {
            Decimal::ZERO
        };
    }

    // 7. SBC / OCF discipline (0..10; skipped when SBC is unavailable/absent)
    if positive_oe && let Some(sbc_pct) = row.sbc_to_ocf_pct {
        score += if sbc_pct <= Decimal::from(5) {
            Decimal::from(10)
        } else if sbc_pct <= Decimal::from(15) {
            Decimal::from(7)
        } else if sbc_pct <= Decimal::from(25) {
            Decimal::from(4)
        } else {
            Decimal::ZERO
        };
    }

    // 8. Balance sheet leverage: Net debt / OE (0..5; skipped when total_debt is unavailable/absent)
    if report.net_debt.is_some_and(|nd| nd <= Decimal::ZERO) {
        score += Decimal::from(5);
    } else if let Some(nd_oe) = row.net_debt_to_oe {
        score += if nd_oe <= Decimal::ONE {
            Decimal::from(5)
        } else if nd_oe <= Decimal::new(25, 1) {
            Decimal::from(3)
        } else if nd_oe <= Decimal::from(4) {
            Decimal::ONE
        } else {
            Decimal::ZERO
        };
    }

    // 9. Warning penalty
    for w in warnings {
        match w.severity {
            WarningSeverity::Red => score -= Decimal::from(15),
            WarningSeverity::Amber => score -= Decimal::from(3),
            WarningSeverity::Info => {}
        }
    }

    if score < Decimal::ZERO {
        Decimal::ZERO
    } else if score > Decimal::from(100) {
        Decimal::from(100)
    } else {
        score.round_dp(2)
    }
}

pub(super) fn is_scheme1_eligible(row: &UniverseRow, now_ms: u64) -> bool {
    !row.is_financial
        && row.sic.is_some()
        && row.years_of_data >= 5
        && !row.warnings_json.contains("\"NON_CONSECUTIVE_5Y\"")
        && !is_filing_stale(row.latest_filing_end.as_deref(), now_ms)
        && row.strict_owner_earnings.is_some_and(|v| v > Decimal::ZERO)
        && !row_has_share_basis_mismatch(row)
}

pub(crate) fn assign_scheme1_quality_pool(
    snapshot: &mut [UniverseRow],
    prices_top: usize,
    now_ms: u64,
) -> usize {
    for row in snapshot.iter_mut() {
        row.in_price_pool = row.in_watchlist;
    }

    let mut ranked_indices: Vec<usize> = snapshot
        .iter()
        .enumerate()
        .filter(|(_, r)| is_scheme1_eligible(r, now_ms))
        .map(|(i, _)| i)
        .collect();

    ranked_indices.sort_by(|&a, &b| {
        let ra = &snapshot[a];
        let rb = &snapshot[b];
        rb.quality_score
            .cmp(&ra.quality_score)
            .then_with(|| ra.ticker.cmp(&rb.ticker))
    });

    for &idx in ranked_indices.iter().take(prices_top) {
        snapshot[idx].in_price_pool = true;
    }

    snapshot.iter().filter(|r| r.in_price_pool).count()
}

pub(super) fn resolve_price_snapshot_with_cache(
    mkt_client: &Client,
    paths: &WorkspacePaths,
    ticker: &str,
    force_refresh: bool,
    now_ms: u64,
    consecutive_rate_limits: &mut usize,
    report: &mut UniverseSyncReport,
) -> Option<(PriceSnapshot, bool)> {
    report.prices_attempted += 1;
    let cached_opt = store::load_cached_price_at(paths, ticker, now_ms);
    let cache_is_fresh = !force_refresh
        && cached_opt
            .as_ref()
            .is_some_and(|c| now_ms.saturating_sub(c.fetched_at_ms) < PRICE_CACHE_FRESH_MS);

    if cache_is_fresh {
        report.prices_cached_fallback += 1;
        return cached_opt.map(|c| (c, false));
    }
    if *consecutive_rate_limits >= 3 {
        if cached_opt.is_some() {
            report.prices_cached_fallback += 1;
        } else {
            report.prices_failed += 1;
        }
        return cached_opt.map(|c| (c, false));
    }

    thread::sleep(Duration::from_millis(140));
    match market::fetch_price_snapshot_with_status(
        mkt_client,
        ticker,
        &paths.price_path(ticker),
        now_ms,
    ) {
        Ok((snap, accepted)) => {
            *consecutive_rate_limits = 0;
            if accepted {
                report.prices_succeeded += 1;
                Some((snap, true))
            } else {
                report.prices_cached_fallback += 1;
                Some((snap, false))
            }
        }
        Err(err) => {
            let msg = format!("{ticker}: {err:#}");
            if msg.contains("429") || msg.contains("Too Many Requests") {
                *consecutive_rate_limits += 1;
                thread::sleep(Duration::from_secs(2));
            }
            if report.price_error_samples.len() < MAX_PRICE_ERR_SAMPLES {
                report.price_error_samples.push(msg);
            }
            if cached_opt.is_some() {
                report.prices_cached_fallback += 1;
            } else {
                report.prices_failed += 1;
            }
            cached_opt.map(|c| (c, false))
        }
    }
}

pub(super) struct PoolPriceSyncBatch {
    pub(super) price_rows: Vec<LakePriceDailyRow>,
    pub(super) updated_snapshot_rows: Vec<QuoteSnapshotUpdate>,
    pub(super) expected_assumptions_digests: HashMap<String, String>,
    pub(super) expected_assumptions_revs: HashMap<String, u64>,
    pub(super) price_watermarks: Vec<SyncWatermark>,
    pub(super) live_watchlist: Option<WatchlistFile>,
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(super) fn fetch_pool_prices_lock_free(
    paths: &WorkspacePaths,
    rows: &[UniverseRow],
    watchlist_file: Option<&WatchlistFile>,
    watchlist: &WatchlistLookup,
    basis_map: &HashMap<
        String,
        (
            &'static str,
            crate::model::AnnualMetricRow,
            calculator::ValuationGuards,
        ),
    >,
    assump_revs: &HashMap<String, u64>,
    force_refresh: bool,
    now_ms: u64,
    report: &mut UniverseSyncReport,
) -> Result<PoolPriceSyncBatch> {
    fetch_pool_prices_lock_free_with_progress(
        paths,
        rows,
        watchlist_file,
        watchlist,
        basis_map,
        assump_revs,
        force_refresh,
        now_ms,
        report,
        &mut |_, _| {},
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fetch_pool_prices_lock_free_with_progress(
    paths: &WorkspacePaths,
    rows: &[UniverseRow],
    watchlist_file: Option<&WatchlistFile>,
    watchlist: &WatchlistLookup,
    basis_map: &HashMap<
        String,
        (
            &'static str,
            crate::model::AnnualMetricRow,
            calculator::ValuationGuards,
        ),
    >,
    assump_revs: &HashMap<String, u64>,
    force_refresh: bool,
    now_ms: u64,
    report: &mut UniverseSyncReport,
    on_quote_progress: &mut dyn FnMut(usize, usize),
) -> Result<PoolPriceSyncBatch> {
    let mut pool_indices: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.in_price_pool)
        .map(|(i, _)| i)
        .collect();
    pool_indices.sort_by(|&a, &b| {
        let ra = &rows[a];
        let rb = &rows[b];
        rb.in_watchlist
            .cmp(&ra.in_watchlist)
            .then_with(|| rb.quality_score.cmp(&ra.quality_score))
            .then_with(|| ra.ticker.cmp(&rb.ticker))
    });

    let mkt_client = market::market_http_client()?;
    let mut consecutive_rate_limits = 0usize;
    let mut price_rows: Vec<LakePriceDailyRow> = Vec::with_capacity(pool_indices.len());
    let mut pending_pool_snaps: Vec<(&UniverseRow, PriceSnapshot)> =
        Vec::with_capacity(pool_indices.len());
    let mut synced_tickers: HashSet<String> = HashSet::new();
    let mut latest_live_trade_date: Option<String> = None;
    let total_pool = pool_indices.len();

    for (loop_idx, &idx) in pool_indices.iter().enumerate() {
        let row = &rows[idx];
        synced_tickers.insert(row.ticker.to_ascii_uppercase());
        let done_count = loop_idx + 1;
        let maybe_snap = resolve_price_snapshot_with_cache(
            &mkt_client,
            paths,
            &row.ticker,
            force_refresh,
            now_ms,
            &mut consecutive_rate_limits,
            report,
        );
        if done_count % 10 == 0 || done_count == total_pool {
            on_quote_progress(done_count, total_pool);
        }
        let Some((snap, is_live)) = maybe_snap else {
            continue;
        };

        let Some(trade_date) = market::trade_date_from_snapshot(&snap) else {
            continue;
        };
        if is_live
            && latest_live_trade_date
                .as_ref()
                .is_none_or(|prev| trade_date > *prev)
        {
            latest_live_trade_date = Some(trade_date.clone());
        }
        price_rows.push(LakePriceDailyRow {
            symbol: snap.symbol.clone(),
            trade_date,
            price: snap.price,
            previous_close: snap.previous_close,
            currency: snap.currency.clone(),
            exchange: snap.exchange.clone(),
            market_time_ms: snap.market_time_ms,
            fetched_at_ms: snap.fetched_at_ms,
            source_url: snap.source_url.clone(),
        });
        if !snap.symbol.eq_ignore_ascii_case(&row.ticker) {
            continue;
        }
        pending_pool_snaps.push((row, snap));
    }

    // Re-read live watchlist.json after potentially long quote network fetching and propagate
    // any parse/read failure instead of silently falling back to stale initial assumptions.
    let live_watchlist = load_watchlist_strict(paths)?;
    let live_lookup = live_watchlist
        .as_ref()
        .map(|wl| WatchlistLookup::from_opt(Some(wl)));
    let effective_lookup = live_lookup.as_ref().unwrap_or(watchlist);

    let rows_by_cik: HashMap<&str, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.cik.as_str(), i))
        .collect();
    let rows_by_ticker: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.ticker.to_ascii_uppercase(), i))
        .collect();

    // Ensure newly admitted SEC watchlist companies, non-SEC watchlist items (e.g. DSY.PA, 1810.HK),
    // and the configured benchmark (e.g. ^GSPC) are synced into prices_daily, AND attach fetched
    // quotes for newly admitted SEC companies to snapshot updates.
    if let Some(wl) = live_watchlist.as_ref().or(watchlist_file) {
        let extra_symbols = wl
            .companies
            .iter()
            .map(|c| (Some(c), c.ticker.as_str()))
            .chain(std::iter::once((None, wl.benchmark_symbol.as_str())));
        for (wl_entry_opt, sym) in extra_symbols {
            let upper = sym.trim().to_ascii_uppercase();
            if upper.is_empty() || !synced_tickers.insert(upper.clone()) {
                continue;
            }
            let Some((snap, is_live)) = resolve_price_snapshot_with_cache(
                &mkt_client,
                paths,
                &upper,
                force_refresh,
                now_ms,
                &mut consecutive_rate_limits,
                report,
            ) else {
                continue;
            };
            let Some(trade_date) = market::trade_date_from_snapshot(&snap) else {
                continue;
            };
            if is_live
                && latest_live_trade_date
                    .as_ref()
                    .is_none_or(|prev| trade_date > *prev)
            {
                latest_live_trade_date = Some(trade_date.clone());
            }
            price_rows.push(LakePriceDailyRow {
                symbol: snap.symbol.clone(),
                trade_date,
                price: snap.price,
                previous_close: snap.previous_close,
                currency: snap.currency.clone(),
                exchange: snap.exchange.clone(),
                market_time_ms: snap.market_time_ms,
                fetched_at_ms: snap.fetched_at_ms,
                source_url: snap.source_url.clone(),
            });
            if let Some(wl_co) = wl_entry_opt {
                let matched_row_idx = wl_co
                    .cik
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .and_then(|c| edgar::normalize_cik(c).ok())
                    .and_then(|norm_cik| rows_by_cik.get(norm_cik.as_str()).copied())
                    .or_else(|| rows_by_ticker.get(&upper).copied())
                    .filter(|&idx| {
                        rows[idx].ticker.eq_ignore_ascii_case(&snap.symbol)
                            && rows[idx].ticker.eq_ignore_ascii_case(&wl_co.ticker)
                    });
                if let Some(idx) = matched_row_idx {
                    pending_pool_snaps.push((&rows[idx], snap));
                }
            }
        }
    }

    let mut updated_snapshot_rows: Vec<QuoteSnapshotUpdate> =
        Vec::with_capacity(pending_pool_snaps.len());
    let mut expected_assumptions_digests: HashMap<String, String> =
        HashMap::with_capacity(pending_pool_snaps.len());
    let mut expected_assumptions_revs: HashMap<String, u64> =
        HashMap::with_capacity(pending_pool_snaps.len());
    for (row, snap) in pending_pool_snaps {
        if !snap.symbol.eq_ignore_ascii_case(&row.ticker) {
            continue;
        }
        let expected_basis_period_end = basis_map
            .get(&row.cik)
            .map(|(_, metric_row, _)| metric_row.period_end.clone());
        let mut quote_update = QuoteSnapshotUpdate {
            cik: row.cik.clone(),
            expected_ticker: snap.symbol.clone(),
            expected_raw_sha256: row.raw_sha256.clone(),
            expected_latest_filing_end: row.latest_filing_end.clone(),
            expected_basis_period_end,
            quote_market_time_ms: snap.market_time_ms,
            quote_fetched_at_ms: snap.fetched_at_ms,
            latest_price: Some(snap.price),
            strike_price: row.strike_price,
            distance_to_strike_pct: None,
            strict_fcf_yield_pct: None,
        };
        let initial_assump = watchlist
            .find(&row.ticker, &row.cik)
            .map(|w| w.assumptions.clone())
            .unwrap_or_else(default_assumptions);
        let assumptions = effective_lookup
            .find(&row.ticker, &row.cik)
            .map(|w| w.assumptions.clone())
            .unwrap_or_else(default_assumptions);
        expected_assumptions_digests
            .insert(row.cik.clone(), valuation_assumptions_digest(&assumptions));
        if assumptions == initial_assump
            && let Some(&rev) = assump_revs.get(&row.cik)
            && rev > 0
        {
            expected_assumptions_revs.insert(row.cik.clone(), rev);
        }
        if row_has_share_basis_mismatch(row) {
            quote_update.strike_price = None;
            quote_update.distance_to_strike_pct = None;
            quote_update.strict_fcf_yield_pct = None;
        } else if let Some((basis_label, metric_row, guards)) = basis_map.get(&row.cik) {
            let val = calculator::compute_valuation(
                basis_label,
                metric_row,
                Some(&snap),
                &assumptions,
                *guards,
            );
            quote_update.strike_price = val.strike_price;
            quote_update.distance_to_strike_pct = val.distance_to_strike_pct;
            quote_update.strict_fcf_yield_pct = val.strict_fcf_yield_mcap_pct;
        }
        updated_snapshot_rows.push(quote_update);
    }

    // Only advance the Yahoo price watermark when at least one live quote succeeded with a session trade date.
    let should_advance_watermark = report.prices_succeeded > 0 && latest_live_trade_date.is_some();
    let mut price_watermarks = Vec::new();
    if should_advance_watermark {
        price_watermarks.push(SyncWatermark {
            source_key: WM_YAHOO_PRICES.to_owned(),
            cursor: latest_live_trade_date,
            etag: None,
            last_modified: None,
            synced_at_ms: now_ms,
        });
    }

    Ok(PoolPriceSyncBatch {
        price_rows,
        updated_snapshot_rows,
        expected_assumptions_digests,
        expected_assumptions_revs,
        price_watermarks,
        live_watchlist,
    })
}

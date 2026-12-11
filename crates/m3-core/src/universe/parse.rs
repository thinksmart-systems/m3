use super::scoring::compute_quality_score_with_warnings;
use super::sic::read_zip_entry_bounded;
use super::*;

pub(crate) fn parse_canonical_tickers_exchange(
    bytes: &[u8],
    watchlist_cik_tickers: &HashMap<String, String>,
) -> Result<Vec<ListedCompany>> {
    #[derive(Deserialize)]
    struct RawTickersExchange {
        fields: Vec<String>,
        data: Vec<Vec<serde_json::Value>>,
    }

    let parsed: RawTickersExchange =
        serde_json::from_slice(bytes).context("parse SEC company_tickers_exchange.json")?;
    let cik_idx = parsed
        .fields
        .iter()
        .position(|f| f.eq_ignore_ascii_case("cik"))
        .context("company_tickers_exchange.json missing 'cik' field")?;
    let name_idx = parsed
        .fields
        .iter()
        .position(|f| f.eq_ignore_ascii_case("name"))
        .context("company_tickers_exchange.json missing 'name' field")?;
    let ticker_idx = parsed
        .fields
        .iter()
        .position(|f| f.eq_ignore_ascii_case("ticker"))
        .context("company_tickers_exchange.json missing 'ticker' field")?;
    let ex_idx = parsed
        .fields
        .iter()
        .position(|f| f.eq_ignore_ascii_case("exchange"))
        .context("company_tickers_exchange.json missing 'exchange' field")?;

    let mut by_cik: BTreeMap<String, Vec<(usize, ListedCompany)>> = BTreeMap::new();
    for (row_idx, row) in parsed.data.iter().enumerate() {
        let Some(ex) = row.get(ex_idx).and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if !is_major_us_exchange(ex) {
            continue;
        }
        let Some(ticker_raw) = row.get(ticker_idx).and_then(|v| v.as_str()) else {
            continue;
        };
        let ticker = ticker_raw.trim().to_ascii_uppercase();
        if ticker.is_empty() {
            continue;
        }
        let cik_raw = match row.get(cik_idx) {
            Some(v) if v.as_u64().is_some() => v.as_u64().unwrap_or(0).to_string(),
            Some(v) if v.as_str().is_some() => v.as_str().unwrap_or("").to_owned(),
            _ => continue,
        };
        let Ok(cik) = edgar::normalize_cik(&cik_raw) else {
            continue;
        };
        let name = row
            .get(name_idx)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&ticker)
            .to_owned();

        by_cik.entry(cik.clone()).or_default().push((
            row_idx,
            ListedCompany {
                cik,
                ticker,
                name,
                exchange: canonical_exchange_label(ex),
                is_non_common_listing: false,
            },
        ));
    }

    let mut canonical = Vec::with_capacity(by_cik.len());
    for (cik, candidates) in by_cik {
        let sibling_tickers: Vec<String> =
            candidates.iter().map(|(_, c)| c.ticker.clone()).collect();

        let best = candidates.iter().min_by_key(|(row_idx, c)| {
            ticker_preference_key(*row_idx, &c.ticker, &c.name, &sibling_tickers)
        });
        let Some((_, primary)) = best else {
            continue;
        };
        let primary_is_non_common = is_non_common_ticker(&primary.ticker, &sibling_tickers);

        if !primary_is_non_common
            && let Some(preferred) = watchlist_cik_tickers.get(&cik)
            && let Some((_, matched)) = candidates
                .iter()
                .find(|(_, c)| c.ticker.eq_ignore_ascii_case(preferred))
            && !is_non_common_ticker(&matched.ticker, &sibling_tickers)
            && !calculator::is_supplemental_security_ticker(&matched.ticker, &primary.ticker)
            && calculator::are_verified_common_share_class_siblings(
                &matched.ticker,
                &primary.ticker,
                &sibling_tickers,
            )
        {
            let mut chosen = matched.clone();
            chosen.is_non_common_listing = false;
            canonical.push(chosen);
            continue;
        }

        let mut chosen = primary.clone();
        chosen.is_non_common_listing = primary_is_non_common;
        canonical.push(chosen);
    }
    Ok(canonical)
}

pub(super) fn is_major_us_exchange(ex: &str) -> bool {
    matches!(
        ex.trim().to_ascii_lowercase().as_str(),
        "nasdaq" | "nyse" | "cboe"
    )
}

pub(super) fn canonical_exchange_label(ex: &str) -> String {
    match ex.trim().to_ascii_lowercase().as_str() {
        "nasdaq" => "Nasdaq".to_owned(),
        "nyse" => "NYSE".to_owned(),
        "cboe" => "CBOE".to_owned(),
        other => other.to_owned(),
    }
}

pub(crate) use crate::calculator::{is_non_common_ticker, is_share_basis_mismatched};

pub(super) fn row_has_share_basis_mismatch(row: &UniverseRow) -> bool {
    row.warnings_json.contains("\"SHARE_BASIS_MISMATCH\"")
        || is_share_basis_mismatched(&row.ticker, false)
}

pub(super) fn ticker_preference_key(
    row_idx: usize,
    ticker: &str,
    issuer_name: &str,
    sibling_tickers: &[String],
) -> (u8, u8, u8, usize) {
    let non_common_penalty = u8::from(is_non_common_ticker(ticker, sibling_tickers));
    let class_punct_penalty = u8::from(ticker.contains('-') || ticker.contains('.'));
    let name_mismatch_penalty =
        u8::from(!calculator::ticker_matches_issuer_name(ticker, issuer_name));
    (
        non_common_penalty,
        class_punct_penalty,
        name_mismatch_penalty,
        row_idx,
    )
}

pub(crate) fn canonical_ticker_for_cik_in_tickers_exchange(
    bytes: &[u8],
    target_cik: &str,
) -> Option<String> {
    let listed = parse_canonical_tickers_exchange(bytes, &HashMap::new()).ok()?;
    listed
        .into_iter()
        .find(|co| co.cik == target_cik)
        .map(|co| co.ticker)
}

pub(super) fn match_cik_json_entry(entry_name: &str) -> Option<String> {
    let base = entry_name.rsplit('/').next().unwrap_or(entry_name);
    let stem = base.strip_prefix("CIK")?.strip_suffix(".json")?;
    if stem.len() == 10 && stem.chars().all(|c| c.is_ascii_digit()) {
        Some(stem.to_owned())
    } else {
        None
    }
}

pub(super) struct WatchlistLookup {
    pub(super) by_ticker: HashMap<String, CompanyEntry>,
    pub(super) by_cik: HashMap<String, CompanyEntry>,
    pub(super) cik_to_ticker: HashMap<String, String>,
}

impl WatchlistLookup {
    pub(super) fn from_opt(wl: Option<&WatchlistFile>) -> Self {
        let mut by_ticker = HashMap::new();
        let mut by_cik = HashMap::new();
        let mut cik_to_ticker = HashMap::new();
        if let Some(file) = wl {
            let mut siblings_by_cik: HashMap<String, Vec<String>> = HashMap::new();
            for co in &file.companies {
                let upper = co.ticker.trim().to_ascii_uppercase();
                if let Some(cik) = co.cik.as_deref().and_then(|c| edgar::normalize_cik(c).ok()) {
                    siblings_by_cik.entry(cik).or_default().push(upper);
                }
            }
            for co in &file.companies {
                let upper = co.ticker.trim().to_ascii_uppercase();
                by_ticker.insert(upper.clone(), co.clone());
                if let Some(cik) = co.cik.as_deref().and_then(|c| edgar::normalize_cik(c).ok()) {
                    let siblings = siblings_by_cik.get(&cik).map(Vec::as_slice).unwrap_or(&[]);
                    let is_supplemental = calculator::is_supplemental_security_ticker(&upper, "")
                        || calculator::is_non_common_ticker(&upper, siblings);
                    if !is_supplemental && !by_cik.contains_key(&cik) {
                        cik_to_ticker.insert(cik.clone(), upper);
                        by_cik.insert(cik, co.clone());
                    }
                }
            }
        }
        Self {
            by_ticker,
            by_cik,
            cik_to_ticker,
        }
    }

    pub(super) fn find(&self, ticker: &str, cik: &str) -> Option<&CompanyEntry> {
        self.by_ticker
            .get(&ticker.to_ascii_uppercase())
            .or_else(|| {
                self.by_cik
                    .get(cik)
                    .filter(|co| !calculator::is_supplemental_security_ticker(&co.ticker, ticker))
            })
    }
}

pub(super) struct ParsedBundle {
    pub(super) matched_entries: usize,
    pub(super) parsed_companies: usize,
    pub(super) skipped_companies: usize,
    pub(super) skip_samples: Vec<SkipDiagnostic>,
    pub(super) companies: Vec<LakeCompanyRow>,
    pub(super) annuals: Vec<LakeAnnualRow>,
    pub(super) ttms: Vec<LakeTtmRow>,
    pub(super) snapshot: Vec<UniverseRow>,
}

pub(super) enum ChunkParseOutcome {
    Parsed {
        annuals: Vec<LakeAnnualRow>,
        ttm: Option<Box<LakeTtmRow>>,
        universe: UniverseRow,
    },
    Skipped {
        skip: SkipDiagnostic,
        universe: UniverseRow,
    },
}

pub(super) fn parse_companyfacts_zip_streaming<F: FnMut(&str)>(
    zip_path: &Path,
    listed: &[ListedCompany],
    sic_map: &HashMap<String, SicInfo>,
    watchlist: &WatchlistLookup,
    cached_prices: &HashMap<String, PriceSnapshot>,
    now_ms: u64,
    on_progress: &mut F,
) -> Result<ParsedBundle> {
    let file = File::open(zip_path).with_context(|| format!("open {}", zip_path.display()))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .with_context(|| format!("open companyfacts zip {}", zip_path.display()))?;

    let listed_by_cik: HashMap<&str, &ListedCompany> =
        listed.iter().map(|c| (c.cik.as_str(), c)).collect();

    let mut target_entries: Vec<(usize, ListedCompany)> = Vec::with_capacity(listed.len());
    let mut matched_ciks: HashSet<String> = HashSet::with_capacity(listed.len());
    for idx in 0..archive.len() {
        let Some(Ok(name)) = archive.name_for_index(idx) else {
            continue;
        };
        if let Some(cik) = match_cik_json_entry(&name)
            && let Some(co) = listed_by_cik.get(cik.as_str())
            && matched_ciks.insert(cik)
        {
            target_entries.push((idx, (*co).clone()));
        }
    }

    let matched_entries = target_entries.len();
    let mut companies = Vec::with_capacity(listed.len());
    let mut annuals = Vec::with_capacity(matched_entries * 6);
    let mut ttms = Vec::with_capacity(matched_entries);
    let mut snapshot = Vec::with_capacity(listed.len());
    let mut skip_samples = Vec::new();
    let mut parsed_companies = 0usize;
    let mut skipped_companies = 0usize;

    for co in listed {
        let sic_info = sic_map.get(&co.cik);
        let sic = sic_info.and_then(|s| s.sic);
        let sic_description = sic_info.and_then(|s| s.sic_description.clone());
        companies.push(LakeCompanyRow {
            cik: co.cik.clone(),
            ticker: co.ticker.clone(),
            name: co.name.clone(),
            exchange: co.exchange.clone(),
            sic,
            sic_description,
            is_financial: is_financial_sic(sic),
            is_active: true,
        });
    }

    let total_targets = target_entries.len();
    let mut processed = 0usize;
    let mut raw_items: Vec<(ListedCompany, Result<Vec<u8>, String>)> =
        Vec::with_capacity(CHUNK_SIZE);
    let mut batch_bytes: usize = 0;

    let mut flush_facts_batch = |items: &mut Vec<(ListedCompany, Result<Vec<u8>, String>)>,
                                 done_count: usize| {
        if items.is_empty() {
            return;
        }
        if total_targets > 0 {
            on_progress(&format!(
                "流式解压并并行解析 XBRL ({done_count}/{total_targets})..."
            ));
        }
        let batch = std::mem::take(items);
        let outcomes: Vec<ChunkParseOutcome> = batch
            .into_par_iter()
            .map(|(co, bytes_res)| {
                let sic_info = sic_map.get(&co.cik);
                let wl_entry = watchlist.find(&co.ticker, &co.cik);
                let price_snap = cached_prices.get(&co.ticker);
                match bytes_res {
                    Ok(bytes) => parse_single_company_bytes(
                        &co, &bytes, sic_info, wl_entry, price_snap, now_ms,
                    ),
                    Err(reason) => ChunkParseOutcome::Skipped {
                        universe: build_unparsed_universe_row(&co, sic_info, wl_entry, price_snap),
                        skip: SkipDiagnostic {
                            ticker: co.ticker,
                            cik: co.cik,
                            reason,
                        },
                    },
                }
            })
            .collect();

        for outcome in outcomes {
            match outcome {
                ChunkParseOutcome::Parsed {
                    annuals: mut co_annuals,
                    ttm,
                    universe,
                } => {
                    parsed_companies += 1;
                    annuals.append(&mut co_annuals);
                    if let Some(t) = ttm {
                        ttms.push(*t);
                    }
                    snapshot.push(universe);
                }
                ChunkParseOutcome::Skipped { skip, universe } => {
                    skipped_companies += 1;
                    if skip_samples.len() < MAX_SKIP_SAMPLES {
                        skip_samples.push(skip);
                    }
                    snapshot.push(universe);
                }
            }
        }
    };

    let mut zip_io_errors = 0usize;
    let mut first_zip_err: Option<String> = None;
    for (idx, co) in target_entries {
        let read_res = (|| -> Result<Vec<u8>, String> {
            let entry = archive
                .by_index(idx)
                .map_err(|e| format!("zip entry read failed: {e}"))?;
            let claimed = entry.size();
            read_zip_entry_bounded(entry, claimed, MAX_FACTS_ENTRY_BYTES, &co.ticker)
        })();
        match &read_res {
            Ok(buf) => batch_bytes += buf.len(),
            Err(err) => {
                zip_io_errors += 1;
                if first_zip_err.is_none() {
                    first_zip_err = Some(format!("{} ({}): {err}", co.ticker, co.cik));
                }
            }
        }
        processed += 1;
        raw_items.push((co, read_res));
        if raw_items.len() >= CHUNK_SIZE || batch_bytes >= MAX_ZIP_BATCH_BYTES {
            flush_facts_batch(&mut raw_items, processed);
            batch_bytes = 0;
        }
    }
    flush_facts_batch(&mut raw_items, processed);

    ensure!(
        zip_io_errors == 0,
        "SEC companyfacts.zip decompression failed on {zip_io_errors} entries (refusing partial lakehouse replacement): {}",
        first_zip_err.as_deref().unwrap_or("unknown zip error")
    );
    if matched_entries > 0 {
        ensure!(
            parsed_companies > 0,
            "SEC companyfacts.zip parsed zero listed companies out of {matched_entries} matched entries"
        );
    }

    // Include listed companies not present in companyfacts.zip at all.
    for co in listed {
        if !matched_ciks.contains(&co.cik) {
            let sic_info = sic_map.get(&co.cik);
            let wl_entry = watchlist.find(&co.ticker, &co.cik);
            let price_snap = cached_prices.get(&co.ticker);
            skipped_companies += 1;
            if skip_samples.len() < MAX_SKIP_SAMPLES {
                skip_samples.push(SkipDiagnostic {
                    ticker: co.ticker.clone(),
                    cik: co.cik.clone(),
                    reason: "missing from companyfacts.zip".to_owned(),
                });
            }
            snapshot.push(build_unparsed_universe_row(
                co, sic_info, wl_entry, price_snap,
            ));
        }
    }

    Ok(ParsedBundle {
        matched_entries,
        parsed_companies,
        skipped_companies,
        skip_samples,
        companies,
        annuals,
        ttms,
        snapshot,
    })
}

pub(crate) fn default_assumptions() -> ValuationAssumptions {
    ValuationAssumptions {
        multiple_low: Decimal::from(18),
        multiple_high: Decimal::from(22),
        target_return_pct: Decimal::from(10),
        expected_growth_pct: Decimal::from(8),
        strike_price_override: None,
    }
}

pub(super) fn default_company_entry(co: &ListedCompany) -> CompanyEntry {
    CompanyEntry {
        ticker: co.ticker.clone(),
        name: co.name.clone(),
        bucket: Bucket::Watch,
        source: DataSource::SecEdgar,
        cik: Some(co.cik.clone()),
        currency: "USD".to_owned(),
        circle: "US Equity".to_owned(),
        too_hard_reason: None,
        assumptions: default_assumptions(),
    }
}

pub(super) fn parse_single_company_bytes(
    co: &ListedCompany,
    raw_bytes: &[u8],
    sic_info: Option<&SicInfo>,
    wl_entry: Option<&CompanyEntry>,
    cached_price: Option<&PriceSnapshot>,
    now_ms: u64,
) -> ChunkParseOutcome {
    let source_url = format!(
        "https://data.sec.gov/api/xbrl/companyfacts/CIK{}.json",
        co.cik
    );
    let facts = match edgar::parse_companyfacts_bytes(
        raw_bytes,
        &co.ticker,
        &co.cik,
        &source_url,
        now_ms,
    ) {
        Ok(f) => f,
        Err(err) => {
            return ChunkParseOutcome::Skipped {
                universe: build_unparsed_universe_row(co, sic_info, wl_entry, cached_price),
                skip: SkipDiagnostic {
                    ticker: co.ticker.clone(),
                    cik: co.cik.clone(),
                    reason: format!("{err:#}"),
                },
            };
        }
    };

    let entry = wl_entry
        .cloned()
        .unwrap_or_else(|| default_company_entry(co));
    let report = calculator::build_report(&entry, Some(&facts), cached_price, now_ms);

    let (annuals, ttm) = extract_lake_facts_rows(co, &facts, &report);
    let universe = build_parsed_universe_row(co, sic_info, wl_entry, Some(&facts), &report, now_ms);

    ChunkParseOutcome::Parsed {
        annuals,
        ttm: ttm.map(Box::new),
        universe,
    }
}

pub(crate) fn clear_out_of_pool_quote_fields(rows: &mut [UniverseRow]) {
    for row in rows {
        if !row.in_price_pool {
            row.latest_price = None;
            row.distance_to_strike_pct = None;
            row.strict_fcf_yield_pct = None;
        }
    }
}

pub(crate) fn extract_lake_facts_rows(
    co: &ListedCompany,
    facts: &RawCompanyFactsSummary,
    report: &MungerReport,
) -> (Vec<LakeAnnualRow>, Option<LakeTtmRow>) {
    let mut annuals = Vec::with_capacity(report.annual_rows.len());
    for (raw_a, metric_a) in facts.annuals.iter().zip(report.annual_rows.iter()) {
        let provenance_json =
            serde_json::to_string(&raw_a.provenance).unwrap_or_else(|_| "[]".to_owned());
        let cash_absent = calculator::has_absent_provenance(&raw_a.provenance, &["cash_and_st"]);
        annuals.push(LakeAnnualRow {
            cik: co.cik.clone(),
            ticker: co.ticker.clone(),
            fiscal_year: raw_a.fiscal_year,
            label: metric_a.label.clone(),
            period_end: metric_a.period_end.clone(),
            filed: raw_a.filed.clone(),
            revenue: metric_a.revenue,
            gross_profit: metric_a.gross_profit,
            gross_margin_pct: metric_a.gross_margin_pct,
            ebit: metric_a.ebit,
            nopat: metric_a.nopat,
            invested_capital: metric_a.invested_capital,
            roic_pct: metric_a.roic_pct,
            roic_note: metric_a.roic_note.clone(),
            roic_total_capital_pct: metric_a.roic_total_capital_pct,
            ocf: metric_a.ocf,
            capex: metric_a.capex,
            fcf: metric_a.fcf,
            sbc: metric_a.sbc,
            strict_owner_earnings: metric_a.strict_owner_earnings,
            sbc_to_ocf_pct: metric_a.sbc_to_ocf_pct,
            buybacks: metric_a.buybacks,
            cash_and_st: (!cash_absent).then_some(metric_a.cash_and_st).flatten(),
            total_debt: metric_a.total_debt,
            net_debt: metric_a.net_debt,
            equity: metric_a.equity,
            diluted_shares: metric_a.diluted_shares,
            ending_shares: raw_a.ending_shares,
            raw_sha256: facts.raw_sha256.clone(),
            provenance_json,
        });
    }

    let ttm = match (facts.ttm.as_ref(), report.ttm_row.as_ref()) {
        (Some(raw_t), Some(metric_t)) => {
            let provenance_json =
                serde_json::to_string(&raw_t.provenance).unwrap_or_else(|_| "[]".to_owned());
            let ttm_tax_absent = calculator::has_absent_provenance(
                &raw_t.provenance,
                &["ttm_tax_expense", "tax_expense"],
            );
            let ttm_sbc_absent =
                calculator::has_absent_provenance(&raw_t.provenance, &["ttm_sbc", "sbc"]);
            let ttm_buybacks_absent =
                calculator::has_absent_provenance(&raw_t.provenance, &["ttm_buybacks", "buybacks"]);
            let ttm_debt_absent = calculator::has_absent_provenance(
                &raw_t.provenance,
                &["ttm_total_debt", "total_debt"],
            );
            let ttm_cash_absent = calculator::has_absent_provenance(
                &raw_t.provenance,
                &["ttm_cash_and_st", "cash_and_st"],
            );
            let ytd_rev_absent =
                calculator::has_absent_provenance(&raw_t.provenance, &["ytd_revenue"]);
            let ytd_ocf_absent = calculator::has_absent_provenance(&raw_t.provenance, &["ytd_ocf"]);
            let ytd_capex_absent =
                calculator::has_absent_provenance(&raw_t.provenance, &["ytd_capex"]);
            let ytd_sbc_absent = calculator::has_absent_provenance(&raw_t.provenance, &["ytd_sbc"]);
            let ytd_buybacks_absent =
                calculator::has_absent_provenance(&raw_t.provenance, &["ytd_buybacks"]);
            let roic_available = !ttm_tax_absent && !ttm_debt_absent && !ttm_cash_absent;
            let total_cap_roic_available = !ttm_tax_absent && !ttm_debt_absent;
            Some(LakeTtmRow {
                cik: co.cik.clone(),
                ticker: co.ticker.clone(),
                label: metric_t.label.clone(),
                period_end: metric_t.period_end.clone(),
                revenue: metric_t.revenue,
                gross_profit: metric_t.gross_profit,
                gross_margin_pct: metric_t.gross_margin_pct,
                ebit: metric_t.ebit,
                nopat: (!ttm_tax_absent).then_some(metric_t.nopat).flatten(),
                invested_capital: (!ttm_debt_absent && !ttm_cash_absent)
                    .then_some(metric_t.invested_capital)
                    .flatten(),
                roic_pct: roic_available.then_some(metric_t.roic_pct).flatten(),
                roic_note: metric_t.roic_note.clone(),
                roic_total_capital_pct: total_cap_roic_available
                    .then_some(metric_t.roic_total_capital_pct)
                    .flatten(),
                ocf: metric_t.ocf,
                capex: metric_t.capex,
                fcf: metric_t.fcf,
                sbc: (!ttm_sbc_absent).then_some(metric_t.sbc).flatten(),
                strict_owner_earnings: (!ttm_sbc_absent)
                    .then_some(metric_t.strict_owner_earnings)
                    .flatten(),
                sbc_to_ocf_pct: (!ttm_sbc_absent)
                    .then_some(metric_t.sbc_to_ocf_pct)
                    .flatten(),
                buybacks: (!ttm_buybacks_absent)
                    .then_some(metric_t.buybacks)
                    .flatten(),
                cash_and_st: (!ttm_cash_absent).then_some(metric_t.cash_and_st).flatten(),
                total_debt: (!ttm_debt_absent).then_some(metric_t.total_debt).flatten(),
                net_debt: (!ttm_debt_absent && !ttm_cash_absent)
                    .then_some(metric_t.net_debt)
                    .flatten(),
                equity: metric_t.equity,
                diluted_shares: metric_t.diluted_shares,
                ytd_period_label: raw_t.latest_ytd.period_label.clone(),
                ytd_start: raw_t.latest_ytd.start.clone(),
                ytd_end: raw_t.latest_ytd.end.clone(),
                ytd_revenue: (!ytd_rev_absent)
                    .then_some(raw_t.latest_ytd.revenue)
                    .flatten(),
                ytd_ocf: (!ytd_ocf_absent).then_some(raw_t.latest_ytd.ocf).flatten(),
                ytd_capex: (!ytd_capex_absent)
                    .then_some(raw_t.latest_ytd.capex)
                    .flatten(),
                ytd_sbc: (!ytd_sbc_absent).then_some(raw_t.latest_ytd.sbc).flatten(),
                ytd_buybacks: (!ytd_buybacks_absent)
                    .then_some(raw_t.latest_ytd.buybacks)
                    .flatten(),
                latest_quarter_label: raw_t.latest_ytd.latest_quarter_label.clone(),
                latest_quarter_ocf: (!ytd_ocf_absent)
                    .then_some(raw_t.latest_ytd.latest_quarter_ocf)
                    .flatten(),
                latest_quarter_capex: (!ytd_capex_absent)
                    .then_some(raw_t.latest_ytd.latest_quarter_capex)
                    .flatten(),
                raw_sha256: facts.raw_sha256.clone(),
                provenance_json,
            })
        }
        _ => None,
    };

    (annuals, ttm)
}

pub(super) fn is_filing_stale(latest_filing_end: Option<&str>, now_ms: u64) -> bool {
    let Some(end_iso) = latest_filing_end.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Ok(end_days) = edgar::parse_date_days(end_iso) else {
        return true;
    };
    let now_days = (now_ms / 86_400_000) as i64;
    now_days.saturating_sub(end_days) > MAX_FILING_STALENESS_DAYS
}

pub(crate) fn build_parsed_universe_row(
    co: &ListedCompany,
    sic_info: Option<&SicInfo>,
    wl_entry: Option<&CompanyEntry>,
    facts: Option<&RawCompanyFactsSummary>,
    report: &MungerReport,
    now_ms: u64,
) -> UniverseRow {
    let latest_prov: &[crate::model::FieldProvenance] = facts
        .and_then(|f| {
            f.ttm
                .as_ref()
                .map(|t| t.provenance.as_slice())
                .or_else(|| f.annuals.last().map(|a| a.provenance.as_slice()))
        })
        .unwrap_or(&[]);
    build_parsed_universe_row_with_latest_prov(co, sic_info, wl_entry, latest_prov, report, now_ms)
}

pub(crate) fn build_parsed_universe_row_with_latest_prov(
    co: &ListedCompany,
    sic_info: Option<&SicInfo>,
    wl_entry: Option<&CompanyEntry>,
    latest_prov: &[crate::model::FieldProvenance],
    report: &MungerReport,
    now_ms: u64,
) -> UniverseRow {
    let sic = sic_info.and_then(|s| s.sic);
    let sic_description = sic_info.and_then(|s| s.sic_description.clone());
    let is_financial = is_financial_sic(sic);
    let years_of_data = report.annual_rows.len();

    let sbc_unavailable = calculator::has_absent_provenance(latest_prov, &["ttm_sbc", "sbc"]);

    let latest_row = report
        .ttm_row
        .as_ref()
        .or_else(|| report.annual_rows.last());
    let strict_owner_earnings = (!sbc_unavailable)
        .then(|| latest_row.and_then(|r| r.strict_owner_earnings))
        .flatten();
    let sbc_to_ocf_pct = latest_row.and_then(|r| r.sbc_to_ocf_pct);
    let primary_val = report
        .ttm_valuation
        .as_ref()
        .or(report.fy_valuation.as_ref());

    let share_basis_mismatch = is_share_basis_mismatched(&co.ticker, co.is_non_common_listing)
        || report
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH");
    let consecutive_5y =
        report.annual_rows.len() >= 5 && calculator::last_5_years_consecutive(&report.annual_rows);
    let stale_financials = report.annual_rows.is_empty()
        || is_filing_stale(report.latest_filing_end.as_deref(), now_ms);
    let has_5y_roic = consecutive_5y
        && report
            .annual_rows
            .iter()
            .rev()
            .take(5)
            .all(|r| r.roic_pct.is_some());
    let has_5y_gm = consecutive_5y
        && report
            .annual_rows
            .iter()
            .rev()
            .take(5)
            .all(|r| r.gross_margin_pct.is_some());

    let mut warnings = report.warnings.clone();
    if share_basis_mismatch && !warnings.iter().any(|w| w.code == "SHARE_BASIS_MISMATCH") {
        warnings.push(crate::model::WarningFlag {
            code: "SHARE_BASIS_MISMATCH".to_owned(),
            severity: WarningSeverity::Amber,
            title: "股本口径与报价类别不一致".to_owned(),
            detail: format!(
                "{} 属于非普通股或与财报稀释股本口径不一致（如 BRK-B），已抑制每股估值",
                co.ticker
            ),
        });
    }
    if years_of_data >= 5 && !consecutive_5y {
        warnings.push(crate::model::WarningFlag {
            code: "NON_CONSECUTIVE_5Y".to_owned(),
            severity: WarningSeverity::Info,
            title: "最近 5 年财报年份不连续".to_owned(),
            detail: "最近 5 份年报存在缺失年份断层，已抑制 5 年均值与方案 1 质量池资格".to_owned(),
        });
    }
    if stale_financials {
        warnings.push(crate::model::WarningFlag {
            code: "STALE_FINANCIALS".to_owned(),
            severity: WarningSeverity::Amber,
            title: "最新有效财报已过期".to_owned(),
            detail: format!(
                "最近有效财报期 ({}) 距今已超过 {MAX_FILING_STALENESS_DAYS} 天，已从方案 1 活跃质量池排除",
                report.latest_filing_end.as_deref().unwrap_or("未知")
            ),
        });
    }
    if sic.is_none() {
        warnings.push(crate::model::WarningFlag {
            code: "UNCLASSIFIED_SIC".to_owned(),
            severity: WarningSeverity::Info,
            title: "缺少 SEC SIC 行业分类".to_owned(),
            detail: "缺少 SEC SIC 行业分类，已从方案 1 自动质量池排除（避免未识别金融股混入）"
                .to_owned(),
        });
    }

    let warnings_count = warnings.len();
    let warnings_json = serde_json::to_string(&warnings).unwrap_or_else(|_| "[]".to_owned());

    let (strike_price, distance_to_strike_pct, strict_fcf_yield_pct) =
        if share_basis_mismatch || sbc_unavailable {
            (None, None, None)
        } else {
            (
                primary_val.and_then(|v| v.strike_price),
                primary_val.and_then(|v| v.distance_to_strike_pct),
                primary_val.and_then(|v| v.strict_fcf_yield_mcap_pct),
            )
        };

    let mut row = UniverseRow {
        ticker: co.ticker.clone(),
        cik: co.cik.clone(),
        name: co.name.clone(),
        exchange: co.exchange.clone(),
        sic,
        sic_description,
        is_financial,
        latest_filing_end: report.latest_filing_end.clone(),
        years_of_data,
        quality_score: Decimal::ZERO,
        in_price_pool: wl_entry.is_some(),
        in_watchlist: wl_entry.is_some(),
        bucket_opt: wl_entry.map(|w| w.bucket),
        latest_price: report.price.as_ref().map(|p| p.price),
        strike_price,
        distance_to_strike_pct,
        strict_fcf_yield_pct,
        roic_5y_avg_pct: has_5y_roic.then_some(report.roic_5y_avg_pct).flatten(),
        roic_5y_stddev_pct: has_5y_roic.then_some(report.roic_5y_stddev_pct).flatten(),
        gross_margin_5y_avg_pct: has_5y_gm
            .then_some(report.gross_margin_5y_avg_pct)
            .flatten(),
        gross_margin_5y_stddev_pct: has_5y_gm
            .then_some(report.gross_margin_5y_stddev_pct)
            .flatten(),
        share_change_3y_pct: report.share_change_3y_pct,
        sbc_to_ocf_pct,
        net_debt_to_oe: report.net_debt_to_owner_earnings,
        strict_owner_earnings,
        warnings_count,
        warnings_json,
        raw_sha256: report.raw_sha256.clone(),
    };
    row.quality_score = compute_quality_score_with_warnings(&row, report, &warnings);
    row
}

pub(super) fn build_unparsed_universe_row(
    co: &ListedCompany,
    sic_info: Option<&SicInfo>,
    wl_entry: Option<&CompanyEntry>,
    cached_price: Option<&PriceSnapshot>,
) -> UniverseRow {
    let sic = sic_info.and_then(|s| s.sic);
    let mut warnings = Vec::new();
    if is_share_basis_mismatched(&co.ticker, co.is_non_common_listing) {
        warnings.push(crate::model::WarningFlag {
            code: "SHARE_BASIS_MISMATCH".to_owned(),
            severity: WarningSeverity::Amber,
            title: "股本口径与报价类别不一致".to_owned(),
            detail: format!(
                "{} 属于非普通股或与财报稀释股本口径不一致（如 BRK-B），已抑制每股估值",
                co.ticker
            ),
        });
    }
    let warnings_count = warnings.len();
    let warnings_json = serde_json::to_string(&warnings).unwrap_or_else(|_| "[]".to_owned());

    UniverseRow {
        ticker: co.ticker.clone(),
        cik: co.cik.clone(),
        name: co.name.clone(),
        exchange: co.exchange.clone(),
        sic,
        sic_description: sic_info.and_then(|s| s.sic_description.clone()),
        is_financial: is_financial_sic(sic),
        latest_filing_end: None,
        years_of_data: 0,
        quality_score: Decimal::ZERO,
        in_price_pool: wl_entry.is_some(),
        in_watchlist: wl_entry.is_some(),
        bucket_opt: wl_entry.map(|w| w.bucket),
        latest_price: cached_price.map(|p| p.price),
        strike_price: None,
        distance_to_strike_pct: None,
        strict_fcf_yield_pct: None,
        roic_5y_avg_pct: None,
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: None,
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: None,
        sbc_to_ocf_pct: None,
        net_debt_to_oe: None,
        strict_owner_earnings: None,
        warnings_count,
        warnings_json,
        raw_sha256: None,
    }
}

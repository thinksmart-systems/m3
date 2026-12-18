use super::*;

pub(super) const REPORT_CACHE_VERSION: u32 = 14;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct CachedReportStamp {
    pub(super) cache_version: u32,
    pub(super) facts_extractor_version: u32,
    #[serde(default)]
    pub(super) facts_raw_sha256: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) enum LoadedFacts {
    Fresh(RawCompanyFactsSummary),
    StaleReextractFailed(RawCompanyFactsSummary),
    Missing,
}

impl LoadedFacts {
    fn summary(&self) -> Option<&RawCompanyFactsSummary> {
        match self {
            Self::Fresh(s) | Self::StaleReextractFailed(s) => Some(s),
            Self::Missing => None,
        }
    }
}

pub(super) fn load_report_cache_stamps(
    paths: &WorkspacePaths,
) -> BTreeMap<String, CachedReportStamp> {
    read_json::<BTreeMap<String, CachedReportStamp>>(&paths.report_cache_versions_path())
        .unwrap_or_default()
}

pub(super) fn save_report_cache_stamps(
    paths: &WorkspacePaths,
    stamps: &BTreeMap<String, CachedReportStamp>,
) -> Result<()> {
    write_json_atomic(&paths.report_cache_versions_path(), stamps)
}

pub(super) fn is_usable_report(rep: &MungerReport) -> bool {
    !rep.annual_rows.is_empty() || rep.ttm_row.is_some() || rep.latest_filing_end.is_some()
}

pub(super) struct CandidateRawBytes {
    bytes: Vec<u8>,
    sha_matched: bool,
    source_url: String,
    fetched_at_ms: u64,
}

pub(super) fn file_mtime_ms(path: &Path) -> Option<u64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    Some(u64::try_from(dur.as_millis()).unwrap_or(u64::MAX))
}

pub(super) fn raw_sec_reextract_candidates(
    paths: &WorkspacePaths,
    norm_cik: &str,
    expected_sha256: Option<&str>,
) -> Vec<CandidateRawBytes> {
    let expected_sha = expected_sha256
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let mut candidate_sources: Vec<(PathBuf, String)> = vec![(
        paths.sec_raw_path(norm_cik),
        format!("https://data.sec.gov/api/xbrl/companyfacts/CIK{norm_cik}.json"),
    )];
    let preserved_dir = paths.lake_preserved_raw_sec_dir();
    if let Some(ref sha) = expected_sha {
        let p = preserved_dir.join(format!("CIK{norm_cik}-{sha}.json"));
        let src = format!("sec-preserved://CIK{norm_cik}-{sha}.json");
        candidate_sources.push((p, src));
    }
    if let Ok(entries) = fs::read_dir(&preserved_dir) {
        let cik_dash_prefix = format!("CIK{norm_cik}-");
        let mut sha_named: Vec<PathBuf> = entries
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                let name = path.file_name()?.to_str()?;
                if path.is_file() && name.starts_with(&cik_dash_prefix) && name.ends_with(".json") {
                    Some(path)
                } else {
                    None
                }
            })
            .collect();
        sha_named.sort();
        sha_named.reverse();
        for p in sha_named {
            if !candidate_sources.iter().any(|(existing, _)| existing == &p) {
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("preserved.json");
                let src = format!("sec-preserved://{name}");
                candidate_sources.push((p, src));
            }
        }
    }
    let legacy_preserved = preserved_dir.join(format!("CIK{norm_cik}.json"));
    if !candidate_sources
        .iter()
        .any(|(existing, _)| existing == &legacy_preserved)
    {
        candidate_sources.push((
            legacy_preserved,
            format!("sec-preserved://CIK{norm_cik}.json"),
        ));
    }

    let mut seen_shas: HashSet<String> = HashSet::new();
    let mut matched: Vec<CandidateRawBytes> = Vec::new();
    let mut fallback: Vec<CandidateRawBytes> = Vec::new();

    let mut push_bytes = |bytes: Vec<u8>, source_url: String, fetched_at_ms: u64| {
        if bytes.is_empty() {
            return;
        }
        let sha = edgar::hex_digest(&bytes);
        if !seen_shas.insert(sha.clone()) {
            return;
        }
        let is_exact = expected_sha.as_deref() == Some(sha.as_str());
        let item = CandidateRawBytes {
            bytes,
            sha_matched: is_exact,
            source_url,
            fetched_at_ms,
        };
        if is_exact {
            matched.push(item);
        } else {
            fallback.push(item);
        }
    };

    for (path, source_url) in candidate_sources {
        if path.is_file()
            && let Ok(bytes) = fs::read(&path)
        {
            let fetched = file_mtime_ms(&path).unwrap_or_else(now_ms);
            push_bytes(bytes, source_url, fetched);
        }
    }

    for attempt in 0..5 {
        let Ok(Some(zip_path)) = paths.resolve_active_sec_raw_file_checked("companyfacts.zip")
        else {
            break;
        };
        let is_gen_file = zip_path.parent().and_then(|p| p.parent())
            == Some(paths.lake_raw_sec_generations_dir().as_path());
        let _gen_read_pin = if is_gen_file {
            match paths.acquire_sec_generation_read_pin(&zip_path) {
                Some(pin) => Some(pin),
                None => {
                    if attempt < 4 {
                        std::thread::yield_now();
                    }
                    continue;
                }
            }
        } else {
            None
        };
        let Ok(file) = fs::File::open(&zip_path) else {
            if attempt < 4 {
                std::thread::yield_now();
            }
            continue;
        };
        if let Ok(mut archive) = zip::ZipArchive::new(std::io::BufReader::new(file)) {
            let target = format!("CIK{norm_cik}.json");
            let idx_opt = (0..archive.len()).find(|&i| {
                archive
                    .name_for_index(i)
                    .and_then(|res| res.ok())
                    .is_some_and(|name| {
                        name.rsplit('/')
                            .next()
                            .is_some_and(|base| base.eq_ignore_ascii_case(&target))
                    })
            });
            if let Some(idx) = idx_opt
                && let Ok(entry) = archive.by_index(idx)
            {
                const MAX_ENTRY: u64 = 128 * 1024 * 1024;
                if entry.size() <= MAX_ENTRY {
                    let mut buf = Vec::new();
                    if entry.take(MAX_ENTRY + 1).read_to_end(&mut buf).is_ok()
                        && u64::try_from(buf.len()).unwrap_or(u64::MAX) <= MAX_ENTRY
                    {
                        let fetched = file_mtime_ms(&zip_path).unwrap_or_else(now_ms);
                        push_bytes(
                            buf,
                            format!(
                                "https://www.sec.gov/Archives/edgar/daily-index/xbrl/companyfacts.zip#{target}"
                            ),
                            fetched,
                        );
                    }
                }
            }
            break;
        }
        break;
    }

    matched.extend(fallback);
    matched
}

pub(super) fn reextract_non_regressing(
    prev: &RawCompanyFactsSummary,
    upgraded: &RawCompanyFactsSummary,
    sha_matched: bool,
) -> bool {
    if upgraded.annuals.is_empty() {
        return false;
    }
    if sha_matched {
        return true;
    }
    let prev_ends: Vec<String> = prev.annuals.iter().map(|a| a.period_end.clone()).collect();
    let new_ends: Vec<String> = upgraded
        .annuals
        .iter()
        .map(|a| a.period_end.clone())
        .collect();
    !edgar::is_annual_period_coverage_regression(
        &prev_ends,
        prev.ttm.as_ref().map(|t| t.as_of_end.as_str()),
        &new_ends,
        upgraded.ttm.as_ref().map(|t| t.as_of_end.as_str()),
        calculator::latest_summary_filing_end(upgraded),
    )
}

pub(super) const CANONICAL_VERIFIED_MIN_EXTRACTOR_VERSION: u32 = 14;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CanonicalTickerResolution {
    Resolved(String),
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PreservedCanonicalGuard {
    VerifiedCommon,
    Supplemental,
    Unresolved,
}

pub(super) fn load_verified_sec_summary(
    path: &Path,
    norm_cik: &str,
) -> Option<RawCompanyFactsSummary> {
    let summary = read_json::<RawCompanyFactsSummary>(path).ok()?;
    (summary.cik == norm_cik
        && summary.extractor_version >= CANONICAL_VERIFIED_MIN_EXTRACTOR_VERSION
        && !calculator::is_unresolved_facts_ticker(&summary.ticker))
    .then_some(summary)
}

pub(super) fn resolve_v1_facts_canonical_ticker_with_url(
    paths: &WorkspacePaths,
    client: Option<&reqwest::blocking::Client>,
    norm_cik: &str,
    tickers_v1_url_override: Option<&str>,
) -> CanonicalTickerResolution {
    if let Ok(Some(te_path)) =
        paths.resolve_active_sec_raw_file_checked("company_tickers_exchange.json")
        && let Ok(bytes) = fs::read(&te_path)
        && let Some(canonical) =
            crate::universe::canonical_ticker_for_cik_in_tickers_exchange(&bytes, norm_cik)
    {
        return CanonicalTickerResolution::Resolved(canonical);
    }

    let v1_cache = paths.sec_tickers_cache();
    if let Ok(bytes) = fs::read(&v1_cache)
        && let Some(canonical) = edgar::canonical_ticker_for_cik_from_v1_bytes(&bytes, norm_cik)
    {
        return CanonicalTickerResolution::Resolved(canonical);
    }

    if let Some(http) = client {
        let fetched = match tickers_v1_url_override {
            Some(url) => {
                edgar::ensure_v1_tickers_cache_with_url(http, &v1_cache, !v1_cache.exists(), url)
            }
            None => edgar::ensure_v1_tickers_cache(http, &v1_cache, !v1_cache.exists()),
        };
        if let Ok(bytes) = fetched
            && let Some(canonical) = edgar::canonical_ticker_for_cik_from_v1_bytes(&bytes, norm_cik)
        {
            return CanonicalTickerResolution::Resolved(canonical);
        }
    }

    if let Ok(Some(db)) = crate::lake::LakeDb::open_read_only_if_exists(paths)
        && let Ok(Some(canonical)) = db.lookup_company_ticker_by_cik(norm_cik)
    {
        return CanonicalTickerResolution::Resolved(canonical);
    }

    CanonicalTickerResolution::Unresolved
}

pub(super) fn resolve_v1_facts_canonical_ticker(
    paths: &WorkspacePaths,
    client: Option<&reqwest::blocking::Client>,
    _requested_ticker: &str,
    norm_cik: &str,
) -> CanonicalTickerResolution {
    resolve_v1_facts_canonical_ticker_with_url(paths, client, norm_cik, None)
}

pub(super) fn load_cached_facts_status(
    paths: &WorkspacePaths,
    company: &CompanyEntry,
) -> LoadedFacts {
    if company.source == DataSource::Manual {
        let manual = paths.manual_financials_path(&company.ticker);
        if manual.exists()
            && let Ok(parsed) = read_json::<RawCompanyFactsSummary>(&manual)
        {
            return LoadedFacts::Fresh(parsed);
        }
    }
    let sec = paths.sec_facts_summary_path(&company.ticker);
    if !sec.exists() {
        return LoadedFacts::Missing;
    }
    let Ok(mut summary) = read_json::<RawCompanyFactsSummary>(&sec) else {
        return LoadedFacts::Missing;
    };
    let needs_canonical_resolution = calculator::is_unresolved_facts_ticker(&summary.ticker);
    let needs_upgrade = summary.extractor_version < edgar::SEC_EXTRACTOR_VERSION
        || summary.schema_version != edgar::SEC_FACTS_SCHEMA_VERSION;
    if company.source == DataSource::SecEdgar && (needs_upgrade || needs_canonical_resolution) {
        let cik_candidate = company
            .cik
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(summary.cik.as_str());
        let Ok(norm_cik) = edgar::normalize_cik(cik_candidate) else {
            if summary.extractor_version < CANONICAL_VERIFIED_MIN_EXTRACTOR_VERSION {
                summary.ticker = edgar::UNRESOLVED_CANONICAL_TICKER.to_owned();
            }
            return LoadedFacts::StaleReextractFailed(summary);
        };
        let canonical_ticker =
            match resolve_v1_facts_canonical_ticker(paths, None, &company.ticker, &norm_cik) {
                CanonicalTickerResolution::Resolved(ticker) => ticker,
                CanonicalTickerResolution::Unresolved => {
                    if needs_canonical_resolution && !needs_upgrade {
                        return LoadedFacts::Fresh(summary);
                    }
                    if !needs_canonical_resolution
                        && summary.extractor_version >= CANONICAL_VERIFIED_MIN_EXTRACTOR_VERSION
                    {
                        return LoadedFacts::StaleReextractFailed(summary);
                    }
                    edgar::UNRESOLVED_CANONICAL_TICKER.to_owned()
                }
            };
        let candidates = raw_sec_reextract_candidates(paths, &norm_cik, Some(&summary.raw_sha256));
        for cand in candidates {
            let (source_url, fetched_at_ms) = if cand.sha_matched {
                (summary.source_url.as_str(), summary.fetched_at_ms)
            } else {
                (cand.source_url.as_str(), cand.fetched_at_ms)
            };
            if let Ok(upgraded) = edgar::parse_companyfacts_bytes(
                &cand.bytes,
                &canonical_ticker,
                &norm_cik,
                source_url,
                fetched_at_ms,
            ) && reextract_non_regressing(&summary, &upgraded, cand.sha_matched)
            {
                let _ = write_json_atomic(&sec, &upgraded);
                return LoadedFacts::Fresh(upgraded);
            }
        }
        if needs_canonical_resolution
            && !needs_upgrade
            && !calculator::is_unresolved_facts_ticker(&canonical_ticker)
        {
            summary.ticker = canonical_ticker;
            let _ = write_json_atomic(&sec, &summary);
            return LoadedFacts::Fresh(summary);
        }
        summary.ticker = canonical_ticker;
        return LoadedFacts::StaleReextractFailed(summary);
    }
    LoadedFacts::Fresh(summary)
}

pub fn load_cached_facts(
    paths: &WorkspacePaths,
    company: &CompanyEntry,
) -> Option<RawCompanyFactsSummary> {
    load_cached_facts_status(paths, company).summary().cloned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReportResolveMode {
    LoadOrMigrate,
    RecomputeInteractive,
}

pub(super) fn price_matches_observation(
    rep_price: Option<&PriceSnapshot>,
    cached_price: Option<&PriceSnapshot>,
) -> bool {
    match (rep_price, cached_price) {
        (Some(rp), Some(cp)) => {
            rp.symbol.eq_ignore_ascii_case(&cp.symbol)
                && rp.price == cp.price
                && rp.market_time_ms == cp.market_time_ms
                && rp.fetched_at_ms == cp.fetched_at_ms
        }
        (None, None) => true,
        _ => false,
    }
}

pub(super) fn sanitize_absent_cash_row(row: &mut crate::model::AnnualMetricRow) {
    if row.roic_note.as_deref() == Some("cash_and_st_unavailable") && row.cash_and_st.is_some() {
        row.cash_and_st = None;
    }
}

pub(super) fn resolve_preserved_canonical_guard(
    paths: &WorkspacePaths,
    company: &CompanyEntry,
    prev: &MungerReport,
    facts_summary: Option<&RawCompanyFactsSummary>,
) -> PreservedCanonicalGuard {
    if company.source != DataSource::SecEdgar {
        return PreservedCanonicalGuard::VerifiedCommon;
    }
    let cik_candidate = company
        .cik
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            facts_summary
                .map(|f| f.cik.as_str())
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| prev.cik.as_deref().filter(|s| !s.trim().is_empty()));
    let Some(norm_cik) = cik_candidate.and_then(|c| edgar::normalize_cik(c).ok()) else {
        return PreservedCanonicalGuard::Unresolved;
    };
    match resolve_v1_facts_canonical_ticker(paths, None, &company.ticker, &norm_cik) {
        CanonicalTickerResolution::Resolved(canonical) => {
            if calculator::is_supplemental_security_ticker(&company.ticker, &canonical) {
                PreservedCanonicalGuard::Supplemental
            } else {
                PreservedCanonicalGuard::VerifiedCommon
            }
        }
        CanonicalTickerResolution::Unresolved => {
            if let Some(f) = facts_summary
                && !calculator::is_unresolved_facts_ticker(&f.ticker)
                && f.extractor_version >= CANONICAL_VERIFIED_MIN_EXTRACTOR_VERSION
            {
                if calculator::is_supplemental_security_ticker(&company.ticker, &f.ticker) {
                    PreservedCanonicalGuard::Supplemental
                } else {
                    PreservedCanonicalGuard::VerifiedCommon
                }
            } else {
                PreservedCanonicalGuard::Unresolved
            }
        }
    }
}

pub(super) fn align_preserved_report(
    prev: &MungerReport,
    company: &CompanyEntry,
    price: Option<&PriceSnapshot>,
    now: u64,
    sync_assumptions: bool,
    canonical_guard: PreservedCanonicalGuard,
) -> (MungerReport, bool) {
    let mut preserved = prev.clone();
    preserved.schema_version = calculator::REPORT_SCHEMA_VERSION;
    let mut modified = preserved.schema_version != prev.schema_version;

    let metadata_changed = preserved.name != company.name
        || preserved.bucket != company.bucket
        || preserved.circle != company.circle
        || preserved.too_hard_reason != company.too_hard_reason
        || (sync_assumptions && preserved.assumptions != company.assumptions);
    if metadata_changed {
        preserved.name = company.name.clone();
        preserved.bucket = company.bucket;
        preserved.circle = company.circle.clone();
        preserved.too_hard_reason = company.too_hard_reason.clone();
        if sync_assumptions {
            preserved.assumptions = company.assumptions.clone();
        }
        modified = true;
    }

    for r in &mut preserved.annual_rows {
        let before = r.cash_and_st;
        sanitize_absent_cash_row(r);
        modified |= r.cash_and_st != before;
    }
    if let Some(ref mut ttm) = preserved.ttm_row {
        let before = ttm.cash_and_st;
        sanitize_absent_cash_row(ttm);
        modified |= ttm.cash_and_st != before;
    }

    let valid_price = price.filter(|p| {
        p.symbol.eq_ignore_ascii_case(&company.ticker)
            && market::validate_quote_session(p, now).is_ok()
    });
    let prev_price_valid = preserved.price.as_ref().is_none_or(|p| {
        p.symbol.eq_ignore_ascii_case(&company.ticker)
            && market::validate_quote_session(p, now).is_ok()
    });
    let price_needs_update =
        !prev_price_valid || !price_matches_observation(preserved.price.as_ref(), valid_price);
    let ticker_non_common = calculator::is_share_basis_mismatched(&company.ticker, false);
    let non_common_mismatch =
        ticker_non_common || canonical_guard == PreservedCanonicalGuard::Supplemental;
    let unresolved_mismatch = canonical_guard == PreservedCanonicalGuard::Unresolved;
    let had_unresolved_warn = preserved.warnings.iter().any(|w| {
        w.code == "SHARE_BASIS_MISMATCH" && w.title == calculator::UNRESOLVED_SHARE_BASIS_TITLE
    });
    if had_unresolved_warn
        && !non_common_mismatch
        && canonical_guard == PreservedCanonicalGuard::VerifiedCommon
    {
        preserved.warnings.retain(|w| {
            !(w.code == "SHARE_BASIS_MISMATCH"
                && w.title == calculator::UNRESOLVED_SHARE_BASIS_TITLE)
        });
        modified = true;
    }
    let has_mismatch_warning = preserved
        .warnings
        .iter()
        .any(|w| w.code == "SHARE_BASIS_MISMATCH");
    let sec_mismatch = non_common_mismatch || unresolved_mismatch || has_mismatch_warning;
    if sec_mismatch && !has_mismatch_warning {
        preserved
            .warnings
            .push(if unresolved_mismatch && !non_common_mismatch {
                calculator::unresolved_share_basis_warning(&company.ticker)
            } else {
                calculator::share_basis_mismatch_warning(&company.ticker, non_common_mismatch)
            });
        modified = true;
    }

    if price_needs_update || sec_mismatch || modified {
        preserved.price = valid_price.cloned();
        let build_guards =
            |row: &crate::model::AnnualMetricRow,
             old_val: Option<&crate::model::ValuationSnapshot>| {
                let inferred_bad_shares = !had_unresolved_warn
                    && old_val.is_some_and(|v| {
                        row.strict_owner_earnings
                            .is_some_and(|oe| oe > Decimal::ZERO)
                            && row.diluted_shares > Decimal::ZERO
                            && v.strike_price.is_none()
                    });
                calculator::ValuationGuards {
                    strict_oe_available: row.strict_owner_earnings.is_some(),
                    share_basis_valid: !sec_mismatch && !inferred_bad_shares,
                    debt_available: row.total_debt.is_some(),
                    cash_available: row.cash_and_st.is_some(),
                }
            };
        preserved.fy_valuation = preserved.annual_rows.last().map(|row| {
            let g = build_guards(row, preserved.fy_valuation.as_ref());
            calculator::compute_valuation(
                "FY",
                row,
                preserved.price.as_ref(),
                &preserved.assumptions,
                g,
            )
        });
        preserved.ttm_valuation = preserved.ttm_row.as_ref().map(|row| {
            let g = build_guards(row, preserved.ttm_valuation.as_ref());
            calculator::compute_valuation(
                "TTM",
                row,
                preserved.price.as_ref(),
                &preserved.assumptions,
                g,
            )
        });
        modified = true;
    }

    let derived_status = calculator::derive_strike_status(
        preserved.bucket,
        !preserved.annual_rows.is_empty(),
        preserved.price.is_some(),
        &preserved.warnings,
        preserved.fy_valuation.as_ref(),
        preserved.ttm_valuation.as_ref(),
    );
    if preserved.status != derived_status {
        preserved.status = derived_status;
        modified = true;
    }

    (preserved, modified)
}

pub(super) fn report_matches_current_inputs(
    rep: &MungerReport,
    company: &CompanyEntry,
    facts_summary: Option<&RawCompanyFactsSummary>,
    price: Option<&PriceSnapshot>,
    now: u64,
) -> bool {
    if rep.schema_version != calculator::REPORT_SCHEMA_VERSION
        || !rep.ticker.eq_ignore_ascii_case(&company.ticker)
        || rep.name != company.name
        || rep.source != company.source
        || rep.bucket != company.bucket
        || rep.circle != company.circle
        || rep.too_hard_reason != company.too_hard_reason
        || rep.assumptions != company.assumptions
    {
        return false;
    }
    let expected_sha = facts_summary.map(|f| f.raw_sha256.as_str());
    if rep.raw_sha256.as_deref() != expected_sha {
        return false;
    }
    let expected_latest_end = facts_summary.and_then(calculator::latest_summary_filing_end);
    if rep.latest_filing_end.as_deref() != expected_latest_end {
        return false;
    }
    let expected_cik = facts_summary
        .map(|f| f.cik.as_str())
        .or(company.cik.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|c| edgar::normalize_cik(c).ok());
    if let Some(exp_cik) = expected_cik.as_deref()
        && rep.cik.as_deref() != Some(exp_cik)
    {
        return false;
    }
    let unresolved_facts = facts_summary.is_some_and(|f| {
        calculator::is_unresolved_facts_ticker(&f.ticker)
            || f.extractor_version < CANONICAL_VERIFIED_MIN_EXTRACTOR_VERSION
    });
    let supplemental_to_facts = facts_summary.is_some_and(|f| {
        !calculator::is_unresolved_facts_ticker(&f.ticker)
            && calculator::is_supplemental_security_ticker(&company.ticker, &f.ticker)
    });
    let sec_mismatch = calculator::is_share_basis_mismatched(&company.ticker, false)
        || unresolved_facts
        || supplemental_to_facts;
    let rep_has_mismatch = rep
        .warnings
        .iter()
        .any(|w| w.code == "SHARE_BASIS_MISMATCH");
    let rep_has_unresolved_warn = rep.warnings.iter().any(|w| {
        w.code == "SHARE_BASIS_MISMATCH" && w.title == calculator::UNRESOLVED_SHARE_BASIS_TITLE
    });
    if (sec_mismatch
        && (!rep_has_mismatch
            || [rep.fy_valuation.as_ref(), rep.ttm_valuation.as_ref()]
                .into_iter()
                .flatten()
                .any(|v| v.strike_price.is_some() || v.strict_fcf_yield_mcap_pct.is_some())))
        || (!unresolved_facts && facts_summary.is_some() && rep_has_unresolved_warn)
    {
        return false;
    }
    let expected_status = calculator::derive_strike_status(
        rep.bucket,
        !rep.annual_rows.is_empty(),
        rep.price.is_some(),
        &rep.warnings,
        rep.fy_valuation.as_ref(),
        rep.ttm_valuation.as_ref(),
    );
    if rep.status != expected_status {
        return false;
    }
    price_matches_observation(rep.price.as_ref(), price)
        && rep.price.as_ref().is_none_or(|p| {
            p.symbol.eq_ignore_ascii_case(&company.ticker)
                && market::validate_quote_session(p, now).is_ok()
        })
}

pub(super) fn is_report_period_regression(prev: &MungerReport, next: &MungerReport) -> bool {
    let prev_ends: Vec<String> = prev
        .annual_rows
        .iter()
        .map(|a| a.period_end.clone())
        .collect();
    let new_ends: Vec<String> = next
        .annual_rows
        .iter()
        .map(|a| a.period_end.clone())
        .collect();
    edgar::is_annual_period_coverage_regression(
        &prev_ends,
        prev.ttm_row.as_ref().map(|t| t.period_end.as_str()),
        &new_ends,
        next.ttm_row.as_ref().map(|t| t.period_end.as_str()),
        next.latest_filing_end.as_deref(),
    )
}

pub(super) fn resolve_report_with_failure_safety(
    paths: &WorkspacePaths,
    company: &CompanyEntry,
    facts_status: &LoadedFacts,
    price: Option<&PriceSnapshot>,
    now: u64,
    stamps: &mut BTreeMap<String, CachedReportStamp>,
    mode: ReportResolveMode,
) -> Result<(MungerReport, bool)> {
    let allow_cache_hit = matches!(mode, ReportResolveMode::LoadOrMigrate);
    let allow_rebuild_with_stale_facts = matches!(mode, ReportResolveMode::RecomputeInteractive);
    let computed_path = paths.computed_report_path(&company.ticker);
    let existing_opt = computed_path
        .exists()
        .then(|| read_json::<MungerReport>(&computed_path).ok())
        .flatten();
    let existing_usable = existing_opt.as_ref().filter(|r| is_usable_report(r));
    let upper = company.ticker.trim().to_ascii_uppercase();
    let facts_summary = facts_status.summary();
    let facts_sha = facts_summary.map(|f| f.raw_sha256.clone());
    let facts_ext = facts_summary.map_or(0, |f| f.extractor_version);
    let facts_is_fresh =
        matches!(facts_status, LoadedFacts::Fresh(_)) || company.source == DataSource::Manual;

    let valid_price = price.filter(|p| {
        p.symbol.eq_ignore_ascii_case(&company.ticker)
            && market::validate_quote_session(p, now).is_ok()
    });

    if allow_cache_hit
        && facts_is_fresh
        && let Some(rep) = existing_opt.as_ref()
    {
        let stamp_ok = stamps.get(&upper).is_some_and(|s| {
            s.cache_version >= REPORT_CACHE_VERSION
                && s.facts_extractor_version >= facts_ext
                && s.facts_raw_sha256 == facts_sha
        });
        if stamp_ok && report_matches_current_inputs(rep, company, facts_summary, valid_price, now)
        {
            return Ok((rep.clone(), false));
        }
    }

    if let Some(prev) = existing_usable
        && company.source == DataSource::SecEdgar
    {
        match facts_status {
            LoadedFacts::Missing | LoadedFacts::StaleReextractFailed(_) => {
                let canonical_guard =
                    resolve_preserved_canonical_guard(paths, company, prev, facts_summary);
                let (preserved, modified) = align_preserved_report(
                    prev,
                    company,
                    valid_price,
                    now,
                    allow_rebuild_with_stale_facts,
                    canonical_guard,
                );
                if allow_rebuild_with_stale_facts && modified {
                    write_json_atomic(&computed_path, &preserved)?;
                }
                return Ok((preserved, false));
            }
            LoadedFacts::Fresh(_) => {}
        }
    }

    let guarded_facts_summary: Option<RawCompanyFactsSummary>;
    let facts_for_build = match facts_summary {
        Some(f)
            if company.source == DataSource::SecEdgar
                && (calculator::is_unresolved_facts_ticker(&f.ticker)
                    || f.extractor_version < CANONICAL_VERIFIED_MIN_EXTRACTOR_VERSION) =>
        {
            let mut cloned = f.clone();
            let cik_candidate = company
                .cik
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(f.cik.as_str());
            if let Ok(norm_cik) = edgar::normalize_cik(cik_candidate)
                && let CanonicalTickerResolution::Resolved(resolved) =
                    resolve_v1_facts_canonical_ticker(paths, None, &company.ticker, &norm_cik)
            {
                cloned.ticker = resolved;
            } else {
                cloned.ticker = edgar::UNRESOLVED_CANONICAL_TICKER.to_owned();
            }
            guarded_facts_summary = Some(cloned);
            guarded_facts_summary.as_ref()
        }
        other => other,
    };
    let rep = calculator::build_report(company, facts_for_build, valid_price, now);
    if let Some(prev) = existing_usable
        && company.source == DataSource::SecEdgar
        && (!is_usable_report(&rep) || is_report_period_regression(prev, &rep))
    {
        let canonical_guard =
            resolve_preserved_canonical_guard(paths, company, prev, facts_summary);
        let (preserved, _) = align_preserved_report(
            prev,
            company,
            valid_price,
            now,
            allow_rebuild_with_stale_facts,
            canonical_guard,
        );
        return Ok((preserved, false));
    }

    write_json_atomic(&computed_path, &rep)?;
    let mut stamp_dirty = false;
    if facts_is_fresh {
        stamps.insert(
            upper,
            CachedReportStamp {
                cache_version: REPORT_CACHE_VERSION,
                facts_extractor_version: facts_ext,
                facts_raw_sha256: facts_sha,
            },
        );
        stamp_dirty = true;
    }
    Ok((rep, stamp_dirty))
}

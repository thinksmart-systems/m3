use super::report_cache::*;
use super::*;

pub fn load_or_recompute_ticker(paths: &WorkspacePaths, ticker: &str) -> Result<MungerReport> {
    let wl = load_watchlist(paths)?;
    let company = wl
        .companies
        .iter()
        .find(|c| c.ticker.eq_ignore_ascii_case(ticker))
        .with_context(|| format!("观察池中不存在 {ticker}"))?;
    let facts_status = load_cached_facts_status(paths, company);
    let price = load_cached_price(paths, &company.ticker);
    let mut stamps = load_report_cache_stamps(paths);
    let (rep, dirty) = resolve_report_with_failure_safety(
        paths,
        company,
        &facts_status,
        price.as_ref(),
        now_ms(),
        &mut stamps,
        ReportResolveMode::LoadOrMigrate,
    )?;
    if dirty {
        let _ = save_report_cache_stamps(paths, &stamps);
    }
    Ok(rep)
}

pub fn load_or_compute_reports(paths: &WorkspacePaths) -> Result<Vec<MungerReport>> {
    let wl = load_watchlist(paths)?;
    let now = now_ms();
    let mut stamps = load_report_cache_stamps(paths);
    let mut stamps_dirty = false;
    let mut reports = Vec::with_capacity(wl.companies.len());
    for company in &wl.companies {
        let facts_status = load_cached_facts_status(paths, company);
        let price = load_cached_price(paths, &company.ticker);
        let (rep, dirty) = resolve_report_with_failure_safety(
            paths,
            company,
            &facts_status,
            price.as_ref(),
            now,
            &mut stamps,
            ReportResolveMode::LoadOrMigrate,
        )?;
        stamps_dirty |= dirty;
        reports.push(rep);
    }
    if stamps_dirty {
        let _ = save_report_cache_stamps(paths, &stamps);
    }
    Ok(reports)
}

pub fn recompute_ticker(paths: &WorkspacePaths, ticker: &str) -> Result<MungerReport> {
    let wl = load_watchlist(paths)?;
    let company = wl
        .companies
        .iter()
        .find(|c| c.ticker.eq_ignore_ascii_case(ticker))
        .with_context(|| format!("观察池中不存在 {ticker}"))?;
    let facts_status = load_cached_facts_status(paths, company);
    let price = load_cached_price(paths, &company.ticker);
    let mut stamps = load_report_cache_stamps(paths);
    let (rep, dirty) = resolve_report_with_failure_safety(
        paths,
        company,
        &facts_status,
        price.as_ref(),
        now_ms(),
        &mut stamps,
        ReportResolveMode::RecomputeInteractive,
    )?;
    if dirty {
        let _ = save_report_cache_stamps(paths, &stamps);
    }
    Ok(rep)
}

pub fn update_company_assumptions(
    paths: &WorkspacePaths,
    ticker: &str,
    assumptions: ValuationAssumptions,
) -> Result<MungerReport> {
    let mut wl = load_watchlist(paths)?;
    let company = wl
        .companies
        .iter_mut()
        .find(|c| c.ticker.eq_ignore_ascii_case(ticker))
        .with_context(|| format!("观察池中不存在 {ticker}"))?;
    company.assumptions = assumptions;
    save_watchlist(paths, &wl)?;
    recompute_ticker(paths, ticker)
}

pub fn update_company_bucket(
    paths: &WorkspacePaths,
    ticker: &str,
    bucket: Bucket,
) -> Result<MungerReport> {
    let mut wl = load_watchlist(paths)?;
    let company = wl
        .companies
        .iter_mut()
        .find(|c| c.ticker.eq_ignore_ascii_case(ticker))
        .with_context(|| format!("观察池中不存在 {ticker}"))?;
    company.bucket = bucket;
    save_watchlist(paths, &wl)?;
    recompute_ticker(paths, ticker)
}

/// Removes a ticker from `workbench/watchlist.json` without deleting human-authored
/// dossiers, research memos, or decision journal entries.
/// Returns `Ok(true)` if an entry was removed, `Ok(false)` if not found.
pub fn remove_company_from_watchlist(paths: &WorkspacePaths, ticker: &str) -> Result<bool> {
    let mut wl = load_watchlist(paths)?;
    let before = wl.companies.len();
    wl.companies
        .retain(|c| !c.ticker.eq_ignore_ascii_case(ticker.trim()));
    if wl.companies.len() == before {
        return Ok(false);
    }
    save_watchlist(paths, &wl)?;
    Ok(true)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn sync_v1_sec_company_with_url(
    paths: &WorkspacePaths,
    sec_client: &reqwest::blocking::Client,
    company: &mut CompanyEntry,
    facts_url_override: Option<&str>,
    now: u64,
) -> std::result::Result<(), String> {
    sync_v1_sec_company_with_urls(paths, sec_client, company, facts_url_override, None, now)
}

pub(super) fn sync_v1_sec_company_with_urls(
    paths: &WorkspacePaths,
    sec_client: &reqwest::blocking::Client,
    company: &mut CompanyEntry,
    facts_url_override: Option<&str>,
    tickers_v1_url_override: Option<&str>,
    now: u64,
) -> std::result::Result<(), String> {
    let cik = match &company.cik {
        Some(cik) if !cik.trim().is_empty() => edgar::normalize_cik(cik),
        _ => {
            let found = edgar::lookup_cik_by_ticker(
                sec_client,
                &paths.sec_tickers_cache(),
                &company.ticker,
                false,
            );
            if let Ok(ref norm) = found {
                company.cik = Some(norm.clone());
            }
            found
        }
    }
    .map_err(|err| format!("CIK 解析失败: {err:#}"))?;

    let raw_path = paths.sec_raw_path(&cik);
    let summary_path = paths.sec_facts_summary_path(&company.ticker);
    let canonical_ticker = match resolve_v1_facts_canonical_ticker_with_url(
        paths,
        Some(sec_client),
        &cik,
        tickers_v1_url_override,
    ) {
        CanonicalTickerResolution::Resolved(ticker) => ticker,
        CanonicalTickerResolution::Unresolved => {
            if let Some(verified) = load_verified_sec_summary(&summary_path, &cik) {
                return Err(format!(
                    "SEC 权威普通股索引不可用，已保留 {} 的现有已验证摘要 ({})",
                    company.ticker, verified.ticker
                ));
            }
            edgar::UNRESOLVED_CANONICAL_TICKER.to_owned()
        }
    };
    let summary_res = match facts_url_override {
        Some(url) => edgar::fetch_and_extract_from_url(
            sec_client,
            &canonical_ticker,
            &cik,
            url,
            &raw_path,
            now,
        ),
        None => edgar::fetch_and_extract(sec_client, &canonical_ticker, &cik, &raw_path, now),
    };
    let summary = summary_res.map_err(|err| format!("SEC 失败: {err:#}"))?;
    write_json_atomic(&summary_path, &summary).map_err(|err| format!("SEC 写入失败: {err:#}"))?;
    Ok(())
}

#[tracing::instrument(skip(paths), fields(filter_ticker, prices_only))]
pub fn sync_all(
    paths: &WorkspacePaths,
    filter_ticker: Option<&str>,
    prices_only: bool,
) -> Result<SyncStatusFile> {
    let mut wl = load_watchlist(paths)?;
    let sec_client = edgar::sec_http_client()?;
    let mkt_client = market::market_http_client()?;
    let now = now_ms();

    let mut statuses = Vec::new();
    let mut watchlist_changed = false;

    for company in &mut wl.companies {
        if let Some(target) = filter_ticker
            && !company.ticker.eq_ignore_ascii_case(target)
        {
            continue;
        }
        let mut errors = Vec::new();
        let mut fin_ok = false;

        if !prices_only {
            match company.source {
                DataSource::SecEdgar => {
                    let prev_cik = company.cik.clone();
                    match sync_v1_sec_company_with_url(paths, &sec_client, company, None, now) {
                        Ok(()) => {
                            if company.cik != prev_cik {
                                watchlist_changed = true;
                            }
                            fin_ok = true;
                        }
                        Err(msg) => {
                            if company.cik != prev_cik {
                                watchlist_changed = true;
                            }
                            errors.push(msg);
                        }
                    }
                }
                DataSource::Manual => {
                    fin_ok = paths.manual_financials_path(&company.ticker).exists();
                }
            }
        } else {
            fin_ok = load_cached_facts(paths, company).is_some();
        }

        let price_ok = match market::fetch_price_snapshot(
            &mkt_client,
            &company.ticker,
            &paths.price_path(&company.ticker),
            now,
        ) {
            Ok(_) => {
                // Non-fatal history sync for Munger 5Y weekly & 1Y daily K-line overlay
                for (interval, range) in [("1wk", "5y"), ("1d", "1y")] {
                    let _ = market::fetch_price_history(
                        &mkt_client,
                        &company.ticker,
                        interval,
                        range,
                        &paths.price_history_path(&company.ticker, interval),
                        now,
                    );
                    std::thread::sleep(std::time::Duration::from_millis(80));
                }
                true
            }
            Err(err) => {
                errors.push(format!("行情失败: {err:#}"));
                false
            }
        };

        let facts_status = load_cached_facts_status(paths, company);
        let price = load_cached_price(paths, &company.ticker);
        let mut stamps = load_report_cache_stamps(paths);
        let (_, dirty) = resolve_report_with_failure_safety(
            paths,
            company,
            &facts_status,
            price.as_ref(),
            now,
            &mut stamps,
            ReportResolveMode::RecomputeInteractive,
        )?;
        if dirty {
            save_report_cache_stamps(paths, &stamps)?;
        }

        statuses.push(SyncTickerStatus {
            ticker: company.ticker.clone(),
            financials_ok: fin_ok,
            price_ok,
            error: (!errors.is_empty()).then(|| errors.join(" | ")),
        });
    }

    if watchlist_changed {
        save_watchlist(paths, &wl)?;
    }

    let (benchmark_ok, benchmark_error) = match market::fetch_price_snapshot(
        &mkt_client,
        &wl.benchmark_symbol,
        &paths.price_path(&wl.benchmark_symbol),
        now,
    ) {
        Ok(bench) => {
            if let Ok(mut journal) = load_journal(paths)
                && journal.benchmark_start_price.is_none()
            {
                journal.benchmark_start_price = Some(bench.price);
                let _ = save_journal(paths, &journal);
            }
            (true, None)
        }
        Err(err) => (false, Some(format!("{err:#}"))),
    };

    let sync_status = SyncStatusFile {
        schema_version: 1,
        synced_at_ms: now,
        benchmark_ok,
        benchmark_error,
        tickers: statuses,
    };
    write_json_atomic(&paths.sync_status_path(), &sync_status)?;
    Ok(sync_status)
}

pub fn add_or_update_company(
    paths: &WorkspacePaths,
    ticker: &str,
    bucket: Bucket,
    name: Option<&str>,
    circle: Option<&str>,
    reason: Option<&str>,
) -> Result<CompanyEntry> {
    add_or_update_company_with_cik(paths, ticker, bucket, name, None, circle, reason)
}

pub fn add_or_update_company_with_cik(
    paths: &WorkspacePaths,
    ticker: &str,
    bucket: Bucket,
    name: Option<&str>,
    cik_override: Option<&str>,
    circle: Option<&str>,
    reason: Option<&str>,
) -> Result<CompanyEntry> {
    let mut wl = load_watchlist(paths)?;
    let upper = ticker.trim().to_ascii_uppercase();

    if let Some(existing) = wl
        .companies
        .iter_mut()
        .find(|c| c.ticker.eq_ignore_ascii_case(&upper))
    {
        existing.bucket = bucket;
        if let Some(n) = name {
            existing.name = n.to_owned();
        }
        if existing.cik.is_none()
            && let Some(raw_cik) = cik_override.map(str::trim).filter(|s| !s.is_empty())
        {
            existing.cik = Some(edgar::normalize_cik(raw_cik)?);
        }
        if let Some(c) = circle {
            existing.circle = c.to_owned();
        }
        if let Some(r) = reason {
            existing.too_hard_reason = Some(r.to_owned());
        }
        let cloned = existing.clone();
        save_watchlist(paths, &wl)?;
        let _ = recompute_ticker(paths, &cloned.ticker);
        return Ok(cloned);
    }

    let is_non_us = upper.contains('.');
    let (source, cik, currency) = if is_non_us {
        let cur = if upper.ends_with(".HK") {
            "HKD"
        } else if upper.ends_with(".PA") || upper.ends_with(".DE") {
            "EUR"
        } else if upper.ends_with(".T") {
            "JPY"
        } else {
            "USD"
        };
        (DataSource::Manual, None, cur.to_owned())
    } else if let Some(raw_cik) = cik_override.map(str::trim).filter(|s| !s.is_empty()) {
        let cik = edgar::normalize_cik(raw_cik)?;
        (DataSource::SecEdgar, Some(cik), "USD".to_owned())
    } else {
        let sec = edgar::sec_http_client()?;
        let cik = edgar::lookup_cik_by_ticker(&sec, &paths.sec_tickers_cache(), &upper, false)?;
        (DataSource::SecEdgar, Some(cik), "USD".to_owned())
    };

    let entry = CompanyEntry {
        ticker: upper.clone(),
        name: name.unwrap_or(&upper).to_owned(),
        bucket,
        source,
        cik,
        currency,
        circle: circle.unwrap_or("待补充能力圈").to_owned(),
        too_hard_reason: reason.map(str::to_owned),
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(18),
            multiple_high: Decimal::from(22),
            target_return_pct: wl.default_target_return_pct,
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    };

    wl.companies.push(entry.clone());
    save_watchlist(paths, &wl)?;

    if !paths.dossier_path(&upper).exists() {
        let skeleton = Dossier::from_draft_and_preserved_judgment(
            1,
            upper.clone(),
            entry.name.clone(),
            civil_today_iso(),
            "agent_draft".to_owned(),
            "待运行 Alan 审讯工作流生成三句话商业逻辑。".to_owned(),
            Latticework {
                microeconomics: "待补充".to_owned(),
                ecology: "待补充".to_owned(),
                psychology_incentives: "待补充".to_owned(),
                capital_allocation: "待补充".to_owned(),
            },
            Vec::new(),
            Vec::new(),
            HumanJudgment::pending(),
        );
        write_json_atomic(&paths.dossier_path(&upper), &skeleton)?;
    }

    Ok(entry)
}

pub fn record_journal_entry(
    paths: &WorkspacePaths,
    ticker: &str,
    action: JournalAction,
    note: &str,
    shares: Option<Decimal>,
    falsification: Option<&str>,
) -> Result<JournalEntry> {
    let mut journal = load_journal(paths)?;
    let wl = load_watchlist(paths)?;
    let upper = ticker.trim().to_ascii_uppercase();

    let now = now_ms();
    let bench_snap = load_cached_price(paths, &wl.benchmark_symbol)
        .filter(|b| market::validate_quote_session(b, now).is_ok());
    let in_watchlist = wl
        .companies
        .iter()
        .any(|c| c.ticker.eq_ignore_ascii_case(&upper));

    let (price, report_for_snapshot) = if in_watchlist {
        let rep = load_or_recompute_ticker(paths, &upper)?;
        let valid_price = rep
            .price
            .as_ref()
            .filter(|snap| {
                snap.symbol.eq_ignore_ascii_case(&upper)
                    && market::validate_quote_session(snap, now).is_ok()
            })
            .map(|snap| snap.price);
        let share_mismatch = calculator::is_share_basis_mismatched(&upper, false)
            || rep
                .warnings
                .iter()
                .any(|w| w.code == "SHARE_BASIS_MISMATCH");
        let price_ok = valid_price.is_some() && rep.ticker.eq_ignore_ascii_case(&upper);
        (valid_price, Some((rep, price_ok, share_mismatch)))
    } else {
        let price_snap = load_cached_price(paths, &upper).filter(|p| {
            p.symbol.eq_ignore_ascii_case(&upper) && market::validate_quote_session(p, now).is_ok()
        });
        let report = read_json::<MungerReport>(&paths.computed_report_path(&upper))
            .ok()
            .filter(|r| {
                r.schema_version >= calculator::REPORT_SCHEMA_VERSION
                    && r.ticker.eq_ignore_ascii_case(&upper)
                    && !r.warnings.iter().any(|w| w.code == "SHARE_BASIS_MISMATCH")
            });
        let share_mismatch = calculator::is_share_basis_mismatched(&upper, false);
        let price_ok = report.as_ref().is_some_and(|r| {
            price_snap.is_some() && price_matches_observation(r.price.as_ref(), price_snap.as_ref())
        });
        (
            price_snap.as_ref().map(|p| p.price),
            report.map(|r| (r, price_ok, share_mismatch)),
        )
    };
    let strict_yield = report_for_snapshot
        .as_ref()
        .filter(|(_, price_ok, share_mismatch)| *price_ok && !*share_mismatch)
        .and_then(|(r, _, _)| r.ttm_valuation.as_ref().or(r.fy_valuation.as_ref()))
        .and_then(|v| v.strict_fcf_yield_mcap_pct);
    let evidence_snapshot_id = crate::evidence_snapshot::capture_journal_evidence_snapshot(
        paths,
        report_for_snapshot.as_ref().map(|(r, p, s)| (r, *p, *s)),
    )?;
    let recorded_at = civil_today_iso();
    let entry = JournalEntry {
        id: format!("j-{}-{}", now_ms(), market::safe_symbol_filename(&upper)),
        recorded_at,
        ticker: upper,
        action,
        price,
        shares,
        strict_fcf_yield_pct: strict_yield,
        benchmark_price: bench_snap.map(|b| b.price),
        rationale: note.to_owned(),
        falsification_trigger: falsification.unwrap_or("待补充客观财务证伪条件").to_owned(),
        evidence_snapshot_id,
    };
    journal.entries.push(entry.clone());
    save_journal(paths, &journal)?;
    Ok(entry)
}

use crate::{
    edgar, industry,
    lake::{LakeDb, SyncWatermark, UniverseRow},
    lake_l1::L1Summary,
    latent::Embedder,
    store::{self, WorkspacePaths},
};
use anyhow::{Context, Result};
use reqwest::blocking::Client;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    thread,
    time::{Duration, Instant},
};

mod filings;
mod news;
mod sec;
mod signals;
#[cfg(test)]
mod tests;

pub use filings::fetch_company_10k_profile;
#[allow(unused_imports)]
pub(crate) use news::{RssNewsItem, parse_rss_items, parse_rss_pub_date};

pub const WM_L1_BOOTSTRAP: &str = "l1_sec_submissions_bootstrap";
pub const WM_L1_CATCHUP: &str = "l1_sec_submissions_catchup";
pub const WM_L1_NEWS: &str = "l1_candidate_news";
pub const WM_L1_EVENTS_CATCHUP: &str = "l1_events_catchup";

const SEC_SUBMISSIONS_BASE_URL: &str = "https://data.sec.gov/submissions";
const SEC_ARCHIVES_DATA_BASE_URL: &str = "https://www.sec.gov/Archives/edgar/data";
const YAHOO_RSS_BASE_URL: &str = "https://feeds.finance.yahoo.com/rss/2.0/headline";

pub(super) const MAX_SUBMISSION_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
const SEC_RATE_LIMIT_MS: u64 = 185;
const NEWS_RATE_LIMIT_MS: u64 = 150;
const MAX_ERRORS_SAMPLE: usize = 20;
const CANDIDATE_POOL_QUERY_LIMIT: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompanyProfileFetchReport {
    pub ticker: String,
    pub cik: String,
    pub filing_date: Option<String>,
    pub chunks_indexed: usize,
    pub from_cache: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventCatchupOptions {
    pub bootstrap: bool,
    pub skip_sec: bool,
    pub skip_news: bool,
    pub skip_docs: bool,
    pub max_ciks: usize,
    pub max_docs: usize,
    pub max_news_tickers: usize,
}

impl Default for EventCatchupOptions {
    fn default() -> Self {
        Self {
            bootstrap: false,
            skip_sec: false,
            skip_news: false,
            skip_docs: false,
            max_ciks: 25,
            max_docs: 12,
            max_news_tickers: 20,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventCatchupReport {
    pub schema_version: u32,
    pub synced_at_ms: u64,
    pub flagship_tokens_used: u64,
    pub bootstrapped_from_zip: bool,
    pub candidate_pool_count: usize,
    pub sec_ciks_checked: usize,
    pub sec_filings_ingested: usize,
    pub docs_attempted: usize,
    pub docs_indexed: usize,
    pub chunks_indexed: usize,
    pub news_tickers_checked: usize,
    pub news_events_ingested: usize,
    pub signals_created_or_updated: usize,
    pub ripple_signals_emitted: usize,
    pub errors_sample: Vec<String>,
    pub summary: L1Summary,
}

#[derive(Debug, Clone)]
pub(super) struct CatchupEnv {
    pub(super) sec_submissions_base_url: String,
    pub(super) sec_archives_data_base_url: String,
    pub(super) yahoo_rss_base_url: String,
    pub(super) sec_rate_limit_ms: u64,
    pub(super) news_rate_limit_ms: u64,
    pub(super) now_ms: u64,
}

impl CatchupEnv {
    pub(super) fn live(now_ms: u64) -> Self {
        Self {
            sec_submissions_base_url: SEC_SUBMISSIONS_BASE_URL.to_owned(),
            sec_archives_data_base_url: SEC_ARCHIVES_DATA_BASE_URL.to_owned(),
            yahoo_rss_base_url: YAHOO_RSS_BASE_URL.to_owned(),
            sec_rate_limit_ms: SEC_RATE_LIMIT_MS,
            news_rate_limit_ms: NEWS_RATE_LIMIT_MS,
            now_ms,
        }
    }
}

pub fn catchup_events(
    paths: &WorkspacePaths,
    opts: &EventCatchupOptions,
) -> Result<EventCatchupReport> {
    catchup_events_with_progress(paths, opts, |_| {})
}

pub fn catchup_events_with_progress<F: FnMut(&str)>(
    paths: &WorkspacePaths,
    opts: &EventCatchupOptions,
    on_progress: F,
) -> Result<EventCatchupReport> {
    let env = CatchupEnv::live(store::now_ms());
    catchup_events_with_env(paths, opts, &env, on_progress)
}

fn catchup_events_with_env<F: FnMut(&str)>(
    paths: &WorkspacePaths,
    opts: &EventCatchupOptions,
    env: &CatchupEnv,
    mut on_progress: F,
) -> Result<EventCatchupReport> {
    let db = LakeDb::open(paths)?;
    if paths.watchlist_path().exists() {
        let _ = db.refresh_watchlist_flags(paths);
    }

    let candidates = db.list_candidate_pool_companies(CANDIDATE_POOL_QUERY_LIMIT)?;
    let embedder = Embedder::from_env();

    let mut report = EventCatchupReport {
        schema_version: 1,
        synced_at_ms: env.now_ms,
        flagship_tokens_used: 0,
        candidate_pool_count: candidates.len(),
        ..Default::default()
    };

    let mut target_ciks: HashSet<String> = HashSet::with_capacity(candidates.len());
    let mut cik_to_ticker: HashMap<String, String> = HashMap::with_capacity(candidates.len());
    let mut candidate_by_cik: HashMap<String, &UniverseRow> =
        HashMap::with_capacity(candidates.len());
    for row in &candidates {
        if let Ok(norm_cik) = edgar::normalize_cik(&row.cik) {
            target_ciks.insert(norm_cik.clone());
            cik_to_ticker.insert(norm_cik.clone(), row.ticker.clone());
            candidate_by_cik.insert(norm_cik, row);
        }
    }

    if let Ok(wl) = store::load_watchlist(paths) {
        for co in wl.companies {
            if let Some(raw_cik) = co.cik.as_deref()
                && let Ok(norm_cik) = edgar::normalize_cik(raw_cik)
            {
                target_ciks.insert(norm_cik.clone());
                cik_to_ticker.entry(norm_cik).or_insert(co.ticker);
            }
        }
    }

    let sec_client = sec_events_http_client()?;
    let mut last_sec_req: Option<Instant> = None;

    // 1. Candidate-pool submissions.zip bootstrap
    if !opts.skip_sec && !target_ciks.is_empty() {
        let has_bootstrap_wm = db.read_watermark(WM_L1_BOOTSTRAP)?.is_some();
        if opts.bootstrap || !has_bootstrap_wm {
            on_progress("从 SEC submissions.zip 引导候选池历史公告...");
            match sec::bootstrap_from_submissions_zip(
                paths,
                &db,
                &target_ciks,
                &cik_to_ticker,
                env,
                &mut report.errors_sample,
            ) {
                Ok(Some(ingested)) => {
                    report.bootstrapped_from_zip = true;
                    report.sec_filings_ingested += ingested;
                }
                Ok(None) => {}
                Err(err) => push_error_sample(
                    &mut report.errors_sample,
                    format!("submissions.zip bootstrap: {err:#}"),
                ),
            }
        }
    }

    // 2. Incremental SEC catch-up
    if !opts.skip_sec && opts.max_ciks > 0 && !candidates.is_empty() {
        on_progress("追平候选池最新 SEC 公告提交...");
        match sec::incremental_sec_catchup(
            &db,
            &sec_client,
            &candidates,
            opts.max_ciks,
            env,
            &mut last_sec_req,
            &mut report.errors_sample,
        ) {
            Ok((checked, ingested, sec_outcomes)) => {
                report.sec_ciks_checked = checked;
                report.sec_filings_ingested += ingested;
                let _ = crate::sync_review_hook::record_sec_submissions_coverage(
                    paths,
                    &sec_outcomes,
                    env.now_ms,
                );
                if ingested > 0
                    && let Err(err) = db.export_filings_parquet(paths)
                {
                    push_error_sample(
                        &mut report.errors_sample,
                        format!("export filings.parquet: {err:#}"),
                    );
                }
            }
            Err(err) => push_error_sample(
                &mut report.errors_sample,
                format!("incremental SEC catchup: {err:#}"),
            ),
        }
    }

    // 3. Company profile baseline + 10-K/8-K text indexing
    if !candidates.is_empty() {
        on_progress("更新候选池公司商业画像与隐空间切片...");
        match filings::index_company_profiles(
            &db,
            &candidates,
            &embedder,
            &mut report.errors_sample,
        ) {
            Ok(indexed) => report.chunks_indexed += indexed,
            Err(err) => push_error_sample(
                &mut report.errors_sample,
                format!("company profile indexing: {err:#}"),
            ),
        }
    }

    if !opts.skip_docs && opts.max_docs > 0 && !candidates.is_empty() {
        on_progress("抓取并切分候选池最新 10-K / 8-K 原文...");
        match filings::index_candidate_filings_text(
            paths,
            &db,
            &sec_client,
            &candidates,
            opts.max_docs,
            &embedder,
            env,
            &mut last_sec_req,
            &mut report.errors_sample,
        ) {
            Ok((attempted, indexed_docs, indexed_chunks)) => {
                report.docs_attempted = attempted;
                report.docs_indexed = indexed_docs;
                report.chunks_indexed += indexed_chunks;
            }
            Err(err) => push_error_sample(
                &mut report.errors_sample,
                format!("filing text indexing: {err:#}"),
            ),
        }
    }

    // 4. Candidate-pool News Ingestion
    if !opts.skip_news && opts.max_news_tickers > 0 && !candidates.is_empty() {
        on_progress("拉取候选池 Yahoo Finance 新闻流...");
        match news::ingest_candidate_news(
            &db,
            &candidates,
            opts.max_news_tickers,
            &embedder,
            env,
            &mut report.errors_sample,
        ) {
            Ok((checked, news_ingested, chunks_added)) => {
                report.news_tickers_checked = checked;
                report.news_events_ingested = news_ingested;
                report.chunks_indexed += chunks_added;
            }
            Err(err) => push_error_sample(
                &mut report.errors_sample,
                format!("candidate news ingestion: {err:#}"),
            ),
        }
    }

    // 5. Deterministic Signal Scoring & Inbox Generation
    on_progress("生成确定性收件箱信号与隐空间传导...");
    let industries = industry::list_industries(paths).unwrap_or_default();
    match signals::generate_signals_and_ripples(
        &db,
        &candidates,
        &industries,
        &embedder,
        env,
        &mut report.errors_sample,
    ) {
        Ok((signals_count, ripples_count)) => {
            report.signals_created_or_updated = signals_count;
            report.ripple_signals_emitted = ripples_count;
        }
        Err(err) => push_error_sample(
            &mut report.errors_sample,
            format!("signal generation: {err:#}"),
        ),
    }

    db.write_watermark(&SyncWatermark {
        source_key: WM_L1_EVENTS_CATCHUP.to_owned(),
        cursor: Some(env.now_ms.to_string()),
        etag: None,
        last_modified: None,
        synced_at_ms: env.now_ms,
    })?;

    report.flagship_tokens_used = 0;
    report.summary = db.l1_summary()?;
    Ok(report)
}

pub(super) fn sec_events_http_client() -> Result<Client> {
    Client::builder()
        .user_agent(edgar::sec_user_agent())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(20))
        .build()
        .context("failed to build SEC HTTP client")
}

pub(super) fn push_error_sample(errors: &mut Vec<String>, msg: String) {
    if errors.len() < MAX_ERRORS_SAMPLE {
        errors.push(msg);
    }
}

pub(super) fn enforce_sec_rate_limit(last_req: &mut Option<Instant>, min_spacing_ms: u64) {
    if min_spacing_ms == 0 {
        *last_req = Some(Instant::now());
        return;
    }
    // Always route SEC EDGAR requests through the process-wide Fair Access rate limiter
    // so concurrent watchlist sync, L1 catchup, and L0 downloads cannot exceed 10 req/s.
    edgar::rate_limit::shared_sec_limiter().acquire();
    let min_dur = Duration::from_millis(min_spacing_ms);
    if let Some(prev) = *last_req {
        let elapsed = prev.elapsed();
        if elapsed < min_dur {
            thread::sleep(min_dur.saturating_sub(elapsed));
        }
    }
    *last_req = Some(Instant::now());
}

pub(super) fn record_sec_rate_limit_backoff(resp: &reqwest::blocking::Response) {
    let delay = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(edgar::rate_limit::parse_retry_after_seconds)
        .unwrap_or(edgar::rate_limit::DEFAULT_RETRY_BASE_BACKOFF)
        .min(edgar::rate_limit::DEFAULT_MAX_RETRY_AFTER);
    edgar::rate_limit::shared_sec_limiter().defer_at_least(delay);
}

pub(super) fn enforce_rate_limit(last_req: &mut Option<Instant>, min_spacing_ms: u64) {
    if min_spacing_ms == 0 {
        *last_req = Some(Instant::now());
        return;
    }
    let min_dur = Duration::from_millis(min_spacing_ms);
    if let Some(prev) = *last_req {
        let elapsed = prev.elapsed();
        if elapsed < min_dur {
            thread::sleep(min_dur.saturating_sub(elapsed));
        }
    }
    *last_req = Some(Instant::now());
}

pub(super) fn read_bounded_reader<R: Read>(mut reader: R, max_bytes: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut limited = (&mut reader).take((max_bytes + 1) as u64);
    limited.read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        buf.truncate(max_bytes);
    }
    Ok(buf)
}

/// Selects watchlist entries first, then fills remaining slots with a rotating cursor.
pub(super) fn select_watchlist_first_rotation(
    candidates: &[UniverseRow],
    cursor: usize,
    limit: usize,
) -> (Vec<&UniverseRow>, usize) {
    if candidates.is_empty() || limit == 0 {
        return (Vec::new(), cursor);
    }
    let (mut watchlist, pool): (Vec<&UniverseRow>, Vec<&UniverseRow>) =
        candidates.iter().partition(|r| r.in_watchlist);
    if watchlist.len() <= limit && !pool.is_empty() {
        let take_n = (limit - watchlist.len()).min(pool.len());
        let start = cursor % pool.len();
        watchlist.extend((0..take_n).map(|o| pool[(start + o) % pool.len()]));
        (watchlist, (start + take_n) % pool.len())
    } else if watchlist.len() <= limit {
        (watchlist, 0)
    } else {
        let take_n = limit.min(candidates.len());
        let start = cursor % candidates.len();
        let selected = (0..take_n)
            .map(|o| &candidates[(start + o) % candidates.len()])
            .collect();
        (selected, (start + take_n) % candidates.len())
    }
}

pub(super) fn format_opt_decimal(val: Option<Decimal>, suffix: &str) -> String {
    match val {
        Some(v) => format!("{}{suffix}", v.round_dp(2).normalize()),
        None => "N/A".to_owned(),
    }
}

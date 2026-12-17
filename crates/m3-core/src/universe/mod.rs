use crate::{
    calculator, edgar,
    lake::{
        LakeAnnualRow, LakeCompanyRow, LakeDb, LakePriceDailyRow, LakeTtmRow, QuoteSnapshotUpdate,
        SEC_LAKE_EXTRACTOR_VERSION, SEC_LAKE_EXTRACTOR_VERSION_NUM, SecSnapshotMeta, SyncWatermark,
        UniverseRow, UniverseSummary, WM_SEC_EXTRACTOR_VERSION, WM_SEC_INPUT_GEN,
        is_issuer_coverage_regression, valuation_assumptions_digest,
    },
    market,
    model::{
        Bucket, CompanyEntry, DataSource, MungerReport, PriceSnapshot, RawCompanyFactsSummary,
        ValuationAssumptions, WarningSeverity, WatchlistFile,
    },
    store::{self, WorkspacePaths},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use reqwest::StatusCode;
use reqwest::blocking::Client;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock},
    thread,
    time::Duration,
};
use zip::ZipArchive;

mod parse;
mod scoring;
pub(crate) mod sec_staging;
mod sic;

#[cfg(test)]
mod tests;

pub(crate) use parse::{
    build_parsed_universe_row_with_latest_prov, canonical_ticker_for_cik_in_tickers_exchange,
    clear_out_of_pool_quote_fields, default_assumptions, parse_canonical_tickers_exchange,
};
pub(crate) use scoring::assign_scheme1_quality_pool;
pub use scoring::compute_quality_score;
pub(crate) use sec_staging::is_valid_gen_dir_name;
pub use sic::is_financial_sic;
#[cfg(test)]
pub(crate) use sic::parse_submission_sic_bytes;

use parse::*;
use scoring::*;
use sec_staging::*;
use sic::*;

pub(super) const COMPANY_TICKERS_EXCHANGE_URL: &str =
    "https://www.sec.gov/files/company_tickers_exchange.json";
pub(super) const SUBMISSIONS_ZIP_URL: &str =
    "https://www.sec.gov/Archives/edgar/daily-index/bulkdata/submissions.zip";
pub(super) const COMPANYFACTS_ZIP_URL: &str =
    "https://www.sec.gov/Archives/edgar/daily-index/xbrl/companyfacts.zip";

pub(super) const TICKERS_EXCHANGE_FILE: &str = "company_tickers_exchange.json";
pub(super) const SUBMISSIONS_ZIP_FILE: &str = "submissions.zip";
pub(super) const SIC_MAP_FILE: &str = "sic_map.json";
pub(super) const COMPANYFACTS_ZIP_FILE: &str = "companyfacts.zip";

pub(super) const WM_TICKERS_EXCHANGE: &str = "sec_company_tickers_exchange";
pub(super) const WM_SUBMISSIONS_ZIP: &str = "sec_submissions_zip";
pub(super) const WM_COMPANYFACTS_ZIP: &str = "sec_companyfacts_zip";
pub(super) const WM_YAHOO_PRICES: &str = "yahoo_prices";

pub(super) const CHUNK_SIZE: usize = 32;
pub(super) const MAX_ZIP_BATCH_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_SUBMISSION_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
pub(super) const MAX_FACTS_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
pub(super) const PRICE_CACHE_FRESH_MS: u64 = 6 * 3600 * 1000;
pub(super) const MAX_FILING_STALENESS_DAYS: i64 = 550;
pub(super) const MAX_SKIP_SAMPLES: usize = 25;
pub(super) const MAX_PRICE_ERR_SAMPLES: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UniverseSyncOptions {
    pub full_sec: bool,
    pub prices_top: usize,
    pub skip_prices: bool,
}

impl Default for UniverseSyncOptions {
    fn default() -> Self {
        Self {
            full_sec: false,
            prices_top: 400,
            skip_prices: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkipDiagnostic {
    pub ticker: String,
    pub cik: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UniverseSyncStage {
    Index,
    DownloadSec,
    ParseAndCommit,
    Quotes,
    Exporting,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UniverseSyncProgress {
    pub stage: UniverseSyncStage,
    pub fraction: f32,
    pub message: String,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub parsed_companies: Option<usize>,
    pub quotes_done: Option<usize>,
    pub quotes_total: Option<usize>,
    pub lake_ready: bool,
}

impl UniverseSyncProgress {
    fn new(stage: UniverseSyncStage, fraction: f32, message: impl Into<String>) -> Self {
        Self {
            stage,
            fraction: fraction.clamp(0.0, 1.0),
            message: message.into(),
            downloaded_bytes: None,
            total_bytes: None,
            parsed_companies: None,
            quotes_done: None,
            quotes_total: None,
            lake_ready: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UniverseSyncReport {
    pub schema_version: u32,
    pub synced_at_ms: u64,
    pub sec_downloaded: bool,
    pub sec_not_modified: bool,
    pub submissions_downloaded: bool,
    pub total_listed_companies: usize,
    pub matched_companyfacts_entries: usize,
    pub parsed_companies: usize,
    pub skipped_companies: usize,
    pub financial_sector_companies: usize,
    pub non_financial_companies: usize,
    pub quality_pool_count: usize,
    pub prices_attempted: usize,
    pub prices_succeeded: usize,
    pub prices_cached_fallback: usize,
    pub prices_failed: usize,
    pub skip_samples: Vec<SkipDiagnostic>,
    pub price_error_samples: Vec<String>,
    #[serde(default)]
    pub sic_warning: Option<String>,
    pub summary: UniverseSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListedCompany {
    pub cik: String,
    pub ticker: String,
    pub name: String,
    pub exchange: String,
    pub is_non_common_listing: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SicInfo {
    pub sic: Option<u32>,
    pub sic_description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SecInputManifest {
    pub(super) schema_version: u32,
    pub(super) generation_id: String,
    pub(super) generation_dir: String,
    pub(super) committed_at_ms: u64,
}

#[derive(Debug, Clone)]
pub(super) struct ResolvedSecInputPaths {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) generation_id: Option<String>,
    pub(super) tickers_path: PathBuf,
    pub(super) submissions_zip_path: PathBuf,
    pub(super) sic_map_path: PathBuf,
    pub(super) facts_zip_path: PathBuf,
}

#[derive(Default)]
pub(super) struct PreSyncLakeState {
    pub(super) tickers_wm: Option<SyncWatermark>,
    pub(super) submissions_wm: Option<SyncWatermark>,
    pub(super) facts_wm: Option<SyncWatermark>,
    pub(super) prev_sec_gen: Option<(u64, u64)>,
    pub(super) prev_input_gen: Option<String>,
    pub(super) parsed_financial_companies: usize,
    pub(super) needs_schema_backfill: bool,
    pub(super) all_ciks: HashSet<String>,
    pub(super) parsed_ciks: HashSet<String>,
    pub(super) prev_ttm_ciks: HashSet<String>,
    pub(super) classified_sic_ciks: HashSet<String>,
    pub(super) prev_sic_map: HashMap<String, SicInfo>,
    pub(super) prev_parsed_rows: HashMap<String, UniverseRow>,
    pub(super) prev_extractor_versions: HashMap<String, u32>,
    pub(super) prev_annual_period_ends: HashMap<String, Vec<String>>,
    pub(super) prev_ttm_period_ends: HashMap<String, String>,
    pub(super) prev_assumptions_rev: u64,
}

pub(super) fn read_pre_sync_state(paths: &WorkspacePaths) -> Result<PreSyncLakeState> {
    let db_path = paths.lake_db_path();
    match fs::symlink_metadata(&db_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() && !db_path.exists() {
                anyhow::bail!(
                    "refusing to inspect or create DuckDB through dangling symlink at {}",
                    db_path.display()
                );
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(PreSyncLakeState::default());
        }
        Err(err) => {
            return Err(err).with_context(|| {
                format!(
                    "inspect DuckDB lakehouse {} before sync (refusing to treat unreadable lake as empty)",
                    db_path.display()
                )
            });
        }
    }
    let db = LakeDb::open_existing_for_pre_sync(paths)
        .context("open existing DuckDB lakehouse for pre-sync state (refusing to treat unreadable lake as empty)")?
        .with_context(|| {
            format!(
                "existing DuckDB lakehouse {} could not be opened for pre-sync inspection",
                db_path.display()
            )
        })?;
    let tickers_wm = db
        .read_watermark(WM_TICKERS_EXCHANGE)
        .context("read tickers exchange watermark")?;
    let submissions_wm = db
        .read_watermark(WM_SUBMISSIONS_ZIP)
        .context("read submissions zip watermark")?;
    let facts_wm = db
        .read_watermark(WM_COMPANYFACTS_ZIP)
        .context("read companyfacts zip watermark")?;
    let prev_sec_gen = db
        .read_sec_generation()
        .context("read pre-sync SEC lakehouse generation")?;
    let prev_input_gen = db
        .read_sec_input_generation()
        .context("read pre-sync SEC input generation")?;
    let (prev_assumptions_rev, _) = db
        .load_assumptions_state()
        .context("read pre-sync assumptions revision")?;
    let parsed_financial_companies = db
        .universe_summary()
        .context("read pre-sync universe summary")?
        .parsed_financial_companies;
    let needs_schema_backfill = db
        .has_missing_exact_decimals()
        .context("check pre-sync DuckDB schema/extractor version")?;
    let prev = db
        .load_previous_sec_snapshot()
        .context("load previous SEC lakehouse snapshot")?;
    let prev_sic_map = prev
        .sic_map
        .into_iter()
        .map(|(cik, (sic, sic_description))| {
            (
                cik,
                SicInfo {
                    sic,
                    sic_description,
                },
            )
        })
        .collect();
    Ok(PreSyncLakeState {
        tickers_wm,
        submissions_wm,
        facts_wm,
        prev_sec_gen,
        prev_input_gen,
        parsed_financial_companies,
        needs_schema_backfill,
        all_ciks: prev.all_ciks,
        parsed_ciks: prev.parsed_ciks,
        prev_ttm_ciks: prev.ttm_ciks,
        classified_sic_ciks: prev.classified_sic_ciks,
        prev_sic_map,
        prev_parsed_rows: prev.parsed_rows,
        prev_extractor_versions: prev.extractor_versions,
        prev_annual_period_ends: prev.annual_period_ends,
        prev_ttm_period_ends: prev.ttm_period_ends,
        prev_assumptions_rev,
    })
}

pub(super) fn load_watchlist_strict(paths: &WorkspacePaths) -> Result<Option<WatchlistFile>> {
    if !paths.watchlist_path().exists() {
        return Ok(None);
    }
    let wl = store::load_watchlist(paths).with_context(|| {
        format!(
            "load watchlist at {} (refusing to treat unreadable watchlist as empty)",
            paths.watchlist_path().display()
        )
    })?;
    Ok(Some(wl))
}

pub(super) struct SecFeedUrls<'a> {
    pub(super) tickers_exchange_url: &'a str,
    pub(super) submissions_zip_url: &'a str,
    pub(super) companyfacts_zip_url: &'a str,
}

impl<'a> SecFeedUrls<'a> {
    const LIVE: Self = Self {
        tickers_exchange_url: COMPANY_TICKERS_EXCHANGE_URL,
        submissions_zip_url: SUBMISSIONS_ZIP_URL,
        companyfacts_zip_url: COMPANYFACTS_ZIP_URL,
    };
}

#[allow(dead_code)]
pub fn sync_universe(
    paths: &WorkspacePaths,
    opts: &UniverseSyncOptions,
) -> Result<UniverseSyncReport> {
    sync_universe_with_progress(paths, opts, |_| {})
}

pub fn sync_universe_with_progress<F: FnMut(&str)>(
    paths: &WorkspacePaths,
    opts: &UniverseSyncOptions,
    mut on_progress: F,
) -> Result<UniverseSyncReport> {
    sync_universe_with_structured_progress(paths, opts, |prog| on_progress(&prog.message))
}

/// Syncs the US L0 lakehouse while streaming structured stage, byte, and readiness updates.
pub fn sync_universe_with_structured_progress<F: FnMut(UniverseSyncProgress)>(
    paths: &WorkspacePaths,
    opts: &UniverseSyncOptions,
    on_progress: F,
) -> Result<UniverseSyncReport> {
    sync_universe_with_sec_urls_structured(paths, opts, &SecFeedUrls::LIVE, on_progress)
}

#[cfg(test)]
pub(super) fn sync_universe_with_sec_urls<F: FnMut(&str)>(
    paths: &WorkspacePaths,
    opts: &UniverseSyncOptions,
    sec_urls: &SecFeedUrls<'_>,
    mut on_progress: F,
) -> Result<UniverseSyncReport> {
    sync_universe_with_sec_urls_structured(paths, opts, sec_urls, |prog| on_progress(&prog.message))
}

#[allow(clippy::float_arithmetic)]
pub(super) fn format_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

#[allow(clippy::float_arithmetic)]
fn progress_fraction(base: f32, span: f32, done: u64, total: Option<u64>, fallback: f32) -> f32 {
    let ratio = total
        .filter(|&t| t > 0)
        .map(|t| (done as f32 / t as f32).clamp(0.0, 1.0))
        .unwrap_or(fallback);
    base + span * ratio
}

pub(super) fn parse_progress_ratio(msg: &str) -> Option<(usize, usize)> {
    let start = msg.rfind('(')?;
    let end = msg[start + 1..].find(')')?;
    let inside = &msg[start + 1..start + 1 + end];
    let (done_s, tot_s) = inside.split_once('/')?;
    let done = done_s.trim().parse::<usize>().ok()?;
    let total = tot_s.trim().parse::<usize>().ok()?;
    (total > 0).then_some((done, total))
}

pub(super) fn sync_universe_with_sec_urls_structured<F: FnMut(UniverseSyncProgress)>(
    paths: &WorkspacePaths,
    opts: &UniverseSyncOptions,
    sec_urls: &SecFeedUrls<'_>,
    mut on_progress: F,
) -> Result<UniverseSyncReport> {
    let _sec_sync_lock = acquire_sec_sync_lock(paths)?;
    let now = store::now_ms();
    let pre_state = read_pre_sync_state(paths)?;
    // Never prune older gen-* directories before asset validation & repair commit.
    let active_paths = reconcile_sec_input_generation_on_disk_for_sync_locked(
        paths,
        pre_state.prev_input_gen.as_deref(),
        now,
    )?;
    let watchlist = load_watchlist_strict(paths)?;
    let watchlist_ctx = WatchlistLookup::from_opt(watchlist.as_ref());

    let mut max_fraction = 0.0_f32;
    let mut on_progress = move |mut prog: UniverseSyncProgress| {
        prog.fraction = prog.fraction.clamp(0.0, 1.0).max(max_fraction);
        max_fraction = prog.fraction;
        on_progress(prog);
    };

    on_progress(UniverseSyncProgress::new(
        UniverseSyncStage::Index,
        0.02,
        "下载/校验 SEC 上市公司索引...",
    ));
    let meta_client = sec_http_client_with_timeout(60)?;
    let bulk_client = sec_http_client_with_timeout(600)?;

    let mut pending_sec_watermarks: Vec<SyncWatermark> = Vec::new();

    let tickers_valid = is_valid_tickers_exchange_file(
        &active_paths.tickers_path,
        &pre_state.all_ciks,
        pre_state
            .tickers_wm
            .as_ref()
            .and_then(|w| w.cursor.as_deref()),
    );
    let staged_tickers = fetch_sec_file_staged(
        &meta_client,
        &ConditionalFetchSpec {
            url: sec_urls.tickers_exchange_url,
            dest_path: &active_paths.tickers_path,
            watermark_key: WM_TICKERS_EXCHANGE,
            cached_wm: pre_state.tickers_wm.as_ref(),
            now_ms: now,
            force_download: !tickers_valid,
            record_integrity_cursor: true,
        },
        |tmp_path| validate_tickers_exchange_file(tmp_path, &pre_state.all_ciks),
    )?;
    let tickers_downloaded = matches!(staged_tickers, StagedSecFetch::Downloaded { .. });
    if let StagedSecFetch::Downloaded { ref watermark, .. } = staged_tickers {
        pending_sec_watermarks.push(watermark.clone());
    }

    let active_tickers_path = staged_tickers.active_path(&active_paths.tickers_path);
    validate_tickers_exchange_file(active_tickers_path, &pre_state.all_ciks)?;
    let tickers_bytes = fs::read(active_tickers_path)
        .with_context(|| format!("read {}", active_tickers_path.display()))?;
    let listed = parse_canonical_tickers_exchange(&tickers_bytes, &watchlist_ctx.cik_to_ticker)?;
    ensure!(
        !listed.is_empty(),
        "SEC company_tickers_exchange.json produced zero Nasdaq/NYSE/CBOE companies"
    );

    on_progress(UniverseSyncProgress::new(
        UniverseSyncStage::Index,
        0.04,
        "获取/读取 SEC SIC 行业分类...",
    ));
    let listed_ciks: HashSet<String> = listed.iter().map(|c| c.cik.clone()).collect();
    let expected_sic_active: HashSet<String> = pre_state
        .classified_sic_ciks
        .intersection(&listed_ciks)
        .cloned()
        .collect();
    let expected_parsed_active: HashSet<String> = pre_state
        .parsed_ciks
        .intersection(&listed_ciks)
        .cloned()
        .collect();
    let SicLoadOutcome {
        map: sic_map,
        downloaded: submissions_downloaded,
        watermark: sub_wm_opt,
        warning: sic_warning,
        staged_submissions,
    } = load_or_fetch_sic_map_with_url_and_progress(
        sec_urls.submissions_zip_url,
        &active_paths.submissions_zip_path,
        &active_paths.sic_map_path,
        &bulk_client,
        pre_state.submissions_wm.as_ref(),
        &listed_ciks,
        &expected_sic_active,
        &pre_state.prev_sic_map,
        tickers_downloaded,
        now,
        &mut |dl, total| {
            let msg = match total.filter(|&t| t > 0) {
                Some(t) => format!(
                    "下载 SEC SIC 索引（{} / {}）...",
                    format_mb(dl),
                    format_mb(t)
                ),
                None => format!("下载 SEC SIC 索引（{}）...", format_mb(dl)),
            };
            let mut prog = UniverseSyncProgress::new(
                UniverseSyncStage::Index,
                progress_fraction(0.04, 0.08, dl, total, 0.5),
                msg,
            );
            prog.downloaded_bytes = Some(dl);
            prog.total_bytes = total;
            on_progress(prog);
        },
    )?;
    if let Some(wm) = sub_wm_opt {
        pending_sec_watermarks.push(wm);
    }

    on_progress(UniverseSyncProgress::new(
        UniverseSyncStage::DownloadSec,
        0.12,
        "检查 SEC companyfacts.zip 批量包...",
    ));
    let facts_cursor_ok = pre_state
        .facts_wm
        .as_ref()
        .and_then(|w| w.cursor.as_deref())
        .is_some_and(|c| {
            c.starts_with("len=") && verify_file_integrity_cursor(&active_paths.facts_zip_path, c)
        });
    let facts_zip_valid = active_paths.facts_zip_path.is_file()
        && facts_cursor_ok
        && is_valid_zip_file(&active_paths.facts_zip_path);
    let staged_facts = fetch_sec_file_staged_with_progress(
        &bulk_client,
        &ConditionalFetchSpec {
            url: sec_urls.companyfacts_zip_url,
            dest_path: &active_paths.facts_zip_path,
            watermark_key: WM_COMPANYFACTS_ZIP,
            cached_wm: pre_state.facts_wm.as_ref(),
            now_ms: now,
            force_download: !facts_zip_valid,
            record_integrity_cursor: true,
        },
        |tmp_path| validate_companyfacts_zip_tmp(tmp_path, &listed_ciks, &expected_parsed_active),
        &mut |dl, total| {
            let msg = match total.filter(|&t| t > 0) {
                Some(t) => format!(
                    "下载 SEC companyfacts.zip（{} / {}）...",
                    format_mb(dl),
                    format_mb(t)
                ),
                None => format!("下载 SEC companyfacts.zip（{}）...", format_mb(dl)),
            };
            let mut prog = UniverseSyncProgress::new(
                UniverseSyncStage::DownloadSec,
                progress_fraction(0.12, 0.36, dl, total, 0.5),
                msg,
            );
            prog.downloaded_bytes = Some(dl);
            prog.total_bytes = total;
            on_progress(prog);
        },
    )?;
    let sec_downloaded = matches!(staged_facts, StagedSecFetch::Downloaded { .. });
    let sec_not_modified = matches!(staged_facts, StagedSecFetch::NotModified);
    if let StagedSecFetch::Downloaded { ref watermark, .. } = staged_facts {
        pending_sec_watermarks.push(watermark.clone());
    }

    let ticker_changed_since_prev = listed.iter().any(|co| {
        pre_state
            .prev_parsed_rows
            .get(&co.cik)
            .is_some_and(|prev| !prev.ticker.eq_ignore_ascii_case(&co.ticker))
    });
    let need_sec_parse = sec_downloaded
        || tickers_downloaded
        || submissions_downloaded
        || ticker_changed_since_prev
        || opts.full_sec
        || pre_state.parsed_financial_companies == 0
        || pre_state.needs_schema_backfill;

    let mut report = UniverseSyncReport {
        schema_version: 1,
        synced_at_ms: now,
        sec_downloaded,
        sec_not_modified,
        submissions_downloaded,
        total_listed_companies: listed.len(),
        sic_warning,
        ..Default::default()
    };

    let cached_prices: HashMap<String, PriceSnapshot> = if need_sec_parse {
        listed
            .iter()
            .filter_map(|co| {
                store::load_cached_price(paths, &co.ticker)
                    .filter(|p| {
                        p.symbol.eq_ignore_ascii_case(&co.ticker)
                            && market::validate_quote_session(p, now).is_ok()
                    })
                    .map(|p| (co.ticker.clone(), p))
            })
            .collect()
    } else {
        HashMap::new()
    };

    let parsed_bundle_opt: Option<ParsedBundle> = if need_sec_parse {
        on_progress(UniverseSyncProgress::new(
            UniverseSyncStage::ParseAndCommit,
            0.48,
            "流式解压并并行计算全美股 XBRL 财务指标...",
        ));
        let active_facts_path = staged_facts.active_path(&active_paths.facts_zip_path);
        let mut parse_progress_adapter = |msg: &str| {
            let mut prog = if let Some((done, total)) = parse_progress_ratio(msg) {
                let frac =
                    progress_fraction(0.48, 0.20, done as u64, Some(total.max(1) as u64), 0.0);
                let mut p = UniverseSyncProgress::new(UniverseSyncStage::ParseAndCommit, frac, msg);
                p.parsed_companies = Some(done);
                p
            } else {
                UniverseSyncProgress::new(UniverseSyncStage::ParseAndCommit, 0.48, msg)
            };
            prog.lake_ready = false;
            on_progress(prog);
        };
        let parsed_bundle = parse_companyfacts_zip_streaming(
            active_facts_path,
            &listed,
            &sic_map,
            &watchlist_ctx,
            &cached_prices,
            now,
            &mut parse_progress_adapter,
        )?;
        validate_parsed_bundle_coverage(
            &parsed_bundle.snapshot,
            &parsed_bundle.annuals,
            &parsed_bundle.ttms,
            &pre_state,
            &expected_parsed_active,
        )?;
        Some(parsed_bundle)
    } else {
        None
    };

    // Identify issuers needing preserved facts/provenance (failed/skipped OR period-key regression)
    // before ranking Scheme 1 pool flags; exact `(CIK, SHA-256)` bytes are also verified and staged
    // inside DuckDB pre_commit before active archive replacement or DB commit.
    let mut new_annual_ends_by_cik: HashMap<&str, Vec<String>> = HashMap::new();
    if let Some(b) = parsed_bundle_opt.as_ref() {
        for a in &b.annuals {
            new_annual_ends_by_cik
                .entry(a.cik.as_str())
                .or_default()
                .push(a.period_end.clone());
        }
    }
    let mut new_ttm_end_by_cik: HashMap<&str, &str> = HashMap::new();
    if let Some(b) = parsed_bundle_opt.as_ref() {
        for t in &b.ttms {
            new_ttm_end_by_cik.insert(t.cik.as_str(), t.period_end.as_str());
        }
    }
    let parsed_fail_ciks: HashSet<String> = parsed_bundle_opt
        .as_ref()
        .map(|b| {
            b.snapshot
                .iter()
                .filter_map(|u| {
                    let prev_row = pre_state.prev_parsed_rows.get(&u.cik)?;
                    let is_unparsed = u.years_of_data == 0 && u.raw_sha256.is_none();
                    let regressed =
                        if let Some(prev_ends) = pre_state.prev_annual_period_ends.get(&u.cik) {
                            let new_ends = new_annual_ends_by_cik
                                .get(u.cik.as_str())
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            edgar::is_annual_period_coverage_regression(
                                prev_ends,
                                pre_state
                                    .prev_ttm_period_ends
                                    .get(&u.cik)
                                    .map(String::as_str),
                                new_ends,
                                new_ttm_end_by_cik.get(u.cik.as_str()).copied(),
                                u.latest_filing_end.as_deref(),
                            )
                        } else {
                            is_issuer_coverage_regression(
                                prev_row.years_of_data,
                                pre_state.prev_ttm_ciks.contains(&u.cik),
                                prev_row.latest_filing_end.as_deref(),
                                u.years_of_data,
                                new_ttm_end_by_cik.contains_key(u.cik.as_str()),
                                u.latest_filing_end.as_deref(),
                            )
                        };
                    (is_unparsed || regressed).then(|| u.cik.clone())
                })
                .collect()
        })
        .unwrap_or_default();
    let preserved_fail_ciks = &parsed_fail_ciks;

    let price_sync_inputs = {
        let mut db = LakeDb::open(paths)?;
        if let Some(parsed_bundle) = parsed_bundle_opt {
            report.matched_companyfacts_entries = parsed_bundle.matched_entries;
            report.parsed_companies = parsed_bundle.parsed_companies;
            report.skipped_companies = parsed_bundle.skipped_companies;
            report.skip_samples = parsed_bundle.skip_samples;

            let default_dig = valuation_assumptions_digest(&default_assumptions());
            let mut snapshot = parsed_bundle.snapshot;
            let mut preserved_quality_overrides: HashMap<String, Decimal> = HashMap::new();
            // Rank effective merged rows once (preserved previous metrics + newly parsed) before
            // applying Scheme 1 pool flags and clearing out-of-pool quotes atomically in DuckDB.
            let mut effective_snapshot: Vec<UniverseRow> = snapshot
                .iter()
                .map(|row| {
                    if preserved_fail_ciks.contains(&row.cik)
                        && let Some(prev_row) = pre_state.prev_parsed_rows.get(&row.cik)
                    {
                        let mut merged = prev_row.clone();
                        let ticker_changed = !prev_row.ticker.eq_ignore_ascii_case(&row.ticker);
                        let prev_had_mismatch = row_has_share_basis_mismatch(prev_row);
                        let (warn_cnt, warn_json, has_share_mismatch) =
                            crate::lake::reconcile_preserved_warnings_json(
                                &prev_row.warnings_json,
                                &row.warnings_json,
                                &row.ticker,
                                !ticker_changed,
                                row.sic.is_none(),
                            );
                        merged.ticker = row.ticker.clone();
                        merged.name = row.name.clone();
                        merged.exchange = row.exchange.clone();
                        merged.sic = row.sic;
                        merged.sic_description = row.sic_description.clone();
                        merged.is_financial = row.is_financial;
                        merged.in_watchlist = row.in_watchlist;
                        merged.bucket_opt = row.bucket_opt;
                        merged.warnings_count = warn_cnt;
                        merged.warnings_json = warn_json;
                        if row.is_financial {
                            merged.quality_score = Decimal::ZERO;
                        } else if !prev_had_mismatch && has_share_mismatch {
                            merged.quality_score = (prev_row.quality_score - Decimal::from(3))
                                .max(Decimal::ZERO)
                                .round_dp(2);
                        } else if prev_had_mismatch && !has_share_mismatch && !ticker_changed {
                            merged.quality_score = prev_row.quality_score;
                        }
                        if ticker_changed || has_share_mismatch {
                            merged.strike_price = None;
                            merged.distance_to_strike_pct = None;
                            merged.strict_fcf_yield_pct = None;
                        }
                        if ticker_changed {
                            merged.latest_price = None;
                        }
                        preserved_quality_overrides
                            .insert(merged.cik.clone(), merged.quality_score);
                        merged
                    } else {
                        row.clone()
                    }
                })
                .collect();
            let mut pool_count =
                assign_scheme1_quality_pool(&mut effective_snapshot, opts.prices_top, now);
            for (staged_row, eff_row) in snapshot.iter_mut().zip(effective_snapshot.iter()) {
                staged_row.in_price_pool = eff_row.in_price_pool;
                if preserved_fail_ciks.contains(&staged_row.cik) {
                    staged_row.warnings_count = eff_row.warnings_count;
                    staged_row.warnings_json = eff_row.warnings_json.clone();
                    staged_row.quality_score = eff_row.quality_score;
                }
            }
            clear_out_of_pool_quote_fields(&mut snapshot);

            let mut snapshot_meta_by_cik: HashMap<String, SecSnapshotMeta> =
                HashMap::with_capacity(snapshot.len());
            for r in &snapshot {
                let assump_opt = watchlist_ctx
                    .find(&r.ticker, &r.cik)
                    .map(|w| w.assumptions.clone());
                let assumptions_dig = assump_opt
                    .as_ref()
                    .map(valuation_assumptions_digest)
                    .unwrap_or_else(|| default_dig.clone());
                let cached_p = if r.in_price_pool && r.latest_price.is_some() {
                    cached_prices.get(&r.ticker)
                } else {
                    None
                };
                let ext_ver = if preserved_fail_ciks.contains(&r.cik) {
                    pre_state
                        .prev_extractor_versions
                        .get(&r.cik)
                        .copied()
                        .unwrap_or(0)
                } else if r.years_of_data > 0 && r.raw_sha256.is_some() {
                    SEC_LAKE_EXTRACTOR_VERSION_NUM
                } else {
                    0
                };
                snapshot_meta_by_cik.insert(
                    r.cik.clone(),
                    SecSnapshotMeta {
                        quote_market_time_ms: cached_p.and_then(|p| p.market_time_ms),
                        quote_fetched_at_ms: cached_p.map(|p| p.fetched_at_ms),
                        assumptions_digest: Some(assumptions_dig),
                        assumptions: assump_opt,
                        extractor_version: ext_ver,
                        quality_score_override: preserved_quality_overrides.get(&r.cik).copied(),
                    },
                );
            }

            let all_extractors_current = !preserved_fail_ciks.iter().any(|cik| {
                pre_state
                    .prev_extractor_versions
                    .get(cik)
                    .copied()
                    .unwrap_or(0)
                    < SEC_LAKE_EXTRACTOR_VERSION_NUM
            });
            if all_extractors_current {
                pending_sec_watermarks.push(SyncWatermark {
                    source_key: WM_SEC_EXTRACTOR_VERSION.to_owned(),
                    cursor: Some(SEC_LAKE_EXTRACTOR_VERSION.to_owned()),
                    etag: None,
                    last_modified: None,
                    synced_at_ms: now,
                });
            }

            report.financial_sector_companies =
                effective_snapshot.iter().filter(|r| r.is_financial).count();
            report.non_financial_companies = effective_snapshot
                .iter()
                .filter(|r| !r.is_financial)
                .count();

            on_progress(UniverseSyncProgress::new(
                UniverseSyncStage::ParseAndCommit,
                0.70,
                "写入 DuckDB 湖仓...",
            ));
            let commit_now = store::now_ms().max(now);
            let latest_watchlist = load_watchlist_strict(paths)?;
            let post_parse_watchlist =
                (latest_watchlist != watchlist).then_some(latest_watchlist.as_ref());
            if post_parse_watchlist.is_some() {
                let latest_ctx = WatchlistLookup::from_opt(latest_watchlist.as_ref());
                for r in &mut effective_snapshot {
                    let wl_entry = latest_ctx.find(&r.ticker, &r.cik);
                    r.in_watchlist = wl_entry.is_some();
                    r.bucket_opt = wl_entry.map(|w| w.bucket);
                }
                pool_count = assign_scheme1_quality_pool(
                    &mut effective_snapshot,
                    opts.prices_top,
                    commit_now,
                );
                for (staged_row, eff_row) in snapshot.iter_mut().zip(effective_snapshot.iter()) {
                    staged_row.in_price_pool = eff_row.in_price_pool;
                    staged_row.in_watchlist = eff_row.in_watchlist;
                    staged_row.bucket_opt = eff_row.bucket_opt;
                    if !staged_row.in_price_pool
                        && let Some(meta) = snapshot_meta_by_cik.get_mut(&staged_row.cik)
                    {
                        meta.quote_market_time_ms = None;
                        meta.quote_fetched_at_ms = None;
                    }
                }
                clear_out_of_pool_quote_fields(&mut snapshot);
            }
            report.quality_pool_count = pool_count;
            let mut refreshed_disk_quotes: HashMap<String, PriceSnapshot> = HashMap::new();
            for r in &effective_snapshot {
                if !r.in_price_pool || row_has_share_basis_mismatch(r) {
                    continue;
                }
                if let Some(p) = store::load_cached_price(paths, &r.ticker).filter(|p| {
                    p.symbol.eq_ignore_ascii_case(&r.ticker)
                        && market::validate_quote_session(p, commit_now).is_ok()
                }) {
                    refreshed_disk_quotes.insert(r.cik.clone(), p);
                }
            }
            let next_input_gen_id = format!(
                "gen-{:020}-{commit_now}-{}",
                pre_state.prev_sec_gen.map_or(1, |(g, _)| g + 1),
                std::process::id()
            );
            pending_sec_watermarks.push(SyncWatermark {
                source_key: WM_SEC_INPUT_GEN.to_owned(),
                cursor: Some(next_input_gen_id.clone()),
                etag: None,
                last_modified: None,
                synced_at_ms: commit_now,
            });
            let mut gen_guard = StagedSecGenerationGuard::new(
                paths,
                next_input_gen_id,
                staged_tickers,
                staged_submissions,
                staged_facts,
                sic_map.clone(),
                active_paths.clone(),
            );
            let mut committed_keep_preserved: HashMap<String, Vec<Option<String>>> = HashMap::new();
            let expectations = crate::lake::SecGenerationExpectations {
                expected_prev_sec_gen: Some(pre_state.prev_sec_gen),
                expected_prev_assumptions_rev: Some(pre_state.prev_assumptions_rev),
                batch_synced_at_ms: commit_now,
                post_parse_watchlist,
                recompute_prices_top: Some(opts.prices_top),
                refreshed_disk_quotes: &refreshed_disk_quotes,
            };
            db.replace_sec_lake_generation_with_meta_and_commit_hook(
                &parsed_bundle.companies,
                &parsed_bundle.annuals,
                &parsed_bundle.ttms,
                &snapshot,
                &snapshot_meta_by_cik,
                &pending_sec_watermarks,
                &expectations,
                |actual_preserved_with_sha| {
                    stage_preserved_raw_issuer_bytes(
                        paths,
                        &active_paths.facts_zip_path,
                        actual_preserved_with_sha,
                    )?;
                    committed_keep_preserved = actual_preserved_with_sha.clone();
                    gen_guard.promote_before_commit()
                },
            )?;
            gen_guard.finalize(paths, commit_now)?;
            prune_preserved_raw_issuer_bytes(paths, &committed_keep_preserved)?;
            if post_parse_watchlist.is_some() {
                let updated = db.load_all_universe_rows()?;
                report.quality_pool_count = updated.iter().filter(|r| r.in_price_pool).count();
            }
            if opts.skip_prices {
                let mut prog = UniverseSyncProgress::new(
                    UniverseSyncStage::Exporting,
                    0.96,
                    "原子导出 ZSTD Parquet 视图...",
                );
                prog.lake_ready = true;
                prog.parsed_companies = Some(report.parsed_companies);
                on_progress(prog);
                db.export_all_parquets(paths)?;
                report.summary = db.universe_summary()?;
                None
            } else {
                let live_wl = load_watchlist_strict(paths)?;
                if live_wl != latest_watchlist {
                    let empty_wl = WatchlistFile {
                        schema_version: 1,
                        benchmark_symbol: "^GSPC".to_owned(),
                        default_target_return_pct: Decimal::from(10),
                        companies: Vec::new(),
                    };
                    db.reconcile_watchlist_and_pool(
                        live_wl.as_ref().unwrap_or(&empty_wl),
                        opts.prices_top,
                        store::now_ms().max(commit_now),
                    )?;
                }
                let live_wl_ctx = WatchlistLookup::from_opt(live_wl.as_ref());
                let rows = db.load_all_universe_rows()?;
                report.quality_pool_count = rows.iter().filter(|r| r.in_price_pool).count();
                let basis_map = db.load_latest_valuation_basis()?;
                let (_, assump_state) = db.load_assumptions_state()?;
                let assump_revs: HashMap<String, u64> = assump_state
                    .into_iter()
                    .map(|(cik, (_, rev))| (cik, rev))
                    .collect();
                Some((live_wl, live_wl_ctx, rows, basis_map, assump_revs))
            }
        } else {
            on_progress(UniverseSyncProgress::new(
                UniverseSyncStage::ParseAndCommit,
                0.68,
                "SEC 数据未变更，刷新观察池标记与方案 1 候选池...",
            ));
            let refresh_wl = load_watchlist_strict(paths)?;
            db.refresh_watchlist_flags(paths)?;
            let mut snapshot = db.load_all_universe_rows()?;
            let pool_count = assign_scheme1_quality_pool(&mut snapshot, opts.prices_top, now);
            let pool_ciks: HashSet<String> = snapshot
                .iter()
                .filter(|r| r.in_price_pool)
                .map(|r| r.cik.clone())
                .collect();
            db.sync_price_pool_flags_checked(&pool_ciks, Some(pre_state.prev_sec_gen))?;
            if let Some(gen_id) = active_paths.generation_id.as_deref() {
                let gens_dir = paths.lake_raw_sec_generations_dir();
                let gen_dir =
                    ensure_valid_sec_gen_dir(&gens_dir, gen_id, "active SEC input generation")?;
                if read_manifest_gen_id(paths)?.as_deref() != Some(gen_id) {
                    publish_sec_input_manifest_and_links(paths, gen_id, &gen_dir, now)?;
                }
                cleanup_sec_input_generations(paths, &gens_dir, &[gen_id]);
            }
            report.quality_pool_count = pool_count;
            report.parsed_companies = snapshot.iter().filter(|r| r.years_of_data > 0).count();
            report.financial_sector_companies = snapshot.iter().filter(|r| r.is_financial).count();
            report.non_financial_companies = snapshot.iter().filter(|r| !r.is_financial).count();
            if opts.skip_prices {
                let mut prog = UniverseSyncProgress::new(
                    UniverseSyncStage::Exporting,
                    0.96,
                    "原子导出 ZSTD Parquet 视图...",
                );
                prog.lake_ready = true;
                prog.parsed_companies = Some(report.parsed_companies);
                on_progress(prog);
                db.export_all_parquets(paths)?;
                report.summary = db.universe_summary()?;
                None
            } else {
                let live_wl = load_watchlist_strict(paths)?;
                if live_wl != refresh_wl {
                    let empty_wl = WatchlistFile {
                        schema_version: 1,
                        benchmark_symbol: "^GSPC".to_owned(),
                        default_target_return_pct: Decimal::from(10),
                        companies: Vec::new(),
                    };
                    db.reconcile_watchlist_and_pool(
                        live_wl.as_ref().unwrap_or(&empty_wl),
                        opts.prices_top,
                        store::now_ms().max(now),
                    )?;
                }
                let live_wl_ctx = WatchlistLookup::from_opt(live_wl.as_ref());
                let rows = db.load_all_universe_rows()?;
                report.quality_pool_count = rows.iter().filter(|r| r.in_price_pool).count();
                let basis_map = db.load_latest_valuation_basis()?;
                let (_, assump_state) = db.load_assumptions_state()?;
                let assump_revs: HashMap<String, u64> = assump_state
                    .into_iter()
                    .map(|(cik, (_, rev))| (cik, rev))
                    .collect();
                Some((live_wl, live_wl_ctx, rows, basis_map, assump_revs))
            }
        }
    };

    if let Some((live_wl, live_wl_ctx, rows, basis_map, assump_revs)) = price_sync_inputs {
        let total_pool = report.quality_pool_count;
        let parsed_companies = report.parsed_companies;
        let mut ready_prog = UniverseSyncProgress::new(
            UniverseSyncStage::Quotes,
            0.72,
            format!(
                "全美股 L0 基础库已就绪（{parsed_companies} 家），正在补充 Top {total_pool} 候选池报价…"
            ),
        );
        ready_prog.lake_ready = true;
        ready_prog.parsed_companies = Some(parsed_companies);
        ready_prog.quotes_done = Some(0);
        ready_prog.quotes_total = Some(total_pool);
        on_progress(ready_prog);

        let pool_batch = fetch_pool_prices_lock_free_with_progress(
            paths,
            &rows,
            live_wl.as_ref(),
            &live_wl_ctx,
            &basis_map,
            &assump_revs,
            opts.full_sec,
            now,
            &mut report,
            &mut |done, total| {
                let mut q_prog = UniverseSyncProgress::new(
                    UniverseSyncStage::Quotes,
                    progress_fraction(0.72, 0.23, done as u64, Some(total.max(1) as u64), 0.0),
                    format!("补充候选池与观察池报价 ({done}/{total})…"),
                );
                q_prog.lake_ready = true;
                q_prog.parsed_companies = Some(parsed_companies);
                q_prog.quotes_done = Some(done);
                q_prog.quotes_total = Some(total);
                on_progress(q_prog);
            },
        )?;

        let mut db = LakeDb::open(paths)?;
        let commit = crate::lake::PriceSyncCommit {
            prices: &pool_batch.price_rows,
            updated_rows: &pool_batch.updated_snapshot_rows,
            expected_assumptions_digests: &pool_batch.expected_assumptions_digests,
            expected_assumptions_revs: &pool_batch.expected_assumptions_revs,
            watermarks: &pool_batch.price_watermarks,
        };
        db.sync_watchlist_and_upsert_prices(
            paths,
            pool_batch.live_watchlist.as_ref(),
            opts.prices_top,
            &commit,
        )?;
        report.quality_pool_count = db
            .load_all_universe_rows()?
            .iter()
            .filter(|r| r.in_price_pool)
            .count();
        let mut exp_prog = UniverseSyncProgress::new(
            UniverseSyncStage::Exporting,
            0.96,
            "原子导出 ZSTD Parquet 视图...",
        );
        exp_prog.lake_ready = true;
        exp_prog.parsed_companies = Some(parsed_companies);
        on_progress(exp_prog);
        db.export_all_parquets(paths)?;
        report.summary = db.universe_summary()?;
    }

    Ok(report)
}

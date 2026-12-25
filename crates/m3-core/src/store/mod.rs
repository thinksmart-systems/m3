use crate::{
    calculator,
    domain_types::{HumanJudgmentConfirmation, Ticker},
    edgar, market,
    model::{
        Bucket, CompanyEntry, DataSource, DecisionJournal, Dossier, HumanJudgment, JournalAction,
        JournalEntry, Latticework, MungerReport, PriceHistorySnapshot, PriceSnapshot,
        RawCompanyFactsSummary, SyncStatusFile, SyncTickerStatus, ValuationAssumptions,
        WatchlistFile,
    },
};
use anyhow::{Context, Result};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn atomic_temp_path(dest: &Path) -> PathBuf {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact");
    dest.with_file_name(format!(".{name}.{pid}.{seq}.tmp"))
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn civil_today_iso() -> String {
    chrono::Local::now()
        .date_naive()
        .format("%Y-%m-%d")
        .to_string()
}

pub fn resolve_repo_root() -> Result<PathBuf> {
    let m3_paths = crate::app_config::M3Paths::resolve()?;
    resolve_repo_root_with_paths(&m3_paths)
}

pub fn resolve_repo_root_with_paths(m3_paths: &crate::app_config::M3Paths) -> Result<PathBuf> {
    if let Ok(explicit) = std::env::var("M3_REPO_ROOT")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit.trim());
        anyhow::ensure!(
            p.join("workbench/watchlist.json").exists(),
            "M3_REPO_ROOT `{}` 缺少 workbench/watchlist.json",
            explicit.trim()
        );
        return p.canonicalize().context("canonicalize M3_REPO_ROOT");
    }
    if let Ok(cwd) = std::env::current_dir()
        && let Some(a) = cwd
            .ancestors()
            .find(|a| a.join("workbench/watchlist.json").exists())
    {
        return Ok(a.canonicalize().unwrap_or_else(|_| a.to_path_buf()));
    }
    if let Some(configured) = crate::app_config::read_workspace_root_with_paths(m3_paths) {
        return Ok(configured);
    }
    crate::app_config::ensure_initialized_workspace(&m3_paths.default_workspace_dir())
}

pub use crate::atomic_io::{write_atomic, write_atomic_private};

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    write_atomic(path, &bytes)
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).with_context(|| format!("读取失败 {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("解析失败 {}", path.display()))
}

#[derive(Debug, Clone)]
pub struct WorkspacePaths {
    pub repo_root: PathBuf,
    pub workbench_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl WorkspacePaths {
    pub fn from_root(repo_root: PathBuf) -> Self {
        Self {
            workbench_dir: repo_root.join("workbench"),
            data_dir: repo_root.join("data/munger"),
            repo_root,
        }
    }

    pub fn watchlist_path(&self) -> PathBuf {
        self.workbench_dir.join("watchlist.json")
    }

    pub fn journal_path(&self) -> PathBuf {
        self.workbench_dir.join("journal.json")
    }

    pub fn industries_dir(&self) -> PathBuf {
        self.workbench_dir.join("industries")
    }

    pub fn industry_profile_path(&self, slug: &str) -> PathBuf {
        self.industries_dir().join(format!("{slug}.json"))
    }

    pub fn industry_primer_path(&self, slug: &str) -> PathBuf {
        self.industries_dir().join(format!("{slug}.md"))
    }

    pub fn dossiers_dir(&self) -> PathBuf {
        self.workbench_dir.join("dossiers")
    }

    pub fn dossier_path(&self, ticker: &str) -> PathBuf {
        self.dossiers_dir()
            .join(format!("{}.json", market::safe_symbol_filename(ticker)))
    }

    pub fn manual_financials_path(&self, ticker: &str) -> PathBuf {
        self.workbench_dir
            .join("manual_financials")
            .join(format!("{}.json", market::safe_symbol_filename(ticker)))
    }

    pub fn sec_tickers_cache(&self) -> PathBuf {
        self.data_dir.join("raw/sec/company_tickers.json")
    }

    pub fn sec_raw_path(&self, cik: &str) -> PathBuf {
        self.data_dir.join("raw/sec").join(format!("CIK{cik}.json"))
    }

    pub fn sec_facts_summary_path(&self, ticker: &str) -> PathBuf {
        self.data_dir.join("raw/sec").join(format!(
            "{}_facts.json",
            market::safe_symbol_filename(ticker)
        ))
    }

    pub fn price_path(&self, symbol: &str) -> PathBuf {
        self.data_dir
            .join("raw/prices")
            .join(format!("{}.json", market::safe_symbol_filename(symbol)))
    }

    pub fn price_history_path(&self, symbol: &str, interval: &str) -> PathBuf {
        self.data_dir.join("raw/prices").join(format!(
            "{}_{interval}.json",
            market::safe_symbol_filename(symbol)
        ))
    }

    pub fn computed_report_path(&self, ticker: &str) -> PathBuf {
        self.data_dir
            .join("computed")
            .join(format!("{}.json", market::safe_symbol_filename(ticker)))
    }

    pub fn sync_status_path(&self) -> PathBuf {
        self.data_dir.join("sync-status.json")
    }

    pub fn lake_dir(&self) -> PathBuf {
        self.data_dir.join("lake")
    }

    pub fn lake_db_path(&self) -> PathBuf {
        self.lake_dir().join("m3.duckdb")
    }

    pub fn lake_parquet_dir(&self) -> PathBuf {
        self.lake_dir().join("parquet")
    }

    pub fn lake_raw_sec_dir(&self) -> PathBuf {
        self.lake_dir().join("raw/sec")
    }

    pub fn lake_preserved_raw_sec_dir(&self) -> PathBuf {
        self.lake_raw_sec_dir().join("preserved")
    }

    pub fn lake_raw_sec_generations_dir(&self) -> PathBuf {
        self.lake_raw_sec_dir().join("generations")
    }

    pub fn lake_raw_sec_manifest_path(&self) -> PathBuf {
        self.lake_raw_sec_dir().join("CURRENT.json")
    }

    pub(crate) fn resolve_active_sec_raw_file_checked(
        &self,
        file_name: &str,
    ) -> Result<Option<PathBuf>> {
        if let Some(db) = crate::lake::LakeDb::open_read_only_if_exists(self).context(
            "failed to open committed DuckDB lake to resolve active SEC input generation",
        )? && let Some(db_gen) = db
            .read_sec_input_generation()
            .context("failed to read committed SEC input generation watermark from DuckDB")?
        {
            let trimmed = db_gen.trim();
            anyhow::ensure!(
                crate::universe::is_valid_gen_dir_name(trimmed),
                "invalid committed SEC input generation {trimmed:?}"
            );
            let candidate = self
                .lake_raw_sec_generations_dir()
                .join(trimmed)
                .join(file_name);
            let candidate_ok =
                fs::metadata(&candidate).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
            anyhow::ensure!(
                candidate_ok,
                "committed SEC input generation {trimmed:?} is missing or empty {file_name} at {}",
                candidate.display()
            );
            return Ok(Some(candidate));
        }
        #[derive(Deserialize)]
        struct SecInputManifestRef {
            #[serde(default)]
            generation_id: String,
            #[serde(default)]
            generation_dir: String,
        }
        let manifest_path = self.lake_raw_sec_manifest_path();
        match fs::symlink_metadata(&manifest_path) {
            Ok(_) => {
                let manifest: SecInputManifestRef =
                    read_json(&manifest_path).with_context(|| {
                        format!(
                            "failed to parse SEC input manifest {}",
                            manifest_path.display()
                        )
                    })?;
                let id_trimmed = manifest.generation_id.trim();
                let trimmed = manifest.generation_dir.trim();
                anyhow::ensure!(
                    crate::universe::is_valid_gen_dir_name(trimmed) && id_trimmed == trimmed,
                    "invalid or mismatched SEC input manifest generation (id={id_trimmed:?}, dir={trimmed:?})"
                );
                let candidate = self
                    .lake_raw_sec_generations_dir()
                    .join(trimmed)
                    .join(file_name);
                let candidate_ok =
                    fs::metadata(&candidate).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
                anyhow::ensure!(
                    candidate_ok,
                    "committed SEC input manifest generation {trimmed:?} is missing or empty {file_name} at {}",
                    candidate.display()
                );
                return Ok(Some(candidate));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "failed to inspect SEC input manifest {}",
                        manifest_path.display()
                    )
                });
            }
        }
        let legacy = self.lake_raw_sec_dir().join(file_name);
        Ok(legacy.is_file().then_some(legacy))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn resolve_active_sec_raw_file(&self, file_name: &str) -> PathBuf {
        match self.resolve_active_sec_raw_file_checked(file_name) {
            Ok(Some(path)) => path,
            Ok(None) => self.lake_raw_sec_dir().join(file_name),
            Err(_) => self
                .lake_raw_sec_generations_dir()
                .join(".unreadable-committed-generation")
                .join(file_name),
        }
    }

    pub(crate) fn acquire_sec_generation_read_pin(&self, resolved_file: &Path) -> Option<File> {
        let gens_dir = self.lake_raw_sec_generations_dir();
        let gen_dir = resolved_file.parent()?;
        if gen_dir.parent()? != gens_dir || !gen_dir.is_dir() {
            return None;
        }
        let lock_path = gen_dir.join(".gen.lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock_path)
            .or_else(|err| {
                if err.kind() == std::io::ErrorKind::NotFound && gen_dir.is_dir() {
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .create(true)
                        .truncate(false)
                        .open(&lock_path)
                } else {
                    Err(err)
                }
            })
            .or_else(|_| File::open(&lock_path))
            .ok()?;
        file.lock_shared().ok()?;
        if !gen_dir.is_dir() || !resolved_file.is_file() {
            return None;
        }
        Some(file)
    }

    pub fn report_cache_versions_path(&self) -> PathBuf {
        self.data_dir
            .join("computed")
            .join(".report_cache_versions.json")
    }
}

fn with_advisory_file_lock<T>(lock_path: &Path, op: impl FnOnce() -> Result<T>) -> Result<T> {
    if let Some(parent) = lock_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create lock parent directory {}", parent.display()))?;
    }
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .with_context(|| format!("open store lock {}", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("acquire store lock {}", lock_path.display()))?;
    let res = op();
    drop(lock_file);
    res
}

/// Runs `op` while holding an exclusive advisory file lock on `workbench/.watchlist.lock`.
pub(crate) fn with_watchlist_lock<T>(
    paths: &WorkspacePaths,
    op: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_advisory_file_lock(&paths.workbench_dir.join(".watchlist.lock"), op)
}

/// Runs `op` while holding an exclusive advisory file lock on `workbench/.journal.lock`.
pub(crate) fn with_journal_lock<T>(
    paths: &WorkspacePaths,
    op: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_advisory_file_lock(&paths.workbench_dir.join(".journal.lock"), op)
}

/// Runs `op` while holding an exclusive advisory file lock for `ticker`'s dossier file.
pub(crate) fn with_dossier_lock<T>(
    paths: &WorkspacePaths,
    ticker: &str,
    op: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let upper = normalize_dossier_ticker(ticker)?;
    let lock_path = paths
        .dossiers_dir()
        .join(format!(".{}.lock", market::safe_symbol_filename(&upper)));
    with_advisory_file_lock(&lock_path, op)
}

pub fn load_watchlist(paths: &WorkspacePaths) -> Result<WatchlistFile> {
    read_json(&paths.watchlist_path())
}

pub(crate) fn save_watchlist_unlocked(paths: &WorkspacePaths, wl: &WatchlistFile) -> Result<()> {
    write_json_atomic(&paths.watchlist_path(), wl)
}

pub fn save_watchlist(paths: &WorkspacePaths, wl: &WatchlistFile) -> Result<()> {
    with_watchlist_lock(paths, || save_watchlist_unlocked(paths, wl))
}

pub fn load_journal(paths: &WorkspacePaths) -> Result<DecisionJournal> {
    read_json(&paths.journal_path())
}

pub(crate) fn save_journal_unlocked(
    paths: &WorkspacePaths,
    journal: &DecisionJournal,
) -> Result<()> {
    let path = paths.journal_path();
    if path.exists() {
        let existing: DecisionJournal = read_json(&path)?;
        crate::atomic_io::verify_journal_append_only(&existing, journal)?;
    }
    write_json_atomic(&path, journal)?;
    debug_assert!(
        path.exists(),
        "save_journal must leave journal file on disk"
    );
    Ok(())
}

pub fn save_journal(paths: &WorkspacePaths, journal: &DecisionJournal) -> Result<()> {
    with_journal_lock(paths, || save_journal_unlocked(paths, journal))
}

pub fn load_dossier(paths: &WorkspacePaths, ticker: &str) -> Result<Option<Dossier>> {
    let path = paths.dossier_path(ticker);
    path.exists().then(|| read_json(&path)).transpose()
}

pub use crate::domain_types::{
    load_cached_price_by_ticker, load_dossier_by_ticker, load_or_init_dossier_by_ticker,
    recompute_by_ticker,
};

pub(super) fn normalize_dossier_ticker(raw: &str) -> Result<String> {
    Ticker::parse(raw)
        .map(Ticker::into_inner)
        .map_err(|_| anyhow::anyhow!("公司代码不能为空或包含非法路径字符"))
}

pub(crate) fn save_dossier_unlocked(paths: &WorkspacePaths, dossier: &Dossier) -> Result<()> {
    let upper = normalize_dossier_ticker(&dossier.ticker)?;
    let mut normalized = dossier.clone();
    normalized.ticker = upper.clone();
    let path = paths.dossier_path(&upper);
    write_json_atomic(&path, &normalized)?;
    debug_assert!(normalized.ticker == upper && path.exists());
    Ok(())
}

pub(crate) fn save_dossier_skeleton_if_missing(
    paths: &WorkspacePaths,
    skeleton: &Dossier,
) -> Result<bool> {
    with_dossier_lock(paths, &skeleton.ticker, || {
        let upper = normalize_dossier_ticker(&skeleton.ticker)?;
        if paths.dossier_path(&upper).exists() {
            return Ok(false);
        }
        save_dossier_unlocked(paths, skeleton)?;
        Ok(true)
    })
}

pub fn load_or_init_dossier(paths: &WorkspacePaths, ticker: &str) -> Result<Dossier> {
    let upper = normalize_dossier_ticker(ticker)?;
    if let Some(mut existing) = load_dossier(paths, &upper)? {
        existing.ticker = upper;
        return Ok(existing);
    }
    let raw_trimmed = ticker.trim();
    if !raw_trimmed.is_empty()
        && raw_trimmed != upper
        && let Some(mut existing) = load_dossier(paths, raw_trimmed)?
    {
        existing.ticker = upper;
        return Ok(existing);
    }

    let resolved_name = load_watchlist(paths)
        .ok()
        .and_then(|wl| {
            wl.companies
                .into_iter()
                .find(|c| c.ticker.eq_ignore_ascii_case(&upper))
                .map(|c| c.name)
        })
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| upper.clone());

    Ok(Dossier::from_draft_and_preserved_judgment(
        1,
        upper,
        resolved_name,
        civil_today_iso(),
        "human_init".to_owned(),
        String::new(),
        Latticework {
            microeconomics: String::new(),
            ecology: String::new(),
            psychology_incentives: String::new(),
            capital_allocation: String::new(),
        },
        Vec::new(),
        Vec::new(),
        HumanJudgment::pending(),
    ))
}

pub fn apply_feynman_sign_off(
    paths: &WorkspacePaths,
    ticker: &str,
    my_stance: String,
    falsification_metrics: Vec<String>,
    checked_at_iso: String,
) -> Result<Dossier> {
    let typed_ticker =
        Ticker::parse(ticker).map_err(|_| anyhow::anyhow!("公司代码不能为空或包含非法路径字符"))?;
    let checked = if checked_at_iso.trim().is_empty() {
        civil_today_iso()
    } else {
        checked_at_iso
    };
    let snapshot_id = crate::evidence_snapshot::capture_evidence_snapshot_for_ticker(
        paths,
        typed_ticker.as_str(),
    )?
    .map(|snap| snap.snapshot_id);
    with_dossier_lock(paths, typed_ticker.as_str(), || {
        let mut dossier = load_or_init_dossier_by_ticker(paths, &typed_ticker)?;
        let confirmation = HumanJudgmentConfirmation::feynman_sign_off(
            Some(my_stance),
            dossier.human_judgment().weight_rationale.clone(),
            falsification_metrics,
            checked,
        )?;
        dossier.apply_confirmed_judgment_with_snapshot(&confirmation, snapshot_id);
        dossier.updated_at = civil_today_iso();
        save_dossier_unlocked(paths, &dossier)?;
        Ok(dossier)
    })
}

pub fn load_cached_price(paths: &WorkspacePaths, symbol: &str) -> Option<PriceSnapshot> {
    load_cached_price_at(paths, symbol, now_ms())
}

pub fn load_cached_price_at(
    paths: &WorkspacePaths,
    symbol: &str,
    as_of_ms: u64,
) -> Option<PriceSnapshot> {
    let path = paths.price_path(symbol);
    let snap: PriceSnapshot = path.exists().then(|| read_json(&path).ok()).flatten()?;
    if !snap.symbol.eq_ignore_ascii_case(symbol.trim()) {
        return None;
    }
    market::validate_quote_session(&snap, as_of_ms)
        .is_ok()
        .then_some(snap)
}

pub fn load_cached_price_history(
    paths: &WorkspacePaths,
    symbol: &str,
    interval: &str,
) -> Option<PriceHistorySnapshot> {
    let path = paths.price_history_path(symbol, interval);
    path.exists().then(|| read_json(&path).ok()).flatten()
}

mod report_cache;
mod sync;
#[cfg(test)]
mod tests;

pub use report_cache::load_cached_facts;
pub use sync::{
    FEYNMAN_GATE_ERROR_CODE, FeynmanGateError, FeynmanGatePolicy, add_or_update_company,
    add_or_update_company_with_cik, add_or_update_company_with_cik_and_gate,
    load_or_compute_reports, load_or_recompute_ticker, recompute_ticker, record_journal_entry,
    record_journal_entry_with_gate, remove_company_from_watchlist, sync_all,
    update_company_assumptions, update_company_bucket, update_company_bucket_with_gate,
};

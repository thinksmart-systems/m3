//! Primary-source SEC filing excerpts, open research questions, and durable deferrals for P1 Discovery (B1).
//!
//! Turns Discovery candidate cards into a verifiable gateway to primary-source SEC filing
//! paragraphs while keeping personal research notes strictly isolated from confirmed judgments
//! and watchlist buckets:
//! - Reuses `latent::extract_sec_sections` + `latent::chunk_text` over cached primary SEC filings
//!   (`data/munger/lake/raw/filings/<cik>/*.txt`) with symlink guards and bounded reads.
//! - When no local filing paragraph is available, returns an explicit [`MissingExcerpt`] with
//!   `source_url` and `gap_reason` — never fabricates text.
//! - Persists open research questions and durable deferrals (`status = Deferred`, never
//!   `Rejected`/`TooHard`) in protected `workbench/discovery_notes.json` using cross-process
//!   file locking, symlink guards, and atomic writes.
//! - Strictly isolates [`DiscoveryMode::Demo`]: demo excerpts, demo questions, and demo deferrals
//!   never read or mutate real workspace files.

use crate::domain_types::Ticker;
use crate::lake::LakeDb;
use crate::lake_l1::LakeFilingRow;
use crate::latent;
use crate::store::{WorkspacePaths, now_ms, read_json, write_json_atomic};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Schema version for persisted `workbench/discovery_notes.json`.
pub const DISCOVERY_NOTES_SCHEMA_VERSION: u32 = 1;
/// Filename inside protected `workbench/` holding durable discovery deferrals and open questions.
pub const DISCOVERY_NOTES_FILENAME: &str = "discovery_notes.json";

const MAX_EXCERPT_FILE_BYTES: usize = 4 * 1024 * 1024;
const EXCERPT_CHUNK_CHARS: usize = 900;
const EXCERPT_CHUNK_OVERLAP: usize = 160;

static DISCOVERY_NOTES_WRITE_MUTEX: Mutex<()> = Mutex::new(());

/// Operating mode for Discovery excerpt & note operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryMode {
    /// Real user workspace backed by `workbench/discovery_notes.json` and cached SEC filings.
    #[default]
    Workspace,
    /// Isolated read-only Qinghe demo fixture; never reads or mutates real workspace files.
    Demo,
}

/// Verified primary-source paragraph excerpt extracted from a cached SEC filing (or isolated demo fixture).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrimarySourceExcerpt {
    pub ticker: String,
    pub filing_period: String,
    pub form_type: String,
    pub section_label: String,
    pub excerpt_text: String,
    pub surrounding_context: String,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub source_sha256: Option<String>,
    #[serde(default)]
    pub is_demo: bool,
}

/// Explicit gap returned when no local primary-source filing excerpt is available.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingExcerpt {
    pub ticker: String,
    #[serde(default)]
    pub source_url: Option<String>,
    pub gap_reason: String,
}

/// Result of looking up a primary-source excerpt for a discovery candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ExcerptLookup {
    Available(PrimarySourceExcerpt),
    Missing(MissingExcerpt),
}

/// Explicit status of a deferred discovery candidate — always `Deferred`, never `Rejected`/`TooHard`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryCandidateStatus {
    Deferred,
}

/// Durable deferral record persisted under protected `workbench/discovery_notes.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeferralRecord {
    pub ticker: String,
    pub reason: String,
    pub deferred_at_ms: u64,
    pub status: DiscoveryCandidateStatus,
}

/// Concrete research doubt saved while reading a discovery candidate's primary-source excerpt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryOpenQuestion {
    pub question_id: String,
    pub ticker: String,
    pub question: String,
    #[serde(default)]
    pub source_section: Option<String>,
    #[serde(default)]
    pub filing_period: Option<String>,
    pub created_at_ms: u64,
}

/// Protected workspace store (`workbench/discovery_notes.json`) for deferrals and open questions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryNotesStore {
    pub schema_version: u32,
    #[serde(default)]
    pub deferrals: BTreeMap<String, DeferralRecord>,
    #[serde(default)]
    pub open_questions: BTreeMap<String, Vec<DiscoveryOpenQuestion>>,
}

impl Default for DiscoveryNotesStore {
    fn default() -> Self {
        Self {
            schema_version: DISCOVERY_NOTES_SCHEMA_VERSION,
            deferrals: BTreeMap::new(),
            open_questions: BTreeMap::new(),
        }
    }
}

/// Protected path for durable discovery deferrals and open questions.
pub fn discovery_notes_path(paths: &WorkspacePaths) -> PathBuf {
    paths.workbench_dir.join(DISCOVERY_NOTES_FILENAME)
}

fn ensure_not_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink(),
                "refusing to follow symlink at {}",
                path.display()
            );
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => {
            Err(anyhow::Error::new(err)
                .context(format!("failed to inspect path {}", path.display())))
        }
    }
}

fn with_notes_write_lock<T>(paths: &WorkspacePaths, op: impl FnOnce() -> Result<T>) -> Result<T> {
    let _in_proc = DISCOVERY_NOTES_WRITE_MUTEX
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure_not_symlink(&paths.workbench_dir)?;
    fs::create_dir_all(&paths.workbench_dir).with_context(|| {
        format!(
            "failed to create workbench dir {}",
            paths.workbench_dir.display()
        )
    })?;
    let lock_path = paths.workbench_dir.join(".discovery_notes.lock");
    ensure_not_symlink(&lock_path)?;
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open lock file {}", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("failed to lock {}", lock_path.display()))?;
    let res = op();
    let _ = lock_file.unlock();
    res
}

fn load_notes_unlocked(paths: &WorkspacePaths) -> Result<DiscoveryNotesStore> {
    let path = discovery_notes_path(paths);
    ensure_not_symlink(&paths.workbench_dir)?;
    ensure_not_symlink(&path)?;
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            let store: DiscoveryNotesStore = read_json(&path).with_context(|| {
                format!("failed to parse discovery notes at {}", path.display())
            })?;
            ensure!(
                store.schema_version == DISCOVERY_NOTES_SCHEMA_VERSION,
                "unsupported discovery notes schema_version {}",
                store.schema_version
            );
            Ok(store)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(DiscoveryNotesStore::default())
        }
        Err(err) => Err(anyhow::Error::new(err)
            .context(format!("failed to stat discovery notes {}", path.display()))),
    }
}

/// Loads persisted discovery deferrals and open questions.
///
/// In [`DiscoveryMode::Demo`], returns a clean empty in-memory store without touching disk.
pub fn load_discovery_notes(
    paths: &WorkspacePaths,
    mode: DiscoveryMode,
) -> Result<DiscoveryNotesStore> {
    if mode == DiscoveryMode::Demo {
        return Ok(DiscoveryNotesStore::default());
    }
    load_notes_unlocked(paths)
}

/// Saves a concrete open research question for a discovery candidate without modifying
/// `watchlist.json`, `journal.json`, or any confirmed understanding judgment.
///
/// In [`DiscoveryMode::Demo`], returns the constructed record in memory without writing to disk.
pub fn save_discovery_open_question(
    paths: &WorkspacePaths,
    ticker: &str,
    question: &str,
    source_section: Option<String>,
    filing_period: Option<String>,
    mode: DiscoveryMode,
) -> Result<DiscoveryOpenQuestion> {
    let canonical = Ticker::parse(ticker).map_err(anyhow::Error::from)?;
    let trimmed = question.trim();
    ensure!(
        !trimmed.is_empty(),
        "open research question must not be empty"
    );
    let ts = now_ms();
    let record = DiscoveryOpenQuestion {
        question_id: format!("dq-{}-{ts}", canonical.as_str().to_ascii_lowercase()),
        ticker: canonical.as_str().to_owned(),
        question: trimmed.to_owned(),
        source_section: source_section.filter(|s| !s.trim().is_empty()),
        filing_period: filing_period.filter(|s| !s.trim().is_empty()),
        created_at_ms: ts,
    };
    if mode == DiscoveryMode::Demo {
        return Ok(record);
    }

    with_notes_write_lock(paths, || {
        let mut store = load_notes_unlocked(paths)?;
        let list = store
            .open_questions
            .entry(record.ticker.clone())
            .or_default();
        // Avoid accidental duplicate submission of the exact same text.
        if let Some(existing) = list.iter().find(|q| q.question == record.question) {
            return Ok(existing.clone());
        }
        list.push(record.clone());
        write_json_atomic(&discovery_notes_path(paths), &store)?;
        Ok(record)
    })
}

/// Durably defers a discovery candidate ("稍后研究 / Defer") with an optional user reason.
///
/// Deferred candidates remain strictly [`DiscoveryCandidateStatus::Deferred`] and are never
/// converted into `Rejected` / `TooHard` or written into `watchlist.json`.
/// In [`DiscoveryMode::Demo`], returns the in-memory record without writing to disk.
pub fn defer_discovery_candidate(
    paths: &WorkspacePaths,
    ticker: &str,
    reason: &str,
    mode: DiscoveryMode,
) -> Result<DeferralRecord> {
    let canonical = Ticker::parse(ticker).map_err(anyhow::Error::from)?;
    let record = DeferralRecord {
        ticker: canonical.as_str().to_owned(),
        reason: reason.trim().to_owned(),
        deferred_at_ms: now_ms(),
        status: DiscoveryCandidateStatus::Deferred,
    };
    if mode == DiscoveryMode::Demo {
        return Ok(record);
    }

    with_notes_write_lock(paths, || {
        let mut store = load_notes_unlocked(paths)?;
        store
            .deferrals
            .insert(record.ticker.clone(), record.clone());
        write_json_atomic(&discovery_notes_path(paths), &store)?;
        Ok(record)
    })
}

/// Removes an active deferral so the candidate returns to normal discovery view.
///
/// In [`DiscoveryMode::Demo`], performs no disk I/O and returns `Ok(false)`.
pub fn clear_discovery_deferral(
    paths: &WorkspacePaths,
    ticker: &str,
    mode: DiscoveryMode,
) -> Result<bool> {
    let canonical = Ticker::parse(ticker).map_err(anyhow::Error::from)?;
    if mode == DiscoveryMode::Demo {
        return Ok(false);
    }
    with_notes_write_lock(paths, || {
        let mut store = load_notes_unlocked(paths)?;
        let removed = store.deferrals.remove(canonical.as_str()).is_some();
        if removed {
            write_json_atomic(&discovery_notes_path(paths), &store)?;
        }
        Ok(removed)
    })
}

fn sec_edgar_company_url(cik: Option<&str>) -> Option<String> {
    let raw = cik?.trim();
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    Some(format!(
        "https://www.sec.gov/cgi-bin/browse-edgar?action=getcompany&CIK={digits:0>10}&type=10-K&dateb=&owner=include&count=20"
    ))
}

fn read_bounded_prefix_and_full_sha256(path: &Path, max_bytes: usize) -> Result<(Vec<u8>, String)> {
    ensure_not_symlink(path)?;
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("failed to stat filing {}", path.display()))?;
    ensure!(
        meta.is_file(),
        "expected regular file at {}",
        path.display()
    );
    let mut file = fs::File::open(path)
        .with_context(|| format!("failed to open filing {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut prefix = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut chunk)
            .with_context(|| format!("failed to read filing {}", path.display()))?;
        if n == 0 {
            break;
        }
        let slice = &chunk[..n];
        hasher.update(slice);
        if prefix.len() < max_bytes {
            let take = (max_bytes - prefix.len()).min(n);
            prefix.extend_from_slice(&slice[..take]);
        }
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok((prefix, hex))
}

fn detect_explicit_form_type(text: &str) -> Option<&'static str> {
    let mut stripped = String::with_capacity(2_048);
    let mut in_tag = false;
    for ch in text.chars().take(8_000) {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                stripped.push(' ');
            }
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
        if stripped.len() >= 2_048 {
            break;
        }
    }
    let normalized = stripped
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase();
    if normalized.contains("FORM 10-K") {
        Some("10-K")
    } else if normalized.contains("FORM 10-Q") {
        Some("10-Q")
    } else if normalized.contains("FORM 20-F") {
        Some("20-F")
    } else if normalized.contains("FORM 8-K") {
        Some("8-K")
    } else {
        None
    }
}

fn sanitize_accession_stem(accession_no: &str) -> String {
    accession_no
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn load_filing_metadata_by_stem(
    paths: &WorkspacePaths,
    cik: &str,
) -> BTreeMap<String, LakeFilingRow> {
    let mut map = BTreeMap::new();
    let Ok(Some(db)) = LakeDb::open_read_only_if_exists(paths) else {
        return map;
    };
    let digits: String = cik.chars().filter(|c| c.is_ascii_digit()).collect();
    let padded = format!("{digits:0>10}");
    let mut ciks = Vec::new();
    for c in [cik.trim().to_owned(), padded, digits] {
        if !c.is_empty() && !ciks.contains(&c) {
            ciks.push(c);
        }
    }
    for c in ciks {
        if let Ok(rows) = db.list_filings_for_cik(&c, 50) {
            for row in rows {
                let stem = sanitize_accession_stem(&row.accession_no);
                map.entry(stem).or_insert(row);
            }
        }
    }
    map
}

fn find_cached_filing_candidates(paths: &WorkspacePaths, cik: &str) -> Vec<PathBuf> {
    let filings_root = paths.lake_dir().join("raw/filings");
    let digits: String = cik.chars().filter(|c| c.is_ascii_digit()).collect();
    let padded = format!("{digits:0>10}");
    let mut dirs = Vec::new();
    for candidate in [cik.trim().to_owned(), padded, digits] {
        if !candidate.is_empty() && !dirs.contains(&candidate) {
            dirs.push(candidate);
        }
    }
    let mut files = Vec::new();
    for dir_name in dirs {
        let dir = filings_root.join(dir_name);
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(m) = fs::symlink_metadata(&p)
                && !m.file_type().is_symlink()
                && m.is_file()
            {
                files.push(p);
            }
        }
    }
    files.sort();
    files.reverse();
    files
}

fn demo_excerpt_for(ticker: &str) -> ExcerptLookup {
    if ticker.eq_ignore_ascii_case("QHMS") {
        ExcerptLookup::Available(PrimarySourceExcerpt {
            ticker: "QHMS".to_owned(),
            filing_period: "FY2025 (2025-12-31)".to_owned(),
            form_type: "10-K (Demo)".to_owned(),
            section_label: "Item 1. Business — Membership Model & Renewal Economics".to_owned(),
            excerpt_text: "Membership fees represent the primary driver of operating profit. In fiscal 2025, warehouse membership renewal rates reached 92.4% across mature regions following the 8% annual fee adjustment introduced in Q2, while merchandise gross margin remained capped near 13.2% to reinforce member price trust.".to_owned(),
            surrounding_context: "Context (Item 1 & Item 7): Management noted that new-region member cohorts renew at a lower initial rate (84.1%) during their first 24 months, and opening 14 new clubs increased pre-opening lease expenses by 11% year-over-year. Investors should verify whether renewal rates hold after fee increases lap in FY2026.".to_owned(),
            source_url: None,
            source_sha256: Some("demo-qhms-10k-2025-sha256".to_owned()),
            is_demo: true,
        })
    } else {
        ExcerptLookup::Missing(MissingExcerpt {
            ticker: ticker.to_ascii_uppercase(),
            source_url: None,
            gap_reason: "Demo fixture has no primary-source filing excerpt for this ticker; never fabricated.".to_owned(),
        })
    }
}

/// Loads a verified primary-source filing excerpt and surrounding paragraph context for a
/// discovery candidate, reusing `latent::extract_sec_sections` + `latent::chunk_text`.
///
/// When no local filing text is cached or extractable, returns [`ExcerptLookup::Missing`] with
/// an explicit `source_url` (SEC EDGAR link when CIK is known) and `gap_reason` — never
/// fabricates text.
pub fn load_primary_source_excerpt(
    paths: &WorkspacePaths,
    ticker: &str,
    cik: Option<&str>,
    _latest_filing_end: Option<&str>,
    mode: DiscoveryMode,
) -> Result<ExcerptLookup> {
    let canonical = Ticker::parse(ticker).map_err(anyhow::Error::from)?;
    if mode == DiscoveryMode::Demo {
        return Ok(demo_excerpt_for(canonical.as_str()));
    }

    let fallback_url = sec_edgar_company_url(cik);
    let Some(cik_raw) = cik.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(ExcerptLookup::Missing(MissingExcerpt {
            ticker: canonical.as_str().to_owned(),
            source_url: fallback_url,
            gap_reason:
                "No SEC CIK available for this candidate; cannot locate local primary filing cache."
                    .to_owned(),
        }));
    };

    let meta_by_stem = load_filing_metadata_by_stem(paths, cik_raw);
    let mut cached_files = find_cached_filing_candidates(paths, cik_raw);
    cached_files.sort_by(|a, b| {
        let stem_a = a.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let stem_b = b.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let date_a = meta_by_stem
            .get(stem_a)
            .map(|r| r.filing_date.as_str())
            .unwrap_or("");
        let date_b = meta_by_stem
            .get(stem_b)
            .map(|r| r.filing_date.as_str())
            .unwrap_or("");
        date_b.cmp(date_a).then_with(|| b.cmp(a))
    });

    for file_path in cached_files {
        let Ok((bytes, full_sha256)) =
            read_bounded_prefix_and_full_sha256(&file_path, MAX_EXCERPT_FILE_BYTES)
        else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        let stem = file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown");
        let meta = meta_by_stem.get(stem);
        let raw_text = String::from_utf8_lossy(&bytes).into_owned();

        let (extract_form, display_form, filing_period, source_url) = if let Some(row) = meta {
            let period = row
                .report_date
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| {
                    let fd = row.filing_date.trim();
                    if fd.is_empty() {
                        None
                    } else {
                        Some(format!("Filed {fd}"))
                    }
                })
                .unwrap_or_else(|| format!("Period unknown (accession {})", row.accession_no));
            let url = if row.filing_url.starts_with("http") {
                Some(row.filing_url.clone())
            } else {
                fallback_url.clone()
            };
            (row.form.as_str(), row.form.clone(), period, url)
        } else {
            let detected = detect_explicit_form_type(&raw_text);
            let extract_f = detected.unwrap_or("SEC");
            let display_f = detected
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| "SEC Filing (unverified form)".to_owned());
            let period = format!("Period unknown (cached accession {stem})");
            (extract_f, display_f, period, fallback_url.clone())
        };

        let extracted = latent::extract_sec_sections(extract_form, &raw_text);

        // Prefer Item 1 / Item 7 / MD&A sections with real paragraph content.
        for sec in &extracted.sections {
            let chunks = latent::chunk_text(
                &sec.section,
                &sec.title,
                &sec.text,
                EXCERPT_CHUNK_CHARS,
                EXCERPT_CHUNK_OVERLAP,
            );
            let Some(first) = chunks.first() else {
                continue;
            };
            let excerpt_text = first.content.trim().to_owned();
            if excerpt_text.is_empty() {
                continue;
            }
            let surrounding_context = if let Some(second) = chunks.get(1) {
                second.content.trim().to_owned()
            } else {
                sec.text
                    .chars()
                    .take(1_400)
                    .collect::<String>()
                    .trim()
                    .to_owned()
            };
            let section_label = if sec.title.trim().is_empty() {
                sec.section.clone()
            } else {
                format!("{} — {}", sec.section, sec.title)
            };

            return Ok(ExcerptLookup::Available(PrimarySourceExcerpt {
                ticker: canonical.as_str().to_owned(),
                filing_period,
                form_type: display_form,
                section_label,
                excerpt_text,
                surrounding_context,
                source_url,
                source_sha256: Some(full_sha256),
                is_demo: false,
            }));
        }
    }

    Ok(ExcerptLookup::Missing(MissingExcerpt {
        ticker: canonical.as_str().to_owned(),
        source_url: fallback_url,
        gap_reason: "No locally cached SEC 10-K/10-Q filing text found for this company; open the SEC EDGAR link or sync filings first.".to_owned(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3_discovery_excerpts_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        WorkspacePaths::from_root(root)
    }

    #[test]
    fn loads_real_cached_sec_filing_excerpt_and_surrounding_context() {
        let paths = temp_ws("real_excerpt");
        let cik = "0000909832";
        let filing_dir = paths.lake_dir().join("raw/filings").join(cik);
        fs::create_dir_all(&filing_dir).unwrap();
        let filing_text = concat!(
            "UNITED STATES SECURITIES AND EXCHANGE COMMISSION\n",
            "FORM 10-K\n\n",
            "ITEM 1. BUSINESS\n",
            "Costco Wholesale operates membership warehouses based on the concept that offering our members low prices on a limited selection of nationally branded and private-label products in a wide range of categories will produce high sales volumes and rapid inventory turnover. ",
            "Membership fees are a critical component of operating profitability and renewal rates in the United States and Canada remained above 92 percent during fiscal 2025 across mature clubs. ",
            "Management continues to reinvest merchandise margin savings into lower member prices rather than expanding short-term gross margin.\n\n",
            "Our warehouse expansion strategy targets disciplined unit economics with low maintenance capital requirements per mature location and strong working capital turnover supported by supplier payment terms. ",
            "International expansion introduces foreign currency translation exposure and local regulatory permitting timelines that can delay new club openings.\n\n",
            "ITEM 1A. RISK FACTORS\n",
            "Competition from mass merchandisers and e-commerce platforms could pressure renewal rates or traffic if value perception erodes.\n"
        );
        let filing_path = filing_dir.join("0000909832-25-000042.txt");
        fs::write(&filing_path, filing_text).unwrap();

        let lookup = load_primary_source_excerpt(
            &paths,
            "COST",
            Some(cik),
            Some("2025-08-31"),
            DiscoveryMode::Workspace,
        )
        .unwrap();

        match lookup {
            ExcerptLookup::Available(ex) => {
                assert_eq!(ex.ticker, "COST");
                assert!(ex.filing_period.contains("Period unknown"));
                assert_eq!(ex.form_type, "10-K");
                assert!(!ex.is_demo);
                assert!(ex.excerpt_text.contains("Membership fees"));
                assert!(!ex.surrounding_context.is_empty());
                assert!(ex.source_sha256.as_deref().is_some_and(|s| s.len() == 64));
                assert!(
                    ex.source_url
                        .as_deref()
                        .is_some_and(|u| u.contains("CIK=0000909832"))
                );
            }
            ExcerptLookup::Missing(m) => panic!("expected available excerpt, got missing: {m:?}"),
        }

        // Record LakeDb filing metadata with an older report_date (2024-08-31) and verify
        // we use the accession's real metadata instead of borrowing candidate's 2025-08-31.
        let db = LakeDb::open(&paths).unwrap();
        db.upsert_filings(&[LakeFilingRow {
            accession_no: "0000909832-25-000042".to_owned(),
            cik: cik.to_owned(),
            ticker: "COST".to_owned(),
            form: "10-K".to_owned(),
            filing_date: "2024-10-09".to_owned(),
            report_date: Some("2024-08-31".to_owned()),
            primary_document: Some("cost-20240831.htm".to_owned()),
            primary_doc_description: Some("10-K".to_owned()),
            items_json: "[]".to_owned(),
            filing_url: "https://www.sec.gov/Archives/edgar/data/909832/000090983225000042/cost-20240831.htm".to_owned(),
            ingested_at_ms: 1_700_000_000_000,
        }])
        .unwrap();
        drop(db);

        let with_meta = load_primary_source_excerpt(
            &paths,
            "COST",
            Some(cik),
            Some("2025-08-31"),
            DiscoveryMode::Workspace,
        )
        .unwrap();
        match with_meta {
            ExcerptLookup::Available(ex) => {
                assert_eq!(ex.filing_period, "2024-08-31");
                assert_eq!(ex.form_type, "10-K");
                assert!(
                    ex.source_url
                        .as_deref()
                        .is_some_and(|u| u.contains("cost-20240831.htm"))
                );
            }
            ExcerptLookup::Missing(m) => panic!("expected available excerpt, got missing: {m:?}"),
        }

        let _ = fs::remove_dir_all(&paths.repo_root);
    }

    #[test]
    fn missing_excerpt_returns_source_url_and_gap_without_fabricating_text() {
        let paths = temp_ws("missing_excerpt");
        let lookup = load_primary_source_excerpt(
            &paths,
            "COST",
            Some("909832"),
            Some("2025-08-31"),
            DiscoveryMode::Workspace,
        )
        .unwrap();

        match lookup {
            ExcerptLookup::Missing(missing) => {
                assert_eq!(missing.ticker, "COST");
                assert!(
                    missing
                        .source_url
                        .as_deref()
                        .is_some_and(|u| u.contains("CIK=0000909832"))
                );
                assert!(!missing.gap_reason.is_empty());
            }
            ExcerptLookup::Available(ex) => panic!("expected missing excerpt, got {ex:?}"),
        }

        let _ = fs::remove_dir_all(&paths.repo_root);
    }

    #[test]
    fn open_question_and_deferral_persist_across_reload_without_becoming_rejection() {
        let paths = temp_ws("durable_notes");

        let q = save_discovery_open_question(
            &paths,
            "COST",
            "会员费上涨能否证明续费？",
            Some("Item 1. Business".to_owned()),
            Some("2025-08-31".to_owned()),
            DiscoveryMode::Workspace,
        )
        .unwrap();
        assert_eq!(q.ticker, "COST");

        let def = defer_discovery_candidate(
            &paths,
            "COST",
            "等下季报核实北美续费率后再深入",
            DiscoveryMode::Workspace,
        )
        .unwrap();
        assert_eq!(def.status, DiscoveryCandidateStatus::Deferred);

        // Reload from disk: persisted cleanly, status stays Deferred, watchlist untouched.
        let reloaded = load_discovery_notes(&paths, DiscoveryMode::Workspace).unwrap();
        let saved_def = reloaded.deferrals.get("COST").expect("deferral persisted");
        assert_eq!(saved_def.status, DiscoveryCandidateStatus::Deferred);
        assert_eq!(saved_def.reason, "等下季报核实北美续费率后再深入");
        let saved_qs = reloaded
            .open_questions
            .get("COST")
            .expect("open question persisted");
        assert_eq!(saved_qs.len(), 1);
        assert_eq!(saved_qs[0].question, "会员费上涨能否证明续费？");
        assert!(!paths.watchlist_path().exists());

        let _ = fs::remove_dir_all(&paths.repo_root);
    }

    #[test]
    fn demo_mode_reads_qinghe_excerpt_and_never_touches_real_workspace_files() {
        let paths = temp_ws("demo_isolation");

        let lookup = load_primary_source_excerpt(
            &paths,
            "QHMS",
            Some("0009000001"),
            Some("2025-12-31"),
            DiscoveryMode::Demo,
        )
        .unwrap();
        match lookup {
            ExcerptLookup::Available(ex) => {
                assert!(ex.is_demo);
                assert_eq!(ex.ticker, "QHMS");
                assert!(ex.excerpt_text.contains("Membership fees"));
            }
            ExcerptLookup::Missing(m) => panic!("expected demo excerpt, got {m:?}"),
        }

        let _ = save_discovery_open_question(
            &paths,
            "QHMS",
            "会员费上涨能否证明续费？",
            None,
            None,
            DiscoveryMode::Demo,
        )
        .unwrap();
        let _ = defer_discovery_candidate(&paths, "QHMS", "稍后再看", DiscoveryMode::Demo).unwrap();

        // Zero files created inside the real workspace!
        assert!(!discovery_notes_path(&paths).exists());
        assert!(!paths.workbench_dir.exists());
        assert!(!paths.watchlist_path().exists());

        let _ = fs::remove_dir_all(&paths.repo_root);
    }
}

//! Immutable, content-addressed point-in-time evidence snapshots (`m3-core::evidence_snapshot`).
//!
//! Captures the deterministic `MungerReport` metrics, fiscal periods, calculator version, and
//! raw SEC provenance SHA-256 at the moment a human judgment or decision journal entry is
//! recorded. Stored under protected `workbench/evidence_snapshots/<snapshot_id>.json` so
//! historical rationale survives cache cleanup, DuckDB rebuilds, and backup/restore cycles.

use crate::model::{
    FieldProvenance, MungerReport, ValuationAssumptions, ValuationSnapshot, serde_decimal_opt,
};
use crate::store::{WorkspacePaths, now_ms, read_json, write_atomic, write_json_atomic};
use anyhow::{Context, Result, bail, ensure};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Current schema version for persisted evidence snapshot files.
pub const EVIDENCE_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
/// Subdirectory inside `workbench/` where immutable evidence snapshots live.
pub const EVIDENCE_SNAPSHOTS_SUBDIR: &str = "evidence_snapshots";
const PRESERVED_SEC_PREFIX: &str = "data/munger/lake/raw/sec/preserved";

/// Deterministic fiscal-year metrics captured at judgment time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceFiscalPeriod {
    pub label: String,
    pub period_end: String,
    #[serde(default, with = "serde_decimal_opt")]
    pub revenue: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strict_owner_earnings: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub roic_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub gross_margin_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub diluted_shares: Option<Decimal>,
}

/// Summary of deterministic `MungerReport` calculations frozen at judgment time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceReportSummary {
    pub currency: String,
    #[serde(default)]
    pub latest_filing_end: Option<String>,
    #[serde(default, with = "serde_decimal_opt")]
    pub price: Option<Decimal>,
    #[serde(default)]
    pub price_fetched_at_ms: Option<u64>,
    #[serde(default, with = "serde_decimal_opt")]
    pub roic_5y_avg_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub gross_margin_5y_avg_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub share_change_3y_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub net_debt: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub net_debt_to_owner_earnings: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strict_fcf_yield_pct: Option<Decimal>,
    pub strike_status: String,
    pub assumptions: ValuationAssumptions,
    #[serde(default)]
    pub fy_valuation: Option<ValuationSnapshot>,
    #[serde(default)]
    pub ttm_valuation: Option<ValuationSnapshot>,
    #[serde(default)]
    pub fiscal_periods: Vec<EvidenceFiscalPeriod>,
    #[serde(default)]
    pub provenance_summary: Vec<FieldProvenance>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub share_basis_mismatched: bool,
}

/// Reference to a protected raw SEC provenance file under `data/munger/lake/raw/sec/preserved/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreservedSecRef {
    pub relative_path: String,
    pub sha256: String,
    pub byte_len: u64,
}

#[derive(Debug, Serialize)]
struct SnapshotHashInput<'a> {
    schema_version: u32,
    ticker: &'a str,
    cik: Option<&'a str>,
    company_name: &'a str,
    source_sha256: Option<&'a str>,
    source_url: Option<&'a str>,
    calculator_version: &'a str,
    report_summary: &'a EvidenceReportSummary,
    raw_sec_preserved_ref: Option<&'a PreservedSecRef>,
}

/// Immutable, content-addressed point-in-time evidence snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSnapshot {
    pub snapshot_id: String,
    pub content_sha256: String,
    pub schema_version: u32,
    pub captured_at_ms: u64,
    pub ticker: String,
    #[serde(default)]
    pub cik: Option<String>,
    pub company_name: String,
    #[serde(default)]
    pub source_sha256: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    pub calculator_version: String,
    pub report_summary: EvidenceReportSummary,
    #[serde(default)]
    pub raw_sec_preserved_ref: Option<PreservedSecRef>,
}

/// Compact listing item returned by [`list_evidence_snapshots`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSnapshotSummary {
    pub snapshot_id: String,
    pub ticker: String,
    pub company_name: String,
    pub captured_at_ms: u64,
    pub latest_filing_end: Option<String>,
    pub source_sha256: Option<String>,
    pub calculator_version: String,
    pub has_preserved_sec_ref: bool,
}

/// Result of verifying an [`EvidenceSnapshot`] and its optional preserved raw SEC file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceVerifyReport {
    pub snapshot_id: String,
    pub content_sha256: String,
    pub ticker: String,
    pub valid: bool,
    pub preserved_sec_verified: bool,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Directory storing immutable evidence snapshots inside `workbench/`.
pub fn evidence_snapshots_dir(paths: &WorkspacePaths) -> PathBuf {
    paths.workbench_dir.join(EVIDENCE_SNAPSHOTS_SUBDIR)
}

/// Validates a snapshot ID against path traversal and returns its JSON path.
pub fn evidence_snapshot_path(paths: &WorkspacePaths, snapshot_id: &str) -> Result<PathBuf> {
    let trimmed = snapshot_id.trim();
    ensure!(
        (8..=128).contains(&trimmed.len())
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "invalid evidence snapshot id `{snapshot_id}`"
    );
    Ok(evidence_snapshots_dir(paths).join(format!("{trimmed}.json")))
}

fn validate_preserved_rel_path(raw: &str) -> Result<PathBuf> {
    ensure!(!raw.is_empty(), "preserved SEC reference path is empty");
    ensure!(
        !raw.contains('\0') && !raw.contains('\\'),
        "preserved SEC reference path `{raw}` contains forbidden characters"
    );
    let mut clean = PathBuf::new();
    let mut parts = Vec::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(part) => {
                let seg = part
                    .to_str()
                    .with_context(|| format!("non-UTF-8 segment in `{raw}`"))?;
                clean.push(part);
                parts.push(seg);
            }
            Component::ParentDir => {
                bail!("preserved SEC reference path `{raw}` contains forbidden `..` traversal");
            }
            Component::RootDir | Component::Prefix(_) | Component::CurDir => {
                bail!("preserved SEC reference path `{raw}` must be a clean relative path");
            }
        }
    }
    let canonical = parts.join("/");
    ensure!(
        canonical == raw && raw.starts_with(&format!("{PRESERVED_SEC_PREFIX}/")),
        "preserved SEC reference path `{raw}` must stay under `{PRESERVED_SEC_PREFIX}/`"
    );
    Ok(clean)
}

fn compute_content_sha256(snapshot: &EvidenceSnapshot) -> Result<String> {
    let input = SnapshotHashInput {
        schema_version: snapshot.schema_version,
        ticker: &snapshot.ticker,
        cik: snapshot.cik.as_deref(),
        company_name: &snapshot.company_name,
        source_sha256: snapshot.source_sha256.as_deref(),
        source_url: snapshot.source_url.as_deref(),
        calculator_version: &snapshot.calculator_version,
        report_summary: &snapshot.report_summary,
        raw_sec_preserved_ref: snapshot.raw_sec_preserved_ref.as_ref(),
    };
    let bytes = serde_json::to_vec(&input).context("serialize evidence snapshot hash payload")?;
    Ok(sha256_hex(&bytes))
}

fn check_no_symlink_components(base: &Path, rel: &Path) -> Result<fs::Metadata> {
    let mut cursor = base.to_path_buf();
    for component in rel.components() {
        cursor.push(component);
        let meta = fs::symlink_metadata(&cursor)
            .with_context(|| format!("missing or unreadable path {}", cursor.display()))?;
        ensure!(
            !meta.file_type().is_symlink(),
            "refusing to follow symlink at {}",
            cursor.display()
        );
    }
    fs::symlink_metadata(&cursor)
        .with_context(|| format!("missing or unreadable path {}", cursor.display()))
}

fn ensure_preserved_sec_ref(
    paths: &WorkspacePaths,
    cik: Option<&str>,
    expected_sha: Option<&str>,
) -> Result<Option<PreservedSecRef>> {
    let Some(cik_norm) = cik
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| crate::edgar::normalize_cik(s).ok())
    else {
        return Ok(None);
    };
    let cik_raw = cik_norm.as_str();
    let preserved_dir = paths.lake_preserved_raw_sec_dir();
    if let Some(sha) = expected_sha
        .map(str::trim)
        .filter(|s| s.len() >= 12 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        let sha_lower = sha.to_ascii_lowercase();
        let canonical_file_name = format!("CIK{cik_raw}-{sha_lower}.json");
        let canonical_path = preserved_dir.join(&canonical_file_name);

        // 1. Check canonical full-SHA preserved filename (matching `universe::sec_staging::preserved_raw_issuer_path`).
        if let Ok(meta) = fs::symlink_metadata(&canonical_path) {
            ensure!(
                !meta.file_type().is_symlink() && meta.is_file(),
                "existing preserved SEC path {} must be a regular file",
                canonical_path.display()
            );
            let bytes = fs::read(&canonical_path)
                .with_context(|| format!("read preserved SEC file {}", canonical_path.display()))?;
            let actual_sha = sha256_hex(&bytes);
            ensure!(
                actual_sha == sha_lower,
                "existing preserved SEC file {} failed SHA-256 verification: expected {sha_lower}, actual {actual_sha}",
                canonical_path.display()
            );
            return Ok(Some(PreservedSecRef {
                relative_path: format!("{PRESERVED_SEC_PREFIX}/{canonical_file_name}"),
                sha256: actual_sha,
                byte_len: bytes.len() as u64,
            }));
        }

        // 2. Check legacy unhashed preserved filename (`CIK{cik}.json`) if its digest matches.
        let legacy_file_name = format!("CIK{cik_raw}.json");
        let legacy_path = preserved_dir.join(&legacy_file_name);
        if let Ok(meta) = fs::symlink_metadata(&legacy_path)
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            let bytes = fs::read(&legacy_path).with_context(|| {
                format!("read legacy preserved SEC file {}", legacy_path.display())
            })?;
            let actual_sha = sha256_hex(&bytes);
            if actual_sha == sha_lower {
                return Ok(Some(PreservedSecRef {
                    relative_path: format!("{PRESERVED_SEC_PREFIX}/{legacy_file_name}"),
                    sha256: actual_sha,
                    byte_len: bytes.len() as u64,
                }));
            }
        }

        // 3. If raw SEC JSON is still in the rebuildable cache, copy it into preserved/ under
        // the canonical full-SHA filename so cache cleanup never removes the judgment's source.
        let raw_cache_path = paths.sec_raw_path(cik_raw);
        if let Ok(meta) = fs::symlink_metadata(&raw_cache_path)
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            let bytes = fs::read(&raw_cache_path)
                .with_context(|| format!("read raw SEC cache {}", raw_cache_path.display()))?;
            let actual_sha = sha256_hex(&bytes);
            if actual_sha == sha_lower {
                write_atomic(&canonical_path, &bytes)?;
                return Ok(Some(PreservedSecRef {
                    relative_path: format!("{PRESERVED_SEC_PREFIX}/{canonical_file_name}"),
                    sha256: actual_sha,
                    byte_len: bytes.len() as u64,
                }));
            }
        }

        // 4. Fallback to the active bulk `companyfacts.zip` archive when the standalone raw SEC
        // cache is absent, copying SHA-verified issuer bytes into preserved/.
        let mut archive_candidates = Vec::new();
        if let Ok(Some(active_zip)) = paths.resolve_active_sec_raw_file_checked("companyfacts.zip")
        {
            archive_candidates.push(active_zip);
        }
        let direct_zip = paths.lake_raw_sec_dir().join("companyfacts.zip");
        if !archive_candidates.contains(&direct_zip) {
            archive_candidates.push(direct_zip);
        }
        let entry_name = format!("CIK{cik_raw}.json");
        for zip_path in archive_candidates {
            if let Ok(meta) = fs::symlink_metadata(&zip_path)
                && !meta.file_type().is_symlink()
                && meta.is_file()
                && let Ok(file) = fs::File::open(&zip_path)
                && let Ok(mut archive) = zip::ZipArchive::new(file)
                && let Ok(mut entry) = archive.by_name(&entry_name)
            {
                let mut bytes = Vec::new();
                if std::io::Read::read_to_end(&mut entry, &mut bytes).is_ok() {
                    let actual_sha = sha256_hex(&bytes);
                    if actual_sha == sha_lower {
                        write_atomic(&canonical_path, &bytes)?;
                        return Ok(Some(PreservedSecRef {
                            relative_path: format!("{PRESERVED_SEC_PREFIX}/{canonical_file_name}"),
                            sha256: actual_sha,
                            byte_len: bytes.len() as u64,
                        }));
                    }
                }
            }
        }
    }
    Ok(None)
}

pub(crate) fn summarize_report(report: &MungerReport) -> EvidenceReportSummary {
    let strict_fcf_yield_pct = report
        .ttm_valuation
        .as_ref()
        .or(report.fy_valuation.as_ref())
        .and_then(|v| v.strict_fcf_yield_mcap_pct);
    let fiscal_periods = report
        .annual_rows
        .iter()
        .map(|row| EvidenceFiscalPeriod {
            label: row.label.clone(),
            period_end: row.period_end.clone(),
            revenue: Some(row.revenue),
            strict_owner_earnings: row.strict_owner_earnings,
            roic_pct: row.roic_pct,
            gross_margin_pct: row.gross_margin_pct,
            diluted_shares: Some(row.diluted_shares),
        })
        .collect();
    let share_basis_mismatched =
        crate::calculator::is_share_basis_mismatched(&report.ticker, false)
            || report
                .warnings
                .iter()
                .any(|w| w.code == "SHARE_BASIS_MISMATCH")
            || !crate::calculator::guards_from_provenance(
                &report.ticker,
                &report.provenance_summary,
                report
                    .annual_rows
                    .last()
                    .map(|r| r.diluted_shares)
                    .unwrap_or(Decimal::ZERO),
                None,
            )
            .share_basis_valid;
    EvidenceReportSummary {
        currency: report.currency.clone(),
        latest_filing_end: report.latest_filing_end.clone(),
        price: report.price.as_ref().map(|p| p.price),
        price_fetched_at_ms: report.price.as_ref().map(|p| p.fetched_at_ms),
        roic_5y_avg_pct: report.roic_5y_avg_pct,
        gross_margin_5y_avg_pct: report.gross_margin_5y_avg_pct,
        share_change_3y_pct: report.share_change_3y_pct,
        net_debt: report.net_debt,
        net_debt_to_owner_earnings: report.net_debt_to_owner_earnings,
        strict_fcf_yield_pct,
        strike_status: format!("{:?}", report.status),
        assumptions: report.assumptions.clone(),
        fy_valuation: report.fy_valuation.clone(),
        ttm_valuation: report.ttm_valuation.clone(),
        fiscal_periods,
        provenance_summary: report.provenance_summary.clone(),
        share_basis_mismatched,
    }
}

/// Captures an immutable, content-addressed [`EvidenceSnapshot`] from `report` and persists it
/// atomically under `workbench/evidence_snapshots/<snapshot_id>.json`.
///
/// If an identical content-addressed snapshot already exists, verifies its integrity and returns
/// it without overwriting.
pub fn capture_evidence_snapshot(
    paths: &WorkspacePaths,
    report: &MungerReport,
) -> Result<EvidenceSnapshot> {
    let cik = report
        .cik
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| crate::edgar::normalize_cik(s).ok())
        .or_else(|| {
            report
                .cik
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        });
    let source_url = cik
        .as_deref()
        .map(|c| format!("https://data.sec.gov/api/xbrl/companyfacts/CIK{c}.json"));
    let raw_sec_preserved_ref =
        ensure_preserved_sec_ref(paths, cik.as_deref(), report.raw_sha256.as_deref())?;
    let calculator_version = format!(
        "m3-core/{} (report-schema-v{})",
        env!("CARGO_PKG_VERSION"),
        crate::calculator::REPORT_SCHEMA_VERSION
    );

    let mut snapshot = EvidenceSnapshot {
        snapshot_id: String::new(),
        content_sha256: String::new(),
        schema_version: EVIDENCE_SNAPSHOT_SCHEMA_VERSION,
        captured_at_ms: now_ms(),
        ticker: report.ticker.trim().to_ascii_uppercase(),
        cik,
        company_name: report.name.clone(),
        source_sha256: report.raw_sha256.clone(),
        source_url,
        calculator_version,
        report_summary: summarize_report(report),
        raw_sec_preserved_ref,
    };
    let content_sha256 = compute_content_sha256(&snapshot)?;
    snapshot.snapshot_id = format!("ev-{}", &content_sha256[..24]);
    snapshot.content_sha256 = content_sha256;

    let path = evidence_snapshot_path(paths, &snapshot.snapshot_id)?;
    if let Ok(meta) = fs::symlink_metadata(&path) {
        ensure!(
            !meta.file_type().is_symlink() && meta.is_file(),
            "evidence snapshot path {} must be a regular file",
            path.display()
        );
        let existing: EvidenceSnapshot = read_json(&path)?;
        ensure!(
            existing.content_sha256 == snapshot.content_sha256
                && compute_content_sha256(&existing)? == snapshot.content_sha256,
            "existing evidence snapshot {} failed immutability integrity check",
            snapshot.snapshot_id
        );
        return Ok(existing);
    }

    write_json_atomic(&path, &snapshot)?;
    Ok(snapshot)
}

/// Captures an optional evidence snapshot for a decision journal entry, suppressing
/// price-dependent valuation fields whenever quote-freshness or share-class guards rejected them.
pub(crate) fn capture_journal_evidence_snapshot(
    paths: &WorkspacePaths,
    candidate: Option<(&MungerReport, bool, bool)>,
) -> Result<Option<String>> {
    let Some((report, price_valid, share_mismatch)) = candidate else {
        return Ok(None);
    };
    let snap = if price_valid && !share_mismatch {
        capture_evidence_snapshot(paths, report)?
    } else {
        let mut sanitized = report.clone();
        if !price_valid {
            sanitized.price = None;
            sanitized.fy_valuation = None;
            sanitized.ttm_valuation = None;
        }
        if share_mismatch {
            sanitized.fy_valuation = None;
            sanitized.ttm_valuation = None;
        }
        capture_evidence_snapshot(paths, &sanitized)?
    };
    Ok(Some(snap.snapshot_id))
}

/// Captures an evidence snapshot for `ticker` if a computed [`MungerReport`] is available.
pub fn capture_evidence_snapshot_for_ticker(
    paths: &WorkspacePaths,
    ticker: &str,
) -> Result<Option<EvidenceSnapshot>> {
    let upper = ticker.trim().to_ascii_uppercase();
    let report_path = paths.computed_report_path(&upper);
    if !report_path.exists() {
        return Ok(None);
    }
    let report = crate::store::load_or_recompute_ticker(paths, &upper)
        .ok()
        .or_else(|| read_json::<MungerReport>(&report_path).ok());
    let Some(report) = report.filter(|r| r.ticker.eq_ignore_ascii_case(&upper)) else {
        return Ok(None);
    };
    let now = now_ms();
    let price_valid = report.price.as_ref().is_some_and(|snap| {
        snap.symbol.eq_ignore_ascii_case(&upper)
            && crate::market::validate_quote_session(snap, now).is_ok()
    });
    let share_mismatch = crate::calculator::is_share_basis_mismatched(&upper, false)
        || report
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH");
    let Some(id) =
        capture_journal_evidence_snapshot(paths, Some((&report, price_valid, share_mismatch)))?
    else {
        return Ok(None);
    };
    load_evidence_snapshot(paths, &id).map(Some)
}

/// Loads a persisted [`EvidenceSnapshot`] by ID without mutating disk state.
pub fn load_evidence_snapshot(
    paths: &WorkspacePaths,
    snapshot_id: &str,
) -> Result<EvidenceSnapshot> {
    let path = evidence_snapshot_path(paths, snapshot_id)?;
    let rel = PathBuf::from("workbench")
        .join(EVIDENCE_SNAPSHOTS_SUBDIR)
        .join(format!("{}.json", snapshot_id.trim()));
    let meta = check_no_symlink_components(&paths.repo_root, &rel)
        .with_context(|| format!("evidence snapshot `{snapshot_id}` not found or invalid"))?;
    ensure!(
        meta.is_file(),
        "evidence snapshot {} must be a regular file",
        path.display()
    );
    read_json(&path)
}

/// Verifies an [`EvidenceSnapshot`]'s schema, content-addressed SHA-256 digest, ID binding,
/// and optional preserved raw SEC provenance file.
pub fn verify_evidence_snapshot(
    paths: &WorkspacePaths,
    snapshot_id: &str,
) -> Result<EvidenceVerifyReport> {
    let (snapshot, source) = load_verified_snapshot(paths, snapshot_id)?;
    Ok(EvidenceVerifyReport {
        snapshot_id: snapshot.snapshot_id,
        content_sha256: snapshot.content_sha256,
        ticker: snapshot.ticker,
        valid: true,
        preserved_sec_verified: source.is_some(),
    })
}

/// Return the exact snapshot and SEC bytes checked together, without a second disk read.
pub(crate) fn load_verified_snapshot(
    paths: &WorkspacePaths,
    snapshot_id: &str,
) -> Result<(EvidenceSnapshot, Option<Vec<u8>>)> {
    let snapshot = load_evidence_snapshot(paths, snapshot_id)?;
    ensure!(
        snapshot.schema_version == EVIDENCE_SNAPSHOT_SCHEMA_VERSION,
        "unsupported evidence snapshot schema_version {} (expected {})",
        snapshot.schema_version,
        EVIDENCE_SNAPSHOT_SCHEMA_VERSION
    );
    let recomputed = compute_content_sha256(&snapshot)?;
    ensure!(
        recomputed == snapshot.content_sha256,
        "evidence snapshot `{snapshot_id}` content SHA-256 mismatch: expected {}, actual {recomputed}",
        snapshot.content_sha256
    );
    let expected_id = format!("ev-{}", &recomputed[..24]);
    ensure!(
        snapshot.snapshot_id == expected_id && snapshot.snapshot_id == snapshot_id.trim(),
        "evidence snapshot id mismatch: file=`{}`, content_id=`{expected_id}`",
        snapshot.snapshot_id
    );

    let mut source = None;
    if let Some(ref preserved) = snapshot.raw_sec_preserved_ref {
        let clean_rel = validate_preserved_rel_path(&preserved.relative_path)?;
        let full_path = paths.repo_root.join(&clean_rel);
        let meta = check_no_symlink_components(&paths.repo_root, &clean_rel).with_context(|| {
            format!(
                "missing or invalid preserved SEC provenance file `{}` referenced by `{snapshot_id}`",
                preserved.relative_path
            )
        })?;
        ensure!(
            meta.is_file(),
            "preserved SEC provenance path {} must be a regular file",
            full_path.display()
        );
        let bytes = fs::read(&full_path)
            .with_context(|| format!("read preserved SEC file {}", full_path.display()))?;
        ensure!(
            bytes.len() as u64 == preserved.byte_len,
            "preserved SEC byte length mismatch for `{}`: expected {}, actual {}",
            preserved.relative_path,
            preserved.byte_len,
            bytes.len()
        );
        let actual_sha = sha256_hex(&bytes);
        ensure!(
            actual_sha == preserved.sha256,
            "preserved SEC SHA-256 mismatch for `{}`: expected {}, actual {actual_sha}",
            preserved.relative_path,
            preserved.sha256
        );
        source = Some(bytes);
    }

    Ok((snapshot, source))
}

/// Lists immutable evidence snapshots under `workbench/evidence_snapshots/`, optionally filtered
/// by ticker (case-insensitive), sorted newest first.
pub fn list_evidence_snapshots(
    paths: &WorkspacePaths,
    ticker_filter: Option<&str>,
) -> Result<Vec<EvidenceSnapshotSummary>> {
    let dir = evidence_snapshots_dir(paths);
    match fs::symlink_metadata(&dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).with_context(|| format!("inspect {}", dir.display())),
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink() && meta.is_dir(),
                "evidence snapshots path {} must be a directory",
                dir.display()
            );
        }
    }

    let filter_upper = ticker_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);

    let mut summaries = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry.with_context(|| format!("iterate {}", dir.display()))?;
        let path = entry.path();
        let meta =
            fs::symlink_metadata(&path).with_context(|| format!("inspect {}", path.display()))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let snapshot: EvidenceSnapshot = read_json(&path)?;
        if let Some(ref want) = filter_upper
            && !snapshot.ticker.eq_ignore_ascii_case(want)
        {
            continue;
        }
        summaries.push(EvidenceSnapshotSummary {
            snapshot_id: snapshot.snapshot_id,
            ticker: snapshot.ticker,
            company_name: snapshot.company_name,
            captured_at_ms: snapshot.captured_at_ms,
            latest_filing_end: snapshot.report_summary.latest_filing_end,
            source_sha256: snapshot.source_sha256,
            calculator_version: snapshot.calculator_version,
            has_preserved_sec_ref: snapshot.raw_sec_preserved_ref.is_some(),
        });
    }
    summaries.sort_by(|a, b| {
        b.captured_at_ms
            .cmp(&a.captured_at_ms)
            .then_with(|| a.snapshot_id.cmp(&b.snapshot_id))
    });
    Ok(summaries)
}

/// Returns the set of filenames under `data/munger/lake/raw/sec/preserved/` currently pinned by
/// immutable evidence snapshots so universe-sync pruning never deletes historical originals.
pub fn referenced_preserved_sec_filenames(paths: &WorkspacePaths) -> Result<HashSet<String>> {
    let dir = evidence_snapshots_dir(paths);
    match fs::symlink_metadata(&dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(err) => return Err(err).with_context(|| format!("inspect {}", dir.display())),
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink() && meta.is_dir(),
                "evidence snapshots path {} must be a directory",
                dir.display()
            );
        }
    }
    let mut pinned = HashSet::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry.with_context(|| format!("iterate {}", dir.display()))?;
        let path = entry.path();
        let meta =
            fs::symlink_metadata(&path).with_context(|| format!("inspect {}", path.display()))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let snapshot: EvidenceSnapshot = read_json(&path)?;
        if let Some(ref preserved) = snapshot.raw_sec_preserved_ref {
            let clean_rel = validate_preserved_rel_path(&preserved.relative_path)?;
            if let Some(name) = clean_rel.file_name().and_then(|n| n.to_str()) {
                pinned.insert(name.to_owned());
            }
        }
    }
    Ok(pinned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{
        RestoreMode, create_workspace_backup, restore_workspace_backup, verify_workspace_backup,
    };
    use crate::domain_types::{HumanJudgmentConfirmation, Ticker, save_human_judgment};
    use crate::model::{
        AnnualMetricRow, Bucket, CompanyEntry, DataSource, DecisionJournal, HumanJudgment,
        JournalAction, PriceSnapshot, StrikeZoneStatus, ValuationAssumptions, WatchlistFile,
    };
    use crate::storage::{StorageCategory, clean_storage_category};
    use crate::store;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-evidence-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    fn sample_assumptions() -> ValuationAssumptions {
        ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(20),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        }
    }

    fn sample_report(
        ticker: &str,
        cik: &str,
        raw_sha256: &str,
        filing_end: &str,
        revenue: i64,
        price: i64,
    ) -> MungerReport {
        MungerReport {
            schema_version: crate::calculator::REPORT_SCHEMA_VERSION,
            computed_at_ms: now_ms(),
            ticker: ticker.to_owned(),
            name: "Costco Wholesale Corp.".to_owned(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: Some(cik.to_owned()),
            currency: "USD".to_owned(),
            circle: "Warehouse Club".to_owned(),
            too_hard_reason: None,
            assumptions: sample_assumptions(),
            price: Some(PriceSnapshot {
                schema_version: 1,
                symbol: ticker.to_owned(),
                price: Decimal::from(price),
                previous_close: None,
                currency: "USD".to_owned(),
                exchange: "NASDAQ".to_owned(),
                market_time_ms: Some(now_ms()),
                fetched_at_ms: now_ms(),
                source_url: "https://example.test/price".to_owned(),
            }),
            raw_sha256: Some(raw_sha256.to_owned()),
            latest_filing_end: Some(filing_end.to_owned()),
            annual_rows: vec![AnnualMetricRow {
                label: "FY2025".to_owned(),
                period_end: filing_end.to_owned(),
                revenue: Decimal::from(revenue),
                gross_profit: Decimal::from(revenue / 8),
                gross_margin_pct: Some(Decimal::new(126, 1)),
                ebit: Decimal::from(9_000_000_000_i64),
                nopat: None,
                invested_capital: None,
                roic_pct: Some(Decimal::new(285, 1)),
                roic_note: None,
                roic_total_capital_pct: None,
                ocf: Decimal::from(11_000_000_000_i64),
                capex: Decimal::from(4_000_000_000_i64),
                fcf: Decimal::from(7_000_000_000_i64),
                sbc: Some(Decimal::from(800_000_000_i64)),
                strict_owner_earnings: Some(Decimal::from(6_200_000_000_i64)),
                sbc_to_ocf_pct: None,
                buybacks: None,
                cash_and_st: None,
                total_debt: None,
                net_debt: None,
                equity: Decimal::from(24_000_000_000_i64),
                diluted_shares: Decimal::from(444_000_000),
            }],
            ttm_row: None,
            latest_ytd: None,
            roic_5y_avg_pct: Some(Decimal::new(285, 1)),
            roic_5y_stddev_pct: None,
            gross_margin_5y_avg_pct: Some(Decimal::new(126, 1)),
            gross_margin_5y_stddev_pct: None,
            share_change_3y_pct: Some(Decimal::new(-5, 1)),
            share_change_5y_pct: None,
            net_debt: Some(Decimal::from(-2_000_000_000_i64)),
            net_debt_to_owner_earnings: Some(Decimal::new(-28, 2)),
            fy_valuation: None,
            ttm_valuation: None,
            warnings: Vec::new(),
            status: StrikeZoneStatus::Wait,
            provenance_summary: Vec::new(),
        }
    }

    #[test]
    fn journal_and_judgment_capture_immutable_snapshots_that_survive_updates_cleanup_and_backup()
    -> Result<()> {
        let paths = temp_ws("lifecycle");
        let cik = "0000909832";
        let raw_bytes_v1 = br#"{"cik":"0000909832","filing":"2025-08-31","rev":254000000000}"#;
        let raw_sha_v1 = sha256_hex(raw_bytes_v1);
        write_atomic(&paths.sec_raw_path(cik), raw_bytes_v1)?;

        // Seed watchlist + journal + computed report v1.
        let wl = WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".to_owned(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "COST".to_owned(),
                name: "Costco Wholesale Corp.".to_owned(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some(cik.to_owned()),
                currency: "USD".to_owned(),
                circle: "Warehouse Club".to_owned(),
                too_hard_reason: None,
                assumptions: sample_assumptions(),
            }],
        };
        store::save_watchlist(&paths, &wl)?;
        let journal = DecisionJournal {
            schema_version: 1,
            account_note: "PAPER".to_owned(),
            currency: "USD".to_owned(),
            starting_cash: Decimal::from(100_000),
            cash_balance: Decimal::from(100_000),
            benchmark_symbol: "^GSPC".to_owned(),
            benchmark_start_price: None,
            positions: Vec::new(),
            entries: Vec::new(),
        };
        store::save_journal(&paths, &journal)?;

        let report_v1 = sample_report("COST", cik, &raw_sha_v1, "2025-08-31", 254_000_000_000, 900);
        if let Some(ref p) = report_v1.price {
            write_json_atomic(&paths.price_path("COST"), p)?;
        }
        write_json_atomic(&paths.computed_report_path("COST"), &report_v1)?;

        // 1. Record decision & human judgment against v1.
        let entry_v1 = store::record_journal_entry(
            &paths,
            "COST",
            JournalAction::Wait,
            "Great moat, waiting for wider margin of safety.",
            None,
            Some("Renewal rate < 88%"),
        )?;
        let snap_id_v1 = entry_v1
            .evidence_snapshot_id
            .clone()
            .context("journal entry must capture evidence_snapshot_id")?;

        let confirmation = HumanJudgmentConfirmation::confirm_by_human(
            HumanJudgment {
                pending_human_review: false,
                my_stance: Some("Own at 25x OE".to_owned()),
                weight_rationale: Some("Durable membership moat".to_owned()),
                falsification_metrics: vec!["Renewal rate < 88%".to_owned()],
                feynman_checked_at: Some("2026-12-14".to_owned()),
                evidence_snapshot_id: None,
            },
            "2026-12-14",
        )?;
        let dossier = save_human_judgment(&paths, &Ticker::parse("COST")?, &confirmation)?;
        assert_eq!(
            dossier.human_judgment().evidence_snapshot_id.as_deref(),
            Some(snap_id_v1.as_str())
        );

        // 2. Later, a newer MungerReport (v2) replaces the computed report; old snapshot is immutable.
        let raw_bytes_v2 = br#"{"cik":"0000909832","filing":"2026-08-31","rev":275000000000}"#;
        let raw_sha_v2 = sha256_hex(raw_bytes_v2);
        write_atomic(&paths.sec_raw_path(cik), raw_bytes_v2)?;
        let report_v2 = sample_report("COST", cik, &raw_sha_v2, "2026-08-31", 275_000_000_000, 950);
        if let Some(ref p) = report_v2.price {
            write_json_atomic(&paths.price_path("COST"), p)?;
        }
        write_json_atomic(&paths.computed_report_path("COST"), &report_v2)?;
        let entry_v2 = store::record_journal_entry(
            &paths,
            "COST",
            JournalAction::Wait,
            "Re-checked after FY26 filing.",
            None,
            None,
        )?;
        let snap_id_v2 = entry_v2
            .evidence_snapshot_id
            .clone()
            .context("second entry must capture new snapshot")?;
        assert_ne!(snap_id_v1, snap_id_v2);

        // Old decision still resolves to exact v1 metrics and v1 SHA-256 provenance.
        let loaded_v1 = load_evidence_snapshot(&paths, &snap_id_v1)?;
        assert_eq!(
            loaded_v1.source_sha256.as_deref(),
            Some(raw_sha_v1.as_str())
        );
        assert_eq!(
            loaded_v1.report_summary.latest_filing_end.as_deref(),
            Some("2025-08-31")
        );
        assert_eq!(
            loaded_v1.report_summary.fiscal_periods[0].revenue,
            Some(Decimal::from(254_000_000_000_i64))
        );

        // 3. Universe-sync pruning must NEVER delete preserved SEC originals pinned by snapshots,
        // while still pruning unreferenced superseded files.
        let unreferenced_sec = paths.lake_preserved_raw_sec_dir().join(
            "CIK0000909832-0000000000000000000000000000000000000000000000000000000000000000.json",
        );
        write_atomic(&unreferenced_sec, b"{}")?;
        crate::universe::sec_staging::prune_preserved_raw_issuer_bytes(
            &paths,
            &std::collections::HashMap::new(),
        )?;
        assert!(!unreferenced_sec.exists());
        assert!(verify_evidence_snapshot(&paths, &snap_id_v1)?.preserved_sec_verified);

        // 4. Clean all rebuildable caches + backup/restore -> v1 & v2 snapshots stay intact & verifiable.
        for category in [
            StorageCategory::SecBulkArchives,
            StorageCategory::SecFilingsCache,
            StorageCategory::QuotesAndCache,
            StorageCategory::DuckDbLakehouse,
        ] {
            clean_storage_category(&paths, None, category)?;
        }
        let v1_check = verify_evidence_snapshot(&paths, &snap_id_v1)?;
        assert!(v1_check.valid && v1_check.preserved_sec_verified);

        let backup_dir = paths.repo_root.with_file_name("m3-ev-backup");
        let restored_dir = paths.repo_root.with_file_name("m3-ev-restored");
        let _ = fs::remove_dir_all(&backup_dir);
        let _ = fs::remove_dir_all(&restored_dir);
        create_workspace_backup(&paths, &backup_dir)?;
        verify_workspace_backup(&backup_dir)?;
        restore_workspace_backup(&backup_dir, &restored_dir, RestoreMode::IntoCopy)?;

        let restored_paths = WorkspacePaths::from_root(restored_dir.clone());
        let restored_check = verify_evidence_snapshot(&restored_paths, &snap_id_v1)?;
        assert!(restored_check.valid && restored_check.preserved_sec_verified);
        let listed = list_evidence_snapshots(&restored_paths, Some("COST"))?;
        assert_eq!(listed.len(), 2);

        let _ = fs::remove_dir_all(&paths.repo_root);
        let _ = fs::remove_dir_all(&backup_dir);
        let _ = fs::remove_dir_all(&restored_dir);
        Ok(())
    }

    #[test]
    fn corrupt_or_missing_snapshot_fails_verification_cleanly() -> Result<()> {
        let paths = temp_ws("corrupt");
        let report = sample_report(
            "COST",
            "0000909832",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "2025-08-31",
            254_000_000_000,
            900,
        );
        let snap = capture_evidence_snapshot(&paths, &report)?;
        assert!(verify_evidence_snapshot(&paths, &snap.snapshot_id)?.valid);

        // Missing snapshot ID fails cleanly.
        assert!(verify_evidence_snapshot(&paths, "ev-000000000000000000000000").is_err());
        // Path traversal ID fails cleanly.
        assert!(verify_evidence_snapshot(&paths, "../watchlist").is_err());

        // Tamper a metric inside the persisted snapshot file -> SHA-256 verification fails.
        let snap_path = evidence_snapshot_path(&paths, &snap.snapshot_id)?;
        let tampered = fs::read_to_string(&snap_path)?.replace("254000000000", "999000000000");
        fs::write(&snap_path, tampered)?;
        let err = verify_evidence_snapshot(&paths, &snap.snapshot_id)
            .err()
            .context("tampered snapshot must fail verification")?;
        assert!(err.to_string().contains("SHA-256 mismatch"));

        // Corrupt existing preserved SEC file must be rejected instead of silently blessed.
        let preserved_sha = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
        let bad_preserved_path = paths
            .lake_preserved_raw_sec_dir()
            .join(format!("CIK0000909832-{preserved_sha}.json"));
        write_atomic(&bad_preserved_path, b"corrupted sec payload")?;
        let report_with_corrupt_preserved = sample_report(
            "COST",
            "0000909832",
            preserved_sha,
            "2025-08-31",
            254_000_000_000,
            900,
        );
        let preserved_err = capture_evidence_snapshot(&paths, &report_with_corrupt_preserved)
            .err()
            .context("corrupt existing preserved SEC file must be rejected")?;
        assert!(preserved_err.to_string().contains("SHA-256 verification"));

        // Existing full-SHA preserved SEC file (universe importer naming) is resolved even when raw cache is absent.
        let staged_bytes = br#"{"cik":"0000909832","staged":true}"#;
        let staged_sha = sha256_hex(staged_bytes);
        let staged_path = paths
            .lake_preserved_raw_sec_dir()
            .join(format!("CIK0000909832-{staged_sha}.json"));
        write_atomic(&staged_path, staged_bytes)?;
        let mut staged_report = sample_report(
            "COST",
            "0000909832",
            &staged_sha,
            "2025-08-31",
            254_000_000_000,
            900,
        );
        let snap_a = capture_evidence_snapshot(&paths, &staged_report)?;
        assert!(snap_a.raw_sec_preserved_ref.is_some());
        assert!(verify_evidence_snapshot(&paths, &snap_a.snapshot_id)?.preserved_sec_verified);

        // Changing valuation assumptions must produce a distinct content-addressed snapshot ID.
        staged_report.assumptions.strike_price_override = Some(Decimal::from(750));
        let snap_b = capture_evidence_snapshot(&paths, &staged_report)?;
        assert_ne!(snap_a.snapshot_id, snap_b.snapshot_id);
        assert_eq!(
            load_evidence_snapshot(&paths, &snap_a.snapshot_id)?
                .report_summary
                .assumptions
                .strike_price_override,
            None
        );
        assert_eq!(
            load_evidence_snapshot(&paths, &snap_b.snapshot_id)?
                .report_summary
                .assumptions
                .strike_price_override,
            Some(Decimal::from(750))
        );

        // Bulk companyfacts.zip-only SEC original is extracted into preserved/ and survives SecBulkArchives cleanup.
        let bulk_bytes = br#"{"cik":"0000320193","source":"companyfacts.zip"}"#;
        let bulk_sha = sha256_hex(bulk_bytes);
        fs::create_dir_all(paths.lake_raw_sec_dir())?;
        let bulk_zip_path = paths.lake_raw_sec_dir().join("companyfacts.zip");
        {
            let zip_file = fs::File::create(&bulk_zip_path)?;
            let mut writer = zip::ZipWriter::new(zip_file);
            writer.start_file(
                "CIK0000320193.json",
                zip::write::SimpleFileOptions::default(),
            )?;
            std::io::Write::write_all(&mut writer, bulk_bytes)?;
            writer.finish()?;
        }
        let bulk_report = sample_report(
            "AAPL",
            "320193",
            &bulk_sha,
            "2025-09-27",
            391_000_000_000,
            230,
        );
        let bulk_snap = capture_evidence_snapshot(&paths, &bulk_report)?;
        assert_eq!(bulk_snap.cik.as_deref(), Some("0000320193"));
        assert!(bulk_snap.raw_sec_preserved_ref.is_some());
        clean_storage_category(&paths, None, StorageCategory::SecBulkArchives)?;
        assert!(!bulk_zip_path.exists());
        assert!(verify_evidence_snapshot(&paths, &bulk_snap.snapshot_id)?.preserved_sec_verified);

        // Journal snapshot capture suppresses rejected quote/valuation fields when guards fail.
        let guarded_id =
            capture_journal_evidence_snapshot(&paths, Some((&bulk_report, false, true)))?
                .context("expected guarded journal snapshot id")?;
        let guarded_snap = load_evidence_snapshot(&paths, &guarded_id)?;
        assert_eq!(guarded_snap.report_summary.price, None);
        assert_eq!(guarded_snap.report_summary.strict_fcf_yield_pct, None);
        assert_eq!(guarded_snap.report_summary.fy_valuation, None);
        assert_eq!(guarded_snap.report_summary.ttm_valuation, None);

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }
}

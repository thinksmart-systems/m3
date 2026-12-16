#![deny(clippy::float_arithmetic)]
//! Workspace provenance verification and cross-period comparability checks for `operating_monitor`.
//!
//! Enforces content-level provenance verification (`H1`):
//! - File existence + SHA-256 + ticker identity alone is NEVER sufficient to drive
//!   `PremiseChallenged` or pause a valuation plan.
//! - Observations referencing an `EvidenceSnapshot` must reconstruct the exact `(metric,
//!   fiscal_period, Decimal value)` from that verified snapshot's structured `fiscal_periods`
//!   (respecting calculator share-basis guards).
//! - Observations referencing a file under `data/munger/lake/raw/sec/` must parse as a structured
//!   disclosure artifact whose content contains a matching `(ticker, metric, fiscal_period, value,
//!   unit, denominator, definition_id)` record.
//! - Multi-period custom observations require explicit comparable `unit` AND `denominator`/basis
//!   (all-`None` metadata is NEVER treated as comparable).
//! - Any observation that fails content verification or comparability downgrades to
//!   `NeedsManualVerification` (preserving `manual_note`), never produces `PremiseChallenged`,
//!   never writes `active_challenges`, and never pauses a valuation plan.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::Result;
use rust_decimal::Decimal;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::evidence_snapshot::{self, EvidenceSnapshot};
use crate::model::serde_decimal_opt;
use crate::operating_monitor::{MetricObservation, OperatingMetricKind, Period};
use crate::store::{self, WorkspacePaths};

struct VerifiedSnapshotEntry {
    ticker: String,
    source_sha256: Option<String>,
    content_sha256: String,
    preserved_sha256: Option<String>,
    /// Reconstructable `(metric, canonical_period)` -> `(exact_decimal_value, unit)` entries
    /// derived strictly from this verified snapshot's structured `fiscal_periods`.
    reconstructed_metrics: BTreeMap<(OperatingMetricKind, Period), (Decimal, String)>,
}

/// Structured disclosure record inside a verified JSON artifact under `data/munger/lake/raw/sec/`.
#[derive(Debug, Deserialize)]
struct StructuredFilingDisclosure {
    #[serde(default)]
    ticker: Option<String>,
    metric: OperatingMetricKind,
    fiscal_period: String,
    #[serde(default, with = "serde_decimal_opt")]
    value: Option<Decimal>,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    denominator: Option<String>,
    #[serde(default)]
    definition_id: Option<String>,
}

/// Top-level structured disclosure envelope supported for verified artifacts under
/// `data/munger/lake/raw/sec/`.
#[derive(Debug, Deserialize)]
struct StructuredFilingEnvelope {
    #[serde(default)]
    ticker: Option<String>,
    disclosures: Vec<StructuredFilingDisclosure>,
}

fn extract_snapshot_metrics(
    snap: &EvidenceSnapshot,
) -> BTreeMap<(OperatingMetricKind, Period), (Decimal, String)> {
    let mut out = BTreeMap::new();
    let currency = snap.report_summary.currency.trim().to_ascii_lowercase();
    let per_share_unit = if currency.is_empty() {
        "usd_per_share".to_owned()
    } else {
        format!("{currency}_per_share")
    };

    for period in &snap.report_summary.fiscal_periods {
        let parsed = Period::parse(period.label.trim()).ok().or_else(|| {
            let end = period.period_end.trim();
            if end.len() >= 4 && end[..4].bytes().all(|b| b.is_ascii_digit()) {
                Period::parse(&format!("FY{}", &end[..4])).ok()
            } else {
                None
            }
        });
        let Some(parsed_period) = parsed else {
            continue;
        };

        // 1. OwnerEarningsPerShare (preserving calculator share-basis guards)
        let share_basis_rejected = snap.report_summary.share_basis_mismatched
            || !crate::calculator::guards_from_provenance(
                &snap.ticker,
                &snap.report_summary.provenance_summary,
                period.diluted_shares.unwrap_or(Decimal::ZERO),
                None,
            )
            .share_basis_valid;
        if !share_basis_rejected
            && let (Some(oe), Some(shares)) = (period.strict_owner_earnings, period.diluted_shares)
            && shares > Decimal::ZERO
            && let Some(oe_per_share) = oe.checked_div(shares)
        {
            out.insert(
                (OperatingMetricKind::OwnerEarningsPerShare, parsed_period),
                (oe_per_share, per_share_unit.clone()),
            );
        }

        // 2. ROIC (%)
        if let Some(roic) = period.roic_pct {
            out.insert(
                (OperatingMetricKind::Roic, parsed_period),
                (roic, "percent".to_owned()),
            );
        }

        // 3. Gross Margin (%)
        if let Some(gm) = period.gross_margin_pct {
            out.insert(
                (OperatingMetricKind::GrossMargin, parsed_period),
                (gm, "percent".to_owned()),
            );
        }
    }

    out
}

fn decimal_eq(a: Decimal, b: Decimal) -> bool {
    a.normalize() == b.normalize()
}

fn verify_obs_against_snapshot_entry(
    entry: &VerifiedSnapshotEntry,
    obs: &MetricObservation,
) -> Result<(), String> {
    let Some(obs_val) = obs.value else {
        return Err("latest value missing".to_owned());
    };
    let Ok(obs_period) = Period::parse(obs.fiscal_period.trim()) else {
        return Err(format!(
            "unverified observation content: invalid fiscal_period `{}`",
            obs.fiscal_period
        ));
    };
    let Some((expected_val, expected_unit)) = entry
        .reconstructed_metrics
        .get(&(obs.metric.clone(), obs_period))
    else {
        return Err(format!(
            "unverified observation content: verified evidence snapshot does not contain `{:?}` for fiscal period `{}`",
            obs.metric, obs.fiscal_period
        ));
    };
    if !decimal_eq(*expected_val, obs_val) {
        return Err(format!(
            "unverified observation content: `{:?}` for `{}` in snapshot is `{}`, not `{}`",
            obs.metric,
            obs.fiscal_period,
            expected_val.normalize(),
            obs_val.normalize()
        ));
    }
    if let Some(obs_unit) = normalize_unit(obs.unit.as_deref())
        && let Some(exp_unit) = normalize_unit(Some(expected_unit.as_str()))
        && obs_unit != exp_unit
    {
        return Err(format!(
            "unverified observation content: unit `{obs_unit}` does not match snapshot unit `{exp_unit}`"
        ));
    }
    Ok(())
}

/// Pre-loaded index of cryptographically verified workspace evidence snapshots.
pub(crate) struct ProvenanceIndex {
    by_snapshot_id: BTreeMap<String, VerifiedSnapshotEntry>,
    snapshot_ids_by_sha256: BTreeMap<String, Vec<String>>,
    tickers_by_sha256: BTreeMap<String, Vec<String>>,
    ciks_by_ticker: BTreeMap<String, BTreeSet<String>>,
}

impl ProvenanceIndex {
    pub(crate) fn load(paths: &WorkspacePaths) -> Result<Self> {
        let mut by_snapshot_id = BTreeMap::new();
        let mut snapshot_ids_by_sha256: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut tickers_by_sha256: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut ciks_by_ticker: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        if let Ok(wl) = store::load_watchlist(paths) {
            for entry in wl.companies {
                if let Some(raw_cik) = entry.cik.as_deref()
                    && let Ok(norm) = crate::edgar::normalize_cik(raw_cik)
                {
                    ciks_by_ticker
                        .entry(entry.ticker.trim().to_ascii_uppercase())
                        .or_default()
                        .insert(norm);
                }
            }
        }

        // Scan each snapshot individually so a single malformed/corrupt snapshot file never
        // discards verified snapshots for other (or the same) tickers.
        let dir = evidence_snapshot::evidence_snapshots_dir(paths);
        let dir_entries = match fs::symlink_metadata(&dir) {
            Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() => fs::read_dir(&dir).ok(),
            _ => None,
        };
        if let Some(entries) = dir_entries {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let Some(snapshot_id) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Ok((snap, _)) = evidence_snapshot::load_verified_snapshot(paths, snapshot_id)
                else {
                    continue;
                };
                let ticker = snap.ticker.trim().to_ascii_uppercase();
                if let Some(raw_cik) = snap.cik.as_deref()
                    && let Ok(norm) = crate::edgar::normalize_cik(raw_cik)
                {
                    ciks_by_ticker
                        .entry(ticker.clone())
                        .or_default()
                        .insert(norm);
                }
                let source_sha = snap
                    .source_sha256
                    .as_deref()
                    .map(|s| s.trim().to_ascii_lowercase());
                let content_sha = snap.content_sha256.trim().to_ascii_lowercase();
                let preserved_sha = snap
                    .raw_sec_preserved_ref
                    .as_ref()
                    .map(|r| r.sha256.trim().to_ascii_lowercase());
                let reconstructed_metrics = extract_snapshot_metrics(&snap);

                for digest in [
                    source_sha.as_deref(),
                    Some(content_sha.as_str()),
                    preserved_sha.as_deref(),
                ]
                .into_iter()
                .flatten()
                {
                    let owners = tickers_by_sha256.entry(digest.to_owned()).or_default();
                    if !owners.iter().any(|t| t == &ticker) {
                        owners.push(ticker.clone());
                    }
                    let ids = snapshot_ids_by_sha256.entry(digest.to_owned()).or_default();
                    if !ids.iter().any(|id| id == &snap.snapshot_id) {
                        ids.push(snap.snapshot_id.clone());
                    }
                }

                by_snapshot_id.insert(
                    snap.snapshot_id,
                    VerifiedSnapshotEntry {
                        ticker,
                        source_sha256: source_sha,
                        content_sha256: content_sha,
                        preserved_sha256: preserved_sha,
                        reconstructed_metrics,
                    },
                );
            }
        }

        Ok(Self {
            by_snapshot_id,
            snapshot_ids_by_sha256,
            tickers_by_sha256,
            ciks_by_ticker,
        })
    }

    pub(crate) fn verify_observation(
        &self,
        paths: &WorkspacePaths,
        ticker: &str,
        obs: &MetricObservation,
        archive_on_verify: bool,
    ) -> Result<Option<String>, String> {
        let canonical_ticker = ticker.trim().to_ascii_uppercase();
        let sha = obs.source_sha256.trim().to_ascii_lowercase();
        let source_ref = obs.source_ref.trim();

        let with_note = |msg: String| -> String {
            match obs
                .manual_note
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(note) => format!("{msg} [manual_note: {note}]"),
                None => msg,
            }
        };

        if sha.bytes().all(|b| b == b'0') {
            return Err(with_note(
                "unverified observation: fabricated all-zero source_sha256".to_owned(),
            ));
        }

        // Path A1: Explicit evidence snapshot reference (`ev-...`) — must match both
        // cryptographic identity AND reconstructable structured metric/period/value content.
        if source_ref.starts_with("ev-") {
            let Some(entry) = self.by_snapshot_id.get(source_ref) else {
                return Err(with_note(format!(
                    "unverified observation: evidence snapshot `{source_ref}` not found or failed integrity check"
                )));
            };
            if entry.ticker != canonical_ticker {
                return Err(with_note(format!(
                    "wrong-ticker provenance: evidence snapshot `{source_ref}` belongs to {}, not {canonical_ticker}",
                    entry.ticker
                )));
            }
            let sha_matches = entry.source_sha256.as_deref() == Some(sha.as_str())
                || entry.content_sha256 == sha
                || entry.preserved_sha256.as_deref() == Some(sha.as_str());
            if !sha_matches {
                return Err(with_note(format!(
                    "unverified observation: evidence snapshot `{source_ref}` SHA-256 does not match source_sha256"
                )));
            }
            return verify_obs_against_snapshot_entry(entry, obs)
                .map(|()| None)
                .map_err(with_note);
        }

        // Path B: Direct verified structured filing artifact under `data/munger/lake/raw/sec/`.
        // Checked before Path A2 so explicit raw-file references always validate the file's
        // actual structured disclosure content and archive into protected `preserved/`.
        let known_ciks = self.ciks_by_ticker.get(&canonical_ticker);
        if let Some(reason) = try_verify_raw_sec_file(
            paths,
            &canonical_ticker,
            known_ciks,
            source_ref,
            &sha,
            obs,
            archive_on_verify,
        ) {
            return match reason {
                RawSecMatch::Verified(preserved_rel) => Ok(preserved_rel),
                RawSecMatch::Failed(msg) => Err(with_note(msg)),
            };
        }

        // Path A2: Match against a cryptographically verified workspace evidence snapshot by SHA-256,
        // still requiring content-level reconstruction of `(metric, fiscal_period, value)`!
        if let Some(owners) = self.tickers_by_sha256.get(&sha) {
            if !owners.iter().any(|t| t == &canonical_ticker) {
                return Err(with_note(format!(
                    "wrong-ticker provenance: source_sha256 belongs to {}, not {canonical_ticker}",
                    owners.join(", ")
                )));
            }
            let mut last_err = None;
            if let Some(ids) = self.snapshot_ids_by_sha256.get(&sha) {
                for id in ids {
                    if let Some(entry) = self.by_snapshot_id.get(id)
                        && entry.ticker == canonical_ticker
                    {
                        match verify_obs_against_snapshot_entry(entry, obs) {
                            Ok(()) => return Ok(None),
                            Err(err) => last_err = Some(err),
                        }
                    }
                }
            }
            return Err(with_note(last_err.unwrap_or_else(|| {
                format!(
                    "unverified observation content: snapshot for {canonical_ticker} does not contain matching structured disclosure for `{:?}` `{}`",
                    obs.metric, obs.fiscal_period
                )
            })));
        }

        let sha_prefix: String = sha.chars().take(16).collect();
        Err(with_note(format!(
            "unverified external observation: source_ref `{source_ref}` / source_sha256 `{sha_prefix}` does not match any verified workspace evidence snapshot or structured filing artifact for {canonical_ticker}"
        )))
    }
}

enum RawSecMatch {
    Verified(Option<String>),
    Failed(String),
}

fn extract_cik_from_json(val: &serde_json::Value) -> Option<String> {
    let raw = match val.get("cik")? {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => return None,
    };
    crate::edgar::normalize_cik(&raw).ok()
}

fn extract_cik_from_filename(file_name_upper: &str) -> Option<String> {
    let rest = file_name_upper.strip_prefix("CIK")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    crate::edgar::normalize_cik(&digits).ok()
}

fn verify_structured_filing_content(
    bytes: &[u8],
    canonical_ticker: &str,
    source_ref: &str,
    obs: &MetricObservation,
) -> Result<(), String> {
    let Some(obs_val) = obs.value else {
        return Err("latest value missing".to_owned());
    };
    let Ok(obs_period) = Period::parse(obs.fiscal_period.trim()) else {
        return Err(format!(
            "unverified observation content: invalid fiscal_period `{}`",
            obs.fiscal_period
        ));
    };

    let (envelope_ticker, rows): (Option<String>, Vec<StructuredFilingDisclosure>) = if let Ok(
        env,
    ) =
        serde_json::from_slice::<StructuredFilingEnvelope>(bytes)
    {
        (env.ticker, env.disclosures)
    } else if let Ok(list) = serde_json::from_slice::<Vec<StructuredFilingDisclosure>>(bytes) {
        (None, list)
    } else {
        return Err(format!(
            "unverified observation content: `{source_ref}` does not contain a structured `disclosures` array matching `{:?}` for `{}`",
            obs.metric, obs.fiscal_period
        ));
    };

    let obs_unit = normalize_unit(obs.unit.as_deref());
    let obs_denom = normalize_token(obs.denominator.as_deref());
    let obs_def = normalize_token(obs.definition_id.as_deref());

    for row in &rows {
        if let Some(t) = row.ticker.as_deref().or(envelope_ticker.as_deref())
            && !t.trim().eq_ignore_ascii_case(canonical_ticker)
        {
            continue;
        }
        if row.metric != obs.metric {
            continue;
        }
        let Ok(row_period) = Period::parse(row.fiscal_period.trim()) else {
            continue;
        };
        if row_period != obs_period {
            continue;
        }
        let Some(row_val) = row.value else {
            continue;
        };
        if !decimal_eq(row_val, obs_val) {
            continue;
        }
        if normalize_unit(row.unit.as_deref()) != obs_unit {
            continue;
        }
        if normalize_token(row.denominator.as_deref()) != obs_denom {
            continue;
        }
        if normalize_token(row.definition_id.as_deref()) != obs_def {
            continue;
        }
        return Ok(());
    }

    Err(format!(
        "unverified observation content: `{source_ref}` does not contain a matching structured disclosure for {canonical_ticker} `{:?}` `{}` = `{}` (unit={:?}, denominator={:?}, definition_id={:?})",
        obs.metric,
        obs.fiscal_period,
        obs_val.normalize(),
        obs_unit,
        obs_denom,
        obs_def
    ))
}

const PRESERVED_RAW_SEC_PREFIX: &str = "data/munger/lake/raw/sec/preserved/";
/// Canonical prefix for explicit missing-source warnings surfaced in Today, Compare, and Restore.
pub const SOURCE_EVIDENCE_MISSING_PREFIX: &str =
    "原件缺失，无法复核 / Referenced source file missing — cannot re-verify:";

/// Atomically archives a verified raw SEC file from the rebuildable cache into protected
/// `data/munger/lake/raw/sec/preserved/` so `backup.rs` preserves it and `storage.rs` cache cleanup
/// never deletes it.
fn archive_verified_raw_sec_file(
    paths: &WorkspacePaths,
    canonical_ticker: &str,
    source_ref: &str,
    bytes: &[u8],
    actual_sha: &str,
) -> Result<String, String> {
    if source_ref.starts_with(PRESERVED_RAW_SEC_PREFIX) {
        return Ok(source_ref.to_owned());
    }
    let rel_dir = Path::new("data/munger/lake/raw/sec/preserved");
    let mut cursor = paths.repo_root.clone();
    for comp in rel_dir.components() {
        cursor.push(comp);
        if let Ok(meta) = fs::symlink_metadata(&cursor)
            && (meta.file_type().is_symlink() || !meta.is_dir())
        {
            return Err(format!(
                "refusing symlink or non-directory at protected archive path {}",
                cursor.display()
            ));
        }
    }
    let file_name = format!("{canonical_ticker}-{actual_sha}.json");
    let preserved_rel = format!("{PRESERVED_RAW_SEC_PREFIX}{file_name}");
    let target_path = paths.lake_preserved_raw_sec_dir().join(&file_name);
    if let Ok(meta) = fs::symlink_metadata(&target_path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!(
                "refusing symlink or non-regular file at {}",
                target_path.display()
            ));
        }
        let existing = fs::read(&target_path)
            .map_err(|e| format!("failed to read existing preserved archive: {e}"))?;
        if sha256_hex(&existing) == actual_sha {
            return Ok(preserved_rel);
        }
    }
    store::write_atomic(&target_path, bytes)
        .map_err(|e| format!("failed to archive primary evidence to `{preserved_rel}`: {e}"))?;
    Ok(preserved_rel)
}

fn try_verify_raw_sec_file(
    paths: &WorkspacePaths,
    canonical_ticker: &str,
    known_ciks: Option<&BTreeSet<String>>,
    source_ref: &str,
    expected_sha: &str,
    obs: &MetricObservation,
    archive_on_verify: bool,
) -> Option<RawSecMatch> {
    if !source_ref.starts_with("data/munger/lake/raw/sec/") {
        return None;
    }
    if source_ref.contains('\0') || source_ref.contains('\\') {
        return Some(RawSecMatch::Failed(format!(
            "unverified observation: invalid raw SEC path `{source_ref}`"
        )));
    }
    let rel = Path::new(source_ref);
    let mut clean_rel = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => clean_rel.push(part),
            _ => {
                return Some(RawSecMatch::Failed(format!(
                    "unverified observation: disallowed path component in `{source_ref}`"
                )));
            }
        }
    }
    let mut cursor = paths.repo_root.clone();
    for comp in clean_rel.components() {
        cursor.push(comp);
        let Ok(meta) = fs::symlink_metadata(&cursor) else {
            return Some(RawSecMatch::Failed(format!(
                "unverified observation: raw SEC file `{source_ref}` does not exist"
            )));
        };
        if meta.file_type().is_symlink() {
            return Some(RawSecMatch::Failed(format!(
                "unverified observation: refusing symlink in raw SEC path `{source_ref}`"
            )));
        }
    }
    let Ok(meta) = fs::symlink_metadata(&cursor) else {
        return Some(RawSecMatch::Failed(format!(
            "unverified observation: raw SEC file `{source_ref}` does not exist"
        )));
    };
    if !meta.is_file() {
        return Some(RawSecMatch::Failed(format!(
            "unverified observation: `{source_ref}` is not a regular file"
        )));
    }
    let Ok(bytes) = fs::read(&cursor) else {
        return Some(RawSecMatch::Failed(format!(
            "unverified observation: failed to read raw SEC file `{source_ref}`"
        )));
    };
    let actual_sha = sha256_hex(&bytes);
    if actual_sha != expected_sha {
        return Some(RawSecMatch::Failed(format!(
            "unverified observation: raw SEC file `{source_ref}` SHA-256 mismatch"
        )));
    }
    let file_name_upper = cursor
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_uppercase)
        .unwrap_or_default();
    let filename_matches_ticker = file_name_upper.starts_with(&format!("{canonical_ticker}."))
        || file_name_upper.starts_with(&format!("{canonical_ticker}_"))
        || file_name_upper.contains(&format!("_{canonical_ticker}_"))
        || file_name_upper.contains(&format!("_{canonical_ticker}."));
    let parsed_json = serde_json::from_slice::<serde_json::Value>(&bytes).ok();
    let json_matches_ticker = parsed_json
        .as_ref()
        .and_then(|v| v.get("ticker").and_then(|t| t.as_str()))
        .is_some_and(|t| t.trim().eq_ignore_ascii_case(canonical_ticker));
    let file_cik = parsed_json
        .as_ref()
        .and_then(extract_cik_from_json)
        .or_else(|| extract_cik_from_filename(&file_name_upper));
    let cik_matches_ticker = file_cik.as_deref().is_some_and(|cik| {
        known_ciks.is_some_and(|set| set.contains(cik))
            || crate::lake::LakeDb::open_read_only_if_exists(paths)
                .ok()
                .flatten()
                .and_then(|db| {
                    db.load_universe_rows_by_tickers(&[canonical_ticker.to_owned()])
                        .ok()
                })
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        crate::edgar::normalize_cik(&row.cik)
                            .ok()
                            .is_some_and(|db_cik| db_cik == cik)
                    })
                })
    });
    if !filename_matches_ticker && !json_matches_ticker && !cik_matches_ticker {
        return Some(RawSecMatch::Failed(format!(
            "wrong-ticker provenance: raw SEC file `{source_ref}` is not bound to {canonical_ticker}"
        )));
    }
    match verify_structured_filing_content(&bytes, canonical_ticker, source_ref, obs) {
        Ok(()) => {
            if archive_on_verify {
                match archive_verified_raw_sec_file(
                    paths,
                    canonical_ticker,
                    source_ref,
                    &bytes,
                    &actual_sha,
                ) {
                    Ok(preserved_rel) => Some(RawSecMatch::Verified(Some(preserved_rel))),
                    Err(msg) => Some(RawSecMatch::Failed(msg)),
                }
            } else {
                let preserved_if_already = source_ref
                    .starts_with(PRESERVED_RAW_SEC_PREFIX)
                    .then(|| source_ref.to_owned());
                Some(RawSecMatch::Verified(preserved_if_already))
            }
        }
        Err(msg) => Some(RawSecMatch::Failed(msg)),
    }
}

fn verify_raw_file_on_disk(paths: &WorkspacePaths, rel_path: &str, expected_sha: &str) -> bool {
    if !rel_path.starts_with("data/munger/lake/raw/sec/")
        || rel_path.contains('\0')
        || rel_path.contains('\\')
    {
        return false;
    }
    let mut cursor = paths.repo_root.clone();
    for comp in Path::new(rel_path).components() {
        match comp {
            Component::Normal(part) => {
                cursor.push(part);
                let Ok(meta) = fs::symlink_metadata(&cursor) else {
                    return false;
                };
                if meta.file_type().is_symlink() {
                    return false;
                }
            }
            _ => return false,
        }
    }
    let Ok(meta) = fs::symlink_metadata(&cursor) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let Ok(bytes) = fs::read(&cursor) else {
        return false;
    };
    sha256_hex(&bytes) == expected_sha
}

fn snapshot_matches_ticker_and_sha(
    snap: &evidence_snapshot::EvidenceSnapshot,
    canonical_ticker: &str,
    expected_sha: &str,
) -> bool {
    snap.ticker.trim().eq_ignore_ascii_case(canonical_ticker)
        && (snap
            .source_sha256
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(expected_sha))
            || snap
                .content_sha256
                .trim()
                .eq_ignore_ascii_case(expected_sha)
            || snap
                .raw_sec_preserved_ref
                .as_ref()
                .is_some_and(|r| r.sha256.trim().eq_ignore_ascii_case(expected_sha)))
}

fn has_verified_snapshot_for_ticker_sha(
    paths: &WorkspacePaths,
    canonical_ticker: &str,
    expected_sha: &str,
) -> bool {
    let dir = evidence_snapshot::evidence_snapshots_dir(paths);
    let Ok(meta) = fs::symlink_metadata(&dir) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(snapshot_id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Ok((snap, _)) = evidence_snapshot::load_verified_snapshot(paths, snapshot_id)
            && snapshot_matches_ticker_and_sha(&snap, canonical_ticker, expected_sha)
        {
            return true;
        }
    }
    false
}

/// Verifies whether the primary source artifact referenced by a persisted operating challenge is
/// still present, readable, and SHA-256-intact on disk (checking protected `preserved_ref`,
/// original `evidence_ref`, or verified `EvidenceSnapshot` via Path A1 or Path A2 SHA lookup).
///
/// Returns `Err(explicit_warning)` when the referenced source file is missing or unreadable
/// after cleanup/restore so Today, Compare, and BackupStore surface a prominent missing-source
/// alert without silently erasing the historical challenge record.
pub(crate) fn verify_persisted_challenge_source(
    paths: &WorkspacePaths,
    ticker: &str,
    evidence_ref: &str,
    preserved_ref: Option<&str>,
    expected_sha256: &str,
) -> Result<(), String> {
    let canonical_ticker = ticker.trim().to_ascii_uppercase();
    let expected_sha = expected_sha256.trim().to_ascii_lowercase();
    let ev_ref = evidence_ref.trim();

    if ev_ref.starts_with("ev-") {
        if let Ok((snap, _)) = evidence_snapshot::load_verified_snapshot(paths, ev_ref)
            && snapshot_matches_ticker_and_sha(&snap, &canonical_ticker, &expected_sha)
        {
            return Ok(());
        }
    } else {
        if let Some(pres) = preserved_ref
            && verify_raw_file_on_disk(paths, pres.trim(), &expected_sha)
        {
            return Ok(());
        }
        if verify_raw_file_on_disk(paths, ev_ref, &expected_sha) {
            return Ok(());
        }
        // Fallback: check canonical preserved archive path (`<TICKER>-<sha256>.json`).
        let canonical_preserved =
            format!("{PRESERVED_RAW_SEC_PREFIX}{canonical_ticker}-{expected_sha}.json");
        if verify_raw_file_on_disk(paths, &canonical_preserved, &expected_sha) {
            return Ok(());
        }
        // Path A2 fallback: descriptive source_ref verified via ticker + SHA-256 snapshot lookup.
        if has_verified_snapshot_for_ticker_sha(paths, &canonical_ticker, &expected_sha) {
            return Ok(());
        }
    }

    let display_ref = preserved_ref.unwrap_or(ev_ref);
    let sha_prefix: String = expected_sha.chars().take(16).collect();
    Err(format!(
        "{SOURCE_EVIDENCE_MISSING_PREFIX} `{display_ref}` (sha256={sha_prefix})"
    ))
}

/// Verifies whether a persisted challenged verdict's referenced primary source is intact on disk.
pub fn verify_challenge_source_on_disk(
    paths: &WorkspacePaths,
    ticker: &str,
    record: &crate::operating_monitor::ChallengedVerdictRecord,
) -> Result<(), String> {
    let crate::operating_monitor::OperatingConditionVerdict::PremiseChallenged {
        evidence_ref,
        source_sha256,
        ..
    } = &record.verdict
    else {
        return Ok(());
    };
    verify_persisted_challenge_source(
        paths,
        ticker,
        evidence_ref,
        record.preserved_evidence_ref.as_deref(),
        source_sha256,
    )
}

/// Verifies every persisted active operating-challenge primary source across the workspace.
/// Returns `(total_active_challenges_checked, missing_source_warnings)`.
pub fn verify_all_persisted_challenge_sources(
    paths: &WorkspacePaths,
) -> Result<(usize, Vec<String>)> {
    let dir = crate::operating_monitor::reports_directory(paths)?;
    if !crate::operating_monitor::guarded(&dir, true)? {
        return Ok((0, Vec::new()));
    }
    let (mut checked, mut missing) = (0usize, Vec::new());
    for entry in fs::read_dir(&dir)?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json")
            || !crate::operating_monitor::guarded(&path, false)?
        {
            continue;
        }
        let report: crate::operating_monitor::OperatingMonitorReport = store::read_json(&path)?;
        for rec in report.active_challenges.values() {
            checked += 1;
            if let Err(warn) = verify_challenge_source_on_disk(paths, &report.ticker, rec) {
                missing.push(format!("{} ({}): {warn}", report.ticker, rec.condition_id));
            }
        }
    }
    Ok((checked, missing))
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn normalize_unit(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| match s.to_ascii_lowercase().as_str() {
            "%" | "pct" | "percent" | "percentage" => "percent".to_owned(),
            "ratio" | "decimal" | "fraction" => "ratio".to_owned(),
            other => other.to_owned(),
        })
}

fn normalize_token(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
}

/// Checks unit, denominator/basis, and definition_id comparability across `rows`.
/// Returns `Some(reason)` when the observations are NOT comparable and must downgrade to
/// `NeedsManualVerification`.
///
/// For multi-period custom metrics, explicit `unit` and `denominator`/basis are required
/// (all-`None` comparability metadata is NEVER treated as comparable).
pub(crate) fn check_series_comparability(
    metric: &OperatingMetricKind,
    rows: &[&MetricObservation],
) -> Option<String> {
    if rows.len() < 2 {
        return None;
    }
    let first = rows[0];
    let first_unit = normalize_unit(first.unit.as_deref());
    let first_denom = normalize_token(first.denominator.as_deref());
    let first_def = normalize_token(first.definition_id.as_deref());

    if matches!(metric, OperatingMetricKind::CustomDisclosedMetric { .. }) {
        if first_unit.is_none() {
            return Some(format!(
                "missing comparability unit on multi-period custom metric ({}): explicit unit is required before challenging a premise",
                first.fiscal_period
            ));
        }
        if first_denom.is_none() {
            return Some(format!(
                "missing comparability denominator/basis on multi-period custom metric ({}): explicit denominator is required before challenging a premise",
                first.fiscal_period
            ));
        }
    } else if first_unit.is_none() && first_denom.is_none() && first_def.is_none() {
        return Some(format!(
            "missing comparability metadata (unit/denominator/definition_id) on multi-period series ({}): explicit basis is required",
            first.fiscal_period
        ));
    }

    for row in &rows[1..] {
        let u = normalize_unit(row.unit.as_deref());
        if u != first_unit {
            return Some(format!(
                "non-comparable units across periods: {} uses `{}` while {} uses `{}`",
                first.fiscal_period,
                first_unit.as_deref().unwrap_or("unspecified"),
                row.fiscal_period,
                u.as_deref().unwrap_or("unspecified"),
            ));
        }
        let d = normalize_token(row.denominator.as_deref());
        if d != first_denom {
            return Some(format!(
                "non-comparable denominator/basis across periods: {} uses `{}` while {} uses `{}`",
                first.fiscal_period,
                first_denom.as_deref().unwrap_or("unspecified"),
                row.fiscal_period,
                d.as_deref().unwrap_or("unspecified"),
            ));
        }
        let def = normalize_token(row.definition_id.as_deref());
        if def != first_def {
            return Some(format!(
                "non-comparable definition_id across periods: {} uses `{}` while {} uses `{}`",
                first.fiscal_period,
                first_def.as_deref().unwrap_or("unspecified"),
                row.fiscal_period,
                def.as_deref().unwrap_or("unspecified"),
            ));
        }
    }

    None
}

#[cfg(test)]
pub(crate) fn seed_verified_evidence(
    paths: &WorkspacePaths,
    ticker: &str,
    raw_sha256: &str,
) -> Result<String> {
    let report = crate::model::MungerReport {
        schema_version: crate::calculator::REPORT_SCHEMA_VERSION,
        computed_at_ms: 1_735_689_600_000,
        ticker: ticker.to_ascii_uppercase(),
        name: format!("{ticker} Corp."),
        bucket: crate::model::Bucket::Core,
        source: crate::model::DataSource::SecEdgar,
        cik: None,
        currency: "USD".into(),
        circle: "Test".into(),
        too_hard_reason: None,
        assumptions: crate::model::ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(18),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(6),
            strike_price_override: None,
        },
        price: None,
        raw_sha256: Some(raw_sha256.to_owned()),
        latest_filing_end: Some("2024-12-31".into()),
        annual_rows: Vec::new(),
        ttm_row: None,
        latest_ytd: None,
        roic_5y_avg_pct: None,
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: None,
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: None,
        share_change_5y_pct: None,
        net_debt: None,
        net_debt_to_owner_earnings: None,
        fy_valuation: None,
        ttm_valuation: None,
        warnings: Vec::new(),
        status: crate::model::StrikeZoneStatus::Wait,
        provenance_summary: Vec::new(),
    };
    let snap = crate::evidence_snapshot::capture_evidence_snapshot(paths, &report)?;
    Ok(snap.snapshot_id)
}

#[cfg(test)]
pub(crate) fn bind_structured_disclosures(
    paths: &WorkspacePaths,
    ticker: &str,
    filename: &str,
    rows: &mut [MetricObservation],
) -> Result<()> {
    let rel = format!("data/munger/lake/raw/sec/{filename}");
    let full = paths.repo_root.join(&rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent)?;
    }
    let disclosures: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "ticker": ticker.to_ascii_uppercase(),
                "metric": r.metric,
                "fiscal_period": r.fiscal_period,
                "value": r.value.map(|v| v.normalize().to_string()),
                "unit": r.unit,
                "denominator": r.denominator,
                "definition_id": r.definition_id,
            })
        })
        .collect();
    let payload = serde_json::to_vec_pretty(&serde_json::json!({
        "ticker": ticker.to_ascii_uppercase(),
        "disclosures": disclosures,
    }))?;
    fs::write(&full, &payload)?;
    let digest = sha256_hex(&payload);
    for r in rows {
        r.source_ref = rel.clone();
        r.source_sha256 = digest.clone();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operating_monitor::{
        ComparisonOp, ConditionCheckMode, OperatingCondition, OperatingConditionVerdict,
        define_operating_condition, evaluate_operating_conditions,
    };
    use crate::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, load_valuation_history, save_valuation_plan,
    };

    const NOW_H1: u64 = 1_740_787_200_000; // 2025-03-01 UTC

    fn h1_workspace() -> Result<WorkspacePaths> {
        let root = store::atomic_temp_path(&std::env::temp_dir().join("m3-h1-provenance"));
        fs::create_dir(&root)?;
        let paths = WorkspacePaths::from_root(root);
        save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                scenarios: vec![],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    ..Default::default()
                },
                formula_description: None,
            },
        )?;
        Ok(paths)
    }

    fn define_renewal(paths: &WorkspacePaths) -> Result<OperatingMetricKind> {
        let metric = OperatingMetricKind::CustomDisclosedMetric {
            name: "member_renewal_rate".into(),
        };
        define_operating_condition(
            paths,
            OperatingCondition {
                condition_id: "renewal_2_drops".into(),
                ticker: "QHMS".into(),
                linked_judgment_version: None,
                description: "Existing-member renewal drops 2 consecutive years".into(),
                source_wording: None,
                check_mode: ConditionCheckMode::AutoCheckable,
                metric: metric.clone(),
                op: ComparisonOp::DropsConsecutivePeriods { periods: 2 },
                threshold: None,
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;
        Ok(metric)
    }

    #[test]
    fn h1_audit_repro_unstructured_comment_file_with_valid_sha_never_pauses_plan() -> Result<()> {
        let p = h1_workspace()?;
        let metric = define_renewal(&p)?;

        // Exact H1 audit repro: valid same-ticker JSON file with valid SHA-256, but NO renewal
        // disclosures inside (`{"ticker":"QHMS","comment":"no renewal data"}`).
        let rel = "data/munger/lake/raw/sec/QHMS_comment.json";
        let full = p.repo_root.join(rel);
        fs::create_dir_all(full.parent().expect("parent"))?;
        let bytes = br#"{"ticker":"QHMS","comment":"no renewal data"}"#;
        fs::write(&full, bytes)?;
        let valid_sha = sha256_hex(bytes);

        let rows = [("FY2022", 92), ("FY2023", 91), ("FY2024", 90)].map(|(period, val)| {
            MetricObservation {
                ticker: "QHMS".into(),
                metric: metric.clone(),
                fiscal_period: period.into(),
                disclosed_at_date: "2025-02-01".into(),
                value: Some(Decimal::from(val)),
                source_sha256: valid_sha.clone(),
                source_ref: rel.into(),
                filing_version: None,
                unit: Some("percent".into()),
                denominator: Some("existing_members".into()),
                definition_id: Some("same_cohort_v1".into()),
                manual_note: Some("Imported from synthetic audit file".into()),
            }
        });

        let report = evaluate_operating_conditions(&p, "QHMS", &rows, NOW_H1)?;
        assert_eq!(report.paused_plan_version, None);
        assert!(report.active_challenges.is_empty());
        assert!(matches!(
            &report.results[0].verdict,
            OperatingConditionVerdict::NeedsManualVerification { reason, .. }
                if reason.contains("unverified observation content")
                    && reason.contains("Imported from synthetic audit file")
        ));
        let history = load_valuation_history(&p, "QHMS")?.expect("plan");
        assert_eq!(history.current_version, 1);
        assert!(!history.versions[0].waiting_plan.needs_review);

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn h1_wrong_period_in_structured_file_and_all_none_comparability_never_pause_plan() -> Result<()>
    {
        let p = h1_workspace()?;
        let metric = define_renewal(&p)?;

        // 1. Structured file only discloses FY2021..FY2023, while observation claims FY2024.
        let mut wrong_period_rows =
            [("FY2022", 92), ("FY2023", 91), ("FY2024", 90)].map(|(period, val)| {
                MetricObservation {
                    ticker: "QHMS".into(),
                    metric: metric.clone(),
                    fiscal_period: period.into(),
                    disclosed_at_date: "2025-02-01".into(),
                    value: Some(Decimal::from(val)),
                    source_sha256: String::new(),
                    source_ref: String::new(),
                    filing_version: None,
                    unit: Some("percent".into()),
                    denominator: Some("existing_members".into()),
                    definition_id: Some("same_cohort_v1".into()),
                    manual_note: None,
                }
            });
        let mut file_rows = wrong_period_rows.clone();
        file_rows[2].fiscal_period = "FY2021".into();
        bind_structured_disclosures(&p, "QHMS", "QHMS_wrong_period.json", &mut file_rows)?;
        for (obs, bound) in wrong_period_rows.iter_mut().zip(file_rows.iter()) {
            obs.source_ref = bound.source_ref.clone();
            obs.source_sha256 = bound.source_sha256.clone();
        }
        let r_wrong_period = evaluate_operating_conditions(&p, "QHMS", &wrong_period_rows, NOW_H1)?;
        assert_eq!(r_wrong_period.paused_plan_version, None);
        assert!(r_wrong_period.active_challenges.is_empty());
        assert!(matches!(
            &r_wrong_period.results[0].verdict,
            OperatingConditionVerdict::NeedsManualVerification { reason, .. }
                if reason.contains("unverified observation content")
        ));

        // 2. All-None unit/denominator/definition_id on multi-period custom observations MUST NOT
        //    be treated as comparable even when structured file content matches!
        let mut none_meta_rows =
            [("FY2022", 92), ("FY2023", 91), ("FY2024", 90)].map(|(period, val)| {
                MetricObservation {
                    ticker: "QHMS".into(),
                    metric: metric.clone(),
                    fiscal_period: period.into(),
                    disclosed_at_date: "2025-02-01".into(),
                    value: Some(Decimal::from(val)),
                    source_sha256: String::new(),
                    source_ref: String::new(),
                    filing_version: None,
                    unit: None,
                    denominator: None,
                    definition_id: None,
                    manual_note: None,
                }
            });
        bind_structured_disclosures(&p, "QHMS", "QHMS_none_meta.json", &mut none_meta_rows)?;
        let r_none_meta = evaluate_operating_conditions(&p, "QHMS", &none_meta_rows, NOW_H1)?;
        assert_eq!(r_none_meta.paused_plan_version, None);
        assert!(r_none_meta.active_challenges.is_empty());
        assert!(matches!(
            &r_none_meta.results[0].verdict,
            OperatingConditionVerdict::NeedsManualVerification { reason, .. }
                if reason.contains("missing comparability unit")
        ));

        // 3. Genuine verified reconstructable series with explicit unit + denominator triggers
        //    PremiseChallenged and pauses the plan exactly once.
        let mut genuine_rows =
            [("FY2022", 92), ("FY2023", 91), ("FY2024", 90)].map(|(period, val)| {
                MetricObservation {
                    ticker: "QHMS".into(),
                    metric: metric.clone(),
                    fiscal_period: period.into(),
                    disclosed_at_date: "2025-02-01".into(),
                    value: Some(Decimal::from(val)),
                    source_sha256: String::new(),
                    source_ref: String::new(),
                    filing_version: None,
                    unit: Some("percent".into()),
                    denominator: Some("existing_members".into()),
                    definition_id: Some("same_cohort_v1".into()),
                    manual_note: None,
                }
            });
        bind_structured_disclosures(&p, "QHMS", "QHMS_genuine.json", &mut genuine_rows)?;
        for _ in 0..2 {
            let r_ok = evaluate_operating_conditions(&p, "QHMS", &genuine_rows, NOW_H1)?;
            assert_eq!(r_ok.paused_plan_version, Some(2));
            assert!(matches!(
                r_ok.results[0].verdict,
                OperatingConditionVerdict::PremiseChallenged { observed_value, .. }
                    if observed_value == Decimal::from(90)
            ));
        }
        let history = load_valuation_history(&p, "QHMS")?.expect("plan");
        assert_eq!(history.current_version, 2);
        assert!(
            history
                .versions
                .last()
                .expect("v2")
                .waiting_plan
                .needs_review
        );

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn h2_raw_cache_file_auto_archived_survives_cache_clear_and_backup_restore() -> Result<()> {
        let p = h1_workspace()?;
        let metric = define_renewal(&p)?;

        // Seed structured disclosure in the ORDINARY rebuildable cache (`lake/raw/sec/`),
        // NOT in `preserved/`.
        let mut rows = [("FY2022", 92), ("FY2023", 91), ("FY2024", 90)].map(|(period, val)| {
            MetricObservation {
                ticker: "QHMS".into(),
                metric: metric.clone(),
                fiscal_period: period.into(),
                disclosed_at_date: "2025-02-01".into(),
                value: Some(Decimal::from(val)),
                source_sha256: String::new(),
                source_ref: String::new(),
                filing_version: None,
                unit: Some("percent".into()),
                denominator: Some("existing_members".into()),
                definition_id: Some("same_cohort_v1".into()),
                manual_note: None,
            }
        });
        bind_structured_disclosures(&p, "QHMS", "QHMS_cache_renewal.json", &mut rows)?;
        let cache_file = p.repo_root.join(&rows[0].source_ref);
        assert!(cache_file.exists());

        // Evaluate -> triggers PremiseChallenged AND auto-archives into `preserved/`.
        let report = evaluate_operating_conditions(&p, "QHMS", &rows, NOW_H1)?;
        assert_eq!(report.paused_plan_version, Some(2));
        let active_rec = report
            .active_challenges
            .get("renewal_2_drops")
            .expect("active challenge persisted");
        let preserved_rel = active_rec
            .preserved_evidence_ref
            .as_deref()
            .expect("preserved_evidence_ref recorded");
        assert!(preserved_rel.starts_with(PRESERVED_RAW_SEC_PREFIX));
        assert!(p.repo_root.join(preserved_rel).exists());

        // Clear the ordinary rebuildable cache file, then backup -> verify -> restore to empty dir.
        fs::remove_file(&cache_file)?;
        assert!(!cache_file.exists());

        let backup_dir = store::atomic_temp_path(&std::env::temp_dir().join("m3-h2-backup"));
        let restore_dir = store::atomic_temp_path(&std::env::temp_dir().join("m3-h2-restore"));
        fs::create_dir_all(&restore_dir)?;
        let _ = crate::backup::create_workspace_backup(&p, &backup_dir)?;
        let _ = crate::backup::verify_workspace_backup(&backup_dir)?;
        let _ = crate::backup::restore_workspace_backup(
            &backup_dir,
            &restore_dir,
            crate::backup::RestoreMode::IntoCopy,
        )?;

        let restored = WorkspacePaths::from_root(restore_dir.clone());
        assert!(restored.repo_root.join(preserved_rel).exists());
        let (checked, missing) = verify_all_persisted_challenge_sources(&restored)?;
        assert_eq!(checked, 1);
        assert!(
            missing.is_empty(),
            "expected intact source, got {missing:?}"
        );

        let queue = crate::today_review::build_today_review_from_workspace(&restored, NOW_H1)?;
        let op_item = queue
            .pending_items
            .iter()
            .find(|i| i.category == crate::today_review::ReviewCategory::OperatingChange)
            .expect("OperatingChange preserved in restored Today queue");
        assert!(!op_item.source_evidence_missing);
        assert!(op_item.source_evidence_warning.is_none());

        let cmp = crate::today_review::load_today_evidence_comparison(&restored, op_item)?;
        assert!(!cmp.source_evidence_missing);

        let _ = fs::remove_dir_all(&p.repo_root);
        let _ = fs::remove_dir_all(&backup_dir);
        let _ = fs::remove_dir_all(&restore_dir);
        Ok(())
    }

    #[test]
    fn h2_legacy_unpreserved_missing_source_preserves_history_and_flags_alert() -> Result<()> {
        let p = h1_workspace()?;
        let metric = define_renewal(&p)?;

        // Persist a legacy/unpreserved active challenge referencing a cache file that is gone.
        let legacy_sha = "ab".repeat(32);
        let legacy_rel = "data/munger/lake/raw/sec/QHMS_legacy_deleted.json";
        let mut active = BTreeMap::new();
        let rec = crate::operating_monitor::ChallengedVerdictRecord {
            condition_id: "renewal_2_drops".into(),
            checked_at_ms: NOW_H1,
            verdict: OperatingConditionVerdict::PremiseChallenged {
                prior_assumption: "Existing-member renewal drops 2 consecutive years".into(),
                observed_value: Decimal::from(90),
                threshold: None,
                evidence_ref: legacy_rel.into(),
                source_sha256: legacy_sha,
            },
            preserved_evidence_ref: None,
        };
        active.insert("renewal_2_drops".to_owned(), rec.clone());
        let legacy_report = crate::operating_monitor::OperatingMonitorReport {
            ticker: "QHMS".into(),
            checked_at_ms: NOW_H1,
            results: vec![crate::operating_monitor::OperatingConditionResult {
                condition_id: "renewal_2_drops".into(),
                verdict: rec.verdict.clone(),
                stale_judgment_link_note: None,
                preserved_evidence_ref: None,
            }],
            paused_plan_version: Some(1),
            active_challenges: active,
            challenged_history: vec![rec],
        };
        let reports_dir = crate::operating_monitor::reports_directory(&p)?;
        fs::create_dir_all(&reports_dir)?;
        store::write_json_atomic(&reports_dir.join("QHMS.json"), &legacy_report)?;
        let _ = metric;

        let backup_dir = store::atomic_temp_path(&std::env::temp_dir().join("m3-h2-legacy-bk"));
        let restore_dir = store::atomic_temp_path(&std::env::temp_dir().join("m3-h2-legacy-rs"));
        fs::create_dir_all(&restore_dir)?;
        let _ = crate::backup::create_workspace_backup(&p, &backup_dir)?;
        let _ = crate::backup::verify_workspace_backup(&backup_dir)?;
        let _ = crate::backup::restore_workspace_backup(
            &backup_dir,
            &restore_dir,
            crate::backup::RestoreMode::IntoCopy,
        )?;

        let restored = WorkspacePaths::from_root(restore_dir.clone());
        let (checked, missing) = verify_all_persisted_challenge_sources(&restored)?;
        assert_eq!(checked, 1);
        assert_eq!(missing.len(), 1);
        assert!(missing[0].contains(SOURCE_EVIDENCE_MISSING_PREFIX));

        let queue = crate::today_review::build_today_review_from_workspace(&restored, NOW_H1)?;
        let op_item = queue
            .pending_items
            .iter()
            .find(|i| i.category == crate::today_review::ReviewCategory::OperatingChange)
            .expect("historical OperatingChange record must be preserved, never silently deleted");
        assert!(op_item.source_evidence_missing);
        assert!(
            op_item
                .source_evidence_warning
                .as_deref()
                .is_some_and(|w| w.contains(SOURCE_EVIDENCE_MISSING_PREFIX))
        );

        let cmp = crate::today_review::load_today_evidence_comparison(&restored, op_item)?;
        assert!(cmp.source_evidence_missing);
        assert!(
            cmp.evidence_gaps
                .iter()
                .any(|g| g.contains(SOURCE_EVIDENCE_MISSING_PREFIX))
        );

        let _ = fs::remove_dir_all(&p.repo_root);
        let _ = fs::remove_dir_all(&backup_dir);
        let _ = fs::remove_dir_all(&restore_dir);
        Ok(())
    }

    #[test]
    fn h2_descriptive_source_ref_backed_by_verified_snapshot_passes_disk_check() -> Result<()> {
        let p = h1_workspace()?;
        let sha = "e".repeat(64);
        let _snap_id = seed_verified_evidence(&p, "QHMS", &sha)?;

        // Path A2: descriptive source_ref (not `ev-...` and not a raw SEC path) backed by SHA-256
        // of an intact verified EvidenceSnapshot.
        verify_persisted_challenge_source(&p, "QHMS", "SEC 10-K FY2025", None, &sha)
            .map_err(|e| anyhow::anyhow!(e))?;

        let rec = crate::operating_monitor::ChallengedVerdictRecord {
            condition_id: "gross_margin_floor".into(),
            checked_at_ms: NOW_H1,
            verdict: OperatingConditionVerdict::PremiseChallenged {
                prior_assumption: "gross margin >= 35%".into(),
                observed_value: Decimal::from(31),
                threshold: Some(Decimal::from(35)),
                evidence_ref: "SEC 10-K FY2025".into(),
                source_sha256: sha,
            },
            preserved_evidence_ref: None,
        };
        let mut active = BTreeMap::new();
        active.insert("gross_margin_floor".into(), rec.clone());
        let report = crate::operating_monitor::OperatingMonitorReport {
            ticker: "QHMS".into(),
            checked_at_ms: NOW_H1,
            results: vec![],
            paused_plan_version: Some(1),
            active_challenges: active,
            challenged_history: vec![rec],
        };
        let reports_dir = crate::operating_monitor::reports_directory(&p)?;
        fs::create_dir_all(&reports_dir)?;
        store::write_json_atomic(&reports_dir.join("QHMS.json"), &report)?;

        let (checked, missing) = verify_all_persisted_challenge_sources(&p)?;
        assert_eq!(checked, 1);
        assert!(
            missing.is_empty(),
            "expected Path A2 snapshot to verify cleanly, got {missing:?}"
        );

        let _ = fs::remove_dir_all(&p.repo_root);
        Ok(())
    }
}

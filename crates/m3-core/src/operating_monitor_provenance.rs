//! Workspace provenance verification and cross-period comparability checks for `operating_monitor`.
//!
//! Ensures unverified external imports, fabricated SHA-256 digests, wrong-ticker evidence,
//! incompatible units (`percent` vs `ratio`), or changed denominators/definitions are NEVER
//! promoted to `PremiseChallenged` and NEVER pause a valuation plan.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::Result;
use sha2::{Digest, Sha256};

use crate::evidence_snapshot;
use crate::operating_monitor::{MetricObservation, OperatingMetricKind};
use crate::store::{self, WorkspacePaths};

struct VerifiedSnapshotEntry {
    ticker: String,
    source_sha256: Option<String>,
    content_sha256: String,
    preserved_sha256: Option<String>,
}

/// Pre-loaded index of cryptographically verified workspace evidence snapshots.
pub(crate) struct ProvenanceIndex {
    by_snapshot_id: BTreeMap<String, VerifiedSnapshotEntry>,
    tickers_by_sha256: BTreeMap<String, Vec<String>>,
    ciks_by_ticker: BTreeMap<String, BTreeSet<String>>,
}

impl ProvenanceIndex {
    pub(crate) fn load(paths: &WorkspacePaths) -> Result<Self> {
        let mut by_snapshot_id = BTreeMap::new();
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
                }

                by_snapshot_id.insert(
                    snap.snapshot_id,
                    VerifiedSnapshotEntry {
                        ticker,
                        source_sha256: source_sha,
                        content_sha256: content_sha,
                        preserved_sha256: preserved_sha,
                    },
                );
            }
        }

        Ok(Self {
            by_snapshot_id,
            tickers_by_sha256,
            ciks_by_ticker,
        })
    }

    pub(crate) fn verify_observation(
        &self,
        paths: &WorkspacePaths,
        ticker: &str,
        obs: &MetricObservation,
    ) -> Result<(), String> {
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

        // Path A1: Explicit evidence snapshot reference (`ev-...`).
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
            return Ok(());
        }

        // Path A2: Match against any cryptographically verified workspace evidence snapshot.
        if let Some(owners) = self.tickers_by_sha256.get(&sha) {
            if owners.iter().any(|t| t == &canonical_ticker) {
                return Ok(());
            }
            return Err(with_note(format!(
                "wrong-ticker provenance: source_sha256 belongs to {}, not {canonical_ticker}",
                owners.join(", ")
            )));
        }

        // Path B: Direct verified file under `data/munger/lake/raw/sec/`.
        let known_ciks = self.ciks_by_ticker.get(&canonical_ticker);
        if let Some(reason) =
            try_verify_raw_sec_file(paths, &canonical_ticker, known_ciks, source_ref, &sha)
        {
            return match reason {
                RawSecMatch::Verified => Ok(()),
                RawSecMatch::Failed(msg) => Err(with_note(msg)),
            };
        }

        let sha_prefix: String = sha.chars().take(16).collect();
        Err(with_note(format!(
            "unverified external observation: source_ref `{source_ref}` / source_sha256 `{sha_prefix}` does not match any verified workspace evidence snapshot or raw SEC file for {canonical_ticker}"
        )))
    }
}

enum RawSecMatch {
    Verified,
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

fn try_verify_raw_sec_file(
    paths: &WorkspacePaths,
    canonical_ticker: &str,
    known_ciks: Option<&BTreeSet<String>>,
    source_ref: &str,
    expected_sha: &str,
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
    Some(RawSecMatch::Verified)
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
pub(crate) fn check_series_comparability(
    _metric: &OperatingMetricKind,
    rows: &[&MetricObservation],
) -> Option<String> {
    if rows.len() < 2 {
        return None;
    }
    let first = rows[0];
    let first_unit = normalize_unit(first.unit.as_deref());
    let first_denom = normalize_token(first.denominator.as_deref());
    let first_def = normalize_token(first.definition_id.as_deref());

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

//! Workspace provenance verification and cross-period comparability checks for `operating_monitor`.
//!
//! Ensures unverified external imports, fabricated SHA-256 digests, wrong-ticker evidence,
//! incompatible units (`percent` vs `ratio`), or changed denominators/definitions are NEVER
//! promoted to `PremiseChallenged` and NEVER pause a valuation plan.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::Result;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};

use crate::evidence_snapshot;
use crate::operating_monitor::{MetricObservation, OperatingMetricKind};
use crate::store::WorkspacePaths;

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
}

impl ProvenanceIndex {
    pub(crate) fn load(paths: &WorkspacePaths) -> Result<Self> {
        let mut by_snapshot_id = BTreeMap::new();
        let mut tickers_by_sha256: BTreeMap<String, Vec<String>> = BTreeMap::new();

        let summaries = match evidence_snapshot::list_evidence_snapshots(paths, None) {
            Ok(list) => list,
            Err(_) => {
                return Ok(Self {
                    by_snapshot_id,
                    tickers_by_sha256,
                });
            }
        };

        for summary in summaries {
            let Ok((snap, _)) =
                evidence_snapshot::load_verified_snapshot(paths, &summary.snapshot_id)
            else {
                continue;
            };
            let ticker = snap.ticker.trim().to_ascii_uppercase();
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
                let entry = tickers_by_sha256.entry(digest.to_owned()).or_default();
                if !entry.iter().any(|t| t == &ticker) {
                    entry.push(ticker.clone());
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

        Ok(Self {
            by_snapshot_id,
            tickers_by_sha256,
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
        if let Some(reason) = try_verify_raw_sec_file(paths, &canonical_ticker, source_ref, &sha) {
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

fn try_verify_raw_sec_file(
    paths: &WorkspacePaths,
    canonical_ticker: &str,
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
    let json_matches_ticker = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| v.get("ticker").and_then(|t| t.as_str()).map(str::to_owned))
        .is_some_and(|t| t.trim().eq_ignore_ascii_case(canonical_ticker));
    if !filename_matches_ticker && !json_matches_ticker {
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

fn is_rate_like_metric(metric: &OperatingMetricKind) -> bool {
    match metric {
        OperatingMetricKind::Roic
        | OperatingMetricKind::GrossMargin
        | OperatingMetricKind::CapexToOcf
        | OperatingMetricKind::ShareCountDilutionPct => true,
        OperatingMetricKind::OwnerEarningsPerShare | OperatingMetricKind::NetDebtToEbit => false,
        OperatingMetricKind::CustomDisclosedMetric { name } => {
            let lower = name.to_ascii_lowercase();
            lower.contains("rate")
                || lower.contains("ratio")
                || lower.contains("margin")
                || lower.contains("pct")
                || lower.contains("yield")
        }
    }
}

/// Checks unit, denominator/basis, and definition_id comparability across `rows`.
/// Returns `Some(reason)` when the observations are NOT comparable and must downgrade to
/// `NeedsManualVerification`.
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

    // Even when `unit` is omitted, catch mixed percent (>1..=100) vs decimal ratio (0..=1) scales
    // on rate/ratio/margin metrics (e.g. `92` mixed with `0.91`).
    if first_unit.is_none() && is_rate_like_metric(metric) {
        let has_decimal_ratio = rows
            .iter()
            .filter_map(|r| r.value)
            .any(|v| v > Decimal::ZERO && v <= Decimal::ONE);
        let has_percent_scale = rows
            .iter()
            .filter_map(|r| r.value)
            .any(|v| v > Decimal::ONE && v <= Decimal::from(100));
        if has_decimal_ratio && has_percent_scale {
            return Some(
                "non-comparable scale across periods: mixed decimal ratio (<=1) and percent (>1) values without explicit unit"
                    .to_owned(),
            );
        }
    }

    None
}

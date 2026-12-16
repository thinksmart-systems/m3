//! Immutable primary-source excerpt bindings and evidence-gap summaries for P2 Understanding
//! sign-offs and P3 Valuation Plans (B2).
//!
//! Guarantees that opening an older confirmed judgment after newer filing periods, cache cleanup,
//! chat deletion, restart, or backup/restore still surfaces the exact primary-source paragraphs
//! and calculation evidence snapshot the owner viewed at sign-off — and carries those explicit
//! versioned bindings into P3 `ValuationPlanVersion`.

use crate::discovery_excerpts::PrimarySourceExcerpt;
use crate::domain_types::Ticker;
use crate::store::WorkspacePaths;
use crate::understanding::{self, UnderstandingVersion};
use crate::valuation_plan::OwnerWaitingPlan;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Provenance verification status for a [`BoundPrimaryExcerpt`].
///
/// Distinguishes excerpts cryptographically verified against a local primary SEC filing or
/// preserved raw SEC file (matching SHA-256 + verbatim substring) from excerpts manually entered
/// or imported by the user without a matching local primary source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExcerptVerificationStatus {
    /// Cryptographically verified against a local primary SEC filing / preserved raw SEC file
    /// (matching 64-hex SHA-256 and verbatim substring).
    VerifiedPrimarySource,
    /// Manually entered or imported excerpt without a matching local primary SEC source.
    #[default]
    HumanEnteredExcerpt,
}

/// Immutable primary-source filing excerpt captured at P2 understanding sign-off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundPrimaryExcerpt {
    pub ticker: String,
    pub filing_period: String,
    pub form_type: String,
    pub section_label: String,
    pub excerpt_text: String,
    pub surrounding_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    pub captured_at_ms: u64,
    #[serde(default)]
    pub verification_status: ExcerptVerificationStatus,
}

impl BoundPrimaryExcerpt {
    /// Converts a verified [`PrimarySourceExcerpt`] from B1 Discovery into an immutable
    /// sign-off attachment. Refuses demo-mode fixtures so demo text never leaks into real
    /// workspace judgments.
    pub fn from_primary_excerpt(ex: &PrimarySourceExcerpt, captured_at_ms: u64) -> Result<Self> {
        ensure!(
            !ex.is_demo,
            "cannot bind demo-mode excerpt for {} into a real workspace judgment",
            ex.ticker
        );
        let canonical = Ticker::parse(&ex.ticker).map_err(anyhow::Error::from)?;
        let excerpt_text = ex.excerpt_text.trim().to_owned();
        ensure!(
            !excerpt_text.is_empty(),
            "bound primary excerpt text must not be empty"
        );
        Ok(Self {
            ticker: canonical.as_str().to_owned(),
            filing_period: ex.filing_period.trim().to_owned(),
            form_type: ex.form_type.trim().to_owned(),
            section_label: ex.section_label.trim().to_owned(),
            excerpt_text,
            surrounding_context: ex.surrounding_context.trim().to_owned(),
            source_url: ex.source_url.clone().filter(|s| !s.trim().is_empty()),
            source_sha256: ex.source_sha256.clone().filter(|s| !s.trim().is_empty()),
            captured_at_ms,
            verification_status: ExcerptVerificationStatus::HumanEnteredExcerpt,
        })
    }

    /// Computes a deterministic SHA-256 digest of the verbatim `excerpt_text`.
    pub fn excerpt_sha256(&self) -> String {
        let digest = Sha256::digest(self.excerpt_text.as_bytes());
        let mut out = String::with_capacity(digest.len() * 2);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }
}

/// Compact immutable reference to a P2 [`BoundPrimaryExcerpt`] carried into a P3 valuation plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundExcerptRef {
    pub judgment_version: u64,
    pub filing_period: String,
    pub form_type: String,
    pub section_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    pub excerpt_sha256: String,
    #[serde(default)]
    pub verification_status: ExcerptVerificationStatus,
}

/// Explicit evidence presence and gap summary for an [`UnderstandingVersion`].
/// Pure-opinion judgments are allowed, but missing evidence is always surfaced explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JudgmentEvidenceSummary {
    pub has_primary_evidence: bool,
    pub excerpt_count: usize,
    #[serde(default)]
    pub verified_excerpt_count: usize,
    pub has_evidence_snapshot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_gap_note: Option<String>,
}

/// Exact historical evidence attached to a specific P2 `UnderstandingVersion`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoricalJudgmentEvidence {
    pub ticker: String,
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_snapshot_id: Option<String>,
    #[serde(default)]
    pub bound_excerpts: Vec<BoundPrimaryExcerpt>,
    pub summary: JudgmentEvidenceSummary,
}

/// Explicit versioned evidence binding carried from P2 (`UnderstandingVersion`) into P3
/// (`ValuationPlanVersion`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanBoundEvidence {
    pub linked_judgment_version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bound_excerpt_refs: Vec<BoundExcerptRef>,
    pub has_primary_evidence: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_gap_note: Option<String>,
}

const MAX_VERIFICATION_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn is_valid_nonzero_sha256(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.len() == 64
        && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
        && trimmed.bytes().any(|b| b != b'0')
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn normalize_ws(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn scan_dir_for_verified_excerpt(
    dir: &std::path::Path,
    expected_sha_lower: &str,
    normalized_excerpt: &str,
    depth: usize,
) -> bool {
    if depth > 4 {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if scan_dir_for_verified_excerpt(
                &entry.path(),
                expected_sha_lower,
                normalized_excerpt,
                depth + 1,
            ) {
                return true;
            }
            continue;
        }
        if !meta.is_file() || meta.len() > MAX_VERIFICATION_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        if sha256_hex(&bytes) != expected_sha_lower {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        if normalize_ws(&text).contains(normalized_excerpt)
            || normalize_ws(&strip_html_tags(&text)).contains(normalized_excerpt)
        {
            return true;
        }
    }
    false
}

/// Cryptographically checks whether `excerpt` matches a local primary SEC filing (under
/// `lake/raw/filings/` or `lake/raw/sec/`, including `preserved/`) by both 64-hex SHA-256 and
/// verbatim text containment. Returns [`ExcerptVerificationStatus::VerifiedPrimarySource`] only
/// when both checks pass; otherwise returns [`ExcerptVerificationStatus::HumanEnteredExcerpt`].
pub fn verify_excerpt_against_workspace(
    paths: &WorkspacePaths,
    excerpt: &BoundPrimaryExcerpt,
) -> ExcerptVerificationStatus {
    let Some(expected_sha) = excerpt
        .source_sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| is_valid_nonzero_sha256(s))
    else {
        return ExcerptVerificationStatus::HumanEnteredExcerpt;
    };
    let normalized_excerpt = normalize_ws(&excerpt.excerpt_text);
    if normalized_excerpt.is_empty() {
        return ExcerptVerificationStatus::HumanEnteredExcerpt;
    }
    let expected_lower = expected_sha.to_ascii_lowercase();
    let roots = [
        paths.lake_dir().join("raw/filings"),
        paths.lake_raw_sec_dir(),
    ];
    for root in &roots {
        if scan_dir_for_verified_excerpt(root, &expected_lower, &normalized_excerpt, 0) {
            return ExcerptVerificationStatus::VerifiedPrimarySource;
        }
    }
    ExcerptVerificationStatus::HumanEnteredExcerpt
}

/// Validates and normalizes `excerpts` before binding them to an understanding version for `ticker`.
/// Without a workspace context, excerpts default to [`ExcerptVerificationStatus::HumanEnteredExcerpt`]
/// unless verified via [`validate_bound_excerpts_in_workspace`].
pub fn validate_bound_excerpts(
    expected_ticker: &str,
    excerpts: &[BoundPrimaryExcerpt],
) -> Result<Vec<BoundPrimaryExcerpt>> {
    let canonical = Ticker::parse(expected_ticker).map_err(anyhow::Error::from)?;
    let mut out = Vec::with_capacity(excerpts.len());
    for ex in excerpts {
        let ex_ticker = Ticker::parse(&ex.ticker).map_err(anyhow::Error::from)?;
        ensure!(
            ex_ticker.as_str() == canonical.as_str(),
            "bound excerpt ticker `{}` does not match target company `{}`",
            ex_ticker.as_str(),
            canonical.as_str()
        );
        let excerpt_text = ex.excerpt_text.trim().to_owned();
        ensure!(
            !excerpt_text.is_empty(),
            "bound primary excerpt for {} must have non-empty excerpt_text",
            canonical.as_str()
        );
        out.push(BoundPrimaryExcerpt {
            ticker: canonical.as_str().to_owned(),
            filing_period: ex.filing_period.trim().to_owned(),
            form_type: ex.form_type.trim().to_owned(),
            section_label: ex.section_label.trim().to_owned(),
            excerpt_text,
            surrounding_context: ex.surrounding_context.trim().to_owned(),
            source_url: ex.source_url.clone().filter(|s| !s.trim().is_empty()),
            source_sha256: ex.source_sha256.clone().filter(|s| !s.trim().is_empty()),
            captured_at_ms: ex.captured_at_ms,
            verification_status: ExcerptVerificationStatus::HumanEnteredExcerpt,
        });
    }
    Ok(out)
}

/// Validates `excerpts` and sets each excerpt's [`ExcerptVerificationStatus`] by cryptographically
/// verifying its `source_sha256` and verbatim `excerpt_text` against local primary SEC filings in
/// `paths`.
pub fn validate_bound_excerpts_in_workspace(
    paths: &WorkspacePaths,
    expected_ticker: &str,
    excerpts: &[BoundPrimaryExcerpt],
) -> Result<Vec<BoundPrimaryExcerpt>> {
    let mut normalized = validate_bound_excerpts(expected_ticker, excerpts)?;
    for ex in &mut normalized {
        ex.verification_status = verify_excerpt_against_workspace(paths, ex);
    }
    Ok(normalized)
}

/// Computes an explicit [`JudgmentEvidenceSummary`] for an [`UnderstandingVersion`].
/// Pure-opinion judgments with neither excerpts nor a snapshot are flagged with an explicit
/// `evidence_gap_note` and `has_primary_evidence = false`.
pub fn summarize_version_evidence(ver: &UnderstandingVersion) -> JudgmentEvidenceSummary {
    let excerpt_count = ver.bound_excerpts.len();
    let verified_excerpt_count = ver
        .bound_excerpts
        .iter()
        .filter(|e| e.verification_status == ExcerptVerificationStatus::VerifiedPrimarySource)
        .count();
    let has_evidence_snapshot = ver
        .evidence_snapshot_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_primary_evidence = excerpt_count > 0 || has_evidence_snapshot;
    let evidence_gap_note = match (excerpt_count > 0, has_evidence_snapshot) {
        (true, true) => None,
        (true, false) => Some(
            "Primary-source excerpts bound, but no calculation evidence snapshot was captured at sign-off."
                .to_owned(),
        ),
        (false, true) => Some(
            "Calculation evidence snapshot bound, but no primary-source filing excerpt was attached at sign-off."
                .to_owned(),
        ),
        (false, false) => Some(
            "Pure-opinion judgment: no primary-source excerpt or calculation evidence snapshot was bound at sign-off."
                .to_owned(),
        ),
    };
    JudgmentEvidenceSummary {
        has_primary_evidence,
        excerpt_count,
        verified_excerpt_count,
        has_evidence_snapshot,
        evidence_gap_note,
    }
}

/// Loads the exact immutable evidence attached to historical P2 version `version` for `ticker`.
/// Newer versions (`v2`, `v3`, ...) never overwrite older versions' bound excerpts or snapshot IDs.
pub fn load_understanding_version_evidence(
    paths: &WorkspacePaths,
    ticker: &str,
    version: u64,
) -> Result<Option<HistoricalJudgmentEvidence>> {
    let Some(record) = understanding::load_understanding(paths, ticker)? else {
        return Ok(None);
    };
    let Some(ver) = record.history.iter().find(|v| v.version == version) else {
        return Ok(None);
    };
    let summary = summarize_version_evidence(ver);
    Ok(Some(HistoricalJudgmentEvidence {
        ticker: ver.ticker.clone(),
        version: ver.version,
        evidence_snapshot_id: ver.evidence_snapshot_id.clone(),
        bound_excerpts: ver.bound_excerpts.clone(),
        summary,
    }))
}

/// Carries explicit versioned evidence bindings from the linked P2 `UnderstandingVersion`
/// (`waiting_plan.linked_judgment_version`) into a P3 `ValuationPlanVersion`.
///
/// - Populates `waiting_plan.evidence_snapshot_id` from the linked judgment version when not
///   explicitly overridden by the caller.
/// - Returns [`PlanBoundEvidence`] containing the exact `bound_excerpt_refs` (or explicit
///   `evidence_gap_note` when the linked judgment was pure opinion).
pub fn carry_judgment_evidence_to_plan(
    paths: &WorkspacePaths,
    ticker: &str,
    waiting_plan: &mut OwnerWaitingPlan,
) -> Result<Option<PlanBoundEvidence>> {
    let Some(linked_v) = waiting_plan.linked_judgment_version else {
        return Ok(None);
    };
    let Some(hist) = load_understanding_version_evidence(paths, ticker, linked_v)? else {
        return Ok(Some(PlanBoundEvidence {
            linked_judgment_version: linked_v,
            evidence_snapshot_id: waiting_plan.evidence_snapshot_id.clone(),
            bound_excerpt_refs: Vec::new(),
            has_primary_evidence: waiting_plan.evidence_snapshot_id.is_some(),
            evidence_gap_note: Some(format!(
                "Linked understanding v{linked_v} was not found when saving valuation plan."
            )),
        }));
    };

    if waiting_plan.evidence_snapshot_id.is_none()
        && let Some(ref snap_id) = hist.evidence_snapshot_id
    {
        waiting_plan.evidence_snapshot_id = Some(snap_id.clone());
    }

    let bound_excerpt_refs: Vec<BoundExcerptRef> = hist
        .bound_excerpts
        .iter()
        .map(|ex| BoundExcerptRef {
            judgment_version: linked_v,
            filing_period: ex.filing_period.clone(),
            form_type: ex.form_type.clone(),
            section_label: ex.section_label.clone(),
            source_sha256: ex.source_sha256.clone(),
            excerpt_sha256: ex.excerpt_sha256(),
            verification_status: ex.verification_status,
        })
        .collect();

    let has_snap = waiting_plan
        .evidence_snapshot_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_primary_evidence = !bound_excerpt_refs.is_empty() || has_snap;
    let evidence_gap_note = if has_primary_evidence {
        if bound_excerpt_refs.is_empty() {
            hist.summary.evidence_gap_note
        } else if !has_snap {
            Some(
                "Carried primary-source excerpts from linked judgment, but no calculation evidence snapshot was bound."
                    .to_owned(),
            )
        } else {
            None
        }
    } else {
        hist.summary.evidence_gap_note.or_else(|| {
            Some(
                "Pure-opinion judgment linked: no primary-source excerpt or evidence snapshot was bound."
                    .to_owned(),
            )
        })
    };

    Ok(Some(PlanBoundEvidence {
        linked_judgment_version: linked_v,
        evidence_snapshot_id: waiting_plan.evidence_snapshot_id.clone(),
        bound_excerpt_refs,
        has_primary_evidence,
        evidence_gap_note,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{RestoreMode, create_workspace_backup, restore_workspace_backup};
    use crate::discovery_excerpts::{DiscoveryMode, ExcerptLookup, load_primary_source_excerpt};
    use crate::evidence_snapshot;
    use crate::lake::LakeDb;
    use crate::lake_l1::LakeFilingRow;
    use crate::model::{
        AnnualMetricRow, Bucket, DataSource, MungerReport, PriceSnapshot, StrikeZoneStatus,
        ValuationAssumptions,
    };
    use crate::storage::{self, StorageCategory};
    use crate::understanding::{
        ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
        UnderstandingLevel, confirm_understanding, confirm_understanding_with_excerpts,
    };
    use crate::valuation_plan::{
        self, OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput,
    };
    use rust_decimal::Decimal;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3_b2_evidence_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        WorkspacePaths::from_root(root)
    }

    fn sample_report(ticker: &str, cik: &str, filing_end: &str) -> MungerReport {
        MungerReport {
            schema_version: crate::calculator::REPORT_SCHEMA_VERSION,
            computed_at_ms: 1_700_000_000_000,
            ticker: ticker.to_owned(),
            name: "Costco Wholesale".to_owned(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: Some(cik.to_owned()),
            currency: "USD".to_owned(),
            circle: "Retail".to_owned(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                target_return_pct: Decimal::from(10),
                multiple_low: Decimal::from(12),
                multiple_high: Decimal::from(18),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
            price: Some(PriceSnapshot {
                schema_version: 1,
                symbol: ticker.to_owned(),
                price: Decimal::from(50),
                previous_close: None,
                currency: "USD".to_owned(),
                exchange: "NASDAQ".to_owned(),
                market_time_ms: Some(1_700_000_000_000),
                fetched_at_ms: 1_700_000_000_000,
                source_url: "https://example.test/price".to_owned(),
            }),
            raw_sha256: None,
            latest_filing_end: Some(filing_end.to_owned()),
            annual_rows: vec![AnnualMetricRow {
                label: format!("FY{}", &filing_end[..4]),
                period_end: filing_end.to_owned(),
                revenue: Decimal::from(1_000_000_i64),
                gross_profit: Decimal::from(130_000_i64),
                gross_margin_pct: Some(Decimal::new(130, 1)),
                ebit: Decimal::from(40_000_i64),
                nopat: None,
                invested_capital: None,
                roic_pct: Some(Decimal::new(240, 1)),
                roic_note: None,
                roic_total_capital_pct: None,
                ocf: Decimal::from(50_000_i64),
                capex: Decimal::from(10_000_i64),
                fcf: Decimal::from(40_000_i64),
                sbc: Some(Decimal::from(2_000_i64)),
                strict_owner_earnings: Some(Decimal::from(38_000_i64)),
                sbc_to_ocf_pct: None,
                buybacks: None,
                cash_and_st: None,
                total_debt: None,
                net_debt: None,
                equity: Decimal::from(200_000_i64),
                diluted_shares: Decimal::from(1_000_i64),
            }],
            ttm_row: None,
            latest_ytd: None,
            roic_5y_avg_pct: Some(Decimal::new(240, 1)),
            roic_5y_stddev_pct: None,
            gross_margin_5y_avg_pct: Some(Decimal::new(130, 1)),
            gross_margin_5y_stddev_pct: None,
            share_change_3y_pct: None,
            share_change_5y_pct: None,
            net_debt: Some(Decimal::ZERO),
            net_debt_to_owner_earnings: Some(Decimal::ZERO),
            fy_valuation: None,
            ttm_valuation: None,
            warnings: Vec::new(),
            status: StrikeZoneStatus::Wait,
            provenance_summary: Vec::new(),
        }
    }

    #[test]
    fn b2_v1_excerpts_and_snapshot_survive_v2_cache_cleanup_chat_deletion_and_backup_restore() {
        let paths = temp_ws("e2e_durability");
        let cik = "0000909832";

        // 1. Seed Period 1 (FY2024) cached filing + LakeDb metadata + evidence snapshot.
        let filing_dir = paths.lake_dir().join("raw/filings").join(cik);
        fs::create_dir_all(&filing_dir).unwrap();
        let v1_acc = "0000909832-24-000010";
        fs::write(
            filing_dir.join(format!("{v1_acc}.txt")),
            "FORM 10-K\n\nITEM 1. BUSINESS\nPeriod One FY2024 membership renewal reached 92.6 percent across North America with disciplined warehouse unit economics.\n",
        )
        .unwrap();
        let db = LakeDb::open(&paths).unwrap();
        db.upsert_filings(&[LakeFilingRow {
            accession_no: v1_acc.to_owned(),
            cik: cik.to_owned(),
            ticker: "COST".to_owned(),
            form: "10-K".to_owned(),
            filing_date: "2024-10-09".to_owned(),
            report_date: Some("2024-08-31".to_owned()),
            primary_document: Some("cost-2024.htm".to_owned()),
            primary_doc_description: Some("10-K".to_owned()),
            items_json: "[]".to_owned(),
            filing_url: "https://www.sec.gov/Archives/edgar/data/909832/v1/cost-2024.htm"
                .to_owned(),
            ingested_at_ms: 1_700_000_000_000,
        }])
        .unwrap();
        drop(db);

        let ExcerptLookup::Available(ex_v1_raw) = load_primary_source_excerpt(
            &paths,
            "COST",
            Some(cik),
            Some("2024-08-31"),
            DiscoveryMode::Workspace,
        )
        .unwrap() else {
            panic!("expected FY2024 excerpt");
        };
        let bound_v1 =
            BoundPrimaryExcerpt::from_primary_excerpt(&ex_v1_raw, 1_700_000_000_100).unwrap();
        let expected_v1_sha = bound_v1.source_sha256.clone();
        let expected_v1_excerpt_sha = bound_v1.excerpt_sha256();

        let snap_v1 = evidence_snapshot::capture_evidence_snapshot(
            &paths,
            &sample_report("COST", cik, "2024-08-31"),
        )
        .unwrap();

        // 2. Confirm P2 v1 with bound FY2024 excerpt + FY2024 evidence snapshot.
        let rec_v1 = confirm_understanding_with_excerpts(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "Membership fees".to_owned(),
                    ..SixQuestionNotes::default()
                },
                change_summary: "FY2024 sign-off".to_owned(),
                evidence_snapshot_id: Some(snap_v1.snapshot_id.clone()),
            },
            std::slice::from_ref(&bound_v1),
        )
        .unwrap();
        assert_eq!(rec_v1.current_version, 1);

        // 3. Even if a newer FY2025 computed report is written on disk before P3 is saved,
        //    saving P3 ValuationPlan v1 linked to P2 v1 MUST carry P2 v1's FY2024 snapshot
        //    rather than auto-capturing the newer FY2025 report!
        crate::store::write_json_atomic(
            &paths.computed_report_path("COST"),
            &sample_report("COST", cik, "2025-08-31"),
        )
        .unwrap();
        let plan_v1 = valuation_plan::save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "base".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(4)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "owner".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(45)),
                    alert_price: Some(Decimal::from(48)),
                    waiting_reason: "Wait for 45".to_owned(),
                    expires_at_ms: None,
                    linked_judgment_version: Some(1),
                    evidence_snapshot_id: None, // must be carried from P2 v1!
                    needs_review: false,
                },
                formula_description: None,
            },
        )
        .unwrap();
        assert_eq!(
            plan_v1.waiting_plan.evidence_snapshot_id.as_deref(),
            Some(snap_v1.snapshot_id.as_str())
        );
        let plan_ev = plan_v1.bound_evidence.expect("P3 carried bound_evidence");
        assert_eq!(plan_ev.linked_judgment_version, 1);
        assert!(plan_ev.has_primary_evidence);
        assert!(plan_ev.evidence_gap_note.is_none());
        assert_eq!(plan_ev.bound_excerpt_refs.len(), 1);
        assert_eq!(plan_ev.bound_excerpt_refs[0].filing_period, "2024-08-31");
        assert_eq!(
            plan_ev.bound_excerpt_refs[0].excerpt_sha256,
            expected_v1_excerpt_sha
        );

        // 4. Period 2 arrives (FY2025): confirm v2 with a completely different excerpt & snapshot.
        let snap_v2 = evidence_snapshot::capture_evidence_snapshot(
            &paths,
            &sample_report("COST", cik, "2025-08-31"),
        )
        .unwrap();
        let bound_v2 = BoundPrimaryExcerpt {
            ticker: "COST".to_owned(),
            filing_period: "2025-08-31".to_owned(),
            form_type: "10-K".to_owned(),
            section_label: "Item 1. Business".to_owned(),
            excerpt_text: "Period Two FY2025 new warehouse expansion accelerated in Asia."
                .to_owned(),
            surrounding_context: "FY2025 context".to_owned(),
            source_url: None,
            source_sha256: Some("b".repeat(64)),
            captured_at_ms: 1_750_000_000_000,
            verification_status: ExcerptVerificationStatus::HumanEnteredExcerpt,
        };
        let rec_v2 = confirm_understanding_with_excerpts(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 1,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "Membership fees + Asia clubs".to_owned(),
                    ..SixQuestionNotes::default()
                },
                change_summary: "FY2025 update".to_owned(),
                evidence_snapshot_id: Some(snap_v2.snapshot_id.clone()),
            },
            &[bound_v2],
        )
        .unwrap();
        assert_eq!(rec_v2.current_version, 2);

        // 5. Clear rebuildable caches (DuckDB + Quotes + SEC filings cache) AND delete Alan chat dir.
        let quotes_dir = paths.data_dir.join("raw");
        fs::create_dir_all(&quotes_dir).unwrap();
        fs::write(quotes_dir.join("COST.json"), b"{}").unwrap();
        let alan_sessions = paths.workbench_dir.join("alan_sessions");
        fs::create_dir_all(&alan_sessions).unwrap();
        fs::write(alan_sessions.join("chat-1.json"), b"{}").unwrap();

        storage::clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
        storage::clean_storage_category(&paths, None, StorageCategory::QuotesAndCache).unwrap();
        storage::clean_storage_category(&paths, None, StorageCategory::SecFilingsCache).unwrap();
        fs::remove_dir_all(&alan_sessions).unwrap();

        // 6. Backup -> restore to a brand-new empty directory.
        let backup_dir = temp_ws("backup_bundle").repo_root;
        let restored_root = temp_ws("restored_empty").repo_root;
        create_workspace_backup(&paths, &backup_dir).unwrap();
        restore_workspace_backup(&backup_dir, &restored_root, RestoreMode::IntoCopy).unwrap();
        let restored_paths = WorkspacePaths::from_root(restored_root.clone());

        // 7. Opening historical v1 in the restored workspace MUST still return v1's exact FY2024
        //    paragraph, SHA-256, and verifiable evidence snapshot!
        let restored_v1 = load_understanding_version_evidence(&restored_paths, "COST", 1)
            .unwrap()
            .expect("v1 historical evidence survived");
        assert_eq!(
            restored_v1.evidence_snapshot_id.as_deref(),
            Some(snap_v1.snapshot_id.as_str())
        );
        assert_eq!(restored_v1.bound_excerpts.len(), 1);
        assert_eq!(restored_v1.bound_excerpts[0].filing_period, "2024-08-31");
        assert!(
            restored_v1.bound_excerpts[0]
                .excerpt_text
                .contains("Period One FY2024 membership renewal")
        );
        assert_eq!(restored_v1.bound_excerpts[0].source_sha256, expected_v1_sha);
        assert_eq!(
            restored_v1.bound_excerpts[0].verification_status,
            ExcerptVerificationStatus::VerifiedPrimarySource
        );
        assert_eq!(restored_v1.summary.verified_excerpt_count, 1);
        assert!(restored_v1.summary.has_primary_evidence);
        assert!(restored_v1.summary.evidence_gap_note.is_none());
        evidence_snapshot::verify_evidence_snapshot(&restored_paths, &snap_v1.snapshot_id).unwrap();

        let restored_v2 = load_understanding_version_evidence(&restored_paths, "COST", 2)
            .unwrap()
            .expect("v2 historical evidence survived");
        assert_eq!(
            restored_v2.bound_excerpts[0].verification_status,
            ExcerptVerificationStatus::HumanEnteredExcerpt
        );
        assert_eq!(restored_v2.summary.verified_excerpt_count, 0);

        let _ = fs::remove_dir_all(&paths.repo_root);
        let _ = fs::remove_dir_all(&backup_dir);
        let _ = fs::remove_dir_all(&restored_root);
    }

    #[test]
    fn h4_excerpt_provenance_distinguishes_verified_primary_from_human_entered_import() {
        let paths = temp_ws("h4_provenance");
        let cik = "0000909832";
        let filing_dir = paths.lake_dir().join("raw/filings").join(cik);
        fs::create_dir_all(&filing_dir).unwrap();
        let raw_bytes = b"FORM 10-K\n\nITEM 1. BUSINESS\nVerified primary passage: membership fees represent over 70 percent of operating income.\n";
        let real_sha = sha256_hex(raw_bytes);
        fs::write(filing_dir.join("0000909832-25-000001.txt"), raw_bytes).unwrap();

        let verified_input = BoundPrimaryExcerpt {
            ticker: "COST".to_owned(),
            filing_period: "2025-08-31".to_owned(),
            form_type: "10-K".to_owned(),
            section_label: "Item 1. Business".to_owned(),
            excerpt_text: "membership fees represent over 70 percent of operating income."
                .to_owned(),
            surrounding_context: String::new(),
            source_url: Some(
                "https://www.sec.gov/Archives/edgar/data/909832/cost-2025.txt".to_owned(),
            ),
            source_sha256: Some(real_sha.clone()),
            captured_at_ms: 1_750_000_000_000,
            verification_status: ExcerptVerificationStatus::HumanEnteredExcerpt,
        };
        let tampered_text_input = BoundPrimaryExcerpt {
            excerpt_text: "Manually altered claim that is NOT in the SEC filing.".to_owned(),
            ..verified_input.clone()
        };
        let human_entered_input = BoundPrimaryExcerpt {
            source_sha256: None,
            excerpt_text: "Owner typed summary from analyst call notes.".to_owned(),
            ..verified_input.clone()
        };

        let rec = confirm_understanding_with_excerpts(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "Membership club".to_owned(),
                    ..SixQuestionNotes::default()
                },
                change_summary: "H4 provenance test".to_owned(),
                evidence_snapshot_id: None,
            },
            &[verified_input, tampered_text_input, human_entered_input],
        )
        .unwrap();

        let hist = load_understanding_version_evidence(&paths, "COST", rec.current_version)
            .unwrap()
            .expect("v1 exists");
        assert_eq!(hist.bound_excerpts.len(), 3);
        assert_eq!(
            hist.bound_excerpts[0].verification_status,
            ExcerptVerificationStatus::VerifiedPrimarySource
        );
        assert_eq!(
            hist.bound_excerpts[1].verification_status,
            ExcerptVerificationStatus::HumanEnteredExcerpt,
            "SHA match without verbatim substring must NOT be marked VerifiedPrimarySource"
        );
        assert_eq!(
            hist.bound_excerpts[2].verification_status,
            ExcerptVerificationStatus::HumanEnteredExcerpt
        );
        assert_eq!(hist.summary.excerpt_count, 3);
        assert_eq!(hist.summary.verified_excerpt_count, 1);

        let _ = fs::remove_dir_all(&paths.repo_root);
    }

    #[test]
    fn b2_pure_opinion_judgment_exposes_explicit_evidence_gap_in_p2_and_p3() {
        let paths = temp_ws("pure_opinion");
        let rec = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "MCO".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "Credit ratings toll bridge".to_owned(),
                    ..SixQuestionNotes::default()
                },
                change_summary: "Pure-opinion initial note".to_owned(),
                evidence_snapshot_id: None,
            },
        )
        .unwrap();
        let hist = load_understanding_version_evidence(&paths, "MCO", rec.current_version)
            .unwrap()
            .expect("v1 exists");
        assert!(!hist.summary.has_primary_evidence);
        assert!(
            hist.summary
                .evidence_gap_note
                .as_deref()
                .is_some_and(|n| n.contains("Pure-opinion"))
        );

        let plan = valuation_plan::save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "MCO".to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "base".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(10)),
                    multiple: Some(Decimal::from(20)),
                    assumptions_source: "owner".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(200)),
                    alert_price: None,
                    waiting_reason: "Wait for 200".to_owned(),
                    expires_at_ms: None,
                    linked_judgment_version: Some(1),
                    evidence_snapshot_id: None,
                    needs_review: false,
                },
                formula_description: None,
            },
        )
        .unwrap();
        let ev = plan.bound_evidence.expect("plan bound_evidence present");
        assert!(!ev.has_primary_evidence);
        assert!(ev.bound_excerpt_refs.is_empty());
        assert!(ev.evidence_snapshot_id.is_none());
        assert!(
            ev.evidence_gap_note
                .as_deref()
                .is_some_and(|n| n.contains("Pure-opinion"))
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
    }
}

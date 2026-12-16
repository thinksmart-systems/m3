#![deny(clippy::float_arithmetic)]
//! Deterministic auto-verification of disclosed financial metrics from verified workspace
//! [`EvidenceSnapshot`](crate::evidence_snapshot::EvidenceSnapshot) files (`B4`).
//!
//! Guarantees:
//! - Only cryptographically verified workspace snapshots (`load_verified_snapshot`) are read;
//!   corrupt or tampered snapshot files are isolated and never trusted.
//! - Currently auto-extracts `OwnerEarningsPerShare` strictly in `rust_decimal::Decimal`
//!   (`strict_owner_earnings / diluted_shares` when both are disclosed and `diluted_shares > 0`).
//! - Never substitutes proxy metrics (such as total revenue) for undisclosed custom or
//!   `ManualFilingRead` metrics; those deterministically evaluate to `NeedsManualVerification`.
//! - Preserves same-period restatements / amended disclosures separately in
//!   [`AutoCheckReport::period_disclosures`] and [`AutoCheckReport::restated_periods`] while
//!   evaluating the latest verified disclosure version per fiscal period.
//! - Re-running against identical verified snapshots, conditions, and workspace state is
//!   idempotent: no duplicate `ChallengedVerdictRecord` entries and no plan version bump.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::evidence_snapshot::{self, EvidenceFiscalPeriod, EvidenceSnapshot};
use crate::model::serde_decimal_opt;
use crate::operating_monitor::{
    self, MetricObservation, OperatingCondition, OperatingMetricKind, OperatingMonitorReport,
    Period, evaluate_operating_conditions_with_options, list_operating_conditions,
    load_latest_operating_report,
};
use crate::store::{self, WorkspacePaths};
use crate::{Ticker, understanding, valuation_plan};

/// Comparability definition ID for auto-extracted strict owner earnings per diluted share.
pub const AUTO_OE_PER_SHARE_DEFINITION_ID: &str = "strict_owner_earnings_per_diluted_share_v1";
/// Denominator basis for auto-extracted strict owner earnings per diluted share.
pub const AUTO_OE_PER_SHARE_DENOMINATOR: &str = "diluted_shares";
const AUTO_CHECK_STATE_SCHEMA_VERSION: u32 = 1;

/// One cryptographically verified period-level disclosure extracted from an `EvidenceSnapshot`.
///
/// Multiple entries may exist for the same `fiscal_period` when a later verified snapshot
/// restates or amends an earlier filing; all versions are preserved for auditability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedPeriodDisclosure {
    pub fiscal_period: String,
    pub period_end: String,
    pub snapshot_id: String,
    pub captured_at_ms: u64,
    pub source_sha256: String,
    pub metric: OperatingMetricKind,
    #[serde(default, with = "serde_decimal_opt")]
    pub value: Option<Decimal>,
    pub unit: String,
    pub denominator: String,
    pub definition_id: String,
    pub is_latest_for_period: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes_snapshot_id: Option<String>,
}

/// Summary of a fiscal period that has more than one verified disclosure version (restatement /
/// amended filing), preserving both the earliest prior version and the latest evaluated version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestatedPeriodSummary {
    pub fiscal_period: String,
    pub prior_snapshot_id: String,
    #[serde(default, with = "serde_decimal_opt")]
    pub prior_value: Option<Decimal>,
    pub latest_snapshot_id: String,
    #[serde(default, with = "serde_decimal_opt")]
    pub latest_value: Option<Decimal>,
    pub disclosure_count: usize,
}

/// Result of extracting verified `OwnerEarningsPerShare` observations from workspace snapshots.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtractedSnapshotSeries {
    pub ticker: String,
    pub verified_snapshot_ids: Vec<String>,
    pub skipped_corrupt_snapshot_ids: Vec<String>,
    pub period_disclosures: Vec<VerifiedPeriodDisclosure>,
    pub restated_periods: Vec<RestatedPeriodSummary>,
    pub evaluated_observations: Vec<MetricObservation>,
}

/// Full report returned by [`auto_check_operating_conditions_with_options`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoCheckReport {
    pub ticker: String,
    pub checked_at_ms: u64,
    pub evaluation_fingerprint: String,
    /// `true` when this exact verified snapshot set, condition list, and workspace state was
    /// already persisted by a prior real auto-check (zero duplicate challenges, zero plan bump).
    pub idempotent_noop: bool,
    pub verified_snapshot_ids: Vec<String>,
    pub skipped_corrupt_snapshot_ids: Vec<String>,
    pub period_disclosures: Vec<VerifiedPeriodDisclosure>,
    pub restated_periods: Vec<RestatedPeriodSummary>,
    pub evaluated_observations: Vec<MetricObservation>,
    pub monitor_report: OperatingMonitorReport,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AutoCheckPersistedState {
    schema_version: u32,
    ticker: String,
    last_persisted_fingerprint: String,
    last_evaluated_at_ms: u64,
    #[serde(default)]
    last_valuation_plan_version: Option<u64>,
    #[serde(default)]
    last_report_sha256: Option<String>,
    verified_snapshot_ids: Vec<String>,
    period_disclosures: Vec<VerifiedPeriodDisclosure>,
}

#[derive(Debug, Serialize)]
struct FingerprintInput<'a> {
    ticker: &'a str,
    conditions: &'a [OperatingCondition],
    period_disclosures: &'a [VerifiedPeriodDisclosure],
    evaluated_observations: &'a [MetricObservation],
    active_understanding_version: Option<u64>,
    active_understanding_eligible: bool,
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

fn is_valid_iso_date(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.len() == 10
        && trimmed
            .parse::<NaiveDate>()
            .is_ok_and(|d| d.to_string() == trimmed)
}

fn resolve_disclosed_at_date(snap: &EvidenceSnapshot) -> String {
    i64::try_from(snap.captured_at_ms)
        .ok()
        .and_then(DateTime::from_timestamp_millis)
        .map(|dt| dt.date_naive().to_string())
        .unwrap_or_else(|| "1970-01-01".to_owned())
}

fn resolve_fiscal_period(period: &EvidenceFiscalPeriod) -> Option<(Period, String)> {
    let label = period.label.trim();
    if let Ok(parsed) = Period::parse(label) {
        return Some((parsed, label.to_owned()));
    }
    let end = period.period_end.trim();
    if is_valid_iso_date(end) {
        let derived = format!("FY{}", &end[..4]);
        if let Ok(parsed) = Period::parse(&derived) {
            return Some((parsed, derived));
        }
    }
    None
}

fn resolve_source_sha256(snap: &EvidenceSnapshot) -> String {
    let valid_hex = |raw: &str| {
        let trimmed = raw.trim();
        trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
    };
    if let Some(ref preserved) = snap.raw_sec_preserved_ref
        && valid_hex(&preserved.sha256)
    {
        return preserved.sha256.trim().to_ascii_lowercase();
    }
    if let Some(ref source_sha) = snap.source_sha256
        && valid_hex(source_sha)
    {
        return source_sha.trim().to_ascii_lowercase();
    }
    snap.content_sha256.trim().to_ascii_lowercase()
}

fn resolve_unit(snap: &EvidenceSnapshot) -> String {
    let currency = snap.report_summary.currency.trim().to_ascii_lowercase();
    if currency.is_empty() {
        "usd_per_share".to_owned()
    } else {
        format!("{currency}_per_share")
    }
}

/// Scans cryptographically verified workspace `EvidenceSnapshot`s for `ticker` and extracts
/// deterministic `OwnerEarningsPerShare` (`strict_owner_earnings / diluted_shares`) observations.
///
/// Corrupt or tampered snapshot files are skipped and reported in `skipped_corrupt_snapshot_ids`.
/// Same-period restatements across multiple snapshots are preserved in `period_disclosures` and
/// summarized in `restated_periods`, while `evaluated_observations` carries the latest verified
/// disclosure per fiscal period. Equivalent financial disclosures across unrelated price/assumption
/// snapshot recaptures are deduplicated by `(source_sha256, value, unit, period_end)`.
pub fn extract_verified_owner_earnings_per_share(
    paths: &WorkspacePaths,
    ticker: &str,
) -> Result<ExtractedSnapshotSeries> {
    extract_verified_owner_earnings_per_share_as_of(paths, ticker, u64::MAX)
}

/// Point-in-time variant of [`extract_verified_owner_earnings_per_share`] that only considers
/// verified snapshots captured at or before `as_of_ms`, preventing future filings or restatements
/// from leaking into earlier as-of checks.
pub fn extract_verified_owner_earnings_per_share_as_of(
    paths: &WorkspacePaths,
    ticker: &str,
    as_of_ms: u64,
) -> Result<ExtractedSnapshotSeries> {
    let canonical_ticker = Ticker::parse(ticker)?.into_inner();
    let dir = evidence_snapshot::evidence_snapshots_dir(paths);

    let mut verified_snapshots: Vec<EvidenceSnapshot> = Vec::new();
    let mut skipped_corrupt_snapshot_ids: Vec<String> = Vec::new();

    if let Ok(meta) = fs::symlink_metadata(&dir)
        && !meta.file_type().is_symlink()
        && meta.is_dir()
        && let Ok(entries) = fs::read_dir(&dir)
    {
        let mut stems: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    return None;
                }
                path.file_stem().and_then(|s| s.to_str()).map(str::to_owned)
            })
            .collect();
        stems.sort();

        for snapshot_id in stems {
            match evidence_snapshot::load_verified_snapshot(paths, &snapshot_id) {
                Ok((snap, _)) => {
                    if snap.ticker.trim().eq_ignore_ascii_case(&canonical_ticker)
                        && snap.captured_at_ms <= as_of_ms
                    {
                        verified_snapshots.push(snap);
                    }
                }
                Err(_) => {
                    skipped_corrupt_snapshot_ids.push(snapshot_id);
                }
            }
        }
    }

    // Order chronologically so later restatements / amendments deterministically supersede earlier ones.
    verified_snapshots.sort_by(|a, b| {
        a.captured_at_ms
            .cmp(&b.captured_at_ms)
            .then_with(|| a.snapshot_id.cmp(&b.snapshot_id))
    });

    let verified_snapshot_ids: Vec<String> = verified_snapshots
        .iter()
        .map(|s| s.snapshot_id.clone())
        .collect();

    struct RawPeriodEntry {
        fiscal_period: String,
        period_end: String,
        disclosed_at_date: String,
        snapshot_id: String,
        captured_at_ms: u64,
        source_sha256: String,
        value: Option<Decimal>,
        unit: String,
    }

    let mut by_period: BTreeMap<Period, Vec<RawPeriodEntry>> = BTreeMap::new();
    for snap in &verified_snapshots {
        let source_sha256 = resolve_source_sha256(snap);
        let unit = resolve_unit(snap);
        let disclosed_at_date = resolve_disclosed_at_date(snap);
        for period in &snap.report_summary.fiscal_periods {
            let Some((parsed_period, canonical_label)) = resolve_fiscal_period(period) else {
                continue;
            };
            // Preserve calculator share-basis guards (e.g. BRK.B / diluted-vs-ending mismatch):
            // never compute a per-share figure when the share basis is rejected.
            let share_basis_rejected = snap.report_summary.share_basis_mismatched
                || !crate::calculator::guards_from_provenance(
                    &snap.ticker,
                    &snap.report_summary.provenance_summary,
                    period.diluted_shares.unwrap_or(Decimal::ZERO),
                    None,
                )
                .share_basis_valid;
            // Pure Decimal division; never substitute revenue or zero-fill missing shares.
            let value = if share_basis_rejected {
                None
            } else {
                match (period.strict_owner_earnings, period.diluted_shares) {
                    (Some(oe), Some(shares)) if shares > Decimal::ZERO => oe.checked_div(shares),
                    _ => None,
                }
            };
            let entries = by_period.entry(parsed_period).or_default();
            // Deduplicate equivalent financial disclosures independently of snapshot_id so
            // quote-only or assumption-only snapshot recaptures retain a stable evidence ref.
            if entries.iter().any(|e| {
                e.snapshot_id == snap.snapshot_id
                    || (e.source_sha256 == source_sha256
                        && e.value == value
                        && e.unit == unit
                        && e.period_end == period.period_end)
            }) {
                continue;
            }
            entries.push(RawPeriodEntry {
                fiscal_period: canonical_label,
                period_end: period.period_end.clone(),
                disclosed_at_date: disclosed_at_date.clone(),
                snapshot_id: snap.snapshot_id.clone(),
                captured_at_ms: snap.captured_at_ms,
                source_sha256: source_sha256.clone(),
                value,
                unit: unit.clone(),
            });
        }
    }

    let mut period_disclosures = Vec::new();
    let mut restated_periods = Vec::new();
    let mut evaluated_observations = Vec::new();

    for entries in by_period.values() {
        let len = entries.len();
        if len >= 2
            && let (Some(first), Some(last)) = (entries.first(), entries.last())
        {
            restated_periods.push(RestatedPeriodSummary {
                fiscal_period: last.fiscal_period.clone(),
                prior_snapshot_id: first.snapshot_id.clone(),
                prior_value: first.value,
                latest_snapshot_id: last.snapshot_id.clone(),
                latest_value: last.value,
                disclosure_count: len,
            });
        }

        let mut prev_snapshot_id: Option<String> = None;
        for (idx, entry) in entries.iter().enumerate() {
            let is_latest = idx + 1 == len;
            period_disclosures.push(VerifiedPeriodDisclosure {
                fiscal_period: entry.fiscal_period.clone(),
                period_end: entry.period_end.clone(),
                snapshot_id: entry.snapshot_id.clone(),
                captured_at_ms: entry.captured_at_ms,
                source_sha256: entry.source_sha256.clone(),
                metric: OperatingMetricKind::OwnerEarningsPerShare,
                value: entry.value,
                unit: entry.unit.clone(),
                denominator: AUTO_OE_PER_SHARE_DENOMINATOR.to_owned(),
                definition_id: AUTO_OE_PER_SHARE_DEFINITION_ID.to_owned(),
                is_latest_for_period: is_latest,
                supersedes_snapshot_id: prev_snapshot_id.clone(),
            });
            prev_snapshot_id = Some(entry.snapshot_id.clone());

            if is_latest {
                evaluated_observations.push(MetricObservation {
                    ticker: canonical_ticker.clone(),
                    metric: OperatingMetricKind::OwnerEarningsPerShare,
                    fiscal_period: entry.fiscal_period.clone(),
                    disclosed_at_date: entry.disclosed_at_date.clone(),
                    value: entry.value,
                    source_sha256: entry.source_sha256.clone(),
                    source_ref: entry.snapshot_id.clone(),
                    filing_version: Some(entry.snapshot_id.clone()),
                    unit: Some(entry.unit.clone()),
                    denominator: Some(AUTO_OE_PER_SHARE_DENOMINATOR.to_owned()),
                    definition_id: Some(AUTO_OE_PER_SHARE_DEFINITION_ID.to_owned()),
                    manual_note: None,
                });
            }
        }
    }

    Ok(ExtractedSnapshotSeries {
        ticker: canonical_ticker,
        verified_snapshot_ids,
        skipped_corrupt_snapshot_ids,
        period_disclosures,
        restated_periods,
        evaluated_observations,
    })
}

fn auto_check_state_dir(paths: &WorkspacePaths) -> Result<PathBuf> {
    let dir = operating_monitor::directory(paths)?.join("auto_check_state");
    operating_monitor::guarded(&dir, true)?;
    Ok(dir)
}

fn load_auto_check_state(
    paths: &WorkspacePaths,
    ticker: &str,
) -> Result<Option<AutoCheckPersistedState>> {
    let path = auto_check_state_dir(paths)?.join(format!("{ticker}.json"));
    if !operating_monitor::guarded(&path, false)? {
        return Ok(None);
    }
    let state: AutoCheckPersistedState = store::read_json(&path)?;
    ensure!(
        state.schema_version == AUTO_CHECK_STATE_SCHEMA_VERSION && state.ticker == ticker,
        "invalid auto-check state for {ticker}"
    );
    Ok(Some(state))
}

fn save_auto_check_state(paths: &WorkspacePaths, state: &AutoCheckPersistedState) -> Result<()> {
    let dir = operating_monitor::directory(paths)?;
    fs::create_dir_all(&dir)?;
    let lock_path = dir.join(".store.lock");
    operating_monitor::guarded(&lock_path, false)?;
    let lock = fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path)?;
    lock.lock()?;
    let state_dir = auto_check_state_dir(paths)?;
    fs::create_dir_all(&state_dir)?;
    let path = state_dir.join(format!("{}.json", state.ticker));
    operating_monitor::guarded(&path, false)?;
    store::write_json_atomic(&path, state)?;
    Ok(())
}

/// Runs deterministic auto-verification of `OwnerEarningsPerShare` from verified workspace
/// `EvidenceSnapshot`s and pauses the waiting plan if any active premise is challenged.
pub fn auto_check_operating_conditions(
    paths: &WorkspacePaths,
    ticker: &str,
    now_ms: u64,
) -> Result<AutoCheckReport> {
    auto_check_operating_conditions_with_options(paths, ticker, now_ms, true)
}

/// Runs deterministic auto-verification of `OwnerEarningsPerShare` from verified workspace
/// `EvidenceSnapshot`s. Set `pause_plan_on_challenge = false` for a read-only preview.
pub fn auto_check_operating_conditions_with_options(
    paths: &WorkspacePaths,
    ticker: &str,
    now_ms: u64,
    pause_plan_on_challenge: bool,
) -> Result<AutoCheckReport> {
    let canonical_ticker = Ticker::parse(ticker)?.into_inner();
    let extracted =
        extract_verified_owner_earnings_per_share_as_of(paths, &canonical_ticker, now_ms)?;
    let conditions = list_operating_conditions(paths, &canonical_ticker)?;
    let understanding_rec = understanding::load_understanding(paths, &canonical_ticker)?;
    let active_understanding_version = understanding_rec
        .as_ref()
        .and_then(|rec| rec.history.last().map(|v| v.version));
    let active_understanding_eligible = understanding_rec
        .as_ref()
        .is_some_and(understanding::is_owner_eligible);
    let current_plan_version = valuation_plan::load_valuation_history(paths, &canonical_ticker)?
        .map(|h| h.current_version);

    let fp_payload = serde_json::to_vec(&FingerprintInput {
        ticker: &canonical_ticker,
        conditions: &conditions,
        period_disclosures: &extracted.period_disclosures,
        evaluated_observations: &extracted.evaluated_observations,
        active_understanding_version,
        active_understanding_eligible,
    })
    .context("serialize auto-check fingerprint")?;
    let evaluation_fingerprint = sha256_hex(&fp_payload);

    if pause_plan_on_challenge
        && let Some(prior_state) = load_auto_check_state(paths, &canonical_ticker)?
        && prior_state.last_persisted_fingerprint == evaluation_fingerprint
        && prior_state.last_valuation_plan_version == current_plan_version
        && let Some(existing_report) = load_latest_operating_report(paths, &canonical_ticker)?
        && let Ok(report_bytes) = serde_json::to_vec(&existing_report)
        && prior_state.last_report_sha256.as_deref() == Some(sha256_hex(&report_bytes).as_str())
    {
        return Ok(AutoCheckReport {
            ticker: canonical_ticker,
            checked_at_ms: existing_report.checked_at_ms,
            evaluation_fingerprint,
            idempotent_noop: true,
            verified_snapshot_ids: extracted.verified_snapshot_ids,
            skipped_corrupt_snapshot_ids: extracted.skipped_corrupt_snapshot_ids,
            period_disclosures: extracted.period_disclosures,
            restated_periods: extracted.restated_periods,
            evaluated_observations: extracted.evaluated_observations,
            monitor_report: existing_report,
        });
    }

    let monitor_report = evaluate_operating_conditions_with_options(
        paths,
        &canonical_ticker,
        &extracted.evaluated_observations,
        now_ms,
        pause_plan_on_challenge,
    )?;

    if pause_plan_on_challenge {
        let post_plan_version = valuation_plan::load_valuation_history(paths, &canonical_ticker)?
            .map(|h| h.current_version);
        let report_sha256 = sha256_hex(
            &serde_json::to_vec(&monitor_report).context("serialize monitor report digest")?,
        );
        save_auto_check_state(
            paths,
            &AutoCheckPersistedState {
                schema_version: AUTO_CHECK_STATE_SCHEMA_VERSION,
                ticker: canonical_ticker.clone(),
                last_persisted_fingerprint: evaluation_fingerprint.clone(),
                last_evaluated_at_ms: now_ms,
                last_valuation_plan_version: post_plan_version,
                last_report_sha256: Some(report_sha256),
                verified_snapshot_ids: extracted.verified_snapshot_ids.clone(),
                period_disclosures: extracted.period_disclosures.clone(),
            },
        )?;
    }

    Ok(AutoCheckReport {
        ticker: canonical_ticker,
        checked_at_ms: now_ms,
        evaluation_fingerprint,
        idempotent_noop: false,
        verified_snapshot_ids: extracted.verified_snapshot_ids,
        skipped_corrupt_snapshot_ids: extracted.skipped_corrupt_snapshot_ids,
        period_disclosures: extracted.period_disclosures,
        restated_periods: extracted.restated_periods,
        evaluated_observations: extracted.evaluated_observations,
        monitor_report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        AnnualMetricRow, Bucket, DataSource, MungerReport, StrikeZoneStatus, ValuationAssumptions,
    };
    use crate::operating_monitor::{
        ComparisonOp, ConditionCheckMode, OperatingConditionVerdict, define_operating_condition,
        evaluate_operating_conditions,
    };
    use crate::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, load_valuation_history, save_valuation_plan,
    };

    const NOW_2025: u64 = 1_740_787_200_000; // 2025-03-01 UTC

    fn temp_workspace() -> Result<WorkspacePaths> {
        let root = store::atomic_temp_path(&std::env::temp_dir().join("m3-monitor-auto"));
        fs::create_dir(&root)?;
        Ok(WorkspacePaths::from_root(root))
    }

    fn annual_row(
        label: &str,
        period_end: &str,
        revenue: i64,
        strict_oe: Option<i64>,
        diluted_shares: i64,
    ) -> AnnualMetricRow {
        AnnualMetricRow {
            label: label.to_owned(),
            period_end: period_end.to_owned(),
            revenue: Decimal::from(revenue),
            gross_profit: Decimal::ZERO,
            gross_margin_pct: None,
            ebit: Decimal::ZERO,
            nopat: None,
            invested_capital: None,
            roic_pct: None,
            roic_note: None,
            roic_total_capital_pct: None,
            ocf: Decimal::ZERO,
            capex: Decimal::ZERO,
            fcf: Decimal::ZERO,
            sbc: None,
            strict_owner_earnings: strict_oe.map(Decimal::from),
            sbc_to_ocf_pct: None,
            buybacks: None,
            cash_and_st: None,
            total_debt: None,
            net_debt: None,
            equity: Decimal::ZERO,
            diluted_shares: Decimal::from(diluted_shares),
        }
    }

    fn capture_snapshot(
        paths: &WorkspacePaths,
        ticker: &str,
        raw_sha256: &str,
        rows: Vec<AnnualMetricRow>,
    ) -> Result<EvidenceSnapshot> {
        let report = MungerReport {
            schema_version: crate::calculator::REPORT_SCHEMA_VERSION,
            computed_at_ms: NOW_2025,
            ticker: ticker.to_ascii_uppercase(),
            name: format!("{ticker} Corp."),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: None,
            currency: "USD".into(),
            circle: "Test".into(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(15),
                multiple_high: Decimal::from(18),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(6),
                strike_price_override: None,
            },
            price: None,
            raw_sha256: Some(raw_sha256.to_owned()),
            latest_filing_end: rows.last().map(|r| r.period_end.clone()),
            annual_rows: rows,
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
            status: StrikeZoneStatus::Wait,
            provenance_summary: Vec::new(),
        };
        evidence_snapshot::capture_evidence_snapshot(paths, &report)
    }

    fn seed_waiting_plan(paths: &WorkspacePaths, ticker: &str) -> Result<()> {
        save_valuation_plan(
            paths,
            &SaveValuationPlanRequest {
                ticker: ticker.to_owned(),
                expected_version: 0,
                scenarios: vec![],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(39)),
                    ..Default::default()
                },
                formula_description: None,
            },
        )?;
        Ok(())
    }

    #[test]
    fn auto_verifies_owner_earnings_per_share_idempotently_and_never_substitutes_undisclosed_metrics()
    -> Result<()> {
        let p = temp_workspace()?;
        seed_waiting_plan(&p, "QHMS")?;
        let confirmed = understanding::confirm_understanding(
            &p,
            &understanding::ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                origin: understanding::JudgmentOrigin::HumanDirect,
                understanding: understanding::UnderstandingLevel::Understood,
                willing_to_own: understanding::OwnershipWillingness::Yes,
                notes: understanding::SixQuestionNotes {
                    how_it_makes_money: "Membership fees".into(),
                    why_customers_stay: "Low unit cost".into(),
                    why_competitors_cant_replace: "Scale".into(),
                    where_cash_goes: "Disciplined clubs".into(),
                    management_trust: "Aligned".into(),
                    falsification_facts: vec!["Check footnote 12 lease obligations".into()],
                    ..Default::default()
                },
                change_summary: "Confirm v1".into(),
                evidence_snapshot_id: None,
            },
        )?;
        assert_eq!(confirmed.current_version, 1);

        // Snapshot has strong revenue ($500M) but strict owner earnings / share = 250 / 100 = 2.50
        // (below threshold 3.00).
        let snap = capture_snapshot(
            &p,
            "QHMS",
            &"a1".repeat(32),
            vec![
                annual_row("FY2023", "2023-12-31", 480_000_000, Some(320), 100),
                annual_row("FY2024", "2024-12-31", 500_000_000, Some(250), 100),
            ],
        )?;
        // Also plant a corrupt snapshot file to prove corrupt snapshots are isolated & skipped.
        let corrupt_path =
            evidence_snapshot::evidence_snapshots_dir(&p).join("ev-corrupt0000000000000000.json");
        fs::write(&corrupt_path, "{not-valid-json")?;

        // 1. Auto-checkable real financial metric: OwnerEarningsPerShare < 3.00
        define_operating_condition(
            &p,
            OperatingCondition {
                condition_id: "oe_floor".into(),
                ticker: "QHMS".into(),
                linked_judgment_version: Some(1),
                description: "Conservative owner earnings per share >= 3.00".into(),
                source_wording: None,
                check_mode: ConditionCheckMode::AutoCheckable,
                metric: OperatingMetricKind::OwnerEarningsPerShare,
                op: ComparisonOp::LessThan,
                threshold: Some(Decimal::from(3)),
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;
        // 2. Undisclosed custom metric: member_renewal_rate MUST NEVER substitute total revenue.
        define_operating_condition(
            &p,
            OperatingCondition {
                condition_id: "renewal_rate".into(),
                ticker: "QHMS".into(),
                linked_judgment_version: Some(1),
                description: "Existing-member renewal rate drops 2 consecutive periods".into(),
                source_wording: None,
                check_mode: ConditionCheckMode::AutoCheckable,
                metric: OperatingMetricKind::CustomDisclosedMetric {
                    name: "member_renewal_rate".into(),
                },
                op: ComparisonOp::DropsConsecutivePeriods { periods: 2 },
                threshold: None,
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;
        // 3. Explicit ManualFilingRead condition MUST always stay NeedsManualVerification.
        define_operating_condition(
            &p,
            OperatingCondition {
                condition_id: "manual_footnote".into(),
                ticker: "QHMS".into(),
                linked_judgment_version: Some(1),
                description: "Check footnote 12 lease obligations".into(),
                source_wording: Some("Check footnote 12 lease obligations".into()),
                check_mode: ConditionCheckMode::ManualFilingRead,
                metric: OperatingMetricKind::CustomDisclosedMetric {
                    name: "lease_footnote_12".into(),
                },
                op: ComparisonOp::NoComparison,
                threshold: None,
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;

        // Preview run (--no-pause-plan) must NOT pause the plan or mark persisted state.
        let check_now = snap.captured_at_ms;
        let preview = auto_check_operating_conditions_with_options(&p, "QHMS", check_now, false)?;
        assert!(!preview.idempotent_noop);
        assert!(preview.monitor_report.paused_plan_version.is_none());
        assert_eq!(
            preview.skipped_corrupt_snapshot_ids,
            vec!["ev-corrupt0000000000000000".to_owned()]
        );
        assert_eq!(
            load_valuation_history(&p, "QHMS")?
                .context("missing plan")?
                .current_version,
            1
        );

        // First real run pauses plan v1 -> v2 and challenges `oe_floor`, while keeping
        // `renewal_rate` and `manual_footnote` at `NeedsManualVerification`.
        let first = auto_check_operating_conditions(&p, "QHMS", check_now)?;
        assert!(!first.idempotent_noop);
        assert_eq!(first.verified_snapshot_ids, vec![snap.snapshot_id.clone()]);
        assert_eq!(first.monitor_report.paused_plan_version, Some(2));
        assert_eq!(first.monitor_report.challenged_history.len(), 1);

        let by_id: BTreeMap<_, _> = first
            .monitor_report
            .results
            .iter()
            .map(|r| (r.condition_id.as_str(), &r.verdict))
            .collect();
        assert_eq!(
            by_id["oe_floor"],
            &OperatingConditionVerdict::PremiseChallenged {
                prior_assumption: "Conservative owner earnings per share >= 3.00".into(),
                observed_value: Decimal::new(25, 1), // 2.5
                threshold: Some(Decimal::from(3)),
                evidence_ref: snap.snapshot_id.clone(),
                source_sha256: "a1".repeat(32),
            }
        );
        assert!(matches!(
            by_id["renewal_rate"],
            OperatingConditionVerdict::NeedsManualVerification {
                missing_metric: OperatingMetricKind::CustomDisclosedMetric { .. },
                ..
            }
        ));
        assert!(matches!(
            by_id["manual_footnote"],
            OperatingConditionVerdict::NeedsManualVerification { .. }
        ));

        // Repeat real run against the exact same verified snapshot MUST be idempotent:
        // zero duplicate challenge records, zero plan version bump.
        let second = auto_check_operating_conditions(&p, "QHMS", check_now + 60_000)?;
        assert!(second.idempotent_noop);
        assert_eq!(second.evaluation_fingerprint, first.evaluation_fingerprint);
        assert_eq!(second.monitor_report.paused_plan_version, Some(2));
        assert_eq!(second.monitor_report.challenged_history.len(), 1);
        assert_eq!(
            load_valuation_history(&p, "QHMS")?
                .context("missing plan")?
                .current_version,
            2
        );

        // Interleaved manual `monitor check` overwrites the shared latest report; the next
        // `auto_check` MUST detect the digest mismatch instead of returning the manual report.
        let _manual = evaluate_operating_conditions(&p, "QHMS", &[], check_now + 90_000)?;
        let after_manual = auto_check_operating_conditions(&p, "QHMS", check_now + 100_000)?;
        assert!(!after_manual.idempotent_noop);
        assert!(matches!(
            after_manual.monitor_report.results[0].verdict,
            OperatingConditionVerdict::PremiseChallenged { .. }
        ));

        // Revoking judgment v1 flips active eligibility without incrementing `version`;
        // auto_check MUST invalidate the cached fingerprint and re-evaluate A1 stale links.
        understanding::revoke_understanding(
            &p,
            "QHMS",
            1,
            understanding::JudgmentOrigin::HumanDirect,
            "Premise invalidated",
        )?;
        let after_revoke = auto_check_operating_conditions(&p, "QHMS", check_now + 120_000)?;
        assert!(!after_revoke.idempotent_noop);
        assert_ne!(
            after_revoke.evaluation_fingerprint,
            first.evaluation_fingerprint
        );
        assert!(
            after_revoke
                .monitor_report
                .results
                .iter()
                .all(|r| r.stale_judgment_link_note.is_some())
        );
        assert!(after_revoke.monitor_report.active_challenges.is_empty());

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn same_period_restatement_preserves_both_versions_and_evaluates_latest() -> Result<()> {
        let p = temp_workspace()?;
        seed_waiting_plan(&p, "QHMS")?;
        define_operating_condition(
            &p,
            OperatingCondition {
                condition_id: "oe_floor".into(),
                ticker: "QHMS".into(),
                linked_judgment_version: None,
                description: "Owner earnings per share >= 3.00".into(),
                source_wording: None,
                check_mode: ConditionCheckMode::AutoCheckable,
                metric: OperatingMetricKind::OwnerEarningsPerShare,
                op: ComparisonOp::LessThan,
                threshold: Some(Decimal::from(3)),
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;

        // Original FY2024 filing: 3.40/share -> Intact.
        let orig = capture_snapshot(
            &p,
            "QHMS",
            &"b1".repeat(32),
            vec![annual_row("FY2024", "2024-12-31", 500, Some(340), 100)],
        )?;
        let run1 = auto_check_operating_conditions(&p, "QHMS", orig.captured_at_ms)?;
        assert!(matches!(
            run1.monitor_report.results[0].verdict,
            OperatingConditionVerdict::Intact { observed_value, .. } if observed_value == Decimal::new(34, 1)
        ));
        assert!(run1.restated_periods.is_empty());

        // Ensure strictly later timestamp for the amended FY2024 snapshot (2.60/share -> Challenged).
        std::thread::sleep(std::time::Duration::from_millis(5));
        let amended = capture_snapshot(
            &p,
            "QHMS",
            &"b2".repeat(32),
            vec![annual_row("FY2024", "2024-12-31", 500, Some(260), 100)],
        )?;
        assert_ne!(orig.snapshot_id, amended.snapshot_id);
        assert!(amended.captured_at_ms > orig.captured_at_ms);

        // Point-in-time as-of check at `orig.captured_at_ms` MUST NOT leak the later amendment!
        let as_of_orig =
            auto_check_operating_conditions_with_options(&p, "QHMS", orig.captured_at_ms, false)?;
        assert_eq!(as_of_orig.period_disclosures.len(), 1);
        assert!(as_of_orig.restated_periods.is_empty());
        assert!(matches!(
            as_of_orig.monitor_report.results[0].verdict,
            OperatingConditionVerdict::Intact { observed_value, .. } if observed_value == Decimal::new(34, 1)
        ));

        let run2 = auto_check_operating_conditions(&p, "QHMS", amended.captured_at_ms)?;
        assert!(!run2.idempotent_noop);
        assert_eq!(run2.period_disclosures.len(), 2);
        assert!(!run2.period_disclosures[0].is_latest_for_period);
        assert_eq!(run2.period_disclosures[0].snapshot_id, orig.snapshot_id);
        assert_eq!(run2.period_disclosures[0].value, Some(Decimal::new(34, 1)));
        assert!(run2.period_disclosures[1].is_latest_for_period);
        assert_eq!(run2.period_disclosures[1].snapshot_id, amended.snapshot_id);
        assert_eq!(
            run2.period_disclosures[1].supersedes_snapshot_id.as_deref(),
            Some(orig.snapshot_id.as_str())
        );
        assert_eq!(run2.restated_periods.len(), 1);
        assert_eq!(run2.restated_periods[0].fiscal_period, "FY2024");
        assert_eq!(
            run2.restated_periods[0].prior_value,
            Some(Decimal::new(34, 1))
        );
        assert_eq!(
            run2.restated_periods[0].latest_value,
            Some(Decimal::new(26, 1))
        );
        assert_eq!(run2.monitor_report.paused_plan_version, Some(2));
        assert!(matches!(
            run2.monitor_report.results[0].verdict,
            OperatingConditionVerdict::PremiseChallenged { observed_value, .. } if observed_value == Decimal::new(26, 1)
        ));

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn fixed_verified_fixture_proves_consecutive_drop_vs_gap_definition_change_and_missing()
    -> Result<()> {
        let p = temp_workspace()?;
        let sha = "c1".repeat(32);
        let snap = capture_snapshot(&p, "QHMS", &sha, vec![])?;
        let metric = OperatingMetricKind::CustomDisclosedMetric {
            name: "member_renewal_rate".into(),
        };
        define_operating_condition(
            &p,
            OperatingCondition {
                condition_id: "renewal_2_drops".into(),
                ticker: "QHMS".into(),
                linked_judgment_version: None,
                description: "Same-cohort existing-member renewal drops 2 consecutive years".into(),
                source_wording: None,
                check_mode: ConditionCheckMode::AutoCheckable,
                metric: metric.clone(),
                op: ComparisonOp::DropsConsecutivePeriods { periods: 2 },
                threshold: None,
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;

        let make_obs =
            |period: &str, val: Option<i64>, denom: &str, def_id: &str| -> MetricObservation {
                MetricObservation {
                    ticker: "QHMS".into(),
                    metric: metric.clone(),
                    fiscal_period: period.into(),
                    disclosed_at_date: "2025-02-01".into(),
                    value: val.map(Decimal::from),
                    source_sha256: sha.clone(),
                    source_ref: snap.snapshot_id.clone(),
                    filing_version: Some(snap.snapshot_id.clone()),
                    unit: Some("percent".into()),
                    denominator: Some(denom.into()),
                    definition_id: Some(def_id.into()),
                    manual_note: None,
                }
            };

        // 1. Contiguous 92% -> 91% -> 90% with identical unit/denominator/definition -> PremiseChallenged.
        let mut valid_drop = [
            make_obs("FY2022", Some(92), "existing_members", "same_cohort_v1"),
            make_obs("FY2023", Some(91), "existing_members", "same_cohort_v1"),
            make_obs("FY2024", Some(90), "existing_members", "same_cohort_v1"),
        ];
        crate::operating_monitor::provenance::bind_structured_disclosures(
            &p,
            "QHMS",
            "QHMS_valid_drop.json",
            &mut valid_drop,
        )?;
        let r_valid = evaluate_operating_conditions(&p, "QHMS", &valid_drop, NOW_2025)?;
        assert!(matches!(
            r_valid.results[0].verdict,
            OperatingConditionVerdict::PremiseChallenged { observed_value, .. } if observed_value == Decimal::from(90)
        ));

        // 2. Missing middle period (FY2021, FY2022, FY2024 — FY2023 omitted) -> NeedsManualVerification.
        let mut gap_series = [
            make_obs("FY2021", Some(93), "existing_members", "same_cohort_v1"),
            make_obs("FY2022", Some(92), "existing_members", "same_cohort_v1"),
            make_obs("FY2024", Some(90), "existing_members", "same_cohort_v1"),
        ];
        crate::operating_monitor::provenance::bind_structured_disclosures(
            &p,
            "QHMS",
            "QHMS_gap_series.json",
            &mut gap_series,
        )?;
        let r_gap = evaluate_operating_conditions(&p, "QHMS", &gap_series, NOW_2025)?;
        assert!(matches!(
            &r_gap.results[0].verdict,
            OperatingConditionVerdict::NeedsManualVerification { reason, .. } if reason.contains("gap")
        ));

        // 3. Changed denominator / definition across periods -> NeedsManualVerification.
        let mut changed_def = [
            make_obs("FY2022", Some(92), "existing_members", "same_cohort_v1"),
            make_obs("FY2023", Some(91), "all_members", "all_members_v2"),
            make_obs("FY2024", Some(90), "all_members", "all_members_v2"),
        ];
        crate::operating_monitor::provenance::bind_structured_disclosures(
            &p,
            "QHMS",
            "QHMS_changed_def.json",
            &mut changed_def,
        )?;
        let r_def = evaluate_operating_conditions(&p, "QHMS", &changed_def, NOW_2025)?;
        assert!(matches!(
            r_def.results[0].verdict,
            OperatingConditionVerdict::NeedsManualVerification { .. }
        ));

        // 4. Missing disclosure value (None) in comparison window -> NeedsManualVerification.
        let missing_val = [
            make_obs("FY2022", Some(92), "existing_members", "same_cohort_v1"),
            make_obs("FY2023", None, "existing_members", "same_cohort_v1"),
            make_obs("FY2024", Some(90), "existing_members", "same_cohort_v1"),
        ];
        let r_missing = evaluate_operating_conditions(&p, "QHMS", &missing_val, NOW_2025)?;
        assert!(matches!(
            r_missing.results[0].verdict,
            OperatingConditionVerdict::NeedsManualVerification { .. }
        ));

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn price_or_assumption_only_snapshot_recapture_keeps_stable_evidence_ref_and_idempotency()
    -> Result<()> {
        let p = temp_workspace()?;
        seed_waiting_plan(&p, "QHMS")?;
        define_operating_condition(
            &p,
            OperatingCondition {
                condition_id: "oe_floor".into(),
                ticker: "QHMS".into(),
                linked_judgment_version: None,
                description: "Owner earnings per share >= 3.00".into(),
                source_wording: None,
                check_mode: ConditionCheckMode::AutoCheckable,
                metric: OperatingMetricKind::OwnerEarningsPerShare,
                op: ComparisonOp::LessThan,
                threshold: Some(Decimal::from(3)),
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;

        let snap1 = capture_snapshot(
            &p,
            "QHMS",
            &"e1".repeat(32),
            vec![annual_row("FY2024", "2024-12-31", 500, Some(250), 100)],
        )?;
        let run1 = auto_check_operating_conditions(&p, "QHMS", snap1.captured_at_ms)?;
        assert!(!run1.idempotent_noop);
        assert_eq!(run1.monitor_report.paused_plan_version, Some(2));

        // Capture a second snapshot with different valuation assumptions (new snapshot_id),
        // but identical SEC `source_sha256` and identical financial metrics.
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut report2 = MungerReport {
            schema_version: crate::calculator::REPORT_SCHEMA_VERSION,
            computed_at_ms: store::now_ms(),
            ticker: "QHMS".into(),
            name: "QHMS Corp.".into(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: None,
            currency: "USD".into(),
            circle: "Test".into(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(12),
                multiple_high: Decimal::from(16),
                target_return_pct: Decimal::from(12),
                expected_growth_pct: Decimal::from(5),
                strike_price_override: None,
            },
            price: None,
            raw_sha256: Some("e1".repeat(32)),
            latest_filing_end: Some("2024-12-31".into()),
            annual_rows: vec![annual_row("FY2024", "2024-12-31", 500, Some(250), 100)],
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
            status: StrikeZoneStatus::Wait,
            provenance_summary: Vec::new(),
        };
        report2.assumptions.multiple_high = Decimal::from(20);
        let snap2 = evidence_snapshot::capture_evidence_snapshot(&p, &report2)?;
        assert_ne!(snap1.snapshot_id, snap2.snapshot_id);

        let run2 = auto_check_operating_conditions(&p, "QHMS", snap2.captured_at_ms)?;
        assert!(run2.idempotent_noop);
        assert!(run2.restated_periods.is_empty());
        assert_eq!(run2.period_disclosures.len(), 1);
        assert_eq!(run2.period_disclosures[0].snapshot_id, snap1.snapshot_id);
        assert_eq!(run2.evaluated_observations[0].source_ref, snap1.snapshot_id);

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn share_basis_guard_suppresses_per_share_earnings_for_dual_class_and_flagged_snapshots()
    -> Result<()> {
        let p = temp_workspace()?;

        // 1. Dual-class ticker BRK.B is rejected by calculator::is_share_basis_mismatched.
        define_operating_condition(
            &p,
            OperatingCondition {
                condition_id: "brk_oe".into(),
                ticker: "BRK.B".into(),
                linked_judgment_version: None,
                description: "Owner earnings per share >= 10".into(),
                source_wording: None,
                check_mode: ConditionCheckMode::AutoCheckable,
                metric: OperatingMetricKind::OwnerEarningsPerShare,
                op: ComparisonOp::LessThan,
                threshold: Some(Decimal::from(10)),
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;
        let brk_snap = capture_snapshot(
            &p,
            "BRK.B",
            &"f1".repeat(32),
            vec![annual_row("FY2024", "2024-12-31", 1000, Some(500), 100)],
        )?;
        assert!(brk_snap.report_summary.share_basis_mismatched);
        let brk_check = auto_check_operating_conditions(&p, "BRK.B", brk_snap.captured_at_ms)?;
        assert_eq!(brk_check.evaluated_observations[0].value, None);
        assert!(matches!(
            brk_check.monitor_report.results[0].verdict,
            OperatingConditionVerdict::NeedsManualVerification { .. }
        ));

        // 2. Ordinary ticker with SHARE_BASIS_MISMATCH warning (e.g. ending-vs-diluted mismatch)
        // must also emit value = None and stay NeedsManualVerification.
        define_operating_condition(
            &p,
            OperatingCondition {
                condition_id: "qhms_oe".into(),
                ticker: "QHMS".into(),
                linked_judgment_version: None,
                description: "Owner earnings per share >= 3".into(),
                source_wording: None,
                check_mode: ConditionCheckMode::AutoCheckable,
                metric: OperatingMetricKind::OwnerEarningsPerShare,
                op: ComparisonOp::LessThan,
                threshold: Some(Decimal::from(3)),
                disclosed_required: true,
                created_at_ms: 0,
            },
        )?;
        let flagged_report = MungerReport {
            schema_version: crate::calculator::REPORT_SCHEMA_VERSION,
            computed_at_ms: store::now_ms(),
            ticker: "QHMS".into(),
            name: "QHMS Corp.".into(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: None,
            currency: "USD".into(),
            circle: "Test".into(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(15),
                multiple_high: Decimal::from(18),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(6),
                strike_price_override: None,
            },
            price: None,
            raw_sha256: Some("f2".repeat(32)),
            latest_filing_end: Some("2024-12-31".into()),
            annual_rows: vec![annual_row("FY2024", "2024-12-31", 500, Some(200), 100)],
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
            warnings: vec![crate::model::WarningFlag {
                code: "SHARE_BASIS_MISMATCH".into(),
                severity: crate::model::WarningSeverity::Red,
                title: "Share basis mismatch".into(),
                detail: "Diluted shares differ from ending shares by >10x".into(),
            }],
            status: StrikeZoneStatus::Wait,
            provenance_summary: Vec::new(),
        };
        let flagged_snap = evidence_snapshot::capture_evidence_snapshot(&p, &flagged_report)?;
        assert!(flagged_snap.report_summary.share_basis_mismatched);
        let flagged_check =
            auto_check_operating_conditions(&p, "QHMS", flagged_snap.captured_at_ms)?;
        assert_eq!(flagged_check.evaluated_observations[0].value, None);
        assert!(matches!(
            flagged_check.monitor_report.results[0].verdict,
            OperatingConditionVerdict::NeedsManualVerification { .. }
        ));

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}

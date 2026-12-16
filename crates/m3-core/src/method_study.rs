#![deny(clippy::float_arithmetic)]
//! Point-in-time research only. Neither screen reads owner state or uses outcome labels.

pub use crate::method_study_cases::*;
use crate::{
    Cik, Ticker, WorkspacePaths, calculator, edgar, evidence_snapshot,
    model::{
        AnnualMetricRow, Bucket, CompanyEntry, DataSource, MungerReport, serde_decimal,
        serde_decimal_opt,
    },
    store, update,
};
use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[path = "method_study_coverage.rs"]
mod coverage;
#[path = "method_study_holdout.rs"]
mod holdout;

fn date(s: &str) -> Result<()> {
    ensure!(
        s.len() == 10 && s.parse::<NaiveDate>().is_ok_and(|d| d.to_string() == s),
        "invalid YYYY-MM-DD: {s}"
    );
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DateWindow {
    pub start_date: String,
    pub end_date: String,
}

impl DateWindow {
    pub(crate) fn contains(&self, day: &str) -> bool {
        self.start_date.as_str() <= day && day <= self.end_date.as_str()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenerRule {
    #[serde(default, with = "serde_decimal_opt")]
    pub min_avg_5y_roic: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub min_incremental_roic: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub min_owner_earnings_per_share: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub max_net_debt_to_ebit: Option<Decimal>,
}

impl ScreenerRule {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.min_avg_5y_roic
                .or(self.min_incremental_roic)
                .or(self.min_owner_earnings_per_share)
                .or(self.max_net_debt_to_ebit)
                .is_some(),
            "empty screen"
        );
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum FailureCriteria {
    #[serde(rename = "no_fewer_errors")]
    TotalErrors,
    #[serde(rename = "no_fewer_misses")]
    Misses,
    #[serde(rename = "no_fewer_false_positives")]
    FalsePositives,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverageEvidence {
    #[serde(default)]
    pub source_ref: String,
    #[serde(default)]
    pub sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodStudyRegistration {
    pub study_id: String,
    pub question: String,
    pub hypothesis_to_falsify: String,
    pub baseline_rule: ScreenerRule,
    pub variant_rule: ScreenerRule,
    pub failure_criteria: FailureCriteria,
    #[serde(with = "serde_decimal")]
    pub good_roic: Decimal,
    pub date_window: DateWindow,
    pub holdout_window: DateWindow,
    #[serde(default)]
    pub universe_evidence: Option<CoverageEvidence>,
    #[serde(default)]
    pub delisted_evidence: Option<CoverageEvidence>,
    pub scope_limitations: Vec<String>,
    pub created_at_ms: u64,
}

impl MethodStudyRegistration {
    fn coverage_limits(&self, paths: &WorkspacePaths) -> Vec<String> {
        let mut limits = self.scope_limitations.clone();
        for (kind, evidence) in [
            ("point-in-time universe roster", &self.universe_evidence),
            ("delisted companies", &self.delisted_evidence),
        ] {
            if !evidence.as_ref().is_some_and(|e| e.verified(paths)) {
                let reason = format!("missing or invalid {kind} evidence (source_ref and SHA-256)");
                if !limits.contains(&reason) {
                    limits.push(reason);
                }
            }
        }
        limits
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatingOutcome {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_snapshot_id: Option<String>,
    pub observed_at_date: String,
    #[serde(with = "serde_decimal")]
    pub roic: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointInTimeObservation<O = OperatingOutcome> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_snapshot_id: Option<String>,
    pub ticker: Ticker,
    #[serde(default)]
    pub eligible_for_personal_portfolio: bool,
    pub fiscal_period: String,
    pub disclosed_at_date: String,
    pub revision: u32,
    pub delisted_at_date: Option<String>,
    #[serde(default, with = "serde_decimal_opt")]
    pub avg_5y_roic: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub incremental_roic: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub owner_earnings_per_share: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub net_debt_to_ebit: Option<Decimal>,
    pub subsequent_operating_outcome: Option<O>,
}

/// Produced only from verified evidence, never from caller-supplied hashes or tag names.
#[derive(Debug, Serialize, Deserialize)]
pub struct FilingProvenance {
    pub cik: Cik,
    pub period_end: String,
    pub filed: String,
    pub source_sha256: String,
    pub xbrl_tags: Vec<String>,
    pub calculation_record_sha256: String,
    pub calculator_version: String,
}

fn verified_filing(
    paths: &WorkspacePaths,
    id: &str,
    ticker: &Ticker,
    filed: &str,
) -> Result<(FilingProvenance, MungerReport)> {
    #[derive(Deserialize)]
    struct Issuer<'a> {
        #[serde(borrow)]
        cik: &'a serde_json::value::RawValue,
    }
    let (snapshot, source) = evidence_snapshot::load_verified_snapshot(paths, id)?;
    ensure!(
        snapshot.snapshot_id == id && snapshot.ticker == ticker.as_str(),
        "wrong evidence snapshot or ticker"
    );
    let raw = source.context("snapshot has no preserved SEC source")?;
    let issuer: Issuer<'_> = serde_json::from_slice(&raw)?;
    let cik = Cik::parse(issuer.cik.get().trim_matches('"'))?;
    ensure!(
        snapshot.cik.as_deref() == Some(cik.as_str()),
        "SEC issuer mismatch"
    );
    let facts = edgar::parse_companyfacts_bytes(
        &raw,
        ticker.as_str(),
        cik.as_str(),
        snapshot.source_url.as_deref().unwrap_or_default(),
        snapshot.captured_at_ms,
    )?;
    ensure!(
        snapshot.source_sha256.as_ref() == Some(&facts.raw_sha256),
        "SEC source SHA-256 mismatch"
    );
    let latest = facts.annuals.last().context("missing annual filing")?;
    date(&latest.period_end)?;
    ensure!(
        latest.period_end.as_str() <= filed,
        "filing precedes period end"
    );
    let summary = &snapshot.report_summary;
    ensure!(
        summary.provenance_summary == latest.provenance,
        "snapshot XBRL provenance mismatch"
    );
    ensure!(
        latest
            .provenance
            .iter()
            .filter_map(|p| p.filed.as_deref())
            .max()
            == Some(filed),
        "disclosure date does not match annual filing"
    );
    let mut tags = std::collections::BTreeSet::new();
    for p in facts
        .annuals
        .iter()
        .rev()
        .take(5)
        .flat_map(|year| &year.provenance)
    {
        if matches!(p.source_tag.as_str(), "absent" | "fallback_ebit") {
            continue;
        }
        let day = p.filed.as_deref().context("undated XBRL fact")?;
        date(day)?;
        ensure!(day <= filed, "later XBRL correction in filing evidence");
        tags.insert(p.source_tag.clone());
    }
    ensure!(!tags.is_empty(), "missing XBRL tags");
    let company = CompanyEntry {
        ticker: snapshot.ticker,
        name: snapshot.company_name,
        cik: snapshot.cik,
        bucket: Bucket::Watch,
        source: DataSource::SecEdgar,
        currency: summary.currency.clone(),
        circle: String::new(),
        too_hard_reason: None,
        assumptions: summary.assumptions.clone(),
    };
    let mut report =
        calculator::build_report(&company, Some(&facts), None, snapshot.captured_at_ms);
    let replay = evidence_snapshot::summarize_report(&report);
    ensure!(
        summary.fiscal_periods == replay.fiscal_periods
            && summary.roic_5y_avg_pct == replay.roic_5y_avg_pct,
        "snapshot annual calculation mismatch"
    );
    // Journal snapshots may suppress per-share valuation. Never restore it by replay.
    if let Some(fy) = &summary.fy_valuation {
        ensure!(
            fy.period_end == latest.period_end
                && fy.owner_earnings_per_share
                    == report
                        .fy_valuation
                        .as_ref()
                        .and_then(|v| v.owner_earnings_per_share),
            "snapshot owner earnings mismatch"
        );
    } else {
        report.fy_valuation = None;
    }
    Ok((
        FilingProvenance {
            cik,
            period_end: latest.period_end.clone(),
            filed: filed.into(),
            source_sha256: facts.raw_sha256,
            xbrl_tags: tags.into_iter().collect(),
            calculation_record_sha256: snapshot.content_sha256,
            calculator_version: snapshot.calculator_version,
        },
        report,
    ))
}

fn incremental_roic(rows: &[AnnualMetricRow]) -> Option<Decimal> {
    let [prior, latest] = rows.last_chunk::<2>()?;
    let days = edgar::parse_date_days(&latest.period_end).ok()?
        - edgar::parse_date_days(&prior.period_end).ok()?;
    let capital = latest
        .invested_capital?
        .checked_sub(prior.invested_capital?)?;
    if !(300..=430).contains(&days) || capital <= Decimal::ZERO {
        return None;
    }
    latest
        .nopat?
        .checked_sub(prior.nopat?)?
        .checked_div(capital)?
        .checked_mul(Decimal::ONE_HUNDRED)
}

fn verify_observation(
    paths: &WorkspacePaths,
    row: &PointInTimeObservation,
    sources: &mut BTreeMap<String, FilingProvenance>,
    limits: &mut Vec<String>,
) -> Result<()> {
    let key = format!("{}/{}", row.ticker, row.fiscal_period);
    if let Some(id) = &row.evidence_snapshot_id {
        let (source, report) = verified_filing(paths, id, &row.ticker, &row.disclosed_at_date)?;
        let annual = report
            .annual_rows
            .last()
            .context("missing annual calculation")?;
        ensure!(row.fiscal_period == annual.label, "fiscal period mismatch");
        let oe = report
            .fy_valuation
            .as_ref()
            .and_then(|v| v.owner_earnings_per_share);
        let leverage = annual
            .net_debt
            .and_then(|debt| debt.checked_div(annual.ebit));
        for (metric, value, expected) in [
            ("avg_5y_roic", row.avg_5y_roic, report.roic_5y_avg_pct),
            (
                "incremental_roic",
                row.incremental_roic,
                incremental_roic(&report.annual_rows),
            ),
            ("owner_earnings_per_share", row.owner_earnings_per_share, oe),
            ("net_debt_to_ebit", row.net_debt_to_ebit, leverage),
        ] {
            ensure!(
                value.is_none() || value == expected,
                "{metric} differs from verified calculation"
            );
        }
        sources.insert(id.clone(), source);
    } else {
        limits.push(format!("{key}: missing filing evidence_snapshot_id"));
    }
    if let Some(outcome) = &row.subsequent_operating_outcome {
        let Some(id) = &outcome.evidence_snapshot_id else {
            limits.push(format!("{key}: missing outcome evidence_snapshot_id"));
            return Ok(());
        };
        let (source, report) = verified_filing(paths, id, &row.ticker, &outcome.observed_at_date)?;
        if let Some(prior) = row
            .evidence_snapshot_id
            .as_ref()
            .and_then(|id| sources.get(id))
        {
            ensure!(
                prior.cik == source.cik && prior.period_end < source.period_end,
                "outcome must be a later fiscal period for the same issuer"
            );
        }
        ensure!(
            report.annual_rows.last().and_then(|r| r.roic_pct) == Some(outcome.roic),
            "subsequent ROIC differs from verified calculation"
        );
        sources.insert(id.clone(), source);
    }
    Ok(())
}

/// One filing per company and period. Same-day corrections are ordered by revision.
pub fn select_point_in_time_observations<'a>(
    observations: &'a [PointInTimeObservation],
    as_of_date: &str,
) -> Result<Vec<&'a PointInTimeObservation>> {
    select(observations, as_of_date)
}

fn select<'a, O>(
    observations: &'a [PointInTimeObservation<O>],
    as_of_date: &str,
) -> Result<Vec<&'a PointInTimeObservation<O>>> {
    fn rank<O>(o: &PointInTimeObservation<O>) -> (&str, u32) {
        (&o.disclosed_at_date, o.revision)
    }
    date(as_of_date)?;
    let mut latest: BTreeMap<_, &PointInTimeObservation<O>> = BTreeMap::new();
    let mut seen = std::collections::HashSet::new();
    for row in observations {
        date(&row.disclosed_at_date)?;
        if row.disclosed_at_date.as_str() > as_of_date {
            continue;
        }
        ensure!(!row.fiscal_period.trim().is_empty(), "blank fiscal period");
        let key = (&row.ticker, &row.fiscal_period);
        ensure!(
            !row.eligible_for_personal_portfolio,
            "research samples cannot grant eligibility"
        );
        ensure!(
            seen.insert((key, rank(row))),
            "ambiguous filing for {:?}",
            key
        );
        if latest
            .get(&key)
            .is_some_and(|previous| rank(row) < rank(previous))
        {
            continue;
        }
        latest.insert(key, row);
    }
    Ok(latest.into_values().collect())
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperimentOutcome {
    Supported,
    Falsified,
    #[default]
    InconclusiveDataLimited,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ByRule {
    pub baseline: Vec<String>,
    pub variant: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct OperatingSummary {
    pub good: usize,
    pub weak: usize,
    pub unknown: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodStudyRun {
    #[serde(default)]
    pub discipline: RunDiscipline,
    pub recorded_at_ms: u64,
    pub code_version: String,
    pub as_of_date: String,
    pub input_sha256: String,
    pub variant_rule: ScreenerRule,
    pub observations: Vec<PointInTimeObservation>,
    /// Verified sources for both screen inputs and later labels, keyed by snapshot ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub observation_provenance: BTreeMap<String, FilingProvenance>,
    pub eligible_for_personal_portfolio: bool,
    pub found_by_both: Vec<String>,
    pub found_only_by_baseline: Vec<String>,
    pub found_only_by_variant: Vec<String>,
    pub missed_good_businesses: ByRule,
    pub false_positives: ByRule,
    pub delisted_included: Vec<String>,
    pub operating_outcome_summary: OperatingSummary,
    pub scope_limited: bool,
    pub scope_limitations: Vec<String>,
    pub inspected_holdout_this_run: bool,
    pub holdout_inspected: bool,
    pub experiment_outcome: ExperimentOutcome,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunDiscipline {
    #[default]
    Exploratory,
    IndependentHoldout,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MethodStudy {
    pub registration: MethodStudyRegistration,
    pub holdout_inspected: bool,
    pub holdout_inspected_at_ms: Option<u64>,
    pub runs: Vec<MethodStudyRun>,
}

fn compare(reg: &MethodStudyRegistration, run: &mut MethodStudyRun) -> Result<()> {
    let summary = &mut run.operating_outcome_summary;
    let misses = &mut run.missed_good_businesses;
    let false_hits = &mut run.false_positives;
    if run.observations.is_empty() {
        run.scope_limitations.push("no visible filings".into());
    }
    for row in &run.observations {
        let id = format!("{}/{}", row.ticker, row.fiscal_period);
        if let Some(day) = &row.delisted_at_date {
            date(day)?;
            run.delisted_included.push(id.clone());
        }
        let baseline = reg.baseline_rule.matches(row);
        let variant = run.variant_rule.matches(row);
        match (baseline, variant) {
            (Some(true), Some(true)) => run.found_by_both.push(id.clone()),
            (Some(true), Some(false)) => run.found_only_by_baseline.push(id.clone()),
            (Some(false), Some(true)) => run.found_only_by_variant.push(id.clone()),
            (Some(false), Some(false)) => (),
            _ => run
                .scope_limitations
                .push(format!("{id}: missing screen metric")),
        }
        let Some(outcome) = &row.subsequent_operating_outcome else {
            summary.unknown += 1;
            continue;
        };
        date(&outcome.observed_at_date)?;
        ensure!(
            outcome.observed_at_date > run.as_of_date,
            "{id}: outcome must follow as-of"
        );
        let good = outcome.roic >= reg.good_roic;
        if good {
            summary.good += 1;
        } else {
            summary.weak += 1;
        }
        for (hit, missed, false_hit) in [
            (baseline, &mut misses.baseline, &mut false_hits.baseline),
            (variant, &mut misses.variant, &mut false_hits.variant),
        ] {
            match (good, hit) {
                (true, Some(false)) => missed.push(id.clone()),
                (false, Some(true)) => false_hit.push(id.clone()),
                _ => (),
            }
        }
    }
    if summary.unknown > 0 {
        run.scope_limitations
            .push("missing subsequent operating results".into());
    }
    run.scope_limited = !run.scope_limitations.is_empty();
    let errors = |missed, false_hits| match reg.failure_criteria {
        FailureCriteria::TotalErrors => missed + false_hits,
        FailureCriteria::Misses => missed,
        FailureCriteria::FalsePositives => false_hits,
    };
    let baseline = errors(misses.baseline.len(), false_hits.baseline.len());
    let variant = errors(misses.variant.len(), false_hits.variant.len());
    run.experiment_outcome = if run.scope_limited {
        ExperimentOutcome::InconclusiveDataLimited
    } else if variant >= baseline {
        ExperimentOutcome::Falsified
    } else {
        ExperimentOutcome::Supported
    };
    Ok(())
}

fn guarded(path: &Path, directory: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(
                if directory { m.is_dir() } else { m.is_file() },
                "refusing symlink or unexpected path type: {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn directory(paths: &WorkspacePaths) -> Result<PathBuf> {
    guarded(&paths.workbench_dir, true)?;
    let dir = paths.workbench_dir.join("method_studies");
    guarded(&dir, true)?;
    Ok(dir)
}

fn study_path(paths: &WorkspacePaths, id: &str) -> Result<PathBuf> {
    ensure!(
        !id.eq_ignore_ascii_case(holdout::LEDGER_ID)
            && (1..=96).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "invalid study id"
    );
    Ok(directory(paths)?.join(format!("{id}.json")))
}

// Keep the file alive through read, append and atomic replacement.
fn write_lock(paths: &WorkspacePaths) -> Result<fs::File> {
    let dir = directory(paths)?;
    fs::create_dir_all(&dir)?;
    let path = dir.join(".method_studies.lock");
    guarded(&path, false)?;
    let file = fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

pub fn register_study(
    paths: &WorkspacePaths,
    mut reg: MethodStudyRegistration,
    complete_universe: bool,
    complete_delisted: bool,
) -> Result<MethodStudy> {
    let path = study_path(paths, &reg.study_id)?;
    ensure!(
        !reg.question.trim().is_empty() && !reg.hypothesis_to_falsify.trim().is_empty(),
        "question and hypothesis required"
    );
    reg.baseline_rule.validate()?;
    reg.variant_rule.validate()?;
    for w in [&reg.date_window, &reg.holdout_window] {
        date(&w.start_date)?;
        date(&w.end_date)?;
        ensure!(w.start_date <= w.end_date, "reversed date window");
    }
    let (window, holdout) = (&reg.date_window, &reg.holdout_window);
    ensure!(
        window.start_date < holdout.start_date
            && (window.end_date < holdout.start_date || window.end_date == holdout.end_date),
        "holdout must follow the study window or form its final segment"
    );
    if !complete_universe {
        reg.scope_limitations
            .push("incomplete historical universe coverage".into());
    }
    if !complete_delisted {
        reg.scope_limitations
            .push("incomplete delisted company coverage".into());
    }
    let _lock = write_lock(paths)?;
    ensure!(!guarded(&path, false)?, "study already registered");
    reg.scope_limitations = reg.coverage_limits(paths);
    let prior = holdout::Ledger::load(paths)?.first_access(&reg)?;
    reg.created_at_ms = store::now_ms();
    let study = MethodStudy {
        registration: reg,
        holdout_inspected: prior.is_some(),
        holdout_inspected_at_ms: prior,
        runs: vec![],
    };
    store::write_json_atomic(&path, &study)?;
    Ok(study)
}

pub fn load_study(paths: &WorkspacePaths, id: &str) -> Result<MethodStudy> {
    let _lock = write_lock(paths)?;
    read_study(paths, id, &holdout::Ledger::load(paths)?)
}

fn read_study(paths: &WorkspacePaths, id: &str, ledger: &holdout::Ledger) -> Result<MethodStudy> {
    let path = study_path(paths, id)?;
    ensure!(guarded(&path, false)?, "unknown study {id}");
    let mut study: MethodStudy = store::read_json(&path)?;
    ensure!(study.registration.study_id == id, "study id mismatch");
    let prior = ledger.first_access(&study.registration)?;
    let legacy = ledger.legacy_first(&study.registration)?;
    let mut viewed = false;
    let mut local_first = None;
    for run in &study.runs {
        if run.inspected_holdout_this_run {
            local_first.get_or_insert(run.recorded_at_ms);
        }
        if run.discipline == RunDiscipline::IndependentHoldout {
            ensure!(
                !viewed
                    && run.inspected_holdout_this_run
                    && [prior, legacy].contains(&Some(run.recorded_at_ms)),
                "invalid independent holdout"
            );
        }
        ensure!(
            (!viewed && !run.inspected_holdout_this_run || run.holdout_inspected)
                && (!run.holdout_inspected || study.holdout_inspected)
                && !run.eligible_for_personal_portfolio
                && run
                    .observations
                    .iter()
                    .all(|row| !row.eligible_for_personal_portfolio),
            "invalid study history"
        );
        viewed = run.holdout_inspected;
    }
    // Multiple legacy IDs may each have recorded a different local first look.
    ensure!(
        study.holdout_inspected == study.holdout_inspected_at_ms.is_some(),
        "invalid holdout history"
    );
    if study.holdout_inspected {
        ensure!(
            prior.is_some()
                && (study.holdout_inspected_at_ms == prior
                    || study.holdout_inspected_at_ms == legacy
                    || study.holdout_inspected_at_ms == local_first),
            "invalid first holdout access"
        );
    }
    study.holdout_inspected = prior.is_some();
    study.holdout_inspected_at_ms = prior;
    Ok(study)
}

pub fn list_studies(paths: &WorkspacePaths) -> Result<Vec<String>> {
    let dir = directory(paths)?;
    let mut ids = Vec::new();
    if dir.try_exists()? {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|s| s == "json") {
                guarded(&path, false)?;
                let id = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .context("invalid study filename")?;
                if id == holdout::LEDGER_ID {
                    continue;
                }
                study_path(paths, id)?;
                ids.push(id.to_owned());
            }
        }
    }
    ids.sort();
    Ok(ids)
}

pub fn run_study(
    paths: &WorkspacePaths,
    id: &str,
    input: &[u8],
    as_of: &str,
    open_holdout: bool,
    variant: Option<ScreenerRule>,
) -> Result<MethodStudyRun> {
    let path = study_path(paths, id)?;
    let _lock = write_lock(paths)?;
    let mut ledger = holdout::Ledger::load(paths)?;
    let mut study = read_study(paths, id, &ledger)?;
    let reg = &study.registration;
    ensure!(
        reg.date_window.contains(as_of) || reg.holdout_window.contains(as_of),
        "as-of outside registered windows"
    );
    let variant_rule = variant.unwrap_or_else(|| reg.variant_rule.clone());
    variant_rule.validate()?;
    ensure!(
        open_holdout || !reg.holdout_window.contains(as_of),
        "sealed as-of date requires --open-holdout"
    );
    let rows: Vec<PointInTimeObservation<&serde_json::value::RawValue>> =
        serde_json::from_slice(input)?;
    let selected = select(&rows, as_of)?;
    let recorded_at_ms = store::now_ms();
    let first_for_scope = open_holdout && !study.holdout_inspected;
    let input_sha256 = open_holdout.then(|| format!("{:x}", Sha256::digest(input)));
    if let Some(hash) = &input_sha256 {
        // Reserve even for exploratory openings: a new sample may be exposed.
        ledger.reserve(reg, hash, recorded_at_ms)?;
        if first_for_scope {
            study.holdout_inspected = true;
            study.holdout_inspected_at_ms = Some(recorded_at_ms);
            store::write_json_atomic(&path, &study)?;
        }
    }
    let observations = holdout::visible_rows(selected, &reg.holdout_window, open_holdout)?;
    let mut run = MethodStudyRun {
        recorded_at_ms,
        code_version: update::current_long_version().into(),
        input_sha256: match input_sha256 {
            Some(hash) => hash,
            None => holdout::digest(&observations)?,
        },
        as_of_date: as_of.into(),
        observations,
        variant_rule,
        eligible_for_personal_portfolio: false,
        // Recheck legacy registrations without rewriting their original declarations.
        scope_limitations: reg.coverage_limits(paths),
        inspected_holdout_this_run: open_holdout,
        holdout_inspected: study.holdout_inspected,
        ..Default::default()
    };
    if open_holdout {
        let seen_events = ledger.record(reg, &run)?;
        if first_for_scope && !seen_events {
            run.discipline = RunDiscipline::IndependentHoldout;
        }
    }
    for row in &run.observations {
        verify_observation(
            paths,
            row,
            &mut run.observation_provenance,
            &mut run.scope_limitations,
        )
        .with_context(|| {
            format!(
                "verify {}/{} revision {}",
                row.ticker, row.fiscal_period, row.revision
            )
        })?;
    }
    compare(reg, &mut run)?;
    study.runs.push(run);
    store::write_json_atomic(&path, &study)?;
    study
        .runs
        .into_iter()
        .next_back()
        .context("missing appended study run")
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use ExperimentOutcome::*;

    const FILINGS: &[u8] = br#"[
      {"ticker":"OUT","fiscal_period":"FY23","disclosed_at_date":"2024-05-01","revision":2,
       "avg_5y_roic":5,"incremental_roic":20},
      {"ticker":"OUT","fiscal_period":"FY23","disclosed_at_date":"2024-02-01","revision":1,
       "avg_5y_roic":15.000000000000000001,"incremental_roic":2,"delisted_at_date":"2024-11-01",
       "subsequent_operating_outcome":{"observed_at_date":"2024-09-01","roic":16}}
    ]"#;
    pub(crate) const MARCH: &str = "2024-03-31";

    pub(crate) fn fixture(name: &str, complete: bool) -> Result<WorkspacePaths> {
        let root = std::env::temp_dir().join(format!(
            "m3-study-{name}-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let paths = WorkspacePaths::from_root(root);
        let mut reg: MethodStudyRegistration = serde_json::from_str(
            r#"{
            "study_id":"test","question":"Fewer errors?","hypothesis_to_falsify":"Incremental wins",
            "baseline_rule":{"min_avg_5y_roic":15},"variant_rule":{"min_incremental_roic":10},
            "good_roic":15,"failure_criteria":"no_fewer_errors",
            "date_window":{"start_date":"2024-01-01","end_date":"2024-12-31"},
            "holdout_window":{"start_date":"2025-01-01","end_date":"2025-12-31"},
            "scope_limitations":[],"created_at_ms":0
        }"#,
        )?;
        let evidence = |source: &str| -> Result<CoverageEvidence> {
            store::write_atomic(&paths.repo_root.join(source), source.as_bytes())?;
            Ok(CoverageEvidence {
                source_ref: source.into(),
                sha256: format!("{:x}", Sha256::digest(source)),
            })
        };
        reg.universe_evidence = Some(evidence("archive/roster")?);
        reg.delisted_evidence = Some(evidence("archive/delisted")?);
        register_study(&paths, reg, complete, complete)?;
        Ok(paths)
    }

    #[test]
    fn incremental_roic_from_ptc_xbrl() -> Result<()> {
        let facts = edgar::parse_companyfacts_bytes(
            include_bytes!("../tests/fixtures/ptc_10k_2025_excerpt.json"),
            "PTC",
            "0000857005",
            "https://data.sec.gov/api/xbrl/companyfacts/CIK0000857005.json",
            0,
        )?;
        let rows: Vec<_> = facts.annuals.iter().map(calculator::from_annual).collect();
        let [prior, latest] = rows.as_slice() else {
            anyhow::bail!("expected exactly two PTC annual periods");
        };
        assert_ne!(latest.nopat, prior.nopat);
        let pct = incremental_roic(&rows).context("expected positive capital growth")?;
        // Pin the Python Decimal reference to 12 places here. The verifier compares unrounded values.
        assert_eq!(
            pct.round_dp(12),
            Decimal::from_str_exact("219.381186459205")?
        );
        println!("incremental_roic={pct}");
        Ok(())
    }

    #[test]
    fn replay_excludes_future_corrections_and_rejects_invalid_dates() -> Result<()> {
        let rows: Vec<_> = serde_json::from_slice(FILINGS)?;
        let march = select_point_in_time_observations(&rows, MARCH)?;
        assert_eq!(march.len(), 1);
        assert_eq!(
            march[0].avg_5y_roic,
            Some(Decimal::from_str_exact("15.000000000000000001")?)
        );
        assert_eq!(
            select_point_in_time_observations(&rows, "2024-05-01")?[0].revision,
            2
        );
        assert!(select_point_in_time_observations(&rows, "2024-02-30").is_err());
        Ok(())
    }

    // Synthetic Company Facts flow through the same extractor, calculator and
    // protected snapshot store as a local SEC-backed report.
    fn snapshot(
        p: &WorkspacePaths,
        ticker: &str,
        year: i32,
        initial_ebit: i32,
        ebit: i32,
    ) -> Result<evidence_snapshot::EvidenceSnapshot> {
        use serde_json::json;
        let mut tags = json!({});
        for (tag, value, balance) in [
            ("Revenues", 1000, false),
            ("GrossProfit", 500, false),
            ("OperatingIncomeLoss", ebit, false),
            ("IncomeTaxExpenseBenefit", 0, false),
            ("NetCashProvidedByUsedInOperatingActivities", 90, false),
            ("PaymentsToAcquirePropertyPlantAndEquipment", 10, false),
            ("ShareBasedCompensation", 5, false),
            ("CashCashEquivalentsAndShortTermInvestments", 20, true),
            ("DebtAndCapitalLeaseObligations", 20, true),
            ("StockholdersEquity", 100, true),
            ("WeightedAverageNumberOfDilutedSharesOutstanding", 10, false),
        ] {
            let unit = if tag.starts_with("Weighted") {
                "shares"
            } else {
                "USD"
            };
            let mut rows = Vec::new();
            for y in 2019..=year {
                let filed = if y == 2023 {
                    "2024-02-01".into()
                } else {
                    format!("{y}-09-01")
                };
                let val = match tag {
                    "StockholdersEquity" => value + y - 2019,
                    "OperatingIncomeLoss" if y < 2024 => initial_ebit,
                    _ => value,
                };
                let mut item = json!({"end":format!("{y}-06-30"),"val":val,"form":"10-K","fp":"FY","filed":filed});
                if !balance {
                    item["start"] = json!(format!("{}-07-01", y - 1));
                }
                rows.push(item);
            }
            tags[tag] = json!({"units":{(unit):rows}});
        }
        let raw = serde_json::to_vec(&json!({"cik":99,"facts":{"us-gaap":tags}}))?;
        let facts = edgar::parse_companyfacts_bytes(&raw, ticker, "99", "", 0)?;
        store::write_atomic(&p.sec_raw_path(&facts.cik), &raw)?;
        let company = CompanyEntry {
            ticker: ticker.into(),
            name: "Example".into(),
            cik: Some(facts.cik.clone()),
            source: DataSource::SecEdgar,
            bucket: Bucket::Watch,
            currency: "USD".into(),
            circle: String::new(),
            too_hard_reason: None,
            assumptions: crate::universe::default_assumptions(),
        };
        let mut report = calculator::build_report(&company, Some(&facts), None, 0);
        if year == 2024 {
            report.fy_valuation = None;
        }
        evidence_snapshot::capture_evidence_snapshot(p, &report)
    }

    fn provenanced(p: &WorkspacePaths, later_ebit: i32) -> Result<serde_json::Value> {
        let mut row = sample(p, "OUT", 30, later_ebit)?;
        row["delisted_at_date"] = "2024-11-01".into();
        Ok(serde_json::json!([row]))
    }

    pub(crate) fn sample(
        p: &WorkspacePaths,
        ticker: &str,
        initial_ebit: i32,
        later_ebit: i32,
    ) -> Result<serde_json::Value> {
        let initial = snapshot(p, ticker, 2023, initial_ebit, initial_ebit)?;
        let later = snapshot(p, ticker, 2024, initial_ebit, later_ebit)?;
        Ok(serde_json::json!({
            "ticker":ticker, "fiscal_period":"FY2023", "disclosed_at_date":"2024-02-01", "revision":1,
            "evidence_snapshot_id":initial.snapshot_id,
            "avg_5y_roic": initial.report_summary.roic_5y_avg_pct.context("missing average")?,
            "incremental_roic":0, "net_debt_to_ebit":0,
            "owner_earnings_per_share":initial.report_summary.fy_valuation.and_then(|v| v.owner_earnings_per_share).context("missing OE")?,
            "subsequent_operating_outcome":{"observed_at_date":"2024-09-01",
                "evidence_snapshot_id":later.snapshot_id,
                "roic":later.report_summary.fiscal_periods.last().and_then(|r| r.roic_pct).context("missing ROIC")?}
        }))
    }

    #[test]
    fn support_requires_verified_inputs_and_outcome_and_retains_filing_evidence() -> Result<()> {
        let p = fixture("sources", true)?;
        let valid = provenanced(&p, 2)?;
        let replay = |v: &serde_json::Value| {
            run_study(&p, "test", &serde_json::to_vec(v)?, MARCH, false, None)
        };
        let mut missing = valid.clone();
        missing[0]["evidence_snapshot_id"] = serde_json::Value::Null;
        let limited = replay(&missing)?;
        assert!(limited.scope_limited && limited.scope_limitations[0].contains("missing filing"));
        assert_eq!(limited.experiment_outcome, InconclusiveDataLimited);
        let mut missing = valid.clone();
        missing[0]["subsequent_operating_outcome"]["evidence_snapshot_id"] =
            serde_json::Value::Null;
        assert_eq!(
            replay(&missing)?.experiment_outcome,
            InconclusiveDataLimited
        );
        assert_eq!(replay(&valid)?.experiment_outcome, Supported);
        let study = load_study(&p, "test")?;
        let sources = &study.runs[2].observation_provenance;
        assert_eq!(sources.len(), 2);
        let id = valid[0]["evidence_snapshot_id"]
            .as_str()
            .context("missing ID")?;
        let snapshot = evidence_snapshot::load_evidence_snapshot(&p, id)?;
        let source = &sources[id];
        assert_eq!(Some(&source.source_sha256), snapshot.source_sha256.as_ref());
        assert_eq!(source.calculation_record_sha256, snapshot.content_sha256);
        for tag in ["OperatingIncomeLoss", "ShareBasedCompensation"] {
            assert!(source.xbrl_tags.iter().any(|actual| actual == tag));
        }
        for field in [
            "avg_5y_roic",
            "owner_earnings_per_share",
            "incremental_roic",
            "net_debt_to_ebit",
        ] {
            let mut forged = valid.clone();
            forged[0][field] = serde_json::json!("987");
            assert!(replay(&forged).is_err());
        }
        for (pointer, value) in [
            ("/0/ticker", "OTHER"),
            ("/0/fiscal_period", "FY2022"),
            ("/0/disclosed_at_date", "2024-01-01"),
            ("/0/subsequent_operating_outcome/roic", "987"),
        ] {
            let mut forged = valid.clone();
            *forged.pointer_mut(pointer).context("missing test field")? = value.into();
            assert!(replay(&forged).is_err(), "{pointer}");
        }
        let raw = snapshot
            .raw_sec_preserved_ref
            .context("missing SEC reference")?;
        fs::write(p.repo_root.join(raw.relative_path), b"corrupted")?;
        assert!(replay(&valid).is_err());
        assert_eq!(load_study(&p, "test")?.runs.len(), 3);
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn failed_screen_and_delisted_non_owner_survive_tuning() -> Result<()> {
        let p = fixture("history", true)?;
        let input = serde_json::to_vec(&provenanced(&p, 30)?)?;
        run_study(&p, "test", &input, MARCH, false, None)?;
        assert!(run_study(&p, "test", b"[]", "2025-01-01", false, None).is_err());
        run_study(&p, "test", b"[]", "2025-01-01", true, None)?;
        let tuned = ScreenerRule {
            min_incremental_roic: Some(Decimal::ZERO),
            ..Default::default()
        };
        for _ in 0..2 {
            let run = run_study(&p, "test", &input, MARCH, false, Some(tuned.clone()))?;
            assert!(run.holdout_inspected && !run.inspected_holdout_this_run);
            assert_eq!(run.discipline, RunDiscipline::Exploratory);
            assert_eq!(run.found_by_both, ["OUT/FY2023"]);
        }
        let study = load_study(&p, "test")?;
        assert_eq!(study.runs.len(), 4);
        let first = &study.runs[0];
        assert!(!first.holdout_inspected && !first.observations[0].eligible_for_personal_portfolio);
        assert_eq!(first.experiment_outcome, Falsified);
        assert_eq!(first.delisted_included, ["OUT/FY2023"]);
        assert_eq!(first.found_only_by_baseline, first.delisted_included);
        assert_eq!(
            first.missed_good_businesses.variant,
            first.delisted_included
        );
        assert_eq!(study.runs[1].experiment_outcome, InconclusiveDataLimited);
        assert_eq!(
            study.holdout_inspected_at_ms,
            Some(study.runs[1].recorded_at_ms)
        );
        assert!(register_study(&p, study.registration, true, true).is_err());
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn march_screen_does_not_decode_or_publish_november_labels() -> Result<()> {
        let p = fixture("seal", true)?;
        let mut reg = load_study(&p, "test")?.registration;
        reg.study_id = "audit".into();
        reg.holdout_window = DateWindow {
            start_date: "2024-10-01".into(),
            end_date: "2024-12-31".into(),
        };
        register_study(&p, reg, true, true)?;
        let mut input = serde_json::json!([{
            "ticker":"OUT","fiscal_period":"FY23","disclosed_at_date":"2024-02-01","revision":1,
            "avg_5y_roic":15,"incremental_roic":2,"delisted_at_date":"2024-10-01",
            "subsequent_operating_outcome":{"observed_at_date":"2024-11-01","roic":16}
        }]);
        let replay = |v: &serde_json::Value, open| {
            run_study(&p, "audit", &serde_json::to_vec(v)?, MARCH, open, None)
        };
        let sealed = replay(&input, false)?;
        assert_eq!(sealed.discipline, RunDiscipline::Exploratory);
        assert!(!sealed.holdout_inspected && !sealed.inspected_holdout_this_run);
        assert!(
            sealed.observations[0]
                .subsequent_operating_outcome
                .is_none()
        );
        assert!(sealed.observations[0].delisted_at_date.is_none());
        assert!(
            sealed.delisted_included.is_empty() && sealed.missed_good_businesses.variant.is_empty()
        );
        assert_eq!(sealed.operating_outcome_summary.unknown, 1);
        assert_eq!(sealed.experiment_outcome, InconclusiveDataLimited);
        let mut poison = input.clone();
        poison[0]["subsequent_operating_outcome"]["roic"] = "not a decimal".into();
        poison[0]["subsequent_operating_outcome"]["evidence_snapshot_id"] = "hidden-id".into();
        assert_eq!(replay(&poison, false)?.input_sha256, sealed.input_sha256);
        let study = load_study(&p, "audit")?;
        assert_eq!(study.holdout_inspected_at_ms, None);
        let history = serde_json::to_string(&study.runs)?;
        for hidden in [
            "2024-11-01",
            "2024-10-01",
            "hidden-id",
            "missing outcome evidence",
        ] {
            assert!(!history.contains(hidden));
        }
        let opened = replay(&input, true)?;
        assert_eq!(opened.discipline, RunDiscipline::IndependentHoldout);
        assert_eq!(opened.operating_outcome_summary.good, 1);
        assert_eq!(opened.missed_good_businesses.variant, ["OUT/FY23"]);
        assert_eq!(opened.delisted_included, ["OUT/FY23"]);
        input[0]["delisted_at_date"] = "2024-12-31".into();
        let closed = replay(&input, false)?;
        assert!(closed.holdout_inspected && closed.delisted_included.is_empty());
        assert_eq!(closed.input_sha256, sealed.input_sha256);
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn one_first_look_across_new_ids_preexisting_studies_and_tuning() -> Result<()> {
        let p = fixture("reregister", true)?;
        let register = |id: &str| {
            let mut reg = load_study(&p, "test")?.registration;
            reg.study_id = id.into();
            reg.question = " FEWER—errors！ ".into();
            reg.hypothesis_to_falsify = "incre mental-WINS?".into();
            register_study(&p, reg, true, true)
        };
        assert!(!register("early")?.holdout_inspected);
        let rows = br#"[
            {"ticker":"X","fiscal_period":"FY23","revision":1,"disclosed_at_date":"2024-02-01",
             "subsequent_operating_outcome":{"observed_at_date":"2025-03-01","roic":"12.0"}},
            {"ticker":"Y","fiscal_period":"FY23","revision":1,"disclosed_at_date":"2024-02-01",
             "delisted_at_date":"2025-02-01"}]"#;
        run_study(&p, "early", rows, MARCH, false, None)?;
        let first = run_study(&p, "test", rows, MARCH, true, None)?;
        assert_eq!(first.discipline, RunDiscipline::IndependentHoldout);
        let new = register("late")?;
        assert!(new.holdout_inspected);
        assert_eq!(new.holdout_inspected_at_ms, Some(first.recorded_at_ms));
        let mut reordered: Vec<PointInTimeObservation> = serde_json::from_slice(rows)?;
        reordered.reverse();
        let input = serde_json::to_vec(&reordered)?;
        for id in ["early", "late", "test"] {
            let tweak = ScreenerRule {
                min_incremental_roic: Some(Decimal::ONE),
                ..Default::default()
            };
            let next = run_study(&p, id, &input, MARCH, true, Some(tweak))?;
            assert!(next.holdout_inspected && next.inspected_holdout_this_run);
            assert_eq!(next.discipline, RunDiscipline::Exploratory);
            assert_eq!(
                load_study(&p, id)?.holdout_inspected_at_ms,
                Some(first.recorded_at_ms)
            );
        }
        let ledger = directory(&p)?.join("_holdout_ledger.json");
        let entries: BTreeMap<String, serde_json::Value> = store::read_json(&ledger)?;
        assert_eq!(entries.len(), 1);
        assert!(
            entries
                .keys()
                .all(|k| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()))
        );
        assert!(register("_HOLDOUT_LEDGER").is_err());
        assert_eq!(list_studies(&p)?, ["early", "late", "test"]);
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn failed_holdout_decode_consumes_first_look_before_corrected_retry() -> Result<()> {
        let p = fixture("failed-decode", true)?;
        let hidden = "0.12345678901234567890123456789";
        let mut input = serde_json::json!([{
            "ticker":"OUT","fiscal_period":"FY23","disclosed_at_date":"2024-02-01","revision":1,
            "subsequent_operating_outcome":{"observed_at_date":"2025-01-01","roic":hidden}
        }]);
        let open = |rows: &serde_json::Value| {
            run_study(&p, "test", &serde_json::to_vec(rows)?, MARCH, true, None)
        };
        let error = open(&input).err().context("expected precision error")?;
        // Read both files directly so load_study cannot mask a missing study write.
        let stored: MethodStudy = store::read_json(&study_path(&p, "test")?)?;
        assert!(stored.holdout_inspected && stored.runs.is_empty());
        let first = stored
            .holdout_inspected_at_ms
            .context("missing first access")?;
        let ledger: serde_json::Value =
            store::read_json(&directory(&p)?.join("_holdout_ledger.json"))?;
        assert!(
            ledger
                .as_object()
                .context("ledger")?
                .values()
                .any(|entry| entry["first_access_ms"] == first)
        );
        assert!(!format!("{error:#}").contains(hidden));
        let mut reg = stored.registration;
        reg.study_id = "renamed".into();
        assert!(register_study(&p, reg, true, true)?.holdout_inspected);
        input[0]["subsequent_operating_outcome"]["roic"] = "0.12".into();
        assert_eq!(open(&input)?.discipline, RunDiscipline::Exploratory);
        assert_eq!(load_study(&p, "test")?.holdout_inspected_at_ms, Some(first));
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn failed_opening_reserves_access_before_snapshot_verification() -> Result<()> {
        let p = fixture("failed-open", true)?;
        let input = br#"[{
            "ticker":"OUT","fiscal_period":"FY23","disclosed_at_date":"2024-02-01","revision":1,
            "subsequent_operating_outcome":{"observed_at_date":"2025-01-01",
                "roic":16,"evidence_snapshot_id":"missing"}
        }]"#;
        let sealed = run_study(&p, "test", input, MARCH, false, None)?;
        assert!(!sealed.holdout_inspected);
        assert!(run_study(&p, "test", input, MARCH, true, None).is_err());
        let study = load_study(&p, "test")?;
        assert!(study.holdout_inspected);
        assert_eq!(study.runs.len(), 1);
        let retry = run_study(&p, "test", FILINGS, MARCH, true, None)?;
        assert_eq!(retry.discipline, RunDiscipline::Exploratory);
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn legacy_implicit_inspection_and_flags_survive_upgrade_conservatively() -> Result<()> {
        let p = fixture("legacy", true)?;
        run_study(&p, "test", FILINGS, MARCH, true, None)?;
        let path = study_path(&p, "test")?;
        let mut old: serde_json::Value = store::read_json(&path)?;
        let registration = old["registration"]
            .as_object_mut()
            .context("registration")?;
        registration.remove("universe_evidence");
        registration.remove("delisted_evidence");
        old["runs"][0]
            .as_object_mut()
            .context("run")?
            .remove("discipline");
        store::write_json_atomic(&path, &old)?;
        fs::remove_file(directory(&p)?.join("_holdout_ledger.json"))?;
        let mut reg = load_study(&p, "test")?.registration;
        reg.study_id = "new".into();
        assert!(register_study(&p, reg, true, true)?.holdout_inspected);
        let input = serde_json::to_vec(&provenanced(&p, 2)?)?;
        let run = run_study(&p, "test", &input, MARCH, true, None)?;
        assert_eq!(run.discipline, RunDiscipline::Exploratory);
        assert_eq!(run.experiment_outcome, InconclusiveDataLimited);
        assert!(
            load_study(&p, "test")?
                .registration
                .scope_limitations
                .is_empty()
        );
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn coverage_requires_matching_workspace_files_at_registration_and_replay() -> Result<()> {
        let p = fixture("coverage-files", true)?;
        let input = serde_json::to_vec(&provenanced(&p, 2)?)?;
        let replay = |id| run_study(&p, id, &input, MARCH, false, None);
        let valid = replay("test")?;
        assert!(!valid.scope_limited && valid.scope_limitations.is_empty());
        assert_eq!(valid.experiment_outcome, Supported);

        for id in ["zeros", "missing", "mismatch"] {
            let mut reg = load_study(&p, "test")?.registration;
            reg.study_id = id.into();
            for e in [&mut reg.universe_evidence, &mut reg.delisted_evidence] {
                let evidence = e.as_mut().context("coverage")?;
                if id != "mismatch" {
                    evidence.source_ref.push_str(".missing");
                }
                if id != "missing" {
                    evidence.sha256 = if id == "zeros" { "0" } else { "a" }.repeat(64);
                }
            }
            let study = register_study(&p, reg, true, true)?;
            let run = replay(id)?;
            assert_eq!(run.scope_limitations, study.registration.scope_limitations);
            assert!(run.scope_limited, "{id}");
            for gap in ["point-in-time universe roster", "delisted companies"] {
                assert!(run.scope_limitations.iter().any(|msg| msg.contains(gap)));
            }
            assert_eq!(run.experiment_outcome, InconclusiveDataLimited);
        }
        fs::write(p.repo_root.join("archive/roster"), b"changed")?;
        fs::remove_file(p.repo_root.join("archive/delisted"))?;
        let changed = replay("test")?;
        assert!(changed.scope_limited && changed.scope_limitations.len() == 2);
        assert_eq!(changed.experiment_outcome, InconclusiveDataLimited);
        assert_eq!(
            load_study(&p, "test")?.runs[0].experiment_outcome,
            Supported
        );
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn coverage_flags_alone_cannot_upgrade_verified_filings() -> Result<()> {
        let p = fixture("coverage", true)?;
        let input = serde_json::to_vec(&provenanced(&p, 2)?)?;
        for id in ["absent", "bad_hash", "blank_ref"] {
            let mut reg = load_study(&p, "test")?.registration;
            reg.study_id = id.into();
            match id {
                "bad_hash" => {
                    reg.universe_evidence.as_mut().context("roster")?.sha256 = "g".repeat(64)
                }
                "blank_ref" => {
                    reg.delisted_evidence
                        .as_mut()
                        .context("delistings")?
                        .source_ref = " ".into()
                }
                _ => {
                    reg.universe_evidence = None;
                    reg.delisted_evidence = None;
                }
            }
            register_study(&p, reg, true, true)?;
            let run = run_study(&p, id, &input, MARCH, false, None)?;
            assert!(run.scope_limited);
            assert_eq!(
                run.scope_limitations.len(),
                if id == "absent" { 2 } else { 1 }
            );
            assert_eq!(run.experiment_outcome, InconclusiveDataLimited);
        }
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn incomplete_universe_and_delistings_limit_conclusions() -> Result<()> {
        let p = fixture("limited", false)?;
        let input = serde_json::to_vec(&provenanced(&p, 2)?)?;
        let run = run_study(&p, "test", &input, MARCH, false, None)?;
        assert!(run.scope_limited && run.scope_limitations.len() == 2);
        assert_eq!(run.experiment_outcome, InconclusiveDataLimited);
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn later_replay_preserves_missing_outcomes_without_inventing_errors() -> Result<()> {
        let p = fixture("unknown", true)?;
        let run = run_study(&p, "test", FILINGS, "2024-05-02", true, None)?;
        assert_eq!(run.found_only_by_variant, ["OUT/FY23"]);
        assert_eq!(run.operating_outcome_summary.unknown, 1);
        assert!(run.false_positives.variant.is_empty() && run.holdout_inspected);
        assert_eq!(run.experiment_outcome, InconclusiveDataLimited);
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn ledger_refuses_links_and_traversal() -> Result<()> {
        use std::os::unix::fs::symlink;
        let p = fixture("links", true)?;
        let dir = directory(&p)?;
        let ledger = dir.join("_holdout_ledger.json");
        fs::remove_file(&ledger)?;
        symlink("test.json", &ledger)?;
        assert!(run_study(&p, "test", FILINGS, MARCH, true, None).is_err());
        assert!(list_studies(&p).is_err());
        fs::remove_file(ledger)?;
        symlink("test.json", dir.join("alias.json"))?;
        assert!(load_study(&p, "alias").is_err());
        assert!(list_studies(&p).is_err());
        assert!(study_path(&p, "../test").is_err());
        let lock = dir.join(".method_studies.lock");
        fs::remove_file(&lock)?;
        symlink("test.json", lock)?;
        assert!(run_study(&p, "test", FILINGS, MARCH, false, None).is_err());
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}

#![deny(clippy::float_arithmetic)]
//! Point-in-time research only. Neither screen reads owner state or uses outcome labels.

use crate::{
    Ticker, WorkspacePaths,
    model::{serde_decimal, serde_decimal_opt},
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
    fn contains(&self, day: &str) -> bool {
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

    fn matches(&self, row: &PointInTimeObservation) -> Option<bool> {
        let mut pass = true;
        for (min, actual) in [
            (self.min_avg_5y_roic, row.avg_5y_roic),
            (self.min_incremental_roic, row.incremental_roic),
            (
                self.min_owner_earnings_per_share,
                row.owner_earnings_per_share,
            ),
        ] {
            if let Some(min) = min {
                pass &= actual? >= min;
            }
        }
        if let Some(max) = self.max_net_debt_to_ebit {
            pass &= row.net_debt_to_ebit? <= max;
        }
        Some(pass)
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
    pub scope_limitations: Vec<String>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatingOutcome {
    pub observed_at_date: String,
    #[serde(with = "serde_decimal")]
    pub roic: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointInTimeObservation {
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
    pub subsequent_operating_outcome: Option<OperatingOutcome>,
}

/// One filing per company and period. Same-day corrections are ordered by revision.
pub fn select_point_in_time_observations<'a>(
    observations: &'a [PointInTimeObservation],
    as_of_date: &str,
) -> Result<Vec<&'a PointInTimeObservation>> {
    fn rank(o: &PointInTimeObservation) -> (&str, u32) {
        (&o.disclosed_at_date, o.revision)
    }
    date(as_of_date)?;
    let mut latest: BTreeMap<_, &PointInTimeObservation> = BTreeMap::new();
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
    pub recorded_at_ms: u64,
    pub code_version: String,
    pub as_of_date: String,
    pub input_sha256: String,
    pub variant_rule: ScreenerRule,
    pub observations: Vec<PointInTimeObservation>,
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
    let holdout = &reg.holdout_window.start_date;
    for row in &run.observations {
        let id = format!("{}/{}", row.ticker, row.fiscal_period);
        if let Some(day) = &row.delisted_at_date {
            date(day)?;
            run.inspected_holdout_this_run |= day >= holdout;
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
        run.inspected_holdout_this_run |= &outcome.observed_at_date >= holdout;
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
        (1..=96).contains(&id.len())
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
    reg.created_at_ms = store::now_ms();
    let study = MethodStudy {
        registration: reg,
        holdout_inspected: false,
        holdout_inspected_at_ms: None,
        runs: vec![],
    };
    store::write_json_atomic(&path, &study)?;
    Ok(study)
}

pub fn load_study(paths: &WorkspacePaths, id: &str) -> Result<MethodStudy> {
    let path = study_path(paths, id)?;
    ensure!(guarded(&path, false)?, "unknown study {id}");
    let study: MethodStudy = store::read_json(&path)?;
    ensure!(study.registration.study_id == id, "study id mismatch");
    let mut first = None;
    for run in &study.runs {
        if run.inspected_holdout_this_run {
            first.get_or_insert(run.recorded_at_ms);
        }
        ensure!(
            run.holdout_inspected == first.is_some()
                && !run.eligible_for_personal_portfolio
                && run
                    .observations
                    .iter()
                    .all(|row| !row.eligible_for_personal_portfolio),
            "invalid study history"
        );
    }
    ensure!(
        study.holdout_inspected_at_ms == first && study.holdout_inspected == first.is_some(),
        "invalid holdout history"
    );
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
    inspect_holdout: bool,
    variant: Option<ScreenerRule>,
) -> Result<MethodStudyRun> {
    let path = study_path(paths, id)?;
    let rows: Vec<PointInTimeObservation> = serde_json::from_slice(input)?;
    let selected = select_point_in_time_observations(&rows, as_of)?;
    let _lock = write_lock(paths)?;
    let mut study = load_study(paths, id)?;
    let reg = &study.registration;
    ensure!(
        reg.date_window.contains(as_of) || reg.holdout_window.contains(as_of),
        "as-of outside registered windows"
    );
    let variant_rule = variant.unwrap_or_else(|| reg.variant_rule.clone());
    variant_rule.validate()?;
    let mut run = MethodStudyRun {
        recorded_at_ms: store::now_ms(),
        code_version: update::current_long_version().into(),
        input_sha256: format!("{:x}", Sha256::digest(input)),
        as_of_date: as_of.into(),
        observations: selected.into_iter().cloned().collect(),
        variant_rule,
        eligible_for_personal_portfolio: false,
        scope_limitations: reg.scope_limitations.clone(),
        inspected_holdout_this_run: inspect_holdout || reg.holdout_window.contains(as_of),
        holdout_inspected: study.holdout_inspected,
        ..Default::default()
    };
    compare(reg, &mut run)?;
    if run.inspected_holdout_this_run {
        study
            .holdout_inspected_at_ms
            .get_or_insert(run.recorded_at_ms);
        study.holdout_inspected = true;
        run.holdout_inspected = true;
    }
    study.runs.push(run);
    store::write_json_atomic(&path, &study)?;
    study
        .runs
        .into_iter()
        .next_back()
        .context("missing appended study run")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ExperimentOutcome::*;

    const FILINGS: &[u8] = br#"[
      {"ticker":"OUT","fiscal_period":"FY23","disclosed_at_date":"2024-05-01","revision":2,
       "avg_5y_roic":5,"incremental_roic":20},
      {"ticker":"OUT","fiscal_period":"FY23","disclosed_at_date":"2024-02-01","revision":1,
       "avg_5y_roic":15.000000000000000001,"incremental_roic":2,"delisted_at_date":"2024-11-01",
       "subsequent_operating_outcome":{"observed_at_date":"2024-09-01","roic":16}}
    ]"#;
    const MARCH: &str = "2024-03-31";

    fn fixture(name: &str, complete: bool) -> Result<WorkspacePaths> {
        let root = std::env::temp_dir().join(format!(
            "m3-study-{name}-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let paths = WorkspacePaths::from_root(root);
        let reg = serde_json::from_str(
            r#"{
            "study_id":"test","question":"Fewer errors?","hypothesis_to_falsify":"Incremental wins",
            "baseline_rule":{"min_avg_5y_roic":15},"variant_rule":{"min_incremental_roic":10},
            "good_roic":15,"failure_criteria":"no_fewer_errors",
            "date_window":{"start_date":"2024-01-01","end_date":"2024-12-31"},
            "holdout_window":{"start_date":"2025-01-01","end_date":"2025-12-31"},
            "scope_limitations":[],"created_at_ms":0
        }"#,
        )?;
        register_study(&paths, reg, complete, complete)?;
        Ok(paths)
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

    #[test]
    fn failed_screen_and_delisted_non_owner_survive_tuning() -> Result<()> {
        let p = fixture("history", true)?;
        run_study(&p, "test", FILINGS, MARCH, false, None)?;
        run_study(&p, "test", b"[]", "2025-01-01", false, None)?;
        let tuned = ScreenerRule {
            min_incremental_roic: Some(Decimal::ONE),
            ..Default::default()
        };
        for _ in 0..2 {
            let run = run_study(&p, "test", FILINGS, MARCH, false, Some(tuned.clone()))?;
            assert!(run.holdout_inspected && !run.inspected_holdout_this_run);
            assert_eq!(run.found_by_both, ["OUT/FY23"]);
        }
        let study = load_study(&p, "test")?;
        assert_eq!(study.runs.len(), 4);
        let first = &study.runs[0];
        assert!(!first.holdout_inspected && !first.observations[0].eligible_for_personal_portfolio);
        assert_eq!(first.experiment_outcome, Falsified);
        assert_eq!(first.delisted_included, ["OUT/FY23"]);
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
    fn incomplete_universe_and_delistings_limit_conclusions() -> Result<()> {
        let p = fixture("limited", false)?;
        let run = run_study(&p, "test", FILINGS, MARCH, false, None)?;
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

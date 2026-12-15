#![deny(clippy::float_arithmetic)]
//! Local premise checks. Observations are supplied for each check, never inferred from a plan.
use crate::{
    Ticker, WorkspacePaths,
    model::{parse_decimal_token, serde_decimal_opt},
    store, valuation_plan,
};

mod serde_decimal_str {
    use super::parse_decimal_token;
    use rust_decimal::Decimal;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(val: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&val.normalize().to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        let raw = String::deserialize(d)?;
        parse_decimal_token(&raw).map_err(serde::de::Error::custom)
    }
}

mod serde_opt_decimal_str {
    use super::parse_decimal_token;
    use rust_decimal::Decimal;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(val: &Option<Decimal>, s: S) -> Result<S::Ok, S::Error> {
        match val {
            Some(v) => s.serialize_some(&v.normalize().to_string()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
        let raw = Option::<String>::deserialize(d)?;
        raw.map(|token| parse_decimal_token(&token).map_err(serde::de::Error::custom))
            .transpose()
    }
}
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum OperatingMetricKind {
    OwnerEarningsPerShare,
    Roic,
    GrossMargin,
    CapexToOcf,
    NetDebtToEbit,
    ShareCountDilutionPct,
    CustomDisclosedMetric { name: String },
}

impl OperatingMetricKind {
    fn validate(&self) -> Result<()> {
        if let Self::CustomDisclosedMetric { name } = self {
            ensure!(
                !name.trim().is_empty() && name == name.trim(),
                "invalid custom metric name"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ComparisonOp {
    LessThan,
    LessThanOrEqual,
    GreaterThan,
    GreaterThanOrEqual,
    DropsConsecutivePeriods { periods: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatingCondition {
    pub condition_id: String,
    pub ticker: String,
    pub linked_judgment_version: Option<u64>,
    pub description: String,
    pub metric: OperatingMetricKind,
    pub op: ComparisonOp,
    #[serde(default, with = "serde_decimal_opt")]
    pub threshold: Option<Decimal>,
    pub disclosed_required: bool,
    pub created_at_ms: u64,
}

impl OperatingCondition {
    fn validate(&self) -> Result<()> {
        let id = self.condition_id.trim();
        ensure!(
            !id.is_empty() && id == self.condition_id && !self.description.trim().is_empty(),
            "condition ID and description required"
        );
        ensure!(
            self.linked_judgment_version != Some(0),
            "judgment version must be positive"
        );
        self.metric.validate()?;
        match self.op {
            ComparisonOp::DropsConsecutivePeriods { periods } => {
                ensure!(
                    periods > 0 && self.threshold.is_none(),
                    "drops require positive periods and no threshold"
                );
            }
            _ => ensure!(self.threshold.is_some(), "comparison requires a threshold"),
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricObservation {
    pub ticker: String,
    pub metric: OperatingMetricKind,
    pub fiscal_period: String,
    pub disclosed_at_date: String,
    #[serde(default, with = "serde_decimal_opt")]
    pub value: Option<Decimal>,
    pub source_sha256: String,
    pub source_ref: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum OperatingConditionVerdict {
    PremiseChallenged {
        prior_assumption: String,
        #[serde(with = "serde_decimal_str")]
        observed_value: Decimal,
        #[serde(default, with = "serde_opt_decimal_str")]
        threshold: Option<Decimal>,
        evidence_ref: String,
        source_sha256: String,
    },
    Intact {
        #[serde(with = "serde_decimal_str")]
        observed_value: Decimal,
        evidence_ref: String,
    },
    NeedsManualVerification {
        missing_metric: OperatingMetricKind,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatingConditionResult {
    pub condition_id: String,
    pub verdict: OperatingConditionVerdict,
}

/// Append-only persisted record of a `PremiseChallenged` verdict so historical challenges
/// are never erased by later checks (including empty or missing-data checks).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengedVerdictRecord {
    pub condition_id: String,
    pub checked_at_ms: u64,
    pub verdict: OperatingConditionVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatingMonitorReport {
    pub ticker: String,
    pub checked_at_ms: u64,
    pub results: Vec<OperatingConditionResult>,
    /// Current paused version, including an existing pause on repeat checks.
    pub paused_plan_version: Option<u64>,
    /// Currently active (not yet cleared by a subsequent `Intact` check) challenged verdicts
    /// keyed by `condition_id`. Preserved across `NeedsManualVerification` (missing-data) checks.
    #[serde(default)]
    pub active_challenges: BTreeMap<String, ChallengedVerdictRecord>,
    /// Append-only audit history of all `PremiseChallenged` verdicts ever recorded for this ticker.
    #[serde(default)]
    pub challenged_history: Vec<ChallengedVerdictRecord>,
}

fn guarded(path: &Path, directory: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                if directory {
                    meta.is_dir()
                } else {
                    meta.is_file()
                },
                "refusing symlink or unexpected path type: {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("inspect {}", path.display())),
    }
}

fn directory(paths: &WorkspacePaths) -> Result<PathBuf> {
    guarded(&paths.workbench_dir, true)?;
    let dir = paths.workbench_dir.join("operating_conditions");
    guarded(&dir, true)?;
    Ok(dir)
}

fn reports_directory(paths: &WorkspacePaths) -> Result<PathBuf> {
    let dir = directory(paths)?.join("reports");
    guarded(&dir, true)?;
    Ok(dir)
}

/// Loads the latest persisted [`OperatingMonitorReport`] for `ticker`, if any.
pub fn load_latest_operating_report(
    paths: &WorkspacePaths,
    ticker: &str,
) -> Result<Option<OperatingMonitorReport>> {
    let ticker = Ticker::parse(ticker)?;
    let path = reports_directory(paths)?.join(format!("{ticker}.json"));
    if !guarded(&path, false)? {
        return Ok(None);
    }
    let report: OperatingMonitorReport = store::read_json(&path)?;
    ensure!(
        report.ticker == ticker.as_str(),
        "operating report ticker mismatch"
    );
    Ok(Some(report))
}

fn persist_latest_operating_report(
    paths: &WorkspacePaths,
    report: &mut OperatingMonitorReport,
) -> Result<()> {
    let dir = directory(paths)?;
    fs::create_dir_all(&dir)?;
    let lock_path = dir.join(".store.lock");
    guarded(&lock_path, false)?;
    let lock = fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path)?;
    lock.lock()?;
    let reports_dir = reports_directory(paths)?;
    fs::create_dir_all(&reports_dir)?;
    let path = reports_dir.join(format!("{}.json", report.ticker));
    let (mut active_challenges, mut history) = if guarded(&path, false)? {
        let prior: OperatingMonitorReport = store::read_json(&path)?;
        ensure!(
            prior.ticker == report.ticker,
            "operating report ticker mismatch"
        );
        let mut active = prior.active_challenges;
        let mut carried = prior.challenged_history;
        for res in prior.results {
            if matches!(
                res.verdict,
                OperatingConditionVerdict::PremiseChallenged { .. }
            ) {
                let rec = ChallengedVerdictRecord {
                    condition_id: res.condition_id.clone(),
                    checked_at_ms: prior.checked_at_ms,
                    verdict: res.verdict.clone(),
                };
                active
                    .entry(res.condition_id.clone())
                    .or_insert(rec.clone());
                if !carried
                    .iter()
                    .any(|h| h.condition_id == res.condition_id && h.verdict == res.verdict)
                {
                    carried.push(rec);
                }
            }
        }
        (active, carried)
    } else {
        (BTreeMap::new(), Vec::new())
    };
    for res in &report.results {
        match &res.verdict {
            OperatingConditionVerdict::PremiseChallenged { .. } => {
                let rec = ChallengedVerdictRecord {
                    condition_id: res.condition_id.clone(),
                    checked_at_ms: report.checked_at_ms,
                    verdict: res.verdict.clone(),
                };
                active_challenges.insert(res.condition_id.clone(), rec.clone());
                if !history
                    .iter()
                    .any(|h| h.condition_id == res.condition_id && h.verdict == res.verdict)
                {
                    history.push(rec);
                }
            }
            OperatingConditionVerdict::Intact { .. } => {
                // Clear active signal once primary-source evidence confirms the premise is intact,
                // while preserving the immutable `challenged_history` audit trail.
                active_challenges.remove(&res.condition_id);
            }
            OperatingConditionVerdict::NeedsManualVerification { .. } => {
                // Missing/incomplete observations NEVER clear an existing active challenge.
            }
        }
    }
    report.active_challenges = active_challenges;
    report.challenged_history = history;
    store::write_json_atomic(&path, report)?;
    Ok(())
}

pub fn list_operating_conditions(
    paths: &WorkspacePaths,
    ticker: &str,
) -> Result<Vec<OperatingCondition>> {
    let ticker = Ticker::parse(ticker)?;
    let path = directory(paths)?.join(format!("{ticker}.json"));
    if !guarded(&path, false)? {
        return Ok(Vec::new());
    }
    let conditions: Vec<OperatingCondition> = store::read_json(&path)?;
    let mut ids = HashSet::new();
    for condition in &conditions {
        ensure!(
            condition.ticker == ticker.as_str(),
            "condition ticker mismatch"
        );
        ensure!(
            ids.insert(&condition.condition_id),
            "duplicate condition ID"
        );
        condition.validate()?;
    }
    Ok(conditions)
}

/// Append a distinct condition under the store lock. IDs cannot overwrite existing assumptions.
pub fn define_operating_condition(
    paths: &WorkspacePaths,
    mut condition: OperatingCondition,
) -> Result<OperatingCondition> {
    condition.ticker = Ticker::parse(&condition.ticker)?.into_inner();
    condition.validate()?;
    let dir = directory(paths)?;
    fs::create_dir_all(&dir)?;
    let lock_path = dir.join(".store.lock");
    guarded(&lock_path, false)?;
    let lock = fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path)?;
    lock.lock()?;
    let mut conditions = list_operating_conditions(paths, &condition.ticker)?;
    ensure!(
        !conditions
            .iter()
            .any(|c| c.condition_id == condition.condition_id),
        "condition ID already defined"
    );
    condition.created_at_ms = store::now_ms();
    conditions.push(condition.clone());
    store::write_json_atomic(&dir.join(format!("{}.json", condition.ticker)), &conditions)?;
    Ok(condition)
}

// A fiscal index keeps quarter boundaries consecutive without conflating annual and quarterly data.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Period {
    Annual(u32),
    Quarterly(u32),
}

impl Period {
    fn parse(raw: &str) -> Result<Self> {
        let label = raw.strip_prefix("FY").unwrap_or(raw);
        let (year, quarter) = match label.split_once('Q') {
            Some((year, q)) => (year.strip_suffix('-').unwrap_or(year), Some(q)),
            None => (label, None),
        };
        ensure!(
            matches!(year.len(), 2 | 4) && year.bytes().all(|b| b.is_ascii_digit()),
            "invalid fiscal period {raw}"
        );
        let year = year.parse::<u32>()? + if year.len() == 2 { 2000 } else { 0 };
        match quarter {
            None => Ok(Self::Annual(year)),
            Some(q) => {
                ensure!(matches!(q, "1" | "2" | "3" | "4"), "invalid quarter {raw}");
                Ok(Self::Quarterly(year * 4 + q.parse::<u32>()?))
            }
        }
    }

    fn follows(self, previous: Self) -> bool {
        match (self, previous) {
            (Self::Annual(a), Self::Annual(b)) | (Self::Quarterly(a), Self::Quarterly(b)) => {
                a == b + 1
            }
            _ => false,
        }
    }
}

type Series<'a> = BTreeMap<Period, &'a MetricObservation>;

fn observations_by_metric<'a>(
    ticker: &str,
    observations: &'a [MetricObservation],
    now_ms: u64,
) -> Result<BTreeMap<&'a OperatingMetricKind, Series<'a>>> {
    let today = DateTime::from_timestamp_millis(now_ms.try_into()?)
        .context("invalid check time")?
        .date_naive();
    let mut all = BTreeMap::new();
    for row in observations {
        ensure!(
            row.ticker.eq_ignore_ascii_case(ticker),
            "observation ticker mismatch"
        );
        row.metric.validate()?;
        ensure!(
            row.source_sha256.len() == 64
                && row.source_sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid source_sha256"
        );
        ensure!(!row.source_ref.trim().is_empty(), "source_ref required");
        let date = row
            .disclosed_at_date
            .parse::<NaiveDate>()
            .context("invalid disclosed_at_date")?;
        ensure!(
            row.disclosed_at_date.len() == 10 && date.to_string() == row.disclosed_at_date,
            "expected YYYY-MM-DD"
        );
        let period = Period::parse(&row.fiscal_period)?;
        if date > today {
            continue;
        }
        let series = all.entry(&row.metric).or_insert_with(Series::new);
        if let Some((&first, _)) = series.first_key_value() {
            ensure!(
                std::mem::discriminant(&first) == std::mem::discriminant(&period),
                "mixed fiscal frequencies for one metric"
            );
        }
        ensure!(
            series.insert(period, row).is_none(),
            "duplicate fiscal period for metric"
        );
    }
    Ok(all)
}

fn evaluate(
    condition: &OperatingCondition,
    series: Option<&Series<'_>>,
) -> OperatingConditionVerdict {
    use OperatingConditionVerdict::*;
    let manual = |reason: &str| NeedsManualVerification {
        missing_metric: condition.metric.clone(),
        reason: reason.into(),
    };
    let mut rows = series.into_iter().flatten().rev();
    let Some((&latest_period, latest)) = rows.next() else {
        return manual("metric not disclosed as of check date");
    };
    let Some(observed_value) = latest.value else {
        return manual("latest value missing");
    };
    let challenged = match (condition.op, condition.threshold) {
        (ComparisonOp::LessThan, Some(t)) => observed_value < t,
        (ComparisonOp::LessThanOrEqual, Some(t)) => observed_value <= t,
        (ComparisonOp::GreaterThan, Some(t)) => observed_value > t,
        (ComparisonOp::GreaterThanOrEqual, Some(t)) => observed_value >= t,
        (ComparisonOp::DropsConsecutivePeriods { periods }, _) => {
            let (mut period, mut value) = (latest_period, observed_value);
            let mut dropping = true;
            for _ in 0..periods {
                let Some((&previous, row)) = rows.next() else {
                    return manual("insufficient fiscal history");
                };
                if !period.follows(previous) {
                    return manual("gap in fiscal history");
                }
                let Some(prior) = row.value else {
                    return manual("missing value in comparison window");
                };
                dropping &= value < prior;
                (period, value) = (previous, prior);
            }
            dropping
        }
        _ => return manual("missing threshold"),
    };
    let evidence_ref = latest.source_ref.clone();
    if challenged {
        PremiseChallenged {
            prior_assumption: condition.description.clone(),
            observed_value,
            threshold: condition.threshold,
            evidence_ref,
            source_sha256: latest.source_sha256.clone(),
        }
    } else {
        Intact {
            observed_value,
            evidence_ref,
        }
    }
}

pub fn evaluate_operating_conditions(
    paths: &WorkspacePaths,
    ticker: &str,
    observations: &[MetricObservation],
    now_ms: u64,
) -> Result<OperatingMonitorReport> {
    evaluate_operating_conditions_with_options(paths, ticker, observations, now_ms, true)
}

pub fn evaluate_operating_conditions_with_options(
    paths: &WorkspacePaths,
    ticker: &str,
    observations: &[MetricObservation],
    now_ms: u64,
    pause_plan_on_challenge: bool,
) -> Result<OperatingMonitorReport> {
    let ticker = Ticker::parse(ticker)?.into_inner();
    let conditions = list_operating_conditions(paths, &ticker)?;
    let all = observations_by_metric(&ticker, observations, now_ms)?;
    let mut results = Vec::new();
    let mut challenged = Vec::new();
    for condition in conditions {
        let verdict = evaluate(&condition, all.get(&condition.metric));
        if matches!(verdict, OperatingConditionVerdict::PremiseChallenged { .. })
            && !crate::today_review::is_operating_challenge_resolved(
                paths,
                &ticker,
                &condition.condition_id,
                &verdict,
            )?
        {
            challenged.push(condition.condition_id.clone());
        }
        results.push(OperatingConditionResult {
            condition_id: condition.condition_id,
            verdict,
        });
    }
    let paused_plan_version = if pause_plan_on_challenge && !challenged.is_empty() {
        let reason = format!("Operating premise challenged: {}", challenged.join(", "));
        valuation_plan::pause_valuation_plan_for_review(paths, &ticker, &reason)?
            .map(|plan| plan.version)
    } else {
        None
    };
    let mut report = OperatingMonitorReport {
        ticker,
        checked_at_ms: now_ms,
        results,
        paused_plan_version,
        active_challenges: BTreeMap::new(),
        challenged_history: Vec::new(),
    };
    if pause_plan_on_challenge {
        persist_latest_operating_report(paths, &mut report)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, load_valuation_history, save_valuation_plan,
    };
    use ComparisonOp::*;
    use OperatingConditionVerdict::*;
    use OperatingMetricKind::*;

    const NOW: u64 = 1_735_689_600_000; // 2025-01-01 UTC

    fn workspace() -> Result<WorkspacePaths> {
        let paths = WorkspacePaths::from_root(store::atomic_temp_path(
            &std::env::temp_dir().join("m3-monitor"),
        ));
        fs::create_dir(&paths.repo_root)?;
        save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                scenarios: vec![],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(39)),
                    ..Default::default()
                },
                formula_description: None,
            },
        )?;
        Ok(paths)
    }

    fn condition(
        metric: OperatingMetricKind,
        op: ComparisonOp,
        threshold: Option<i32>,
    ) -> OperatingCondition {
        OperatingCondition {
            ticker: "qhms".into(),
            condition_id: "premise".into(),
            linked_judgment_version: None,
            description: "Original premise".into(),
            metric,
            op,
            threshold: threshold.map(Decimal::from),
            disclosed_required: true,
            created_at_ms: 0,
        }
    }

    fn row(metric: &OperatingMetricKind, period: &str, value: Option<i32>) -> MetricObservation {
        MetricObservation {
            ticker: "QHMS".into(),
            metric: metric.clone(),
            fiscal_period: period.into(),
            disclosed_at_date: "2024-12-31".into(),
            value: value.map(Decimal::from),
            source_ref: format!("report/{period}"),
            source_sha256: "a1".repeat(32),
        }
    }

    fn assert_plan(paths: &WorkspacePaths, paused: bool) -> Result<()> {
        let history = load_valuation_history(paths, "QHMS")?.context("missing plan")?;
        assert_eq!(history.current_version, if paused { 2 } else { 1 });
        assert!(!history.versions[0].waiting_plan.needs_review);
        let latest = history.versions.last().context("empty history")?;
        assert_eq!(latest.waiting_plan.needs_review, paused);
        Ok(())
    }

    #[test]
    fn renewal_drops_across_quarter_boundary_pause_once_in_fiscal_order() -> Result<()> {
        let p = workspace()?;
        let metric = CustomDisclosedMetric {
            name: "member_renewal_rate".into(),
        };
        define_operating_condition(
            &p,
            condition(metric.clone(), DropsConsecutivePeriods { periods: 2 }, None),
        )?;
        let rows = [
            row(&metric, "2024-Q1", Some(90)),
            row(&metric, "2023-Q3", Some(92)),
            row(&metric, "2023-Q4", Some(91)),
        ];
        for _ in 0..2 {
            let report = evaluate_operating_conditions(&p, "qhms", &rows, NOW)?;
            assert_eq!(report.paused_plan_version, Some(2));
            assert_eq!(
                report.results[0].verdict,
                PremiseChallenged {
                    prior_assumption: "Original premise".into(),
                    observed_value: Decimal::from(90),
                    threshold: None,
                    evidence_ref: "report/2024-Q1".into(),
                    source_sha256: rows[0].source_sha256.clone(),
                }
            );
        }
        assert_plan(&p, true)?;
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn capex_spike_and_earnings_shortfall_each_pause_waiting_plan() -> Result<()> {
        for (metric, op, threshold, value) in [
            (CapexToOcf, GreaterThan, 75, 80),
            (OwnerEarningsPerShare, LessThan, 3, 2),
        ] {
            let p = workspace()?;
            define_operating_condition(&p, condition(metric.clone(), op, Some(threshold)))?;
            let report = evaluate_operating_conditions(
                &p,
                "QHMS",
                &[row(&metric, "FY2023", Some(value))],
                NOW,
            )?;
            assert!(
                matches!(report.results[0].verdict, PremiseChallenged { threshold: Some(t), .. } if t == Decimal::from(threshold))
            );
            assert_plan(&p, true)?;
            fs::remove_dir_all(p.repo_root)?;
        }
        Ok(())
    }

    #[test]
    fn missing_latest_value_never_falls_back_to_healthy_history() -> Result<()> {
        let p = workspace()?;
        define_operating_condition(&p, condition(OwnerEarningsPerShare, LessThan, Some(3)))?;
        let healthy = row(&OwnerEarningsPerShare, "FY2022", Some(4));
        let mut future = row(&OwnerEarningsPerShare, "FY2024", Some(1));
        future.disclosed_at_date = "2025-02-01".into();
        for rows in [
            vec![],
            vec![future.clone()],
            vec![healthy.clone(), row(&OwnerEarningsPerShare, "FY2023", None)],
        ] {
            let report = evaluate_operating_conditions(&p, "QHMS", &rows, NOW)?;
            assert!(matches!(
                report.results[0].verdict,
                NeedsManualVerification { .. }
            ));
        }
        let report = evaluate_operating_conditions(&p, "QHMS", &[future, healthy], NOW)?;
        assert!(
            matches!(report.results[0].verdict, Intact { observed_value, .. } if observed_value == Decimal::from(4))
        );
        assert_plan(&p, false)?;
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn gaps_and_nulls_break_a_drop_window_and_flat_is_not_a_drop() -> Result<()> {
        let p = workspace()?;
        define_operating_condition(
            &p,
            condition(Roic, DropsConsecutivePeriods { periods: 2 }, None),
        )?;
        let mut rows = [
            row(&Roic, "FY2020", Some(10)),
            row(&Roic, "FY2022", Some(9)),
            row(&Roic, "FY2023", Some(8)),
        ];
        let check =
            |rows: &[MetricObservation]| evaluate_operating_conditions(&p, "QHMS", rows, NOW);
        assert!(matches!(
            check(&rows)?.results[0].verdict,
            NeedsManualVerification { .. }
        ));
        assert!(matches!(
            check(&rows[1..])?.results[0].verdict,
            NeedsManualVerification { .. }
        ));
        rows[0] = row(&Roic, "FY2021", None);
        assert!(matches!(
            check(&rows)?.results[0].verdict,
            NeedsManualVerification { .. }
        ));
        rows[0].value = Some(Decimal::from(9));
        assert!(matches!(check(&rows)?.results[0].verdict, Intact { .. }));
        assert_plan(&p, false)?;
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn invalid_batch_cannot_partially_pause_a_plan() -> Result<()> {
        let p = workspace()?;
        define_operating_condition(&p, condition(Roic, LessThanOrEqual, Some(10)))?;
        let valid = row(&Roic, "FY2022", Some(10));
        let check_invalid = |bad| {
            assert!(evaluate_operating_conditions(&p, "QHMS", &[valid.clone(), bad], NOW).is_err());
        };
        check_invalid(valid.clone());
        let mut bad = row(&Roic, "FY2023", Some(8));
        bad.ticker = "OTHER".into();
        check_invalid(bad.clone());
        bad.ticker = "QHMS".into();
        bad.disclosed_at_date = "2023-02-29".into();
        check_invalid(bad.clone());
        bad.disclosed_at_date = "2024-02-29".into();
        for digest in ["x".repeat(64), "a".repeat(63)] {
            bad.source_sha256 = digest;
            check_invalid(bad.clone());
        }
        bad.source_sha256 = valid.source_sha256.clone();
        bad.source_ref.clear();
        check_invalid(bad);
        assert_plan(&p, false)?;
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_traversal_and_symlinks_for_directory_file_and_lock() -> Result<()> {
        use std::os::unix::fs::symlink;
        let p = workspace()?;
        let mut c = condition(Roic, LessThan, Some(10));
        c.ticker = "../outside".into();
        assert!(define_operating_condition(&p, c.clone()).is_err());
        assert!(list_operating_conditions(&p, "../outside").is_err());
        c.ticker = "QHMS".into();
        let dir = p.workbench_dir.join("operating_conditions");
        symlink(&p.repo_root, &dir)?;
        assert!(list_operating_conditions(&p, "QHMS").is_err());
        assert!(define_operating_condition(&p, c.clone()).is_err());
        fs::remove_file(&dir)?;
        fs::create_dir(&dir)?;
        let outside = p.repo_root.join("outside");
        fs::write(&outside, "[]")?;
        for name in [".store.lock", "QHMS.json"] {
            symlink(&outside, dir.join(name))?;
            assert!(define_operating_condition(&p, c.clone()).is_err());
            if name == "QHMS.json" {
                assert!(list_operating_conditions(&p, "QHMS").is_err());
            }
            fs::remove_file(dir.join(name))?;
        }
        assert_eq!(fs::read_to_string(outside)?, "[]");
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}

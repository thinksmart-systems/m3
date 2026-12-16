#![deny(clippy::float_arithmetic)]
//! Local premise checks. Observations are supplied for each check, never inferred from a plan.
pub use crate::operating_monitor_classify::ConditionCheckMode;
use crate::{
    Ticker, WorkspacePaths,
    model::{parse_decimal_token, serde_decimal_opt},
    store, valuation_plan,
};

#[path = "operating_monitor_provenance.rs"]
pub(crate) mod provenance;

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
    NoComparison,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_wording: Option<String>,
    #[serde(default)]
    pub check_mode: ConditionCheckMode,
    pub metric: OperatingMetricKind,
    pub op: ComparisonOp,
    #[serde(default, with = "serde_decimal_opt")]
    pub threshold: Option<Decimal>,
    pub disclosed_required: bool,
    pub created_at_ms: u64,
}

impl OperatingCondition {
    pub(crate) fn validate(&self) -> Result<()> {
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
        self.validate_mode()?;
        match self.op {
            ComparisonOp::NoComparison => {}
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
    /// Optional filing version or SEC accession number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filing_version: Option<String>,
    /// Optional measurement unit (e.g. `"percent"`, `"ratio"`, `"usd_per_share"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Optional denominator or basis (e.g. `"existing_members"`, `"all_members"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denominator: Option<String>,
    /// Optional comparability/definition identifier (e.g. `"same_cohort_renewal_v1"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_id: Option<String>,
    /// Optional owner-entered original manual wording preserved verbatim on verification notices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_note: Option<String>,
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
    /// Populated when `linked_judgment_version` is no longer the active confirmed eligible
    /// judgment (revoked or superseded); stale links never mutate or pause a newer plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_judgment_link_note: Option<String>,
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

pub(crate) fn guarded(path: &Path, directory: bool) -> Result<bool> {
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

pub(crate) fn directory(paths: &WorkspacePaths) -> Result<PathBuf> {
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
                if res.stale_judgment_link_note.is_none() {
                    active
                        .entry(res.condition_id.clone())
                        .or_insert(rec.clone());
                }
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
        if res.stale_judgment_link_note.is_some() {
            // A condition bound to a revoked/superseded judgment must clear any active Today
            // signal regardless of the current verdict (even `NeedsManualVerification`), while
            // preserving immutable `challenged_history`.
            active_challenges.remove(&res.condition_id);
        }
        match &res.verdict {
            OperatingConditionVerdict::PremiseChallenged { .. } => {
                let rec = ChallengedVerdictRecord {
                    condition_id: res.condition_id.clone(),
                    checked_at_ms: report.checked_at_ms,
                    verdict: res.verdict.clone(),
                };
                if res.stale_judgment_link_note.is_none() {
                    active_challenges.insert(res.condition_id.clone(), rec.clone());
                }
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
                // Missing/incomplete observations NEVER clear a non-stale active challenge.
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

fn is_active_confirmed_eligible_judgment(
    rec: &crate::understanding::CompanyUnderstandingRecord,
    version: u64,
) -> bool {
    crate::understanding::is_owner_eligible(rec)
        && rec.history.last().is_some_and(|v| v.version == version)
}

fn lock_linked_judgment(
    paths: &WorkspacePaths,
    ticker: &str,
    linked_version: u64,
) -> Result<fs::File> {
    let dir = crate::understanding::understanding_dir(paths);
    ensure!(
        guarded(&dir, true)?,
        "no understanding record exists for {ticker}"
    );
    let path = dir.join(".understanding.lock");
    guarded(&path, false)?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    lock.lock_shared()?;
    let rec = crate::understanding::load_understanding(paths, ticker)?.with_context(|| {
        format!(
            "cannot link operating condition for {ticker} to judgment v{linked_version}: no understanding record exists"
        )
    })?;
    ensure!(
        is_active_confirmed_eligible_judgment(&rec, linked_version),
        "cannot link {ticker} to judgment v{linked_version}: requires active human_direct confirmation, understood and willing_to_own=yes"
    );
    Ok(lock)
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
    // Keep the active version stable from A1 validation through the atomic append.
    let _judgment_lock = condition
        .linked_judgment_version
        .map(|v| lock_linked_judgment(paths, &condition.ticker, v))
        .transpose()?;
    condition.created_at_ms = store::now_ms();
    conditions.push(condition.clone());
    store::write_json_atomic(&dir.join(format!("{}.json", condition.ticker)), &conditions)?;
    Ok(condition)
}

// A fiscal index keeps quarter boundaries consecutive without conflating annual and quarterly data.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Period {
    Annual(u32),
    Quarterly(u32),
}

impl Period {
    pub(crate) fn parse(raw: &str) -> Result<Self> {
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
    paths: &WorkspacePaths,
    provenance: &provenance::ProvenanceIndex,
    ticker: &str,
    condition: &OperatingCondition,
    series: Option<&Series<'_>>,
) -> OperatingConditionVerdict {
    use OperatingConditionVerdict::*;
    let manual = |reason: &str| NeedsManualVerification {
        missing_metric: condition.metric.clone(),
        reason: reason.into(),
    };
    if condition.check_mode == ConditionCheckMode::ManualFilingRead {
        return manual(&format!(
            "Read the primary filing: {}",
            condition.description
        ));
    }
    let mut rows = series.into_iter().flatten().rev();
    let Some((&latest_period, latest)) = rows.next() else {
        return manual("metric not disclosed as of check date");
    };
    if let Err(reason) = provenance.verify_observation(paths, ticker, latest) {
        return manual(&reason);
    }
    let Some(observed_value) = latest.value else {
        return manual("latest value missing");
    };
    let challenged = match (condition.op, condition.threshold) {
        (
            ComparisonOp::LessThan
            | ComparisonOp::LessThanOrEqual
            | ComparisonOp::GreaterThan
            | ComparisonOp::GreaterThanOrEqual,
            Some(t),
        ) => {
            if let Some((_, prev)) = rows.next()
                && let Some(reason) =
                    provenance::check_series_comparability(&condition.metric, &[*prev, *latest])
            {
                return manual(&reason);
            }
            match condition.op {
                ComparisonOp::LessThan => observed_value < t,
                ComparisonOp::LessThanOrEqual => observed_value <= t,
                ComparisonOp::GreaterThan => observed_value > t,
                ComparisonOp::GreaterThanOrEqual => observed_value >= t,
                ComparisonOp::DropsConsecutivePeriods { .. } | ComparisonOp::NoComparison => false,
            }
        }
        (ComparisonOp::DropsConsecutivePeriods { periods }, _) => {
            let (mut period, mut value) = (latest_period, observed_value);
            let mut window: Vec<&MetricObservation> = vec![*latest];
            let mut dropping = true;
            for _ in 0..periods {
                let Some((&previous, row)) = rows.next() else {
                    return manual("insufficient fiscal history");
                };
                if !period.follows(previous) {
                    return manual("gap in fiscal history");
                }
                if let Err(reason) = provenance.verify_observation(paths, ticker, row) {
                    return manual(&reason);
                }
                let Some(prior) = row.value else {
                    return manual("missing value in comparison window");
                };
                window.push(*row);
                dropping &= value < prior;
                (period, value) = (previous, prior);
            }
            window.reverse();
            if let Some(reason) = provenance::check_series_comparability(&condition.metric, &window)
            {
                return manual(&reason);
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
    let understanding_rec = crate::understanding::load_understanding(paths, &ticker)?;
    let provenance_index = provenance::ProvenanceIndex::load(paths)?;
    let all = observations_by_metric(&ticker, observations, now_ms)?;
    let mut results = Vec::new();
    let mut challenged = Vec::new();
    for condition in conditions {
        if condition.check_mode == ConditionCheckMode::RecordOnly {
            continue;
        }
        let verdict = evaluate(
            paths,
            &provenance_index,
            &ticker,
            &condition,
            all.get(&condition.metric),
        );
        let stale_judgment_link_note = condition.linked_judgment_version.and_then(|ver| {
            let still_active = understanding_rec
                .as_ref()
                .is_some_and(|rec| is_active_confirmed_eligible_judgment(rec, ver));
            (!still_active).then(|| {
                format!(
                    "linked judgment v{ver} for {ticker} is no longer the active confirmed eligible judgment (revoked or superseded); skipped plan pause"
                )
            })
        });
        if stale_judgment_link_note.is_none()
            && matches!(verdict, OperatingConditionVerdict::PremiseChallenged { .. })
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
            stale_judgment_link_note,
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
pub(crate) mod tests {
    use super::*;
    use crate::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, load_valuation_history, save_valuation_plan,
    };
    use ComparisonOp::*;
    use OperatingConditionVerdict::*;
    use OperatingMetricKind::*;

    const NOW: u64 = 1_735_689_600_000; // 2025-01-01 UTC

    fn seed_verified_evidence(
        paths: &WorkspacePaths,
        ticker: &str,
        raw_sha256: &str,
    ) -> Result<String> {
        let report = crate::model::MungerReport {
            schema_version: crate::calculator::REPORT_SCHEMA_VERSION,
            computed_at_ms: NOW,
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

    pub(crate) fn workspace() -> Result<WorkspacePaths> {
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
        let _ = seed_verified_evidence(&paths, "QHMS", &"a1".repeat(32))?;
        Ok(paths)
    }

    fn condition(
        metric: OperatingMetricKind,
        op: ComparisonOp,
        threshold: Option<i32>,
    ) -> OperatingCondition {
        OperatingCondition {
            source_wording: None,
            check_mode: Default::default(),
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

    pub(crate) fn row(
        metric: &OperatingMetricKind,
        period: &str,
        value: Option<i32>,
    ) -> MetricObservation {
        MetricObservation {
            ticker: "QHMS".into(),
            metric: metric.clone(),
            fiscal_period: period.into(),
            disclosed_at_date: "2024-12-31".into(),
            value: value.map(Decimal::from),
            source_ref: format!("report/{period}"),
            source_sha256: "a1".repeat(32),
            filing_version: None,
            unit: None,
            denominator: None,
            definition_id: None,
            manual_note: None,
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
        let mut rows = [
            row(&metric, "2024-Q1", Some(90)),
            row(&metric, "2023-Q3", Some(92)),
            row(&metric, "2023-Q4", Some(91)),
        ];
        for r in &mut rows {
            r.unit = Some("percent".into());
            r.denominator = Some("existing_members".into());
        }
        provenance::bind_structured_disclosures(&p, "QHMS", "QHMS_renewal.json", &mut rows)?;
        for _ in 0..2 {
            let report = evaluate_operating_conditions(&p, "qhms", &rows, NOW)?;
            assert_eq!(report.paused_plan_version, Some(2));
            assert_eq!(
                report.results[0].verdict,
                PremiseChallenged {
                    prior_assumption: "Original premise".into(),
                    observed_value: Decimal::from(90),
                    threshold: None,
                    evidence_ref: rows[0].source_ref.clone(),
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
            let mut rows = [row(&metric, "FY2023", Some(value))];
            provenance::bind_structured_disclosures(&p, "QHMS", "QHMS_single.json", &mut rows)?;
            let report = evaluate_operating_conditions(&p, "QHMS", &rows, NOW)?;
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
        let mut healthy = row(&OwnerEarningsPerShare, "FY2022", Some(4));
        provenance::bind_structured_disclosures(
            &p,
            "QHMS",
            "QHMS_healthy.json",
            std::slice::from_mut(&mut healthy),
        )?;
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
        for r in &mut rows {
            r.unit = Some("percent".into());
        }
        provenance::bind_structured_disclosures(&p, "QHMS", "QHMS_roic_gap.json", &mut rows)?;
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
        rows[0].unit = Some("percent".into());
        assert!(matches!(
            check(&rows)?.results[0].verdict,
            NeedsManualVerification { .. }
        ));
        rows[0].value = Some(Decimal::from(9));
        provenance::bind_structured_disclosures(&p, "QHMS", "QHMS_roic_flat.json", &mut rows)?;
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

    #[test]
    fn a1_linked_judgment_binding_and_stale_link_protection() -> Result<()> {
        use crate::understanding::{
            ConfirmUnderstandingRequest, DraftUnderstandingRequest, JudgmentOrigin,
            OwnershipWillingness, SixQuestionNotes, UnderstandingLevel, confirm_understanding,
            revoke_understanding, save_understanding_draft,
        };

        let p = workspace()?;
        let base_notes = || SixQuestionNotes {
            how_it_makes_money: "Membership fees".into(),
            why_customers_stay: "Low unit cost".into(),
            why_competitors_cant_replace: "Scale".into(),
            where_cash_goes: "Disciplined clubs".into(),
            management_trust: "Aligned".into(),
            falsification_facts: vec!["CapEx/OCF > 0.50".into()],
            ..Default::default()
        };

        // 1. Non-existent linked_judgment_version (Some(999)) on workspace with NO understanding -> rejected!
        let mut bogus = condition(CapexToOcf, GreaterThan, Some(50));
        bogus.condition_id = "bogus_999".into();
        bogus.linked_judgment_version = Some(999);
        assert!(define_operating_condition(&p, bogus).is_err());

        // 2a. Draft-only understanding -> rejected!
        let draft = save_understanding_draft(
            &p,
            &DraftUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: base_notes(),
                change_summary: "Unconfirmed draft".into(),
            },
        )?;
        let mut draft_cond = condition(CapexToOcf, GreaterThan, Some(50));
        draft_cond.condition_id = "draft_v1".into();
        draft_cond.linked_judgment_version = Some(draft.current_version);
        assert!(define_operating_condition(&p, draft_cond).is_err());

        // 2b. Confirmed Understood + No (not owner-eligible) -> rejected!
        let not_willing = confirm_understanding(
            &p,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: draft.current_version,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::No,
                notes: base_notes(),
                change_summary: "Understood but unwilling to own".into(),
                evidence_snapshot_id: None,
            },
        )?;
        let mut not_willing_cond = condition(CapexToOcf, GreaterThan, Some(50));
        not_willing_cond.condition_id = "not_willing".into();
        not_willing_cond.linked_judgment_version = Some(not_willing.current_version);
        assert!(define_operating_condition(&p, not_willing_cond).is_err());

        // 3. Valid confirmed Understood + Yes judgment -> succeeds!
        let confirmed = confirm_understanding(
            &p,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: not_willing.current_version,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: base_notes(),
                change_summary: "Confirmed owner-eligible".into(),
                evidence_snapshot_id: None,
            },
        )?;
        let eligible_ver = confirmed.current_version;
        let mut linked = condition(CapexToOcf, GreaterThan, Some(50));
        linked.condition_id = "linked_capex".into();
        linked.linked_judgment_version = Some(eligible_ver);
        let saved = define_operating_condition(&p, linked)?;
        assert_eq!(saved.linked_judgment_version, Some(eligible_ver));

        // Trigger an active challenge while `eligible_ver` is still active so `active_challenges`
        // is populated before revocation.
        let mut active_rows = [MetricObservation {
            ticker: "QHMS".into(),
            metric: CapexToOcf,
            fiscal_period: "FY2023".into(),
            disclosed_at_date: "2024-02-15".into(),
            value: Some(Decimal::from(75)),
            source_sha256: String::new(),
            source_ref: String::new(),
            filing_version: None,
            unit: Some("percent".into()),
            denominator: None,
            definition_id: None,
            manual_note: None,
        }];
        provenance::bind_structured_disclosures(&p, "QHMS", "QHMS_capex.json", &mut active_rows)?;
        let active_challenge_report = evaluate_operating_conditions(&p, "QHMS", &active_rows, NOW)?;
        assert_eq!(active_challenge_report.active_challenges.len(), 1);
        assert_eq!(active_challenge_report.challenged_history.len(), 1);

        // 2c. Revoke that judgment -> trying to bind a new condition to the revoked OR superseded
        //     version MUST be rejected!
        let revoked = revoke_understanding(
            &p,
            "QHMS",
            eligible_ver,
            JudgmentOrigin::HumanDirect,
            "Premise broken",
        )?;
        for bad_ver in [eligible_ver, revoked.current_version] {
            let mut c = condition(Roic, LessThan, Some(10));
            c.condition_id = format!("bad_ver_{bad_ver}");
            c.linked_judgment_version = Some(bad_ver);
            assert!(define_operating_condition(&p, c).is_err());
        }

        // 3b. Re-confirm a newer judgment v_new and save a fresh unpaused valuation plan:
        //     evaluating the STALE condition bound to `eligible_ver` MUST note `stale_judgment_link_note`,
        //     MUST NOT mutate/pause the newer plan, and MUST NOT activate `active_challenges`!
        let reconfirmed = confirm_understanding(
            &p,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: revoked.current_version,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: base_notes(),
                change_summary: "Re-confirmed under new thesis".into(),
                evidence_snapshot_id: None,
            },
        )?;
        let current_plan_ver = load_valuation_history(&p, "QHMS")?
            .context("missing valuation history")?
            .current_version;
        let fresh_plan = save_valuation_plan(
            &p,
            &SaveValuationPlanRequest {
                ticker: "QHMS".into(),
                expected_version: current_plan_ver,
                scenarios: vec![],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(35)),
                    linked_judgment_version: Some(reconfirmed.current_version),
                    needs_review: false,
                    ..Default::default()
                },
                formula_description: None,
            },
        )?;
        assert!(!fresh_plan.waiting_plan.needs_review);

        let _ = seed_verified_evidence(&p, "QHMS", &"ab".repeat(32))?;
        let report = evaluate_operating_conditions(
            &p,
            "QHMS",
            &[MetricObservation {
                ticker: "QHMS".into(),
                metric: CapexToOcf,
                fiscal_period: "FY2024".into(),
                disclosed_at_date: "2024-12-31".into(),
                value: Some(Decimal::from(80)),
                source_sha256: "ab".repeat(32),
                source_ref: "FY2024 10-K".into(),
                filing_version: None,
                unit: None,
                denominator: None,
                definition_id: None,
                manual_note: None,
            }],
            NOW,
        )?;
        assert_eq!(report.paused_plan_version, None);
        assert!(report.active_challenges.is_empty());
        assert_eq!(report.results.len(), 1);
        assert!(report.results[0].stale_judgment_link_note.is_some());

        let after_plan = load_valuation_history(&p, "QHMS")?
            .context("missing valuation history after stale eval")?;
        assert_eq!(after_plan.current_version, fresh_plan.version);
        assert!(
            !after_plan
                .versions
                .last()
                .context("missing latest plan")?
                .waiting_plan
                .needs_review
        );

        // Even an empty-observation (`NeedsManualVerification`) check on the stale condition MUST
        // keep `active_challenges` empty (never resurrecting the stale prior challenge) while
        // preserving immutable `challenged_history`!
        let empty_after_stale = evaluate_operating_conditions(&p, "QHMS", &[], NOW + 1_000)?;
        assert!(empty_after_stale.active_challenges.is_empty());
        assert!(
            empty_after_stale.results[0]
                .stale_judgment_link_note
                .is_some()
        );
        assert!(!empty_after_stale.challenged_history.is_empty());

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn a2_unverified_provenance_and_comparability_mismatches_never_pause_plan() -> Result<()> {
        let p = workspace()?;
        let metric = CustomDisclosedMetric {
            name: "member_renewal_rate".into(),
        };
        define_operating_condition(
            &p,
            condition(metric.clone(), DropsConsecutivePeriods { periods: 2 }, None),
        )?;

        // 1. Exact audit repro: fabricated all-zero SHA-256 + `nonexistent` source_ref ->
        //    NeedsManualVerification (preserving manual_note), plan stays v1 (NOT paused),
        //    active_challenges empty!
        let fabricated_rows =
            [("FY2022", 92), ("FY2023", 91), ("FY2024", 90)].map(|(period, val)| {
                MetricObservation {
                    ticker: "QHMS".into(),
                    metric: metric.clone(),
                    fiscal_period: period.into(),
                    disclosed_at_date: "2024-12-31".into(),
                    value: Some(Decimal::from(val)),
                    source_sha256: "00".repeat(32),
                    source_ref: "nonexistent".into(),
                    filing_version: None,
                    unit: Some("percent".into()),
                    denominator: Some("existing_members".into()),
                    definition_id: Some("same_cohort_v1".into()),
                    manual_note: Some("Owner copied from earnings slides".into()),
                }
            });
        let fab_report = evaluate_operating_conditions(&p, "QHMS", &fabricated_rows, NOW)?;
        assert_eq!(fab_report.paused_plan_version, None);
        assert!(fab_report.active_challenges.is_empty());
        assert!(matches!(
            &fab_report.results[0].verdict,
            NeedsManualVerification { reason, .. }
                if reason.contains("all-zero") && reason.contains("Owner copied from earnings slides")
        ));
        assert_plan(&p, false)?;

        // 2. Wrong-ticker verified evidence snapshot (MSFT snapshot used for QHMS) ->
        //    NeedsManualVerification naming MSFT, NO pause!
        let msft_sha = "f0".repeat(32);
        let msft_snap_id = seed_verified_evidence(&p, "MSFT", &msft_sha)?;
        let wrong_ticker_rows =
            [("FY2022", 92), ("FY2023", 91), ("FY2024", 90)].map(|(period, val)| {
                MetricObservation {
                    ticker: "QHMS".into(),
                    metric: metric.clone(),
                    fiscal_period: period.into(),
                    disclosed_at_date: "2024-12-31".into(),
                    value: Some(Decimal::from(val)),
                    source_sha256: msft_sha.clone(),
                    source_ref: msft_snap_id.clone(),
                    filing_version: None,
                    unit: Some("percent".into()),
                    denominator: Some("existing_members".into()),
                    definition_id: Some("same_cohort_v1".into()),
                    manual_note: None,
                }
            });
        let wrong_report = evaluate_operating_conditions(&p, "QHMS", &wrong_ticker_rows, NOW)?;
        assert_eq!(wrong_report.paused_plan_version, None);
        assert!(wrong_report.active_challenges.is_empty());
        assert!(matches!(
            &wrong_report.results[0].verdict,
            NeedsManualVerification { reason, .. } if reason.contains("MSFT")
        ));
        assert_plan(&p, false)?;

        // 3. Unit mismatch (`percent` 92 vs `ratio` 0.91) with verified QHMS provenance ->
        //    NeedsManualVerification, NO pause!
        let mut mixed_units = [
            row(&metric, "FY2022", Some(92)),
            row(&metric, "FY2023", Some(91)),
            row(&metric, "FY2024", Some(90)),
        ];
        for r in &mut mixed_units {
            r.denominator = Some("existing_members".into());
        }
        mixed_units[0].unit = Some("percent".into());
        mixed_units[1].unit = Some("ratio".into());
        mixed_units[1].value = Some(Decimal::new(91, 2));
        mixed_units[2].unit = Some("ratio".into());
        mixed_units[2].value = Some(Decimal::new(90, 2));
        provenance::bind_structured_disclosures(&p, "QHMS", "QHMS_units.json", &mut mixed_units)?;
        let unit_report = evaluate_operating_conditions(&p, "QHMS", &mixed_units, NOW)?;
        assert_eq!(unit_report.paused_plan_version, None);
        assert!(matches!(
            &unit_report.results[0].verdict,
            NeedsManualVerification { reason, .. } if reason.contains("non-comparable units")
        ));
        assert_plan(&p, false)?;

        // 4. Denominator/basis change (`existing_members` -> `all_members`) & definition_id change ->
        //    NeedsManualVerification, NO pause!
        let mut changed_denom = [
            row(&metric, "FY2022", Some(92)),
            row(&metric, "FY2023", Some(91)),
            row(&metric, "FY2024", Some(90)),
        ];
        for r in &mut changed_denom {
            r.unit = Some("percent".into());
        }
        changed_denom[0].denominator = Some("existing_members".into());
        changed_denom[1].denominator = Some("existing_members".into());
        changed_denom[2].denominator = Some("all_members".into());
        provenance::bind_structured_disclosures(&p, "QHMS", "QHMS_denom.json", &mut changed_denom)?;
        let denom_report = evaluate_operating_conditions(&p, "QHMS", &changed_denom, NOW)?;
        assert_eq!(denom_report.paused_plan_version, None);
        assert!(matches!(
            &denom_report.results[0].verdict,
            NeedsManualVerification { reason, .. } if reason.contains("denominator/basis")
        ));
        assert_plan(&p, false)?;

        let mut changed_def = [
            row(&metric, "FY2022", Some(92)),
            row(&metric, "FY2023", Some(91)),
            row(&metric, "FY2024", Some(90)),
        ];
        for r in &mut changed_def {
            r.unit = Some("percent".into());
            r.denominator = Some("existing_members".into());
        }
        changed_def[0].definition_id = Some("cohort_v1".into());
        changed_def[1].definition_id = Some("cohort_v1".into());
        changed_def[2].definition_id = Some("cohort_v2".into());
        provenance::bind_structured_disclosures(&p, "QHMS", "QHMS_def.json", &mut changed_def)?;
        let def_report = evaluate_operating_conditions(&p, "QHMS", &changed_def, NOW)?;
        assert_eq!(def_report.paused_plan_version, None);
        assert!(matches!(
            &def_report.results[0].verdict,
            NeedsManualVerification { reason, .. } if reason.contains("definition_id")
        ));
        assert_plan(&p, false)?;

        // 5. Malformed unrelated snapshot JSON MUST NOT discard valid verified snapshots!
        fs::write(
            crate::evidence_snapshot::evidence_snapshots_dir(&p).join("ev-corrupt.json"),
            b"{not valid json",
        )?;

        // 6. Genuine CIK-bound raw SEC Company Facts file (`CIK0000909832-<sha>.json`, no
        //    top-level `ticker` field) resolves via watchlist CIK; and unlabeled ROIC crossing
        //    1.0 (`1.2 -> 0.9 -> 0.6`) validly evaluates PremiseChallenged!
        let wl = crate::model::WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "SPY".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![crate::model::CompanyEntry {
                ticker: "QHMS".into(),
                cik: Some("0000909832".into()),
                name: "Qinghe".into(),
                bucket: crate::model::Bucket::Core,
                circle: "Clubs".into(),
                source: crate::model::DataSource::SecEdgar,
                currency: "USD".into(),
                too_hard_reason: None,
                assumptions: crate::model::ValuationAssumptions {
                    multiple_low: Decimal::from(15),
                    multiple_high: Decimal::from(18),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(6),
                    strike_price_override: None,
                },
            }],
        };
        store::write_json_atomic(&p.watchlist_path(), &wl)?;
        let raw_bytes = br#"{"cik":909832,"entityName":"Qinghe Membership Store","disclosures":[{"metric":"roic","fiscal_period":"FY2022","value":"1.2","unit":"ratio"},{"metric":"roic","fiscal_period":"FY2023","value":"0.9","unit":"ratio"},{"metric":"roic","fiscal_period":"FY2024","value":"0.6","unit":"ratio"}]}"#;
        let raw_sha = provenance::sha256_hex(raw_bytes);
        let raw_rel = format!("data/munger/lake/raw/sec/preserved/CIK0000909832-{raw_sha}.json");
        let raw_full = p.repo_root.join(&raw_rel);
        fs::create_dir_all(raw_full.parent().expect("parent"))?;
        fs::write(&raw_full, raw_bytes)?;

        let mut roic_cond = condition(Roic, DropsConsecutivePeriods { periods: 2 }, None);
        roic_cond.condition_id = "roic_crossing_one".into();
        define_operating_condition(&p, roic_cond)?;
        let roic_rows = [
            ("FY2022", Decimal::new(12, 1)),
            ("FY2023", Decimal::new(9, 1)),
            ("FY2024", Decimal::new(6, 1)),
        ]
        .map(|(period, val)| {
            let mut r = row(&Roic, period, None);
            r.value = Some(val);
            r.source_sha256 = raw_sha.clone();
            r.source_ref = raw_rel.clone();
            r.unit = Some("ratio".into());
            r
        });
        let roic_report = evaluate_operating_conditions(&p, "QHMS", &roic_rows, NOW)?;
        assert_eq!(roic_report.paused_plan_version, Some(2));
        assert!(
            roic_report
                .results
                .iter()
                .any(|r| r.condition_id == "roic_crossing_one"
                    && matches!(r.verdict, PremiseChallenged { .. }))
        );

        // 7. Genuine verified QHMS disclosure + consistent unit/denominator/definition_id ->
        //    validly evaluates PremiseChallenged!
        let mut verified_rows = [
            row(&metric, "FY2022", Some(92)),
            row(&metric, "FY2023", Some(91)),
            row(&metric, "FY2024", Some(90)),
        ];
        for r in &mut verified_rows {
            r.unit = Some("percent".into());
            r.denominator = Some("existing_members".into());
            r.definition_id = Some("same_cohort_v1".into());
        }
        provenance::bind_structured_disclosures(&p, "QHMS", "QHMS_ok.json", &mut verified_rows)?;
        let ok_report = evaluate_operating_conditions(&p, "QHMS", &verified_rows, NOW)?;
        assert!(matches!(
            ok_report.results[0].verdict,
            PremiseChallenged { .. }
        ));
        assert_plan(&p, true)?;

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}

#![deny(clippy::float_arithmetic)]
//! Inspect one recorded comparison without consulting current filings or owner state.
use crate::{
    Ticker,
    method_study::{
        FilingProvenance, MethodStudy, OperatingOutcome, PointInTimeObservation, RunDiscipline,
        ScreenerRule,
    },
    model::{serde_decimal, serde_decimal_opt},
};
use anyhow::{Context, Result, ensure};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseAuditBucket {
    Selected,
    MisSelected,
    Missed,
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseAuditRule {
    Baseline,
    #[default]
    Variant,
}

#[derive(Debug, Serialize)]
pub struct RuleCheck {
    pub metric: &'static str,
    pub operator: &'static str,
    #[serde(with = "serde_decimal")]
    pub threshold: Decimal,
    #[serde(with = "serde_decimal_opt")]
    pub actual: Option<Decimal>,
    pub passed: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct RuleDecision {
    pub passed: Option<bool>,
    pub checks: Vec<RuleCheck>,
}

// A missing input makes the entire conjunction unknown, even after a failed check.
fn verdict(mut checks: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    checks.try_fold(true, |pass, check| Some(pass & check?))
}

impl ScreenerRule {
    fn checks(&self, row: &PointInTimeObservation) -> impl Iterator<Item = RuleCheck> {
        let minimum = |metric, threshold: Option<Decimal>, actual: Option<Decimal>| {
            threshold.map(|threshold| RuleCheck {
                metric,
                operator: ">=",
                threshold,
                actual,
                passed: actual.map(|v| v >= threshold),
            })
        };
        [
            minimum("avg_5y_roic", self.min_avg_5y_roic, row.avg_5y_roic),
            minimum(
                "incremental_roic",
                self.min_incremental_roic,
                row.incremental_roic,
            ),
            minimum(
                "owner_earnings_per_share",
                self.min_owner_earnings_per_share,
                row.owner_earnings_per_share,
            ),
            self.max_net_debt_to_ebit.map(|threshold| RuleCheck {
                metric: "net_debt_to_ebit",
                operator: "<=",
                threshold,
                actual: row.net_debt_to_ebit,
                passed: row.net_debt_to_ebit.map(|v| v <= threshold),
            }),
        ]
        .into_iter()
        .flatten()
    }

    pub(crate) fn matches(&self, row: &PointInTimeObservation) -> Option<bool> {
        verdict(self.checks(row).map(|c| c.passed))
    }

    fn evaluate(&self, row: &PointInTimeObservation) -> RuleDecision {
        let checks: Vec<_> = self.checks(row).collect();
        let passed = verdict(checks.iter().map(|c| c.passed));
        RuleDecision { passed, checks }
    }
}

#[derive(Debug, Serialize)]
pub struct StudyCase<'a> {
    pub bucket: CaseAuditBucket,
    pub ticker: &'a Ticker,
    pub fiscal_period: &'a str,
    pub disclosed_at_date: &'a str,
    pub revision: u32,
    pub evidence_snapshot_id: Option<&'a str>,
    pub filing_provenance: Option<&'a FilingProvenance>,
    #[serde(with = "serde_decimal_opt")]
    pub avg_5y_roic: Option<Decimal>,
    #[serde(with = "serde_decimal_opt")]
    pub incremental_roic: Option<Decimal>,
    #[serde(with = "serde_decimal_opt")]
    pub owner_earnings_per_share: Option<Decimal>,
    #[serde(with = "serde_decimal_opt")]
    pub net_debt_to_ebit: Option<Decimal>,
    pub baseline: RuleDecision,
    pub variant: RuleDecision,
    pub subsequent_operating_outcome: Option<&'a OperatingOutcome>,
    pub outcome_provenance: Option<&'a FilingProvenance>,
    pub delisted_at_date: Option<&'a str>,
    pub evidence_gaps: Vec<&'static str>,
    pub eligible_for_personal_portfolio: bool,
}

#[derive(Debug, Serialize)]
pub struct CaseAudit<'a> {
    pub study_id: &'a str,
    pub attempt: usize,
    pub as_of_date: &'a str,
    pub rule: CaseAuditRule,
    #[serde(with = "serde_decimal")]
    pub good_roic: Decimal,
    pub holdout_sealed: bool,
    pub scope_limited: bool,
    pub cases: Vec<StudyCase<'a>>,
    pub correct_rejections: usize,
    pub eligible_for_personal_portfolio: bool,
    pub never_writes_investable_list: bool,
}

impl MethodStudy {
    /// Attempt numbers start at one. Only the chosen rule determines bucket membership.
    pub fn inspect_cases(
        &self,
        attempt: Option<usize>,
        rule: CaseAuditRule,
        bucket: Option<CaseAuditBucket>,
    ) -> Result<CaseAudit<'_>> {
        use CaseAuditBucket::*;
        let reg = &self.registration;
        ensure!(!self.runs.is_empty(), "study has no recorded attempts");
        let attempt = attempt.unwrap_or(self.runs.len());
        let run = attempt
            .checked_sub(1)
            .and_then(|i| self.runs.get(i))
            .context("attempt must be between 1 and the number of recorded runs")?;
        // Never consult cumulative exposure or another attempt. Repeated openings
        // are exploratory too, so redact their stored final-window events here.
        let sealed =
            run.discipline == RunDiscipline::Exploratory || !run.inspected_holdout_this_run;
        let visible = |day: &str| !sealed || !reg.holdout_window.contains(day);
        let mut cases = Vec::new();
        let mut correct_rejections = 0;
        let mut scope_limited = run.scope_limited;
        for row in &run.observations {
            let baseline = reg.baseline_rule.evaluate(row);
            let variant = run.variant_rule.evaluate(row);
            let decision = match rule {
                CaseAuditRule::Baseline => &baseline,
                CaseAuditRule::Variant => &variant,
            };
            let filing = row
                .evidence_snapshot_id
                .as_ref()
                .and_then(|id| run.observation_provenance.get(id));
            let outcome = row
                .subsequent_operating_outcome
                .as_ref()
                .filter(|o| visible(&o.observed_at_date));
            // Even the completeness flag must not reveal that a hidden label exists.
            scope_limited |= outcome.is_none();
            let later = outcome
                .and_then(|o| o.evidence_snapshot_id.as_ref())
                .and_then(|id| run.observation_provenance.get(id));
            let delisted = row.delisted_at_date.as_deref().filter(|day| visible(day));
            let mut gaps = Vec::new();
            if filing.is_none() {
                gaps.push("missing_filing_provenance");
            }
            gaps.extend(
                decision
                    .checks
                    .iter()
                    .filter(|c| c.actual.is_none())
                    .map(|c| c.metric),
            );
            let failed = delisted.is_some_and(|day| day > run.as_of_date.as_str());
            if !failed && later.is_none() {
                gaps.push(if outcome.is_some() {
                    "missing_outcome_provenance"
                } else {
                    "missing_subsequent_operating_outcome"
                });
                // D1 intentionally makes a missing and a masked label indistinguishable.
                if sealed && outcome.is_none() {
                    gaps.push("holdout_sealed");
                }
            }
            let good = !failed && outcome.is_some_and(|o| o.roic >= reg.good_roic);
            let classification = match (decision.passed, good) {
                _ if !gaps.is_empty() => Unknown,
                (None, _) => Unknown,
                (Some(true), true) => Selected,
                (Some(true), false) => MisSelected,
                (Some(false), true) => Missed,
                (Some(false), false) => {
                    correct_rejections += 1;
                    continue;
                }
            };
            if bucket.is_some_and(|b| b != classification) {
                continue;
            }
            cases.push(StudyCase {
                bucket: classification,
                ticker: &row.ticker,
                fiscal_period: &row.fiscal_period,
                disclosed_at_date: &row.disclosed_at_date,
                revision: row.revision,
                evidence_snapshot_id: row.evidence_snapshot_id.as_deref(),
                filing_provenance: filing,
                avg_5y_roic: row.avg_5y_roic,
                incremental_roic: row.incremental_roic,
                owner_earnings_per_share: row.owner_earnings_per_share,
                net_debt_to_ebit: row.net_debt_to_ebit,
                baseline,
                variant,
                subsequent_operating_outcome: outcome,
                outcome_provenance: later,
                delisted_at_date: delisted,
                evidence_gaps: gaps,
                eligible_for_personal_portfolio: false,
            });
        }
        Ok(CaseAudit {
            study_id: &reg.study_id,
            attempt,
            as_of_date: &run.as_of_date,
            rule,
            good_roic: reg.good_roic,
            holdout_sealed: sealed,
            scope_limited,
            cases,
            correct_rejections,
            eligible_for_personal_portfolio: false,
            never_writes_investable_list: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence_snapshot;
    use crate::method_study::{
        load_study, register_study, run_study,
        tests::{MARCH, fixture, sample},
    };
    use std::fs;

    #[test]
    fn inspect_compares_both_rules_against_preserved_business_evidence() -> Result<()> {
        use CaseAuditBucket::*;
        let p = fixture("cases", true)?;
        let mut rows = vec![
            sample(&p, "A", 30, 30)?,
            sample(&p, "B", 30, 2)?,
            sample(&p, "C", 2, 30)?,
            sample(&p, "D", 30, 30)?,
            sample(&p, "E", 30, 30)?,
            sample(&p, "F", 2, 2)?,
        ];
        rows[3]["net_debt_to_ebit"] = serde_json::Value::Null;
        rows[4]["delisted_at_date"] = "2024-11-01".into();
        let tuned = ScreenerRule {
            min_avg_5y_roic: Some(Decimal::TEN),
            max_net_debt_to_ebit: Some(Decimal::ZERO),
            ..Default::default()
        };
        let input = serde_json::to_vec(&rows)?;
        let expected: Vec<PointInTimeObservation> = serde_json::from_slice(&input)?;
        run_study(&p, "test", &input, MARCH, false, Some(tuned))?;
        let study = load_study(&p, "test")?;
        let audit = study.inspect_cases(None, CaseAuditRule::Variant, None)?;
        assert_eq!(audit.as_of_date, MARCH);
        assert_eq!(audit.correct_rejections, 1);
        assert_eq!(
            audit.cases.iter().map(|c| c.bucket).collect::<Vec<_>>(),
            [Selected, MisSelected, Missed, Unknown, MisSelected]
        );
        for (case, input) in audit.cases.iter().zip(&expected) {
            assert_eq!(case.ticker, &input.ticker);
            assert_eq!(case.revision, input.revision);
            assert_eq!(case.disclosed_at_date, input.disclosed_at_date);
            assert_eq!(case.avg_5y_roic, input.avg_5y_roic);
            assert_eq!(
                case.owner_earnings_per_share,
                input.owner_earnings_per_share
            );
            assert_eq!(
                case.evidence_snapshot_id,
                input.evidence_snapshot_id.as_deref()
            );
            let actual = case.subsequent_operating_outcome.context("later facts")?;
            let later = input
                .subsequent_operating_outcome
                .as_ref()
                .context("test outcome")?;
            assert_eq!(actual.roic, later.roic);
            assert_eq!(actual.observed_at_date, later.observed_at_date);
            assert_eq!(actual.evidence_snapshot_id, later.evidence_snapshot_id);
            for (id, source) in [
                (case.evidence_snapshot_id, case.filing_provenance),
                (
                    actual.evidence_snapshot_id.as_deref(),
                    case.outcome_provenance,
                ),
            ] {
                let snapshot = evidence_snapshot::load_evidence_snapshot(&p, id.context("ID")?)?;
                assert_eq!(
                    source.context("provenance")?.source_sha256,
                    snapshot.source_sha256.context("SHA")?
                );
            }
            assert!(!case.eligible_for_personal_portfolio);
        }
        let missing = &audit.cases[3];
        assert_eq!(missing.evidence_gaps, ["net_debt_to_ebit"]);
        assert_eq!(missing.baseline.passed, Some(true));
        assert_eq!(missing.variant.passed, None);
        assert_eq!(audit.cases[4].delisted_at_date, Some("2024-11-01"));
        let selected = study.inspect_cases(Some(1), CaseAuditRule::Baseline, Some(Selected))?;
        assert_eq!(selected.cases.len(), 2);
        assert_eq!(selected.cases[1].ticker.as_str(), "D");
        assert!(
            !p.watchlist_path().exists() && !crate::understanding::understanding_dir(&p).exists()
        );
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn only_independent_attempt_reveals_holdout_facts_and_sources() -> Result<()> {
        let p = fixture("audit-seal", true)?;
        let mut reg = load_study(&p, "test")?.registration;
        reg.study_id = "sealed".into();
        reg.holdout_window.start_date = "2024-09-01".into();
        reg.holdout_window.end_date = "2024-12-31".into();
        register_study(&p, reg, true, true)?;
        let mut row = sample(&p, "X", 30, 2)?;
        row["delisted_at_date"] = "2024-12-31".into();
        let input = serde_json::to_vec(&[row])?;
        for open in [false, true, true] {
            run_study(&p, "sealed", &input, MARCH, open, None)?;
        }
        let study = load_study(&p, "sealed")?;
        let inspect = |attempt| study.inspect_cases(Some(attempt), CaseAuditRule::Baseline, None);
        let opened = inspect(2)?;
        let case = &opened.cases[0];
        assert_eq!(case.bucket, CaseAuditBucket::MisSelected);
        let sha = &case
            .outcome_provenance
            .context("later filing")?
            .source_sha256;
        let id = case
            .subsequent_operating_outcome
            .and_then(|o| o.evidence_snapshot_id.as_deref())
            .context("outcome ID")?;
        for attempt in [1, 3] {
            let audit = inspect(attempt)?;
            assert!(audit.holdout_sealed && audit.scope_limited);
            assert_eq!(audit.cases[0].bucket, CaseAuditBucket::Unknown);
            assert_eq!(
                audit.cases[0].evidence_gaps,
                ["missing_subsequent_operating_outcome", "holdout_sealed"]
            );
            let json = serde_json::to_string(&audit)?;
            for hidden in [id, sha, "2024-09-01", "2024-12-31"] {
                assert!(!json.contains(hidden));
            }
        }
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}

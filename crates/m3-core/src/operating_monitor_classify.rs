#![deny(clippy::float_arithmetic)]
//! The owner chooses how to check a doubt. Free text never implies a numeric rule.
use crate::{
    Ticker,
    operating_monitor::{ComparisonOp, OperatingCondition, OperatingMetricKind},
};
use anyhow::{Result, ensure};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionCheckMode {
    RecordOnly,
    // Pre-existing conditions all have a comparison, including custom disclosure series.
    #[default]
    AutoCheckable,
    ManualFilingRead,
}

impl OperatingCondition {
    /// Build the exact condition for review. `define_operating_condition` rechecks the
    /// signed version in the target workspace at commit time.
    pub fn from_wording(
        condition_id: String,
        ticker: &str,
        judgment_version: u64,
        wording: String,
        check_mode: ConditionCheckMode,
        comparison: Option<(OperatingMetricKind, ComparisonOp, Option<Decimal>)>,
    ) -> Result<Self> {
        ensure!(
            comparison.is_some() == (check_mode == ConditionCheckMode::AutoCheckable),
            "only automatic checks require a comparison"
        );
        let (metric, op, threshold) = comparison.unwrap_or_else(|| {
            (
                OperatingMetricKind::CustomDisclosedMetric {
                    name: wording.trim().into(),
                },
                ComparisonOp::NoComparison,
                None,
            )
        });
        let condition = Self {
            condition_id,
            ticker: Ticker::parse(ticker)?.into_inner(),
            linked_judgment_version: Some(judgment_version),
            description: wording.trim().into(),
            source_wording: Some(wording),
            check_mode,
            metric,
            op,
            threshold,
            disclosed_required: check_mode != ConditionCheckMode::RecordOnly,
            created_at_ms: 0,
        };
        condition.validate()?;
        Ok(condition)
    }

    pub(crate) fn validate_mode(&self) -> Result<()> {
        let auto = self.check_mode == ConditionCheckMode::AutoCheckable;
        ensure!(
            auto == (self.op != ComparisonOp::NoComparison),
            "comparison incompatible with check mode"
        );
        if auto && self.source_wording.is_none() {
            return Ok(()); // Legacy monitor / CLI definition.
        }
        ensure!(
            self.source_wording
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty())
                && self.linked_judgment_version.is_some(),
            "owner wording and judgment version required"
        );
        if auto {
            ensure!(
                matches!(
                    self.metric,
                    OperatingMetricKind::OwnerEarningsPerShare | OperatingMetricKind::Roic
                ),
                "unsupported automatic metric for owner wording"
            );
        } else {
            ensure!(
                matches!(
                    self.metric,
                    OperatingMetricKind::CustomDisclosedMetric { .. }
                ) && self.threshold.is_none(),
                "qualitative questions cannot carry a numeric rule"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        operating_monitor::{
            OperatingConditionVerdict::*,
            define_operating_condition, evaluate_operating_conditions, list_operating_conditions,
            tests::{row, workspace},
        },
        understanding::*,
    };
    use ConditionCheckMode::*;
    use OperatingMetricKind::*;

    #[test]
    fn only_standard_rules_check_evidence_and_all_wording_requires_active_confirmation()
    -> Result<()> {
        let p = workspace()?;
        let build = |id: &str, text: &str, mode, rule| {
            OperatingCondition::from_wording(id.into(), "qhms", 1, text.into(), mode, rule)
        };
        let question = "  老会员续费率是否连续两期下降？ ";
        let manual = build("read", question, ManualFilingRead, None)?;
        let note = build("note", "Check pricing power", RecordOnly, None)?;
        let drops = ComparisonOp::DropsConsecutivePeriods { periods: 2 };
        assert!(
            build(
                "bad",
                question,
                AutoCheckable,
                Some((manual.metric.clone(), drops, None))
            )
            .is_err()
        );
        assert!(build("empty", " ", RecordOnly, None).is_err());
        let earnings = build(
            "eps",
            "Cash per share?",
            AutoCheckable,
            Some((
                OwnerEarningsPerShare,
                ComparisonOp::LessThan,
                Some(Decimal::new(305, 2)),
            )),
        )?;
        let roic = build(
            "return",
            "Returns slipping?",
            AutoCheckable,
            Some((Roic, drops, None)),
        )?;
        let conditions = [manual, note, earnings, roic];
        for c in &conditions {
            assert!(define_operating_condition(&p, c.clone()).is_err());
        }
        let mut req = ConfirmUnderstandingRequest {
            ticker: "QHMS".into(),
            expected_version: 0,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: SixQuestionNotes {
                how_it_makes_money: "Fees".into(),
                why_customers_stay: "Prices".into(),
                why_competitors_cant_replace: "Scale".into(),
                where_cash_goes: "Stores".into(),
                management_trust: "Aligned".into(),
                falsification_facts: vec!["Renewals fall".into()],
                ..Default::default()
            },
            change_summary: "Membership model".into(),
            evidence_snapshot_id: None,
        };
        confirm_understanding(&p, &req)?;
        for c in &conditions {
            define_operating_condition(&p, c.clone())?;
        }
        let saved = list_operating_conditions(&p, "QHMS")?;
        assert_eq!(saved[0].source_wording.as_deref(), Some(question));
        for (c, original) in saved.iter().zip(&conditions) {
            assert_eq!(c.linked_judgment_version, Some(1));
            assert_eq!(c.check_mode, original.check_mode);
        }
        let mut obs = [
            row(&saved[0].metric, "FY2024", Some(90)),
            row(&saved[1].metric, "FY2024", Some(9)),
            row(&OwnerEarningsPerShare, "FY2024", Some(3)),
            row(&Roic, "FY2022", Some(15)),
            row(&Roic, "FY2023", Some(14)),
            row(&Roic, "FY2024", Some(13)),
        ];
        for r in &mut obs {
            r.unit = Some("percent".into());
        }
        crate::operating_monitor::provenance::bind_structured_disclosures(
            &p,
            "QHMS",
            "QHMS_classify.json",
            &mut obs,
        )?;
        let report = evaluate_operating_conditions(&p, "QHMS", &obs, 1_735_689_600_000)?;
        assert_eq!(report.results.len(), 3);
        assert!(
            matches!(&report.results[0].verdict, NeedsManualVerification { reason, .. } if reason.contains(question.trim()))
        );
        assert!(report.active_challenges.contains_key("eps"));
        assert!(report.active_challenges.contains_key("return"));
        assert_eq!(report.challenged_history.len(), 2);

        req.expected_version = 1;
        confirm_understanding(&p, &req)?;
        let stale = build("later", "What changed?", RecordOnly, None)?;
        assert!(define_operating_condition(&p, stale).is_err());
        assert_eq!(list_operating_conditions(&p, "QHMS")?, saved);
        std::fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn old_json_keeps_numeric_comparisons_without_inventing_a_source_or_signature() -> Result<()> {
        let c: OperatingCondition = serde_json::from_str(
            r#"{
            "condition_id":"prior","ticker":"QHMS","description":"old",
            "metric":{"custom_disclosed_metric":{"name":"renewals"}},
            "op":"less_than","threshold":"0.905","disclosed_required":true,"created_at_ms":42
        }"#,
        )?;
        c.validate()?;
        assert_eq!(c.check_mode, AutoCheckable);
        assert_eq!(c.source_wording, None);
        assert_eq!(c.linked_judgment_version, None);
        assert_eq!(c.threshold, Some(Decimal::new(905, 3)));
        Ok(())
    }
}

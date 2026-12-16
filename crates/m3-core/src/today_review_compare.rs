//! Side-by-side historical evidence comparison loader for P4 "Today" review items (A4).
//!
//! Given a [`TodayReviewItem`], loads the **exact** bound historical owner judgment version
//! (`judgment_version`) and the **exact** bound historical valuation plan version (`plan_version`)
//! plus their referenced point-in-time evidence snapshot metadata, alongside the item's new facts
//! and explicit evidence gaps.
//!
//! Safety invariants:
//! - NEVER silently substitutes a newer judgment version, newer valuation plan version, or current
//!   filing when the bound historical record or evidence snapshot is missing.
//! - Rejects any item whose `ticker`, `judgment_version`, or `plan_version` contradicts its
//!   canonical `item_key`.
//! - Provides [`verify_comparison_action_guard`] so UI actions from the comparison drawer refuse
//!   to resolve/write when the active review item changed ticker, key, or bound versions.

use super::{
    ConditionCheckOutcome, PriceVsWillingSummary, ReviewCategory, TodayReviewItem, parse_item_key,
};
use crate::evidence_snapshot;
use crate::model::serde_decimal_opt;
use crate::store::WorkspacePaths;
use crate::understanding::{
    self, JudgmentOrigin, JudgmentStatus, OwnershipWillingness, UnderstandingLevel,
    UnderstandingVersion,
};
use crate::valuation_plan::{self, ValuationPlanVersion, ValuationScenarioResult};
use anyhow::{Result, bail};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Exact historical owner judgment version bound to a [`TodayReviewItem`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoricalJudgmentSnapshot {
    pub version: u64,
    pub status: JudgmentStatus,
    pub understanding: UnderstandingLevel,
    pub willing_to_own: OwnershipWillingness,
    pub origin: JudgmentOrigin,
    pub how_it_makes_money: String,
    pub why_customers_stay: String,
    pub why_competitors_cant_replace: String,
    pub where_cash_goes: String,
    pub management_trust: String,
    pub falsification_facts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_knowledge: Option<String>,
    #[serde(default)]
    pub change_summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_at_ms: Option<u64>,
}

impl From<&UnderstandingVersion> for HistoricalJudgmentSnapshot {
    fn from(v: &UnderstandingVersion) -> Self {
        Self {
            version: v.version,
            status: v.status,
            understanding: v.understanding,
            willing_to_own: v.willing_to_own,
            origin: v.origin,
            how_it_makes_money: v.notes.how_it_makes_money.clone(),
            why_customers_stay: v.notes.why_customers_stay.clone(),
            why_competitors_cant_replace: v.notes.why_competitors_cant_replace.clone(),
            where_cash_goes: v.notes.where_cash_goes.clone(),
            management_trust: v.notes.management_trust.clone(),
            falsification_facts: v.notes.falsification_facts.clone(),
            missing_knowledge: v.notes.missing_knowledge.clone(),
            change_summary: v.change_summary.clone(),
            evidence_snapshot_id: v.evidence_snapshot_id.clone(),
            confirmed_at_ms: v.confirmed_at_ms,
        }
    }
}

/// Exact historical valuation plan version bound to a [`TodayReviewItem`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoricalValuationSnapshot {
    pub version: u64,
    pub created_at_ms: u64,
    pub formula_description: String,
    pub scenarios: Vec<ValuationScenarioResult>,
    #[serde(default, with = "serde_decimal_opt")]
    pub willing_price: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub alert_price: Option<Decimal>,
    #[serde(default)]
    pub waiting_reason: String,
    #[serde(default)]
    pub needs_review: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_judgment_version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_snapshot_id: Option<String>,
}

impl From<&ValuationPlanVersion> for HistoricalValuationSnapshot {
    fn from(v: &ValuationPlanVersion) -> Self {
        Self {
            version: v.version,
            created_at_ms: v.created_at_ms,
            formula_description: v.formula_description.clone(),
            scenarios: v.scenarios.clone(),
            willing_price: v.waiting_plan.willing_price,
            alert_price: v.waiting_plan.alert_price,
            waiting_reason: v.waiting_plan.waiting_reason.clone(),
            needs_review: v.waiting_plan.needs_review,
            linked_judgment_version: v.waiting_plan.linked_judgment_version,
            evidence_snapshot_id: v.waiting_plan.evidence_snapshot_id.clone(),
        }
    }
}

/// Metadata & integrity verification status for a point-in-time evidence snapshot bound to the
/// historical judgment or valuation plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundEvidenceSnapshotMeta {
    pub snapshot_id: String,
    pub bound_by: String,
    pub ticker: String,
    pub captured_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_filing_end: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    pub verified_integrity: bool,
    pub preserved_sec_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity_note: Option<String>,
}

/// New facts, operating challenge, or price event carried by the active [`TodayReviewItem`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewFactSummary {
    pub category: ReviewCategory,
    pub source_id: String,
    pub source_revision: String,
    pub headline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_assumption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_vs_willing: Option<PriceVsWillingSummary>,
    pub plan_paused_for_review: bool,
    #[serde(default)]
    pub missing_verification_items: Vec<String>,
}

/// Complete side-by-side comparison payload for one [`TodayReviewItem`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodayEvidenceComparison {
    pub item_key: String,
    pub ticker: String,
    pub bound_judgment_version: u64,
    pub bound_plan_version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub historical_judgment: Option<HistoricalJudgmentSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub historical_valuation: Option<HistoricalValuationSnapshot>,
    #[serde(default)]
    pub evidence_snapshots: Vec<BoundEvidenceSnapshotMeta>,
    pub new_facts: NewFactSummary,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub source_evidence_missing: bool,
    #[serde(default)]
    pub evidence_gaps: Vec<String>,
}

/// Loads the exact historical judgment version, exact historical valuation plan version, bound
/// evidence snapshot metadata, new facts, and explicit evidence gaps for `item`.
///
/// Never silently substitutes a newer judgment/plan version or current filing when the bound
/// historical record or snapshot is missing. Rejects any item whose `ticker`, `judgment_version`,
/// or `plan_version` contradicts its canonical `item_key`.
pub fn load_today_evidence_comparison(
    paths: &WorkspacePaths,
    item: &TodayReviewItem,
) -> Result<TodayEvidenceComparison> {
    let parsed = parse_item_key(&item.item_key)?;
    let ticker = item.ticker.trim().to_ascii_uppercase();
    if parsed.ticker != ticker {
        bail!(
            "cannot open evidence comparison: item ticker `{ticker}` does not match item_key ticker `{}`",
            parsed.ticker
        );
    }
    if parsed.judgment_version != item.judgment_version {
        bail!(
            "cannot open evidence comparison: item judgment_version v{} does not match item_key jv{}",
            item.judgment_version,
            parsed.judgment_version
        );
    }
    if parsed.plan_version != item.plan_version {
        bail!(
            "cannot open evidence comparison: item plan_version v{} does not match item_key pv{}",
            item.plan_version,
            parsed.plan_version
        );
    }

    let mut evidence_gaps = Vec::new();
    let mut snapshot_sources: BTreeMap<String, Vec<&'static str>> = BTreeMap::new();

    // 1. Exact historical judgment version (never substitute latest version!).
    let historical_judgment = if item.judgment_version == 0 {
        evidence_gaps.push(format!(
            "No confirmed owner judgment was bound for {ticker} when this review item was generated (judgment v0)."
        ));
        None
    } else {
        match understanding::load_understanding(paths, &ticker)? {
            Some(record) => match record
                .history
                .iter()
                .find(|v| v.version == item.judgment_version)
            {
                Some(ver) => {
                    if let Some(ref sid) = ver.evidence_snapshot_id
                        && !sid.trim().is_empty()
                    {
                        snapshot_sources
                            .entry(sid.trim().to_owned())
                            .or_default()
                            .push("judgment");
                    }
                    Some(HistoricalJudgmentSnapshot::from(ver))
                }
                None => {
                    evidence_gaps.push(format!(
                        "Bound historical judgment v{} for {ticker} is missing (current latest is v{}; refusing to substitute latest).",
                        item.judgment_version, record.current_version
                    ));
                    None
                }
            },
            None => {
                evidence_gaps.push(format!(
                    "Bound historical judgment v{} for {ticker} is missing: workbench/understanding/{ticker}.json not found.",
                    item.judgment_version
                ));
                None
            }
        }
    };

    // 2. Exact historical valuation plan version (never substitute latest version!).
    let historical_valuation = if item.plan_version == 0 {
        evidence_gaps.push(format!(
            "No valuation plan was bound for {ticker} when this review item was generated (plan v0)."
        ));
        None
    } else {
        match valuation_plan::load_valuation_history(paths, &ticker)? {
            Some(hist) => match hist
                .versions
                .iter()
                .find(|v| v.version == item.plan_version)
            {
                Some(ver) => {
                    if let Some(ref sid) = ver.waiting_plan.evidence_snapshot_id
                        && !sid.trim().is_empty()
                    {
                        snapshot_sources
                            .entry(sid.trim().to_owned())
                            .or_default()
                            .push("valuation_plan");
                    }
                    Some(HistoricalValuationSnapshot::from(ver))
                }
                None => {
                    evidence_gaps.push(format!(
                        "Bound historical valuation plan v{} for {ticker} is missing (current latest is v{}; refusing to substitute latest).",
                        item.plan_version, hist.current_version
                    ));
                    None
                }
            },
            None => {
                evidence_gaps.push(format!(
                    "Bound historical valuation plan v{} for {ticker} is missing: workbench/valuation_plans/{ticker}.json not found.",
                    item.plan_version
                ));
                None
            }
        }
    };

    // 3. Bound point-in-time evidence snapshots (verified against SHA-256; never backfilled!).
    let mut evidence_snapshots = Vec::new();
    if snapshot_sources.is_empty()
        && (historical_judgment.is_some() || historical_valuation.is_some())
    {
        evidence_gaps.push(format!(
            "No immutable point-in-time evidence snapshot ID was attached to {ticker}'s bound judgment v{} or valuation plan v{}.",
            item.judgment_version, item.plan_version
        ));
    }
    for (snap_id, bound_labels) in snapshot_sources {
        let bound_by = bound_labels.join("+");
        match evidence_snapshot::load_evidence_snapshot(paths, &snap_id) {
            Ok(snap) => {
                if !snap.ticker.eq_ignore_ascii_case(&ticker) {
                    evidence_gaps.push(format!(
                        "Bound evidence snapshot `{snap_id}` belongs to `{}` instead of `{ticker}` (rejected).",
                        snap.ticker
                    ));
                    continue;
                }
                match evidence_snapshot::verify_evidence_snapshot(paths, &snap_id) {
                    Ok(report) => {
                        evidence_snapshots.push(BoundEvidenceSnapshotMeta {
                            snapshot_id: snap.snapshot_id,
                            bound_by,
                            ticker: snap.ticker,
                            captured_at_ms: snap.captured_at_ms,
                            latest_filing_end: snap.report_summary.latest_filing_end,
                            source_sha256: snap.source_sha256,
                            verified_integrity: report.valid,
                            preserved_sec_verified: report.preserved_sec_verified,
                            integrity_note: None,
                        });
                    }
                    Err(err) => {
                        let note = format!("integrity check failed: {err:#}");
                        evidence_gaps.push(format!(
                            "Bound evidence snapshot `{snap_id}` failed integrity check ({note}); refusing to substitute current filings."
                        ));
                        evidence_snapshots.push(BoundEvidenceSnapshotMeta {
                            snapshot_id: snap.snapshot_id,
                            bound_by,
                            ticker: snap.ticker,
                            captured_at_ms: snap.captured_at_ms,
                            latest_filing_end: snap.report_summary.latest_filing_end,
                            source_sha256: snap.source_sha256,
                            verified_integrity: false,
                            preserved_sec_verified: false,
                            integrity_note: Some(note),
                        });
                    }
                }
            }
            Err(err) => {
                evidence_gaps.push(format!(
                    "Bound evidence snapshot `{snap_id}` is missing or unreadable ({err:#}); refusing to backfill with current filings."
                ));
            }
        }
    }

    // 4. New facts / operating challenge / price event + explicit missing-text gap.
    let missing_verification_items = match &item.condition_outcome {
        ConditionCheckOutcome::NeedsVerification { missing_items } => missing_items.clone(),
        ConditionCheckOutcome::Triggered | ConditionCheckOutcome::NotTriggered => Vec::new(),
    };
    if item
        .new_evidence
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
        && item.price_vs_willing.is_none()
    {
        evidence_gaps.push(
            "No new filing excerpt or event text was attached to this review item.".to_owned(),
        );
    }

    let mut source_evidence_missing = item.source_evidence_missing;
    if let Some(ref warn) = item.source_evidence_warning
        && !evidence_gaps.iter().any(|g| g == warn)
    {
        evidence_gaps.push(warn.clone());
    }
    if item.category == ReviewCategory::OperatingChange
        && let Ok(Some(report)) =
            crate::operating_monitor::load_latest_operating_report(paths, &ticker)
    {
        for rec in report.active_challenges.values() {
            let matches_item = super::episodes::encode_condition_source_id(&rec.condition_id)
                == item.source_id
                && super::episodes::operating_challenge_revision(&rec.verdict).as_deref()
                    == Some(item.source_revision.as_str());
            if !matches_item {
                continue;
            }
            if let Err(warn) =
                crate::operating_monitor::verify_challenge_source_on_disk(paths, &ticker, rec)
            {
                source_evidence_missing = true;
                if !evidence_gaps.iter().any(|g| g == &warn) {
                    evidence_gaps.push(warn);
                }
            }
        }
    }

    Ok(TodayEvidenceComparison {
        item_key: item.item_key.clone(),
        ticker,
        bound_judgment_version: item.judgment_version,
        bound_plan_version: item.plan_version,
        historical_judgment,
        historical_valuation,
        evidence_snapshots,
        new_facts: NewFactSummary {
            category: item.category,
            source_id: item.source_id.clone(),
            source_revision: item.source_revision.clone(),
            headline: item.headline.clone(),
            prior_assumption: item.prior_assumption.clone(),
            new_evidence: item.new_evidence.clone(),
            price_vs_willing: item.price_vs_willing.clone(),
            plan_paused_for_review: item.plan_paused_for_review,
            missing_verification_items,
        },
        source_evidence_missing,
        evidence_gaps,
    })
}

/// Verifies that a [`TodayEvidenceComparison`] still matches the active [`TodayReviewItem`]
/// (exact `item_key`, `ticker`, `judgment_version`, and `plan_version`) before allowing any
/// resolution action from the comparison drawer.
pub fn verify_comparison_action_guard(
    comparison: &TodayEvidenceComparison,
    active_item: &TodayReviewItem,
) -> Result<()> {
    let active_ticker = active_item.ticker.trim().to_ascii_uppercase();
    if comparison.item_key != active_item.item_key {
        bail!(
            "stale comparison drawer: comparison item_key `{}` does not match active item `{}`",
            comparison.item_key,
            active_item.item_key
        );
    }
    if comparison.ticker != active_ticker {
        bail!(
            "ticker mismatch in comparison drawer: comparison is bound to `{}` but active item is `{active_ticker}`",
            comparison.ticker
        );
    }
    if comparison.bound_judgment_version != active_item.judgment_version
        || comparison.bound_plan_version != active_item.plan_version
    {
        bail!(
            "stale comparison versions: comparison bound (jv{}, pv{}) does not match active item (jv{}, pv{})",
            comparison.bound_judgment_version,
            comparison.bound_plan_version,
            active_item.judgment_version,
            active_item.plan_version
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::now_ms;
    use crate::today_review::TodayReviewItem;
    use crate::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput,
    };
    use anyhow::Context;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static CMP_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = CMP_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-today-compare-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    #[test]
    fn a4_evidence_comparison_loads_exact_historical_versions_and_reports_gaps_without_backfill()
    -> Result<()> {
        let paths = temp_ws("a4-compare-history");

        // 1. Seed historical v1 judgment + v1 valuation plan.
        let _ = understanding::confirm_understanding(
            &paths,
            &understanding::ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                origin: understanding::JudgmentOrigin::HumanDirect,
                understanding: understanding::UnderstandingLevel::Understood,
                willing_to_own: understanding::OwnershipWillingness::Yes,
                notes: understanding::SixQuestionNotes {
                    how_it_makes_money: "v1 membership fees".to_owned(),
                    why_customers_stay: "v1 sticky clubs".to_owned(),
                    why_competitors_cant_replace: "v1 scale".to_owned(),
                    where_cash_goes: "v1 new stores".to_owned(),
                    management_trust: "v1 founder aligned".to_owned(),
                    falsification_facts: vec!["v1 renewal < 85%".to_owned()],
                    ..understanding::SixQuestionNotes::default()
                },
                change_summary: "v1 confirm".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;
        let _ = valuation_plan::save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(3)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "FY2024 10-K".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    alert_price: Some(Decimal::from(42)),
                    waiting_reason: "v1 wait for 40".to_owned(),
                    linked_judgment_version: Some(1),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;

        // 2. Append newer v2 judgment + v3 valuation plan (must NOT be substituted for v1!).
        let _ = understanding::confirm_understanding(
            &paths,
            &understanding::ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 1,
                origin: understanding::JudgmentOrigin::HumanDirect,
                understanding: understanding::UnderstandingLevel::Understood,
                willing_to_own: understanding::OwnershipWillingness::Yes,
                notes: understanding::SixQuestionNotes {
                    how_it_makes_money: "v2 UPDATED business model".to_owned(),
                    why_customers_stay: "v2 UPDATED".to_owned(),
                    why_competitors_cant_replace: "v2 UPDATED".to_owned(),
                    where_cash_goes: "v2 UPDATED".to_owned(),
                    management_trust: "v2 UPDATED".to_owned(),
                    falsification_facts: vec!["v2 DIFFERENT falsification".to_owned()],
                    ..understanding::SixQuestionNotes::default()
                },
                change_summary: "v2 confirm".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;
        let _ = valuation_plan::save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 2,
                scenarios: vec![ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(5)),
                    multiple: Some(Decimal::from(20)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(55)),
                    alert_price: None,
                    waiting_reason: "v2 UPDATED wait for 55".to_owned(),
                    linked_judgment_version: Some(2),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;

        // 3. Item bound to (jv1, pv1) MUST load exact v1 judgment & v1 valuation plan (never v2!).
        let item_v1 = TodayReviewItem {
            item_key: "operating_change:QHMS:10-K-2026:rev1:jv1:pv1".to_owned(),
            category: ReviewCategory::OperatingChange,
            ticker: "QHMS".to_owned(),
            source_id: "10-K-2026".to_owned(),
            source_revision: "rev1".to_owned(),
            judgment_version: 1,
            plan_version: 1,
            condition_outcome: ConditionCheckOutcome::Triggered,
            headline: "Renewal rate slipped to 83%".to_owned(),
            prior_assumption: Some("v1 renewal >= 85%".to_owned()),
            new_evidence: Some("FY2026 10-K p.14 reports 83% mature-store renewal".to_owned()),
            price_vs_willing: None,
            plan_paused_for_review: true,
            source_evidence_missing: false,
            source_evidence_warning: None,
            resolution: None,
        };

        let cmp = load_today_evidence_comparison(&paths, &item_v1)?;
        assert_eq!(cmp.bound_judgment_version, 1);
        assert_eq!(cmp.bound_plan_version, 1);
        let hist_j = cmp
            .historical_judgment
            .as_ref()
            .context("expected exact historical judgment v1")?;
        assert_eq!(hist_j.version, 1);
        assert_eq!(hist_j.how_it_makes_money, "v1 membership fees");
        assert_eq!(hist_j.falsification_facts, vec!["v1 renewal < 85%"]);

        let hist_v = cmp
            .historical_valuation
            .as_ref()
            .context("expected exact historical valuation plan v1")?;
        assert_eq!(hist_v.version, 1);
        assert_eq!(hist_v.willing_price, Some(Decimal::from(40)));
        assert_eq!(hist_v.waiting_reason, "v1 wait for 40");

        // Missing evidence snapshot ID must be explicitly surfaced as a gap (never fabricated).
        assert!(
            cmp.evidence_gaps
                .iter()
                .any(|g| g.contains("No immutable point-in-time evidence snapshot ID")),
            "expected explicit snapshot gap, got {:?}",
            cmp.evidence_gaps
        );

        // 4. Reject wrong-ticker or version-mismatched items immediately.
        let mut wrong_ticker_item = item_v1.clone();
        wrong_ticker_item.ticker = "OTHER".to_owned();
        assert!(load_today_evidence_comparison(&paths, &wrong_ticker_item).is_err());

        let mut stale_ver_item = item_v1.clone();
        stale_ver_item.judgment_version = 2;
        assert!(load_today_evidence_comparison(&paths, &stale_ver_item).is_err());

        // 5. Action guard rejects stale/mismatched active items and accepts exact match.
        verify_comparison_action_guard(&cmp, &item_v1)?;
        let mut active_v2 = item_v1.clone();
        active_v2.item_key = "operating_change:QHMS:10-K-2026:rev1:jv2:pv2".to_owned();
        active_v2.judgment_version = 2;
        active_v2.plan_version = 2;
        assert!(verify_comparison_action_guard(&cmp, &active_v2).is_err());
        assert!(verify_comparison_action_guard(&cmp, &wrong_ticker_item).is_err());

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn comparison_missing_source_flag_is_scoped_to_selected_challenge() -> Result<()> {
        let paths = temp_ws("compare-scoped-missing");
        let _u1 = understanding::confirm_understanding(
            &paths,
            &understanding::ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                origin: understanding::JudgmentOrigin::HumanDirect,
                understanding: understanding::UnderstandingLevel::Understood,
                willing_to_own: understanding::OwnershipWillingness::Yes,
                notes: understanding::SixQuestionNotes {
                    how_it_makes_money: "membership".into(),
                    why_customers_stay: "retention".into(),
                    why_competitors_cant_replace: "scale".into(),
                    where_cash_goes: "stores".into(),
                    management_trust: "aligned".into(),
                    falsification_facts: vec!["renewal < 85%".into()],
                    ..understanding::SixQuestionNotes::default()
                },
                change_summary: "v1".into(),
                evidence_snapshot_id: None,
            },
        )?;
        let _v1 = valuation_plan::save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "base".into(),
                    per_share_owner_earnings: Some(Decimal::from(5)),
                    multiple: Some(Decimal::from(10)),
                    assumptions_source: "FY2025 10-K".into(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    alert_price: Some(Decimal::from(44)),
                    waiting_reason: "wait".into(),
                    linked_judgment_version: Some(1),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;

        // Seed one intact preserved file and one missing raw-cache reference.
        let intact_rel = "data/munger/lake/raw/sec/preserved/QHMS-intact.json";
        let intact_path = paths.repo_root.join(intact_rel);
        fs::create_dir_all(intact_path.parent().context("parent")?)?;
        let intact_bytes = br#"{"cik":"0000000001"}"#;
        fs::write(&intact_path, intact_bytes)?;
        let intact_sha = crate::latent::sha256_hex(intact_bytes);
        let missing_sha = "b".repeat(64);

        let intact_verdict =
            crate::operating_monitor::OperatingConditionVerdict::PremiseChallenged {
                prior_assumption: "renewal >= 85%".into(),
                observed_value: Decimal::from(80),
                threshold: Some(Decimal::from(85)),
                evidence_ref: intact_rel.into(),
                source_sha256: intact_sha,
            };
        let missing_verdict =
            crate::operating_monitor::OperatingConditionVerdict::PremiseChallenged {
                prior_assumption: "margin >= 20%".into(),
                observed_value: Decimal::from(15),
                threshold: Some(Decimal::from(20)),
                evidence_ref: "data/munger/lake/raw/sec/CIK0000000001.json".into(),
                source_sha256: missing_sha,
            };
        let mut active = std::collections::BTreeMap::new();
        active.insert(
            "cond_intact".into(),
            crate::operating_monitor::ChallengedVerdictRecord {
                condition_id: "cond_intact".into(),
                checked_at_ms: 1_700_000_000_000,
                verdict: intact_verdict.clone(),
                preserved_evidence_ref: Some(intact_rel.into()),
            },
        );
        active.insert(
            "cond_missing".into(),
            crate::operating_monitor::ChallengedVerdictRecord {
                condition_id: "cond_missing".into(),
                checked_at_ms: 1_700_000_000_000,
                verdict: missing_verdict.clone(),
                preserved_evidence_ref: None,
            },
        );
        let report = crate::operating_monitor::OperatingMonitorReport {
            ticker: "QHMS".into(),
            checked_at_ms: 1_700_000_000_000,
            results: vec![],
            paused_plan_version: Some(1),
            active_challenges: active,
            challenged_history: vec![],
        };
        let reports_dir = crate::operating_monitor::reports_directory(&paths)?;
        fs::create_dir_all(&reports_dir)?;
        crate::store::write_json_atomic(&reports_dir.join("QHMS.json"), &report)?;

        let intact_rev =
            crate::today_review::episodes::operating_challenge_revision(&intact_verdict)
                .context("intact rev")?;
        let missing_rev =
            crate::today_review::episodes::operating_challenge_revision(&missing_verdict)
                .context("missing rev")?;

        let make_item = |source_id: &str, source_rev: &str| TodayReviewItem {
            item_key: format!("operating_change:QHMS:{source_id}:{source_rev}:jv1:pv1"),
            category: ReviewCategory::OperatingChange,
            ticker: "QHMS".into(),
            source_id: source_id.into(),
            source_revision: source_rev.into(),
            judgment_version: 1,
            plan_version: 1,
            condition_outcome: ConditionCheckOutcome::Triggered,
            headline: "test".into(),
            prior_assumption: Some("assumption".into()),
            new_evidence: Some("evidence".into()),
            price_vs_willing: None,
            plan_paused_for_review: true,
            source_evidence_missing: false,
            source_evidence_warning: None,
            resolution: None,
        };

        // 1. Intact operating challenge must NOT inherit missing-source alert from sibling challenge.
        let cmp_intact =
            load_today_evidence_comparison(&paths, &make_item("cond_intact", &intact_rev))?;
        assert!(!cmp_intact.source_evidence_missing);

        // 2. Unrelated filing-generated OperatingChange must NOT inherit operating-monitor warning.
        let cmp_filing = load_today_evidence_comparison(&paths, &make_item("10-K-2026", "rev1"))?;
        assert!(!cmp_filing.source_evidence_missing);

        // 3. The actual missing-source challenge MUST be flagged.
        let cmp_missing =
            load_today_evidence_comparison(&paths, &make_item("cond_missing", &missing_rev))?;
        assert!(cmp_missing.source_evidence_missing);
        assert!(
            cmp_missing
                .evidence_gaps
                .iter()
                .any(|g| { g.contains(crate::operating_monitor::SOURCE_EVIDENCE_MISSING_PREFIX) })
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }
}

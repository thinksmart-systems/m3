//! Real revision validation & linkage for P4 "Today" `ReviewResolution::Revise` (A5).
//!
//! Enforces that resolving a review item with `Revise`:
//! 1. Carries a non-empty revision note explaining what changed,
//! 2. Links to at least one genuinely newer **Confirmed** human judgment version (`> prior_jv`)
//!    or genuinely newer valuation plan version (`> prior_pv`) already persisted on disk
//!    (unconfirmed drafts never satisfy this gate),
//! 3. Records structured `revised_understanding_version` / `revised_valuation_plan_version` on the
//!    immutable `ReviewResolutionRecord`,
//! 4. Never implicitly unpauses a `PausedNeedsReview` valuation plan.

use super::{ParsedItemKey, TodayReviewQueue};
use crate::store::WorkspacePaths;
use crate::understanding::{self, JudgmentOrigin, JudgmentStatus};
use crate::valuation_plan;
use anyhow::{Result, ensure};

/// Verified newer judgment / valuation plan versions linked to a `Revise` resolution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct RevisionLinkage {
    pub revised_understanding_version: Option<u64>,
    pub revised_valuation_plan_version: Option<u64>,
}

/// Validates that a `Revise` resolution has a non-empty revision note and at least one genuinely
/// newer confirmed owner judgment (`> prior_jv`) or newer valuation plan (`> prior_pv`).
pub(super) fn validate_revise_linkage(
    paths: &WorkspacePaths,
    ticker: &str,
    prior_jv: u64,
    prior_pv: u64,
    trimmed_note: &str,
) -> Result<RevisionLinkage> {
    ensure!(
        !trimmed_note.is_empty(),
        "revise resolution requires a non-empty revision note explaining what changed"
    );

    let latest_confirmed_jv = understanding::load_understanding(paths, ticker)?
        .and_then(|record| {
            record
                .history
                .iter()
                .filter(|v| {
                    v.status == JudgmentStatus::Confirmed
                        && v.origin == JudgmentOrigin::HumanDirect
                        && v.confirmed_at_ms.is_some()
                })
                .map(|v| v.version)
                .max()
        })
        .filter(|&ver| ver > prior_jv);

    let latest_pv = valuation_plan::load_valuation_history(paths, ticker)?
        .map(|hist| hist.current_version)
        .filter(|&ver| ver > prior_pv);

    ensure!(
        latest_confirmed_jv.is_some() || latest_pv.is_some(),
        "revise resolution for {ticker} requires a genuinely newer confirmed owner judgment (> v{prior_jv}) or newer valuation plan (> v{prior_pv}) before clearing the review item"
    );

    Ok(RevisionLinkage {
        revised_understanding_version: latest_confirmed_jv,
        revised_valuation_plan_version: latest_pv,
    })
}

/// Resolved target metadata for a `ReviewResolution::Revise` operation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ReviseTargetMatch {
    /// Optional bumped `item_key` in the current queue that represents the exact same underlying
    /// review item (so resolving `Revise` also clears the bumped key). Left `None` when the edit
    /// replaced the item with a genuinely new question or a newly paused plan that must stay open.
    pub alias_key: Option<String>,
    pub observed_price: Option<rust_decimal::Decimal>,
}

/// Resolves the target of a `ReviewResolution::Revise` call against `queue` and historical
/// workspace state.
///
/// Handles three cases cleanly:
/// 1. Exact `item_key` match in `queue.pending_items`.
/// 2. Bumped `:jv<N>:pv<M>` pending item for the exact same `(kind, ticker, source_id, source_revision)`
///    stem (or same `open_question` text — if the owner entered a *different* `next_question`,
///    returns `alias_key: None` so the newly entered question stays pending!).
/// 3. Historical `open_question` or `plan_due` whose trigger identity changed during the edit
///    (e.g., confirming a revised judgment cleared `next_question` or auto-paused a linked
///    `willing_price` plan into `valuation_plan:paused_needs_review`): validates that the
///    historical version existed on disk and resolves `trimmed_key` without dismissing the new item.
pub(super) fn resolve_revise_target(
    paths: &WorkspacePaths,
    queue: &TodayReviewQueue,
    trimmed_key: &str,
    parsed_key: &ParsedItemKey,
) -> Result<ReviseTargetMatch> {
    if let Some(exact) = queue
        .pending_items
        .iter()
        .find(|item| item.item_key == trimmed_key)
    {
        ensure!(
            exact.ticker.eq_ignore_ascii_case(&parsed_key.ticker),
            "ticker mismatch: queue item `{trimmed_key}` belongs to {}, not {}",
            exact.ticker,
            parsed_key.ticker
        );
        return Ok(ReviseTargetMatch {
            alias_key: None,
            observed_price: exact.price_vs_willing.as_ref().map(|p| p.current_price),
        });
    }

    if parsed_key.kind == "open_question" {
        let prior_question = understanding::load_understanding(paths, &parsed_key.ticker)?
            .and_then(|rec| {
                let exact_ver = rec
                    .history
                    .iter()
                    .find(|v| v.version == parsed_key.judgment_version)
                    .or_else(|| {
                        rec.active_draft
                            .as_ref()
                            .filter(|d| d.version == parsed_key.judgment_version)
                    })
                    .or_else(|| {
                        rec.draft_history
                            .iter()
                            .find(|d| d.version == parsed_key.judgment_version)
                    })?;
                exact_ver
                    .notes
                    .next_question
                    .as_deref()
                    .map(str::trim)
                    .filter(|q| !q.is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        // Mirror `resume_next_question`: if a draft version left `next_question`
                        // blank, it inherited the latest prior confirmed version's question.
                        rec.history
                            .iter()
                            .rev()
                            .find(|v| v.version < parsed_key.judgment_version)
                            .and_then(|v| v.notes.next_question.as_deref())
                            .map(str::trim)
                            .filter(|q| !q.is_empty())
                            .map(str::to_owned)
                    })
            });

        ensure!(
            prior_question.is_some(),
            "review item `{trimmed_key}` does not exist as a pending item for {}",
            parsed_key.ticker
        );

        let same_question_item = queue.pending_items.iter().find(|item| {
            item.category == super::ReviewCategory::OpenResearchQuestion
                && item.ticker.eq_ignore_ascii_case(&parsed_key.ticker)
                && item.source_id == "understanding"
                && item.judgment_version >= parsed_key.judgment_version
                && item.plan_version >= parsed_key.plan_version
                && item
                    .new_evidence
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    == prior_question.as_deref()
        });
        return Ok(ReviseTargetMatch {
            alias_key: same_question_item.map(|i| i.item_key.clone()),
            observed_price: None,
        });
    }

    if let Some(stem) = trimmed_key.rsplit_once(":jv").map(|(s, _)| s)
        && let Some(bumped) = queue.pending_items.iter().find(|item| {
            item.ticker.eq_ignore_ascii_case(&parsed_key.ticker)
                && item.item_key.rsplit_once(":jv").map(|(s, _)| s) == Some(stem)
                && item.judgment_version >= parsed_key.judgment_version
                && item.plan_version >= parsed_key.plan_version
        })
    {
        return Ok(ReviseTargetMatch {
            alias_key: Some(bumped.item_key.clone()),
            observed_price: bumped.price_vs_willing.as_ref().map(|p| p.current_price),
        });
    }

    if parsed_key.kind == "plan_due" && parsed_key.plan_version > 0 {
        let prior_plan_exists = valuation_plan::load_valuation_history(paths, &parsed_key.ticker)?
            .is_some_and(|hist| {
                hist.versions
                    .iter()
                    .any(|v| v.version == parsed_key.plan_version)
            });
        if prior_plan_exists {
            return Ok(ReviseTargetMatch {
                alias_key: None,
                observed_price: None,
            });
        }
    }

    anyhow::bail!(
        "review item `{trimmed_key}` does not exist as a pending item for {}",
        parsed_key.ticker
    )
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::understanding::{
        ConfirmUnderstandingRequest, DraftUnderstandingRequest, JudgmentOrigin,
        OwnershipWillingness, SixQuestionNotes, UnderstandingLevel,
    };
    use crate::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput,
    };
    use anyhow::Context;
    use std::sync::atomic::{AtomicU64, Ordering};

    static REV_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = REV_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-today-revise-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    fn seed_qhms_v1(paths: &WorkspacePaths) -> Result<()> {
        let _ = understanding::confirm_understanding(
            paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "v1 membership".to_owned(),
                    why_customers_stay: "v1 renewal".to_owned(),
                    why_competitors_cant_replace: "v1 scale".to_owned(),
                    where_cash_goes: "v1 stores".to_owned(),
                    management_trust: "v1 aligned".to_owned(),
                    falsification_facts: vec!["renewal < 85%".to_owned()],
                    next_question: Some("Verify Q3 renewal footnote".to_owned()),
                    ..SixQuestionNotes::default()
                },
                change_summary: "v1 confirm".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;
        let _ = valuation_plan::save_valuation_plan(
            paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(3)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    waiting_reason: "v1 wait".to_owned(),
                    needs_review: true,
                    linked_judgment_version: Some(1),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;
        Ok(())
    }

    #[test]
    fn a5_revise_requires_note_and_newer_confirmed_version_is_idempotent_and_preserves_plan_pause()
    -> Result<()> {
        let paths = temp_ws("a5-core-revise");
        seed_qhms_v1(&paths)?;

        let q1 = build_today_review_from_workspace(&paths, 2_000_000_000_000)?;
        let item = q1
            .pending_items
            .iter()
            .find(|i| i.ticker == "QHMS" && i.category == ReviewCategory::OpenResearchQuestion)
            .context("expected QHMS open_research_question")?
            .clone();
        assert_eq!(item.judgment_version, 1);
        assert_eq!(item.plan_version, 1);

        // 1. Empty note must be rejected.
        assert!(
            resolve_today_review_item(&paths, &item.item_key, "QHMS", ReviewResolution::Revise, "")
                .is_err()
        );

        // 2. Non-empty note with NO newer confirmed judgment or valuation plan must be rejected.
        assert!(
            resolve_today_review_item(
                &paths,
                &item.item_key,
                "QHMS",
                ReviewResolution::Revise,
                "Claimed revision without editing anything"
            )
            .is_err()
        );

        // 3. Saving an unconfirmed DRAFT must still be rejected!
        let _ = understanding::save_understanding_draft(
            &paths,
            &DraftUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 1,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "draft edit only".to_owned(),
                    ..SixQuestionNotes::default()
                },
                change_summary: "draft only".to_owned(),
            },
        )?;
        assert!(
            resolve_today_review_item(
                &paths,
                &item.item_key,
                "QHMS",
                ReviewResolution::Revise,
                "Tried to revise with only a draft"
            )
            .is_err()
        );

        // 4. Confirming a genuinely newer judgment v3 (after draft v2) allows Revise with structured version linkage!
        let _ = understanding::confirm_understanding_replacing(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 2,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "v2 revised membership".to_owned(),
                    why_customers_stay: "v2 verified Q3 renewal".to_owned(),
                    why_competitors_cant_replace: "v2 scale".to_owned(),
                    where_cash_goes: "v2 stores".to_owned(),
                    management_trust: "v2 aligned".to_owned(),
                    falsification_facts: vec!["renewal < 85%".to_owned()],
                    next_question: Some("Verify Q3 renewal footnote".to_owned()),
                    ..SixQuestionNotes::default()
                },
                change_summary: "Updated renewal premise after Q3 footnote".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;

        let rec1 = resolve_today_review_item(
            &paths,
            &item.item_key,
            "QHMS",
            ReviewResolution::Revise,
            "Updated renewal premise after Q3 footnote",
        )?;
        assert_eq!(rec1.resolution, ReviewResolution::Revise);
        assert_eq!(rec1.revised_understanding_version, Some(3));

        // 5. Idempotency: repeating the exact same Revise call returns existing record without duplicating history.
        let rec2 = resolve_today_review_item(
            &paths,
            &item.item_key,
            "QHMS",
            ReviewResolution::Revise,
            "Updated renewal premise after Q3 footnote",
        )?;
        assert_eq!(rec2, rec1);
        let ledger = load_today_review_ledger(&paths)?;
        assert_eq!(ledger.resolution_history.len(), 1);

        // 6. Resolving Revise MUST NEVER implicitly unpause a PausedNeedsReview valuation plan!
        let val_hist = valuation_plan::load_valuation_history(&paths, "QHMS")?
            .context("expected QHMS valuation history")?;
        let latest_plan = val_hist
            .versions
            .last()
            .context("expected latest valuation plan")?;
        assert!(
            latest_plan.waiting_plan.needs_review,
            "Revise resolution must never implicitly unpause a PausedNeedsReview plan"
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn a5_revise_preserves_new_research_question_and_handles_paused_plan_trigger_transition()
    -> Result<()> {
        let paths = temp_ws("a5-new-q-and-plan-transition");
        let now = 2_000_000_000_000u64;
        seed_qhms_v1(&paths)?;
        // Unpause plan v1 -> save plan v2 (willing=40, linked to jv1, needs_review=false) + cached price=39.
        let _ = valuation_plan::save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 1,
                scenarios: vec![ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(3)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    waiting_reason: "active wait".to_owned(),
                    needs_review: false,
                    linked_judgment_version: Some(1),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;
        let price_path = paths.price_path("QHMS");
        if let Some(parent) = price_path.parent() {
            fs::create_dir_all(parent)?;
        }
        write_json_atomic(
            &price_path,
            &crate::model::PriceSnapshot {
                schema_version: 1,
                symbol: "QHMS".to_owned(),
                currency: "USD".to_owned(),
                price: Decimal::from(39),
                previous_close: None,
                exchange: "NASDAQ".to_owned(),
                market_time_ms: Some(now),
                fetched_at_ms: now,
                source_url: "https://example.test/quote/QHMS".to_owned(),
            },
        )?;

        let q_before = build_today_review_from_workspace(&paths, now)?;
        let old_q_item = q_before
            .pending_items
            .iter()
            .find(|i| i.category == ReviewCategory::OpenResearchQuestion)
            .context("expected old open_question item")?
            .clone();
        let old_price_item = q_before
            .pending_items
            .iter()
            .find(|i| i.category == ReviewCategory::PlanDueOrPriceReached)
            .context("expected willing_price item")?
            .clone();

        // Confirm judgment v2 with a DIFFERENT next_question (this also auto-pauses linked plan v2 -> v3!).
        let _ = understanding::confirm_understanding_replacing(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 1,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "v2 membership".to_owned(),
                    why_customers_stay: "v2 renewal".to_owned(),
                    why_competitors_cant_replace: "v2 scale".to_owned(),
                    where_cash_goes: "v2 stores".to_owned(),
                    management_trust: "v2 aligned".to_owned(),
                    falsification_facts: vec!["renewal < 85%".to_owned()],
                    next_question: Some("Brand new Q4 CapEx question".to_owned()),
                    ..SixQuestionNotes::default()
                },
                change_summary: "Answered Q3 renewal and opened new Q4 question".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;

        // 1. Resolving old open_question MUST NOT dismiss the newly entered different next_question!
        let rec_q = resolve_today_review_item(
            &paths,
            &old_q_item.item_key,
            "QHMS",
            ReviewResolution::Revise,
            "Answered Q3 renewal",
        )?;
        assert_eq!(rec_q.revised_understanding_version, Some(2));
        let q_after_q = build_today_review_from_workspace(&paths, now + 1_000)?;
        assert!(
            q_after_q.pending_items.iter().any(|i| {
                i.category == ReviewCategory::OpenResearchQuestion
                    && i.new_evidence.as_deref() == Some("Brand new Q4 CapEx question")
            }),
            "newly entered different next_question must remain pending!"
        );

        // 2. Resolving old willing_price item after judgment v2 auto-paused the plan MUST succeed
        //    AND leave the newly created paused_needs_review item visible!
        let rec_p = resolve_today_review_item(
            &paths,
            &old_price_item.item_key,
            "QHMS",
            ReviewResolution::Revise,
            "Updated judgment v2; plan paused for re-review",
        )?;
        assert_eq!(rec_p.revised_understanding_version, Some(2));
        let q_after_p = build_today_review_from_workspace(&paths, now + 2_000)?;
        assert!(
            q_after_p.pending_items.iter().any(|i| {
                i.category == ReviewCategory::PlanDueOrPriceReached
                    && i.source_revision == "paused_needs_review"
            }),
            "paused_needs_review item must remain pending until owner replaces plan"
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }
}

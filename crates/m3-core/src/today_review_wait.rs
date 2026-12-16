//! Explicit Wait Trigger Conditions, Deterministic Reopen-Once Semantics, and Data-Gap Recheck
//! Guard for P4 "Today" Review Items (A6).
//!
//! - Every `Wait` resolution may carry an explicit [`WaitTriggerCondition`] (`NextFiling` or
//!   `UntilDate`) persisted durably inside `workbench/today_reviews.json`.
//! - Repeated syncs before the specified filing arrives or before `target_date` stay quiet and
//!   expose the active wait via `TodayReviewQueue::waiting_items`.
//! - Once the specified filing arrives or `current_date >= target_date`, the item reopens
//!   **exactly once** with a deterministic reopened `item_key`; handling the reopened item once
//!   prevents any loop on subsequent syncs.
//! - Rejecting pure `data_gap` / `coverage_gap` / `price_gap` items as investment rejections is
//!   blocked by core validation (use Recheck instead).

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail, ensure};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    ConditionCheckOutcome, ParsedItemKey, ReviewCategory, ReviewFilingSignal, ReviewResolution,
    ReviewResolutionRecord, TodayQuietState, TodayReviewItem, TodayReviewLedger, TodayReviewQueue,
    build_item_key, coverage_date_for_ms, load_today_review_ledger, parse_item_key,
    resolve_today_review_item_in_queue_with_wait,
};
use crate::domain_types::Ticker;
use crate::store::WorkspacePaths;

/// Explicit next trigger condition for a "Wait" resolution on a Today review item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WaitTriggerCondition {
    /// Reopen once when a new filing matching `form_type` (`10-Q`, `10-K`, `8-K`, `20-F`, `6-K`,
    /// `DEF 14A`, or `AnyFiling`) arrives for the ticker after this wait was recorded.
    NextFiling {
        form_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_filing_date: Option<String>,
        note: String,
    },
    /// Reopen once when the review UTC date reaches or passes `target_date` (`YYYY-MM-DD`).
    UntilDate { target_date: String, note: String },
}

impl WaitTriggerCondition {
    /// Validates and canonicalizes a [`WaitTriggerCondition`].
    pub fn validated(self) -> Result<Self> {
        match self {
            Self::NextFiling {
                form_type,
                min_filing_date,
                note,
            } => {
                let canonical_form = normalize_wait_form_type(&form_type)?;
                let min_date = match min_filing_date {
                    Some(raw) if !raw.trim().is_empty() => {
                        let trimmed = raw.trim();
                        let parsed = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").map_err(|e| {
                            anyhow::anyhow!(
                                "invalid wait min_filing_date `{trimmed}` (expected YYYY-MM-DD): {e}"
                            )
                        })?;
                        Some(parsed.format("%Y-%m-%d").to_string())
                    }
                    _ => None,
                };
                let trimmed_note = note.trim();
                ensure!(
                    !trimmed_note.is_empty(),
                    "wait next_filing condition requires a non-empty note"
                );
                Ok(Self::NextFiling {
                    form_type: canonical_form,
                    min_filing_date: min_date,
                    note: trimmed_note.to_owned(),
                })
            }
            Self::UntilDate { target_date, note } => {
                let trimmed_date = target_date.trim();
                let parsed = NaiveDate::parse_from_str(trimmed_date, "%Y-%m-%d").map_err(|e| {
                    anyhow::anyhow!(
                        "invalid wait target_date `{trimmed_date}` (expected YYYY-MM-DD): {e}"
                    )
                })?;
                let trimmed_note = note.trim();
                ensure!(
                    !trimmed_note.is_empty(),
                    "wait until_date condition requires a non-empty note"
                );
                Ok(Self::UntilDate {
                    target_date: parsed.format("%Y-%m-%d").to_string(),
                    note: trimmed_note.to_owned(),
                })
            }
        }
    }

    /// Returns the human-readable note stored in this wait condition.
    pub fn note(&self) -> &str {
        match self {
            Self::NextFiling { note, .. } | Self::UntilDate { note, .. } => note.as_str(),
        }
    }

    /// Concise display label for Today queue waiting list and reopened headlines.
    pub fn trigger_label(&self) -> String {
        match self {
            Self::NextFiling {
                form_type,
                min_filing_date: Some(min_d),
                ..
            } => format!("next {form_type} (>= {min_d})"),
            Self::NextFiling {
                form_type,
                min_filing_date: None,
                ..
            } => format!("next {form_type}"),
            Self::UntilDate { target_date, .. } => format!("until {target_date}"),
        }
    }
}

/// Visible summary of a durable active wait condition persisted in `workbench/today_reviews.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveWaitSummary {
    pub item_key: String,
    pub ticker: String,
    pub condition: WaitTriggerCondition,
    pub recorded_at_ms: u64,
    pub reopened: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened_item_key: Option<String>,
}

/// Normalizes supported SEC form types for [`WaitTriggerCondition::NextFiling`].
pub fn normalize_wait_form_type(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty(),
        "wait filing form_type must not be empty"
    );
    let upper = trimmed.to_ascii_uppercase();
    match upper.as_str() {
        "10-K" | "10K" => Ok("10-K".to_owned()),
        "10-Q" | "10Q" => Ok("10-Q".to_owned()),
        "8-K" | "8K" => Ok("8-K".to_owned()),
        "20-F" | "20F" => Ok("20-F".to_owned()),
        "6-K" | "6K" => Ok("6-K".to_owned()),
        "DEF 14A" | "DEF14A" => Ok("DEF 14A".to_owned()),
        "ANY" | "ANYFILING" | "ANY_FILING" | "ANY-FILING" => Ok("AnyFiling".to_owned()),
        _ => bail!(
            "unsupported wait filing form `{trimmed}` (expected 10-Q, 10-K, 8-K, 20-F, 6-K, DEF 14A, or AnyFiling)"
        ),
    }
}

/// Validates resolution arguments, blocks investment `Reject` on pure data/coverage gaps, and
/// rejects company-filing waits on workspace-wide (`WORKSPACE`) coverage items.
pub(super) fn validate_resolve_args(
    item_key: &str,
    ticker: &str,
    resolution: &ReviewResolution,
    wait_condition: Option<&WaitTriggerCondition>,
) -> Result<(String, ParsedItemKey, Ticker)> {
    let trimmed_key = item_key.trim();
    let parsed_key = parse_item_key(trimmed_key)?;
    let parsed_ticker = Ticker::parse(ticker).map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(
        parsed_key
            .ticker
            .eq_ignore_ascii_case(parsed_ticker.as_str()),
        "ticker mismatch: review item `{trimmed_key}` belongs to {}, not {}",
        parsed_key.ticker,
        parsed_ticker.as_str()
    );
    if *resolution == ReviewResolution::Reject
        && matches!(
            parsed_key.kind.as_str(),
            "data_gap" | "coverage_gap" | "price_gap"
        )
    {
        bail!(
            "cannot record an investment Reject on data/coverage gap `{trimmed_key}`; use Recheck / refresh instead"
        );
    }
    if matches!(
        wait_condition,
        Some(WaitTriggerCondition::NextFiling { .. })
    ) && parsed_ticker.as_str().eq_ignore_ascii_case("WORKSPACE")
    {
        bail!(
            "workspace-wide item `{trimmed_key}` cannot wait on a company SEC filing; use an UntilDate trigger instead"
        );
    }
    if let ReviewResolution::WaitNextFiling { reason } = resolution {
        ensure!(
            !reason.trim().is_empty(),
            "wait_next_filing resolution requires a non-empty reason"
        );
    }
    Ok((trimmed_key.to_owned(), parsed_key, parsed_ticker))
}

/// Persists an owner's resolution for `item_key` atomically under `workbench/today_reviews.json`
/// after verifying canonical `item_key` ownership, existence in the current workspace review queue
/// (or existing resolution ledger for idempotent retry), and pausing the linked waiting plan when
/// rejecting an `OperatingChange` or `PlanDueOrPriceReached` item.
pub fn resolve_today_review_item(
    paths: &WorkspacePaths,
    item_key: &str,
    ticker: &str,
    resolution: ReviewResolution,
    note: &str,
) -> Result<ReviewResolutionRecord> {
    let (trimmed_key, _, _) = validate_resolve_args(item_key, ticker, &resolution, None)?;
    let existing_ledger = load_today_review_ledger(paths)?;
    if existing_ledger.resolutions.contains_key(&trimmed_key) {
        let empty = TodayReviewQueue {
            generated_at_ms: 0,
            plan_statuses: BTreeMap::new(),
            quiet_state: TodayQuietState::HasPendingItems { pending_count: 0 },
            pending_items: Vec::new(),
            resolved_items: Vec::new(),
            checked_sources: Vec::new(),
            company_coverage: None,
            waiting_items: Vec::new(),
        };
        return resolve_today_review_item_in_queue_with_wait(
            paths,
            &empty,
            &trimmed_key,
            ticker,
            resolution,
            note,
            None,
        );
    }
    let queue = super::build_today_review_from_workspace_inner(paths, 0, false)?;
    resolve_today_review_item_in_queue_with_wait(
        paths,
        &queue,
        &trimmed_key,
        ticker,
        resolution,
        note,
        None,
    )
}

/// Persists a `WaitNextFiling` resolution with an explicit [`WaitTriggerCondition`] atomically
/// under `workbench/today_reviews.json`.
pub fn resolve_today_review_wait(
    paths: &WorkspacePaths,
    item_key: &str,
    ticker: &str,
    condition: WaitTriggerCondition,
) -> Result<ReviewResolutionRecord> {
    let validated = condition.validated()?;
    let note = validated.note().to_owned();
    let resolution = ReviewResolution::WaitNextFiling {
        reason: note.clone(),
    };
    let (trimmed_key, _, _) =
        validate_resolve_args(item_key, ticker, &resolution, Some(&validated))?;
    let existing_ledger = load_today_review_ledger(paths)?;
    if existing_ledger.resolutions.contains_key(&trimmed_key) {
        let empty = TodayReviewQueue {
            generated_at_ms: 0,
            plan_statuses: BTreeMap::new(),
            quiet_state: TodayQuietState::HasPendingItems { pending_count: 0 },
            pending_items: Vec::new(),
            resolved_items: Vec::new(),
            checked_sources: Vec::new(),
            company_coverage: None,
            waiting_items: Vec::new(),
        };
        return resolve_today_review_item_in_queue_with_wait(
            paths,
            &empty,
            &trimmed_key,
            ticker,
            resolution,
            &note,
            Some(validated),
        );
    }
    let queue = super::build_today_review_from_workspace_inner(paths, 0, false)?;
    resolve_today_review_item_in_queue_with_wait(
        paths,
        &queue,
        &trimmed_key,
        ticker,
        resolution,
        &note,
        Some(validated),
    )
}

/// Persists a `WaitNextFiling` resolution with an explicit [`WaitTriggerCondition`] validated
/// against an explicit [`TodayReviewQueue`].
pub fn resolve_today_review_wait_in_queue(
    paths: &WorkspacePaths,
    queue: &TodayReviewQueue,
    item_key: &str,
    ticker: &str,
    condition: WaitTriggerCondition,
) -> Result<ReviewResolutionRecord> {
    let validated = condition.validated()?;
    let note = validated.note().to_owned();
    let resolution = ReviewResolution::WaitNextFiling {
        reason: note.clone(),
    };
    resolve_today_review_item_in_queue_with_wait(
        paths,
        queue,
        item_key,
        ticker,
        resolution,
        &note,
        Some(validated),
    )
}

/// Evaluates all durable active wait conditions in `ledger` against `current_ms` and
/// `corpus_filings`.
///
/// - Unmet waits stay quiet and are returned in `Vec<ActiveWaitSummary>` (`reopened = false`).
/// - Met waits emit a single deterministic reopened [`TodayReviewItem`] into `dedup_items`;
///   once that reopened item is resolved in `ledger.resolutions`, it will never re-alert.
pub(super) fn evaluate_active_waits(
    ledger: &TodayReviewLedger,
    corpus_filings: &[ReviewFilingSignal],
    valuation_by_ticker: &BTreeMap<String, crate::valuation_plan::CompanyValuationHistory>,
    current_ms: u64,
    dedup_items: &mut BTreeMap<String, TodayReviewItem>,
    open_operating_change_tickers: &mut BTreeSet<String>,
) -> Vec<ActiveWaitSummary> {
    let current_date = coverage_date_for_ms(current_ms);
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();
    let mut waiting_items = Vec::new();

    for rec in ledger.resolutions.values() {
        let Some(ref condition) = rec.wait_condition else {
            continue;
        };
        if !seen_keys.insert(rec.item_key.clone()) {
            continue;
        }
        let Ok(parsed) = parse_item_key(&rec.item_key) else {
            continue;
        };
        let reopen_kind = parsed.kind.as_str();
        let wait_tag = wait_identity_tag(&rec.item_key);
        let until_prefix = format!("{reopen_kind}:{}:wait_until_", rec.ticker);
        let filing_prefix = format!("{reopen_kind}:{}:wait_filing_{wait_tag}_", rec.ticker);

        // If any reopened item for this originating wait has already been resolved in the durable
        // ledger, the wait is permanently consumed (never re-alerts even if the triggering filing
        // is later excluded from `corpus_filings` or a newer filing arrives).
        let already_consumed = ledger.resolutions.keys().any(|k| {
            k.starts_with(&filing_prefix)
                || (k.starts_with(&until_prefix) && k.contains(&format!("_{wait_tag}:")))
        });
        if already_consumed {
            continue;
        }

        let trigger = match condition {
            WaitTriggerCondition::UntilDate { target_date, .. } => {
                if current_date.as_str() >= target_date.as_str() {
                    Some((
                        format!("wait_until_{target_date}_{wait_tag}"),
                        target_date.clone(),
                        format!(
                            "Wait target date {target_date} reached (current date {current_date})"
                        ),
                    ))
                } else {
                    None
                }
            }
            WaitTriggerCondition::NextFiling {
                form_type,
                min_filing_date,
                ..
            } => find_matching_trigger_filing(
                corpus_filings,
                &rec.ticker,
                rec.resolved_at_ms,
                form_type,
                min_filing_date.as_deref(),
            )
            .map(|f| {
                (
                    format!("wait_filing_{wait_tag}_{}", f.source_id),
                    f.source_revision.clone(),
                    format!(
                        "Expected filing arrived: {} ({}, {})",
                        f.headline, f.source_id, f.source_revision
                    ),
                )
            }),
        };

        match trigger {
            None => {
                waiting_items.push(ActiveWaitSummary {
                    item_key: rec.item_key.clone(),
                    ticker: rec.ticker.clone(),
                    condition: condition.clone(),
                    recorded_at_ms: rec.resolved_at_ms,
                    reopened: false,
                    reopened_item_key: None,
                });
            }
            Some((source_id, source_rev, evidence)) => {
                let current_pv = valuation_by_ticker
                    .get(&rec.ticker)
                    .map(|h| h.current_version)
                    .unwrap_or(parsed.plan_version);
                let reopen_key = build_item_key(
                    reopen_kind,
                    &rec.ticker,
                    &source_id,
                    &source_rev,
                    parsed.judgment_version,
                    current_pv,
                );
                let resolution = ledger.resolutions.get(&reopen_key).cloned();
                let already_handled = resolution.is_some();
                let (reopen_category, reopen_outcome) = match reopen_kind {
                    "data_gap" | "coverage_gap" | "price_gap" => (
                        ReviewCategory::DataGapOrStale,
                        ConditionCheckOutcome::NeedsVerification {
                            missing_items: vec![evidence.clone()],
                        },
                    ),
                    "plan_due" => (
                        ReviewCategory::PlanDueOrPriceReached,
                        ConditionCheckOutcome::Triggered,
                    ),
                    "open_question" => (
                        ReviewCategory::OpenResearchQuestion,
                        ConditionCheckOutcome::Triggered,
                    ),
                    "discovery" => (
                        ReviewCategory::NewDiscovery,
                        ConditionCheckOutcome::Triggered,
                    ),
                    _ => (
                        ReviewCategory::OperatingChange,
                        ConditionCheckOutcome::Triggered,
                    ),
                };
                let is_operating_change = reopen_category == ReviewCategory::OperatingChange;
                let has_active_plan = is_operating_change
                    && !already_handled
                    && valuation_by_ticker
                        .get(&rec.ticker)
                        .and_then(|h| h.versions.last())
                        .is_some_and(|v| {
                            v.waiting_plan.willing_price.is_some()
                                || v.waiting_plan.alert_price.is_some()
                        });
                if is_operating_change && !already_handled {
                    open_operating_change_tickers.insert(rec.ticker.clone());
                }
                dedup_items
                    .entry(reopen_key.clone())
                    .or_insert(TodayReviewItem {
                        item_key: reopen_key.clone(),
                        category: reopen_category,
                        ticker: rec.ticker.clone(),
                        source_id,
                        source_revision: source_rev,
                        judgment_version: parsed.judgment_version,
                        plan_version: current_pv,
                        condition_outcome: reopen_outcome,
                        headline: format!(
                            "{} wait condition met ({})",
                            rec.ticker,
                            condition.trigger_label()
                        ),
                        prior_assumption: Some(condition.note().to_owned()),
                        new_evidence: Some(evidence),
                        price_vs_willing: None,
                        plan_paused_for_review: has_active_plan,
                        source_evidence_missing: false,
                        source_evidence_warning: None,
                        resolution,
                    });
                if !already_handled {
                    waiting_items.push(ActiveWaitSummary {
                        item_key: rec.item_key.clone(),
                        ticker: rec.ticker.clone(),
                        condition: condition.clone(),
                        recorded_at_ms: rec.resolved_at_ms,
                        reopened: true,
                        reopened_item_key: Some(reopen_key),
                    });
                }
            }
        }
    }

    waiting_items.sort_by(|a, b| {
        a.ticker
            .cmp(&b.ticker)
            .then_with(|| a.item_key.cmp(&b.item_key))
    });
    waiting_items
}

fn wait_identity_tag(origin_item_key: &str) -> String {
    let digest = Sha256::digest(origin_item_key.as_bytes());
    let mut out = String::with_capacity(12);
    for byte in &digest[..6] {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn find_matching_trigger_filing<'a>(
    corpus_filings: &'a [ReviewFilingSignal],
    ticker: &str,
    recorded_at_ms: u64,
    form_type: &str,
    min_filing_date: Option<&str>,
) -> Option<&'a ReviewFilingSignal> {
    let is_any = form_type.eq_ignore_ascii_case("AnyFiling");
    let form_upper = form_type.to_ascii_uppercase();
    corpus_filings
        .iter()
        .filter(|f| {
            if !f.ticker.eq_ignore_ascii_case(ticker) {
                return false;
            }
            // Exclude local operating-monitor evaluations; only real filings can trigger filing waits.
            if f.source_id.starts_with("operating_condition:") {
                return false;
            }
            if f.published_at_ms <= recorded_at_ms {
                return false;
            }
            if let Some(min_d) = min_filing_date {
                let pub_date = coverage_date_for_ms(f.published_at_ms);
                let rev_ok = f.source_revision.len() == 10 && f.source_revision.as_str() >= min_d;
                if !rev_ok && pub_date.as_str() < min_d {
                    return false;
                }
            }
            if is_any {
                return true;
            }
            f.source_id.to_ascii_uppercase().contains(&form_upper)
                || f.headline.to_ascii_uppercase().contains(&form_upper)
                || f.new_evidence.to_ascii_uppercase().contains(&form_upper)
        })
        .min_by_key(|f| (f.published_at_ms, f.source_id.as_str()))
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::store::now_ms;
    use anyhow::Context;
    use std::sync::atomic::{AtomicU64, Ordering};

    static WAIT_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = WAIT_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-today-wait-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    #[test]
    fn a6_wait_until_date_and_next_filing_persist_reopen_once_and_block_data_gap_reject()
    -> Result<()> {
        let paths = temp_ws("a6-wait-reopen-once");
        // Seed a filing review item at t0 (2026-06-01).
        let t0 = 1_780_272_000_000u64; // 2026-06-01T00:00:00Z
        let initial_filing = ReviewFilingSignal {
            ticker: "QHMS".to_owned(),
            source_id: "10-Q-2026Q1".to_owned(),
            source_revision: "2026-05-15".to_owned(),
            headline: "Q1 CapEx elevated during remodel".to_owned(),
            new_evidence: "10-Q Q1 CapEx elevated".to_owned(),
            prior_assumption: Some("CapEx normalizes".to_owned()),
            undermines_assumption: true,
            missing_fields: Vec::new(),
            global_rank: Some(1),
            published_at_ms: t0 - 1_000,
        };
        let cov = vec![SourceCoverageStatus {
            source_name: "sec_filing_events".to_owned(),
            checked_scope: "QHMS".to_owned(),
            last_success_ms: Some(t0),
            required: true,
            stale_after_ms: Some(365 * 24 * 60 * 60 * 1000),
            gap_reason: None,
        }];

        let q0 = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: t0,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![initial_filing.clone()],
                source_coverage: cov.clone(),
                ..TodayReviewInput::default()
            },
        )?;
        let item = q0
            .pending_items
            .iter()
            .find(|i| i.ticker == "QHMS")
            .context("expected QHMS item")?
            .clone();

        // 1. Wait until 2099-01-15 -> persisted durably across reload, stays quiet before target date.
        let rec = resolve_today_review_wait_in_queue(
            &paths,
            &q0,
            &item.item_key,
            "QHMS",
            WaitTriggerCondition::UntilDate {
                target_date: "2099-01-15".to_owned(),
                note: "Check annual renewal rate after FY2098".to_owned(),
            },
        )?;
        assert!(rec.wait_condition.is_some());

        // Repeated syncs BEFORE 2099-01-15 (e.g. 2098-12-31) MUST stay quiet and list active wait!
        let before_date_ms = 4_070_822_400_000u64; // 2098-12-31
        let q_before = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: before_date_ms,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![initial_filing.clone()],
                source_coverage: vec![SourceCoverageStatus {
                    last_success_ms: Some(before_date_ms),
                    ..cov[0].clone()
                }],
                ..TodayReviewInput::default()
            },
        )?;
        assert!(q_before.pending_items.is_empty());
        assert_eq!(q_before.waiting_items.len(), 1);
        assert!(!q_before.waiting_items[0].reopened);

        // 2. Reaching 2099-01-15 reopens the item EXACTLY ONCE.
        let on_date_ms = 4_072_118_400_000u64; // 2099-01-15
        let q_reopen = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: on_date_ms,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![initial_filing.clone()],
                source_coverage: vec![SourceCoverageStatus {
                    last_success_ms: Some(on_date_ms),
                    ..cov[0].clone()
                }],
                ..TodayReviewInput::default()
            },
        )?;
        let reopened = q_reopen
            .pending_items
            .iter()
            .find(|i| i.source_id.starts_with("wait_until_2099-01-15_"))
            .context("expected reopened item on target_date")?
            .clone();

        // Handling the reopened item once prevents any future re-alert loop.
        let _ = resolve_today_review_item_in_queue(
            &paths,
            &q_reopen,
            &reopened.item_key,
            "QHMS",
            ReviewResolution::Maintain,
            "Reviewed on target date",
        )?;
        let q_after_handle = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: on_date_ms + 86_400_000,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![initial_filing],
                source_coverage: vec![SourceCoverageStatus {
                    last_success_ms: Some(on_date_ms + 86_400_000),
                    ..cov[0].clone()
                }],
                ..TodayReviewInput::default()
            },
        )?;
        assert!(q_after_handle.pending_items.is_empty());
        assert!(q_after_handle.waiting_items.is_empty());

        // 3. Rejecting a pure DataGap / CoverageGap / PriceGap item as investment Reject MUST fail!
        assert!(
            resolve_today_review_item(
                &paths,
                "data_gap:QHMS:sec_sync:missing:jv0:pv0",
                "QHMS",
                ReviewResolution::Reject,
                "network error",
            )
            .is_err()
        );
        assert!(
            resolve_today_review_item(
                &paths,
                "coverage_gap:QHMS:sec_filing_events:stale:jv0:pv0",
                "QHMS",
                ReviewResolution::Reject,
                "stale sync",
            )
            .is_err()
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn a6_wait_next_filing_reopens_only_when_matching_form_arrives_after_wait() -> Result<()> {
        let paths = temp_ws("a6-wait-next-filing");
        let now = now_ms();
        let old_8k = ReviewFilingSignal {
            ticker: "QHMS".to_owned(),
            source_id: "8-K-2026-01".to_owned(),
            source_revision: "2026-01-10".to_owned(),
            headline: "Initial 8-K item".to_owned(),
            new_evidence: "8-K update".to_owned(),
            prior_assumption: None,
            undermines_assumption: true,
            missing_fields: Vec::new(),
            global_rank: Some(1),
            published_at_ms: now.saturating_sub(100_000),
        };
        let q0 = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: now,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![old_8k.clone()],
                ..TodayReviewInput::default()
            },
        )?;
        let item = q0.pending_items[0].clone();

        let rec = resolve_today_review_wait_in_queue(
            &paths,
            &q0,
            &item.item_key,
            "QHMS",
            WaitTriggerCondition::NextFiling {
                form_type: "10-Q".to_owned(),
                min_filing_date: None,
                note: "Wait for Q2 10-Q segment footnote".to_owned(),
            },
        )?;

        // An unrelated 8-K arriving after the wait MUST NOT trigger a 10-Q wait!
        let new_8k = ReviewFilingSignal {
            ticker: "QHMS".to_owned(),
            source_id: "8-K-2026-02".to_owned(),
            source_revision: "2026-02-01".to_owned(),
            headline: "Routine 8-K".to_owned(),
            new_evidence: "8-K filing".to_owned(),
            prior_assumption: None,
            undermines_assumption: false,
            missing_fields: Vec::new(),
            global_rank: Some(1),
            published_at_ms: rec.resolved_at_ms + 10_000,
        };
        let q_8k = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: rec.resolved_at_ms + 20_000,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![old_8k.clone(), new_8k.clone()],
                ..TodayReviewInput::default()
            },
        )?;
        assert!(
            !q_8k
                .pending_items
                .iter()
                .any(|i| i.source_id.starts_with("wait_filing_"))
        );
        assert_eq!(q_8k.waiting_items.len(), 1);
        assert!(!q_8k.waiting_items[0].reopened);

        // Matching 10-Q arriving after wait DOES reopen the wait!
        let new_10q = ReviewFilingSignal {
            ticker: "QHMS".to_owned(),
            source_id: "10-Q-2026Q2".to_owned(),
            source_revision: "2026-08-10".to_owned(),
            headline: "Q2 2026 10-Q filed".to_owned(),
            new_evidence: "10-Q segment footnote published".to_owned(),
            prior_assumption: None,
            undermines_assumption: false,
            missing_fields: Vec::new(),
            global_rank: Some(1),
            published_at_ms: rec.resolved_at_ms + 50_000,
        };
        let q_10q = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: rec.resolved_at_ms + 60_000,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![old_8k, new_8k, new_10q],
                ..TodayReviewInput::default()
            },
        )?;
        let reopened_10q = q_10q
            .pending_items
            .iter()
            .find(|i| i.source_id.ends_with("_10-Q-2026Q2"))
            .context("expected reopened 10-Q wait item")?
            .clone();

        // Handling the reopened 10-Q wait permanently consumes it: even if 10-Q-2026Q2 is later
        // excluded from corpus_filings and a newer 10-Q-2026Q3 arrives, it must NOT re-trigger!
        let _ = resolve_today_review_item_in_queue(
            &paths,
            &q_10q,
            &reopened_10q.item_key,
            "QHMS",
            ReviewResolution::Maintain,
            "Handled Q2 10-Q",
        )?;
        let newer_10q = ReviewFilingSignal {
            ticker: "QHMS".to_owned(),
            source_id: "10-Q-2026Q3".to_owned(),
            source_revision: "2026-11-10".to_owned(),
            headline: "Q3 2026 10-Q filed".to_owned(),
            new_evidence: "10-Q Q3".to_owned(),
            prior_assumption: None,
            undermines_assumption: false,
            missing_fields: Vec::new(),
            global_rank: Some(1),
            published_at_ms: rec.resolved_at_ms + 90_000,
        };
        let q_later = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: rec.resolved_at_ms + 100_000,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![newer_10q],
                ..TodayReviewInput::default()
            },
        )?;
        assert!(
            !q_later
                .pending_items
                .iter()
                .any(|i| i.source_id.starts_with("wait_filing_")),
            "consumed filing wait must never re-trigger on a subsequent filing"
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn a6_distinct_waits_do_not_collide_and_operating_monitor_never_triggers_any_filing_wait()
    -> Result<()> {
        let paths = temp_ws("a6-no-collision-no-monitor-trigger");
        let now = now_ms();
        let f1 = ReviewFilingSignal {
            ticker: "QHMS".to_owned(),
            source_id: "10-Q-A".to_owned(),
            source_revision: "2026-01-01".to_owned(),
            headline: "Issue A".to_owned(),
            new_evidence: "10-Q A".to_owned(),
            prior_assumption: None,
            undermines_assumption: true,
            missing_fields: Vec::new(),
            global_rank: Some(1),
            published_at_ms: now.saturating_sub(20_000),
        };
        let f2 = ReviewFilingSignal {
            ticker: "QHMS".to_owned(),
            source_id: "10-Q-B".to_owned(),
            source_revision: "2026-01-02".to_owned(),
            headline: "Issue B".to_owned(),
            new_evidence: "10-Q B".to_owned(),
            prior_assumption: None,
            undermines_assumption: true,
            missing_fields: Vec::new(),
            global_rank: Some(2),
            published_at_ms: now.saturating_sub(10_000),
        };
        let q0 = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: now,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![f1.clone(), f2.clone()],
                ..TodayReviewInput::default()
            },
        )?;
        assert_eq!(q0.pending_items.len(), 2);

        // Defer BOTH items to the exact same date 2099-05-01 -> must produce 2 distinct reopened items!
        let _ = resolve_today_review_wait_in_queue(
            &paths,
            &q0,
            &q0.pending_items[0].item_key,
            "QHMS",
            WaitTriggerCondition::UntilDate {
                target_date: "2099-05-01".to_owned(),
                note: "Wait A".to_owned(),
            },
        )?;
        let _ = resolve_today_review_wait_in_queue(
            &paths,
            &q0,
            &q0.pending_items[1].item_key,
            "QHMS",
            WaitTriggerCondition::UntilDate {
                target_date: "2099-05-01".to_owned(),
                note: "Wait B".to_owned(),
            },
        )?;
        let on_date_ms = 4_081_276_800_000u64; // 2099-05-01
        let q_reopen = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: on_date_ms,
                scoped_tickers: vec!["QHMS".to_owned()],
                corpus_filings: vec![f1, f2],
                ..TodayReviewInput::default()
            },
        )?;
        let reopened_items: Vec<_> = q_reopen
            .pending_items
            .iter()
            .filter(|i| i.source_id.starts_with("wait_until_2099-05-01_"))
            .collect();
        assert_eq!(
            reopened_items.len(),
            2,
            "two distinct waits on the same date must not collide"
        );
        // Resolving one leaves the other pending!
        let _ = resolve_today_review_item_in_queue(
            &paths,
            &q_reopen,
            &reopened_items[0].item_key,
            "QHMS",
            ReviewResolution::Maintain,
            "Resolved A only",
        )?;
        let q_after_one = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: on_date_ms + 1_000,
                scoped_tickers: vec!["QHMS".to_owned()],
                ..TodayReviewInput::default()
            },
        )?;
        assert_eq!(
            q_after_one
                .pending_items
                .iter()
                .filter(|i| i.source_id.starts_with("wait_until_2099-05-01_"))
                .count(),
            1
        );

        // Operating-monitor signal must NEVER trigger an AnyFiling wait!
        let f_any = ReviewFilingSignal {
            ticker: "AAPL".to_owned(),
            source_id: "10-K-2026".to_owned(),
            source_revision: "2026-01-01".to_owned(),
            headline: "AAPL item".to_owned(),
            new_evidence: "10-K".to_owned(),
            prior_assumption: None,
            undermines_assumption: true,
            missing_fields: Vec::new(),
            global_rank: Some(1),
            published_at_ms: now.saturating_sub(5_000),
        };
        let q_aapl = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: now,
                scoped_tickers: vec!["AAPL".to_owned()],
                corpus_filings: vec![f_any.clone()],
                ..TodayReviewInput::default()
            },
        )?;
        let aapl_item = q_aapl
            .pending_items
            .iter()
            .find(|i| i.ticker == "AAPL")
            .context("expected AAPL item")?;
        let wait_rec = resolve_today_review_wait_in_queue(
            &paths,
            &q_aapl,
            &aapl_item.item_key,
            "AAPL",
            WaitTriggerCondition::NextFiling {
                form_type: "AnyFiling".to_owned(),
                min_filing_date: None,
                note: "Wait for any SEC filing".to_owned(),
            },
        )?;
        let monitor_sig = ReviewFilingSignal {
            ticker: "AAPL".to_owned(),
            source_id: "operating_condition:margin".to_owned(),
            source_revision: "FY2026".to_owned(),
            headline: "Local monitor alert".to_owned(),
            new_evidence: "margin challenged".to_owned(),
            prior_assumption: None,
            undermines_assumption: true,
            missing_fields: Vec::new(),
            global_rank: None,
            published_at_ms: wait_rec.resolved_at_ms + 10_000,
        };
        let q_mon = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: wait_rec.resolved_at_ms + 20_000,
                scoped_tickers: vec!["AAPL".to_owned()],
                corpus_filings: vec![f_any, monitor_sig],
                ..TodayReviewInput::default()
            },
        )?;
        assert!(
            !q_mon
                .pending_items
                .iter()
                .any(|i| i.ticker == "AAPL" && i.source_id.starts_with("wait_filing_")),
            "operating_condition monitor signal must never trigger an AnyFiling wait"
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn non_operating_wait_reopen_preserves_category_without_pausing_plan_and_blocks_workspace_filing_wait()
    -> Result<()> {
        use crate::valuation_plan::{
            OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput,
        };
        use rust_decimal::Decimal;

        let paths = temp_ws("non-op-and-ws");
        let t_base: u64 = 1_776_211_200_000; // 2026-04-15T00:00:00Z
        let t_after: u64 = 1_777_593_600_000; // 2026-05-01T00:00:00Z

        // 1. Seed a waiting valuation plan for COST and a triggered price drop so a `plan_due`
        //    (`PlanDueOrPriceReached`) item is created.
        let _ = crate::valuation_plan::save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(20)),
                    multiple: Some(Decimal::from(35)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(700)),
                    alert_price: Some(Decimal::from(720)),
                    waiting_reason: "Wait for 700".to_owned(),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;
        let mut prices = BTreeMap::new();
        prices.insert("COST".to_owned(), Decimal::from(695));

        let q0 = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: t_base,
                scoped_tickers: vec!["COST".to_owned()],
                current_prices: prices.clone(),
                source_coverage: vec![SourceCoverageStatus {
                    source_name: "sec_filing_events".to_owned(),
                    checked_scope: "WORKSPACE".to_owned(),
                    last_success_ms: None,
                    required: true,
                    stale_after_ms: Some(86_400_000),
                    gap_reason: Some("missing sync".to_owned()),
                }],
                ..TodayReviewInput::default()
            },
        )?;

        // 2. Workspace-wide coverage_gap rejects NextFiling but accepts UntilDate.
        let ws_item = q0
            .pending_items
            .iter()
            .find(|i| i.ticker == "WORKSPACE")
            .context("expected WORKSPACE coverage_gap item")?;
        let ws_err = resolve_today_review_wait_in_queue(
            &paths,
            &q0,
            &ws_item.item_key,
            "WORKSPACE",
            WaitTriggerCondition::NextFiling {
                form_type: "10-Q".to_owned(),
                min_filing_date: None,
                note: "invalid workspace filing wait".to_owned(),
            },
        );
        assert!(
            ws_err.is_err(),
            "WORKSPACE coverage_gap must reject NextFiling wait"
        );
        resolve_today_review_wait_in_queue(
            &paths,
            &q0,
            &ws_item.item_key,
            "WORKSPACE",
            WaitTriggerCondition::UntilDate {
                target_date: "2026-05-01".to_owned(),
                note: "recheck workspace coverage".to_owned(),
            },
        )?;

        // 3. Defer COST PlanDueOrPriceReached until 2026-05-01 -> must reopen as
        //    PlanDueOrPriceReached (NOT OperatingChange) and must NOT pause the active plan.
        let plan_item = q0
            .pending_items
            .iter()
            .find(|i| i.ticker == "COST" && i.category == ReviewCategory::PlanDueOrPriceReached)
            .context("expected COST PlanDueOrPriceReached item")?;
        resolve_today_review_wait_in_queue(
            &paths,
            &q0,
            &plan_item.item_key,
            "COST",
            WaitTriggerCondition::UntilDate {
                target_date: "2026-05-01".to_owned(),
                note: "revisit price trigger after May".to_owned(),
            },
        )?;

        let q_reopen = build_today_review_queue(
            &paths,
            &TodayReviewInput {
                now_ms: t_after,
                scoped_tickers: vec!["COST".to_owned()],
                current_prices: prices,
                ..TodayReviewInput::default()
            },
        )?;
        let reopened_plan = q_reopen
            .pending_items
            .iter()
            .find(|i| i.ticker == "COST" && i.source_id.starts_with("wait_until_"))
            .context("expected reopened COST plan_due item")?;
        assert_eq!(
            reopened_plan.category,
            ReviewCategory::PlanDueOrPriceReached
        );
        assert!(
            !reopened_plan.plan_paused_for_review,
            "reopening a non-operating PlanDueOrPriceReached wait must not pause active valuation plan"
        );
        assert!(reopened_plan.item_key.starts_with("plan_due:COST:"));

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }
}

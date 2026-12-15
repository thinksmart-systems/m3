//! P4 "Today" daily review queue engine (`m3-core::today_review`).
//!
//! Pure deterministic Rust (zero LLM, zero UI, `rust_decimal::Decimal` for prices):
//! - Strictly prioritizes `OperatingChange` BEFORE `PlanDueOrPriceReached` so a price drop
//!   never hides a broken business or valuation premise.
//! - Filters corpus filings by scoped watched/understood tickers BEFORE pagination/limits so
//!   a relevant filing at global rank #201 is never dropped.
//! - Deduplicates by `(kind, ticker, source_id, source_revision, judgment_version, plan_version)`:
//!   repeated syncs produce one item, while amended filings or bumped judgment/plan versions
//!   produce a fresh review item.
//! - Surfaces explicit 3-way `ConditionCheckOutcome` (`Triggered`, `NotTriggered`,
//!   `NeedsVerification { missing_items }`) and honest `TodayQuietState` (never claims
//!   `AllQuietVerified` when required sources are missing or stale).
//! - Persists owner resolutions (`Maintain`, `Revise`, `Reject`, `WaitNextFiling`) atomically
//!   under protected `workbench/today_reviews.json` with cross-process locking and symlink guards.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail, ensure};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::domain_types::Ticker;
use crate::model::SyncStatusFile;
use crate::store::{self, WorkspacePaths, now_ms, read_json, write_json_atomic};
use crate::understanding;
use crate::valuation_plan::{
    self, SaveValuationPlanRequest, ValuationPlanVersion, ValuationScenarioInput, WaitingTrigger,
};

#[path = "today_review_compare.rs"]
mod compare;
pub use compare::{
    BoundEvidenceSnapshotMeta, HistoricalJudgmentSnapshot, HistoricalValuationSnapshot,
    NewFactSummary, TodayEvidenceComparison, load_today_evidence_comparison,
    verify_comparison_action_guard,
};

#[path = "today_review_coverage.rs"]
mod coverage;
pub use coverage::{
    CompanyCoverageGap, CompanyCoverageStatus, CompanyCoverageSummary, CompanySourceCoverage,
    CoverageSource, TODAY_COVERAGE_FILENAME, TODAY_COVERAGE_SCHEMA_VERSION, TodayCoverageLedger,
    coverage_date_for_ms, load_company_coverage, record_company_coverage, today_coverage_path,
};

#[path = "today_review_episodes.rs"]
mod episodes;
pub use episodes::PriceEpisodeState;
pub(crate) use episodes::is_operating_challenge_resolved;

#[path = "today_review_revise.rs"]
mod revise;
use episodes::{
    PriceEpisodeObservation, apply_price_episode_observations, build_plan_trigger_item,
    confirmed_judgment_version, serde_decimal_str, serde_opt_decimal_str,
};

/// Current schema version for persisted `workbench/today_reviews.json`.
pub const TODAY_REVIEWS_SCHEMA_VERSION: u32 = 1;
/// Protected filename under `workbench/` storing durable review resolutions.
pub const TODAY_REVIEWS_FILENAME: &str = "today_reviews.json";

static TODAY_REVIEWS_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();

/// Priority-ordered review category for the P4 "Today" queue.
///
/// Variant declaration order defines the strict display/triage priority:
/// `OperatingChange` ALWAYS precedes `PlanDueOrPriceReached`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewCategory {
    /// Filing or fact undermining original understanding or valuation assumption.
    OperatingChange,
    /// Missing or stale required data sources or incomplete filing fields.
    DataGapOrStale,
    /// Waiting plan expired or market price reached owner's willing price.
    PlanDueOrPriceReached,
    /// Unfinished P2 research question (`next_question`) or due follow-up.
    OpenResearchQuestion,
    /// P1 first-run or newly surfaced business discovery candidate.
    NewDiscovery,
}

/// Three explicit deterministic outcomes for a review condition check (`docs/architecture.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ConditionCheckOutcome {
    Triggered,
    NotTriggered,
    NeedsVerification { missing_items: Vec<String> },
}

/// Honest overall quiet/coverage state for the P4 "Today" queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TodayQuietState {
    HasPendingItems {
        pending_count: usize,
    },
    AllQuietVerified {
        checked_sources: Vec<String>,
        last_sync_ms: u64,
    },
    CoverageIncomplete {
        missing_or_stale_sources: Vec<String>,
    },
}

/// Explicit owner decision resolving a review item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ReviewResolution {
    Maintain,
    Revise,
    Reject,
    WaitNextFiling { reason: String },
}

/// Durable persisted record of an owner's resolution for a specific `item_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewResolutionRecord {
    pub item_key: String,
    pub ticker: String,
    pub resolution: ReviewResolution,
    #[serde(default)]
    pub note: String,
    pub resolved_at_ms: u64,
    /// Observed market price at the time of resolution for price-triggered items.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "serde_opt_decimal_str"
    )]
    pub observed_price: Option<Decimal>,
    /// Linked newer confirmed understanding version when `resolution == ReviewResolution::Revise`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revised_understanding_version: Option<u64>,
    /// Linked newer valuation plan version when `resolution == ReviewResolution::Revise`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revised_valuation_plan_version: Option<u64>,
}

/// Durable write-ahead intent ensuring an interrupted `Reject` plan-pause can be safely replayed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPlanPause {
    pub ticker: String,
    pub expected_plan_version: u64,
    pub reason: String,
}

/// Persisted durable ledger under `workbench/today_reviews.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodayReviewLedger {
    pub schema_version: u32,
    #[serde(default)]
    pub resolutions: BTreeMap<String, ReviewResolutionRecord>,
    /// Append-only audit trail of all recorded resolutions (negative/reject decisions never erased).
    #[serde(default)]
    pub resolution_history: Vec<ReviewResolutionRecord>,
    /// Recoverable write-ahead intents for linked valuation plan pauses.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending_plan_pauses: BTreeMap<String, PendingPlanPause>,
    /// Durable per-`(ticker, plan_version, trigger_kind)` price-crossing episode state.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub price_episodes: BTreeMap<String, PriceEpisodeState>,
}

impl Default for TodayReviewLedger {
    fn default() -> Self {
        Self {
            schema_version: TODAY_REVIEWS_SCHEMA_VERSION,
            resolutions: BTreeMap::new(),
            resolution_history: Vec::new(),
            pending_plan_pauses: BTreeMap::new(),
            price_episodes: BTreeMap::new(),
        }
    }
}

/// Filing or evidence event from the corpus evaluated by the review engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewFilingSignal {
    pub ticker: String,
    pub source_id: String,
    pub source_revision: String,
    pub headline: String,
    pub new_evidence: String,
    #[serde(default)]
    pub prior_assumption: Option<String>,
    pub undermines_assumption: bool,
    #[serde(default)]
    pub missing_fields: Vec<String>,
    #[serde(default)]
    pub global_rank: Option<usize>,
    #[serde(default)]
    pub published_at_ms: u64,
}

/// Coverage status for a single data source checked during a review pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCoverageStatus {
    pub source_name: String,
    pub checked_scope: String,
    #[serde(default)]
    pub last_success_ms: Option<u64>,
    pub required: bool,
    #[serde(default)]
    pub stale_after_ms: Option<u64>,
    #[serde(default)]
    pub gap_reason: Option<String>,
}

/// Lightweight P1 discovery item surfaced in the Today queue at lowest priority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryReviewCandidate {
    pub ticker: String,
    pub source_id: String,
    pub headline: String,
    pub summary: String,
}

/// Structured price vs owner willing-price comparison (pure `Decimal`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceVsWillingSummary {
    #[serde(with = "serde_decimal_str")]
    pub current_price: Decimal,
    #[serde(with = "serde_decimal_str")]
    pub willing_price: Decimal,
    pub trigger_state: String,
}

/// Single deduplicated review item surfaced in the P4 "Today" queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodayReviewItem {
    pub item_key: String,
    pub category: ReviewCategory,
    pub ticker: String,
    pub source_id: String,
    pub source_revision: String,
    pub judgment_version: u64,
    pub plan_version: u64,
    pub condition_outcome: ConditionCheckOutcome,
    pub headline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_assumption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_vs_willing: Option<PriceVsWillingSummary>,
    pub plan_paused_for_review: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<ReviewResolutionRecord>,
}

/// Input bundle for building a deterministic [`TodayReviewQueue`].
#[derive(Debug, Clone, Default)]
pub struct TodayReviewInput {
    pub now_ms: u64,
    /// Optional explicit ticker scope (combined with watchlist + saved understanding/valuation tickers).
    pub scoped_tickers: Vec<String>,
    /// Full-corpus filings to filter by scoped tickers BEFORE pagination.
    pub corpus_filings: Vec<ReviewFilingSignal>,
    /// Pagination offset applied strictly AFTER ticker scoping.
    pub page_offset: usize,
    /// Optional pagination limit applied strictly AFTER ticker scoping.
    pub page_limit: Option<usize>,
    /// Current verified prices keyed by uppercase ticker.
    pub current_prices: BTreeMap<String, Decimal>,
    /// Source coverage checks used to enforce honest quiet state.
    pub source_coverage: Vec<SourceCoverageStatus>,
    /// Optional P1 discovery candidates.
    pub discovery_candidates: Vec<DiscoveryReviewCandidate>,
    /// Optional structured per-company coverage summary computed from `workbench/today_coverage.json`.
    pub company_coverage: Option<CompanyCoverageSummary>,
}

/// Deterministic output of the P4 "Today" review engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodayReviewQueue {
    pub generated_at_ms: u64,
    pub quiet_state: TodayQuietState,
    pub pending_items: Vec<TodayReviewItem>,
    pub resolved_items: Vec<TodayReviewItem>,
    pub checked_sources: Vec<SourceCoverageStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_coverage: Option<CompanyCoverageSummary>,
}

/// Canonical path to the protected review resolution ledger (`workbench/today_reviews.json`).
pub fn today_reviews_path(paths: &WorkspacePaths) -> PathBuf {
    paths.workbench_dir.join(TODAY_REVIEWS_FILENAME)
}

fn check_no_symlink_components(base: &Path, rel: &Path) -> Result<()> {
    let mut cursor = base.to_path_buf();
    for component in rel.components() {
        cursor.push(component);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => ensure!(
                !meta.file_type().is_symlink(),
                "refusing to follow symlink at {}",
                cursor.display()
            ),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => return Err(err).with_context(|| format!("inspect {}", cursor.display())),
        }
    }
    Ok(())
}

fn with_today_reviews_lock<T>(paths: &WorkspacePaths, op: impl FnOnce() -> Result<T>) -> Result<T> {
    let _in_proc = TODAY_REVIEWS_MUTEX
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| anyhow::anyhow!("today reviews mutex poisoned"))?;
    check_no_symlink_components(&paths.repo_root, Path::new("workbench"))?;
    fs::create_dir_all(&paths.workbench_dir)
        .with_context(|| format!("create workbench dir {}", paths.workbench_dir.display()))?;
    let lock_path = paths.workbench_dir.join(".today_reviews.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open today reviews lock {}", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("lock today reviews store {}", lock_path.display()))?;
    let res = op();
    let _ = lock_file.unlock();
    res
}

/// Loads the durable [`TodayReviewLedger`] from `workbench/today_reviews.json`.
pub fn load_today_review_ledger(paths: &WorkspacePaths) -> Result<TodayReviewLedger> {
    let rel = Path::new("workbench").join(TODAY_REVIEWS_FILENAME);
    check_no_symlink_components(&paths.repo_root, &rel)?;
    let path = today_reviews_path(paths);
    match fs::symlink_metadata(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(TodayReviewLedger::default()),
        Err(err) => Err(err).with_context(|| format!("inspect {}", path.display())),
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink() && meta.is_file(),
                "today reviews ledger {} must be a regular file",
                path.display()
            );
            let ledger: TodayReviewLedger = read_json(&path)?;
            ensure!(
                ledger.schema_version == TODAY_REVIEWS_SCHEMA_VERSION,
                "unsupported today reviews schema_version {} (expected {})",
                ledger.schema_version,
                TODAY_REVIEWS_SCHEMA_VERSION
            );
            Ok(ledger)
        }
    }
}

#[path = "today_review_keys.rs"]
mod keys;
pub use keys::{ParsedItemKey, build_item_key, parse_item_key, parse_resolution_action};

fn validate_resolve_args(
    item_key: &str,
    ticker: &str,
    resolution: &ReviewResolution,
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
    let (trimmed_key, _, _) = validate_resolve_args(item_key, ticker, &resolution)?;
    let existing_ledger = load_today_review_ledger(paths)?;
    if existing_ledger.resolutions.contains_key(&trimmed_key) {
        let empty = TodayReviewQueue {
            generated_at_ms: 0,
            quiet_state: TodayQuietState::HasPendingItems { pending_count: 0 },
            pending_items: Vec::new(),
            resolved_items: Vec::new(),
            checked_sources: Vec::new(),
            company_coverage: None,
        };
        return resolve_today_review_item_in_queue(
            paths,
            &empty,
            &trimmed_key,
            ticker,
            resolution,
            note,
        );
    }
    let queue = build_today_review_from_workspace_inner(paths, 0, false)?;
    resolve_today_review_item_in_queue(paths, &queue, &trimmed_key, ticker, resolution, note)
}

/// Persists an owner's resolution for `item_key` validated against an explicit [`TodayReviewQueue`].
pub fn resolve_today_review_item_in_queue(
    paths: &WorkspacePaths,
    queue: &TodayReviewQueue,
    item_key: &str,
    ticker: &str,
    resolution: ReviewResolution,
    note: &str,
) -> Result<ReviewResolutionRecord> {
    let (trimmed_key, parsed_key, parsed_ticker) =
        validate_resolve_args(item_key, ticker, &resolution)?;
    let trimmed_key = trimmed_key.as_str();

    with_today_reviews_lock(paths, || {
        let mut ledger = load_today_review_ledger(paths)?;
        let trimmed_note = note.trim();
        let path = today_reviews_path(paths);
        if let Some(existing) = ledger.resolutions.get(trimmed_key).cloned() {
            if existing.resolution == resolution && existing.note == trimmed_note {
                if let Some(intent) = ledger.pending_plan_pauses.get(trimmed_key).cloned() {
                    complete_pending_plan_pause(paths, &intent)?;
                    ledger.pending_plan_pauses.remove(trimmed_key);
                    write_json_atomic(&path, &ledger)?;
                }
                return Ok(existing);
            }
            bail!(
                "review item `{trimmed_key}` is already resolved as {:?} at {}; prior resolutions are immutable",
                existing.resolution,
                existing.resolved_at_ms
            );
        }

        let (alias_key, observed_price, pause_intent, revision_linkage) = if resolution
            == ReviewResolution::Revise
        {
            let linkage = revise::validate_revise_linkage(
                paths,
                parsed_ticker.as_str(),
                parsed_key.judgment_version,
                parsed_key.plan_version,
                trimmed_note,
            )?;
            let matched = revise::resolve_revise_target(paths, queue, trimmed_key, &parsed_key)?;
            (matched.alias_key, matched.observed_price, None, linkage)
        } else {
            let target = queue
                .pending_items
                .iter()
                .find(|item| item.item_key == trimmed_key)
                .with_context(|| {
                    format!(
                        "review item `{trimmed_key}` does not exist as a pending item for {}",
                        parsed_ticker.as_str()
                    )
                })?;
            ensure!(
                target.ticker.eq_ignore_ascii_case(parsed_ticker.as_str()),
                "ticker mismatch: queue item `{trimmed_key}` belongs to {}, not {}",
                target.ticker,
                parsed_ticker.as_str()
            );
            ensure!(
                target.judgment_version == parsed_key.judgment_version
                    && target.plan_version == parsed_key.plan_version,
                "version mismatch for review item `{trimmed_key}`"
            );
            let pause_intent = if resolution == ReviewResolution::Reject
                && matches!(
                    target.category,
                    ReviewCategory::OperatingChange | ReviewCategory::PlanDueOrPriceReached
                )
                && target.plan_version > 0
            {
                let history =
                    valuation_plan::load_valuation_history(paths, parsed_ticker.as_str())?
                        .with_context(|| {
                            format!(
                                "valuation plan version conflict for {}: expected v{}, none exists",
                                parsed_ticker.as_str(),
                                target.plan_version
                            )
                        })?;
                ensure!(
                    history.current_version == target.plan_version,
                    "valuation plan version conflict for {}: review targets plan v{}, current is v{}",
                    parsed_ticker.as_str(),
                    target.plan_version,
                    history.current_version
                );
                let reason = if trimmed_note.is_empty() {
                    format!("Owner rejected review item: {}", target.headline)
                } else {
                    format!("Owner rejected review item: {trimmed_note}")
                };
                Some(PendingPlanPause {
                    ticker: parsed_ticker.as_str().to_owned(),
                    expected_plan_version: target.plan_version,
                    reason,
                })
            } else {
                None
            };
            (
                None,
                target.price_vs_willing.as_ref().map(|p| p.current_price),
                pause_intent,
                revise::RevisionLinkage::default(),
            )
        };

        let record = ReviewResolutionRecord {
            item_key: trimmed_key.to_owned(),
            ticker: parsed_ticker.as_str().to_owned(),
            resolution,
            note: trimmed_note.to_owned(),
            resolved_at_ms: now_ms(),
            observed_price,
            revised_understanding_version: revision_linkage.revised_understanding_version,
            revised_valuation_plan_version: revision_linkage.revised_valuation_plan_version,
        };
        ledger
            .resolutions
            .insert(trimmed_key.to_owned(), record.clone());
        if let Some(alias) = alias_key
            && alias != trimmed_key
        {
            ledger.resolutions.insert(alias, record.clone());
        }
        ledger.resolution_history.push(record.clone());
        if let Some(ref intent) = pause_intent {
            ledger
                .pending_plan_pauses
                .insert(trimmed_key.to_owned(), intent.clone());
        }
        // Persist rejection + pause intent atomically BEFORE mutating valuation_plan so a crash
        // can never lose the rejection audit record and retries/subsequent reads recover cleanly.
        write_json_atomic(&path, &ledger)?;

        if let Some(intent) = pause_intent {
            complete_pending_plan_pause(paths, &intent)?;
            ledger.pending_plan_pauses.remove(trimmed_key);
            write_json_atomic(&path, &ledger)?;
        }
        Ok(record)
    })
}

fn complete_pending_plan_pause(paths: &WorkspacePaths, intent: &PendingPlanPause) -> Result<()> {
    let Some(history) = valuation_plan::load_valuation_history(paths, &intent.ticker)? else {
        return Ok(());
    };
    // Terminal outcomes: either our interrupted pause already landed, or a concurrent valuation
    // save already superseded `expected_plan_version` (the newer plan gets its own `:pv<N>` key).
    if history.current_version > intent.expected_plan_version {
        return Ok(());
    }
    let _ = pause_valuation_plan_for_review_at_version(
        paths,
        &intent.ticker,
        intent.expected_plan_version,
        &intent.reason,
    )?;
    Ok(())
}

/// Replays any interrupted `Reject` plan-pause intents persisted in `workbench/today_reviews.json`.
fn replay_pending_plan_pauses(paths: &WorkspacePaths) -> Result<()> {
    let ledger = load_today_review_ledger(paths)?;
    if ledger.pending_plan_pauses.is_empty() {
        return Ok(());
    }
    with_today_reviews_lock(paths, || {
        let mut ledger = load_today_review_ledger(paths)?;
        let keys: Vec<String> = ledger.pending_plan_pauses.keys().cloned().collect();
        let mut changed = false;
        for key in keys {
            if let Some(intent) = ledger.pending_plan_pauses.get(&key).cloned()
                && complete_pending_plan_pause(paths, &intent).is_ok()
            {
                ledger.pending_plan_pauses.remove(&key);
                changed = true;
            }
        }
        if changed {
            write_json_atomic(&today_reviews_path(paths), &ledger)?;
        }
        Ok(())
    })
}

/// Filters full-corpus filings by `scoped_tickers` BEFORE applying pagination (`offset`/`limit`).
///
/// This guarantees that a relevant filing ranked #201 globally is never dropped by global truncation.
pub fn filter_scoped_filings(
    corpus_filings: &[ReviewFilingSignal],
    scoped_tickers: &BTreeSet<String>,
    page_offset: usize,
    page_limit: Option<usize>,
) -> Vec<ReviewFilingSignal> {
    let iter = corpus_filings
        .iter()
        .filter(|f| scoped_tickers.contains(&f.ticker.trim().to_ascii_uppercase()))
        .skip(page_offset);
    match page_limit {
        Some(limit) => iter.take(limit).cloned().collect(),
        None => iter.cloned().collect(),
    }
}

/// Flags an active valuation waiting plan with `needs_review = true` only when the persisted
/// `current_version` equals `expected_version`, preventing a stale review from pausing a newer plan.
pub fn pause_valuation_plan_for_review_at_version(
    paths: &WorkspacePaths,
    ticker: &str,
    expected_version: u64,
    reason: &str,
) -> Result<Option<ValuationPlanVersion>> {
    let parsed = Ticker::parse(ticker).map_err(|e| anyhow::anyhow!("{e}"))?;
    let Some(history) = valuation_plan::load_valuation_history(paths, parsed.as_str())? else {
        bail!(
            "valuation plan version conflict for {}: expected v{}, but no valuation plan exists",
            parsed.as_str(),
            expected_version
        );
    };
    ensure!(
        history.current_version == expected_version,
        "valuation plan version conflict for {}: review targets plan v{}, but current plan is v{}",
        parsed.as_str(),
        expected_version,
        history.current_version
    );
    pause_valuation_plan_inner(paths, parsed.as_str(), &history, expected_version, reason)
}

/// Flags an active valuation waiting plan with `needs_review = true` by appending a new immutable
/// version, pausing it for new paper allocation while preserving all prior versions verbatim.
pub fn pause_valuation_plan_for_review(
    paths: &WorkspacePaths,
    ticker: &str,
    reason: &str,
) -> Result<Option<ValuationPlanVersion>> {
    let parsed = Ticker::parse(ticker).map_err(|e| anyhow::anyhow!("{e}"))?;
    let Some(history) = valuation_plan::load_valuation_history(paths, parsed.as_str())? else {
        return Ok(None);
    };
    pause_valuation_plan_inner(
        paths,
        parsed.as_str(),
        &history,
        history.current_version,
        reason,
    )
}

fn pause_valuation_plan_inner(
    paths: &WorkspacePaths,
    canonical_ticker: &str,
    history: &valuation_plan::CompanyValuationHistory,
    expected_version: u64,
    reason: &str,
) -> Result<Option<ValuationPlanVersion>> {
    let Some(latest) = history.versions.last() else {
        return Ok(None);
    };
    if latest.waiting_plan.needs_review {
        return Ok(Some(latest.clone()));
    }

    let scenarios: Vec<ValuationScenarioInput> =
        latest.scenarios.iter().map(|s| s.input.clone()).collect();
    let mut waiting_plan = latest.waiting_plan.clone();
    waiting_plan.needs_review = true;
    let trimmed_reason = reason.trim();
    if !trimmed_reason.is_empty() {
        if waiting_plan.waiting_reason.is_empty() {
            waiting_plan.waiting_reason = format!("Paused for review: {trimmed_reason}");
        } else if !waiting_plan.waiting_reason.contains(trimmed_reason) {
            waiting_plan.waiting_reason = format!(
                "{} [Paused for review: {}]",
                waiting_plan.waiting_reason, trimmed_reason
            );
        }
    }

    let req = SaveValuationPlanRequest {
        ticker: canonical_ticker.to_owned(),
        expected_version,
        scenarios,
        waiting_plan,
        formula_description: Some(latest.formula_description.clone()),
    };
    let saved = valuation_plan::save_valuation_plan(paths, &req)?;
    Ok(Some(saved))
}

fn collect_tickers_from_dir(dir: &Path, out: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && let Ok(t) = Ticker::parse(stem)
        {
            out.insert(t.as_str().to_owned());
        }
    }
}

fn resolve_scoped_tickers(paths: &WorkspacePaths, explicit: &[String]) -> BTreeSet<String> {
    let mut scoped = BTreeSet::new();
    for raw in explicit {
        if let Ok(t) = Ticker::parse(raw) {
            scoped.insert(t.as_str().to_owned());
        }
    }
    if let Ok(wl) = store::load_watchlist(paths) {
        for item in wl.companies {
            if let Ok(t) = Ticker::parse(&item.ticker) {
                scoped.insert(t.as_str().to_owned());
            }
        }
    }
    collect_tickers_from_dir(&understanding::understanding_dir(paths), &mut scoped);
    collect_tickers_from_dir(&valuation_plan::valuation_plans_dir(paths), &mut scoped);
    collect_tickers_from_dir(
        &paths.workbench_dir.join("operating_conditions"),
        &mut scoped,
    );
    scoped
}

fn source_gap_reason(src: &SourceCoverageStatus, current_ms: u64) -> Option<String> {
    if let Some(reason) = src
        .gap_reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(reason.to_owned());
    }
    let Some(last) = src.last_success_ms else {
        return Some("never synced".to_owned());
    };
    if let Some(stale_after) = src.stale_after_ms
        && current_ms.saturating_sub(last) > stale_after
    {
        return Some(format!(
            "stale (last_success_ms={last}, exceeded threshold {stale_after}ms)"
        ));
    }
    None
}

fn sync_price_episodes(
    paths: &WorkspacePaths,
    observations: &[PriceEpisodeObservation],
    current_ms: u64,
) -> Result<TodayReviewLedger> {
    let ledger = load_today_review_ledger(paths)?;
    if observations.is_empty() {
        return Ok(ledger);
    }
    let mut probe = ledger.price_episodes.clone();
    if !apply_price_episode_observations(&mut probe, &ledger.resolutions, observations, current_ms)
    {
        return Ok(ledger);
    }
    with_today_reviews_lock(paths, || {
        let mut latest = load_today_review_ledger(paths)?;
        let resolutions_snapshot = latest.resolutions.clone();
        if apply_price_episode_observations(
            &mut latest.price_episodes,
            &resolutions_snapshot,
            observations,
            current_ms,
        ) {
            write_json_atomic(&today_reviews_path(paths), &latest)?;
        }
        Ok(latest)
    })
}

/// Evaluates all scoped filings, coverage gaps, valuation plans, open P2 research questions,
/// and discovery candidates into a deduplicated, priority-ordered [`TodayReviewQueue`].
pub fn build_today_review_queue(
    paths: &WorkspacePaths,
    input: &TodayReviewInput,
) -> Result<TodayReviewQueue> {
    let current_ms = if input.now_ms == 0 {
        now_ms()
    } else {
        input.now_ms
    };
    let scoped_tickers = resolve_scoped_tickers(paths, &input.scoped_tickers);

    // Load per-ticker P2 understanding & P3 valuation plan versions once.
    let mut understanding_by_ticker = BTreeMap::new();
    let mut valuation_by_ticker = BTreeMap::new();
    for ticker in &scoped_tickers {
        if let Some(u) = understanding::load_understanding(paths, ticker)? {
            understanding_by_ticker.insert(ticker.clone(), u);
        }
        if let Some(v) = valuation_plan::load_valuation_history(paths, ticker)? {
            valuation_by_ticker.insert(ticker.clone(), v);
        }
    }

    // Evaluate verified prices & update durable price-crossing episodes before reading resolutions.
    let mut evaluated_triggers: BTreeMap<String, (Option<Decimal>, Option<WaitingTrigger>)> =
        BTreeMap::new();
    let mut episode_observations: Vec<PriceEpisodeObservation> = Vec::new();
    for (ticker, history) in &valuation_by_ticker {
        let Some(latest) = history.versions.last() else {
            continue;
        };
        let price_opt =
            input.current_prices.get(ticker).copied().or_else(|| {
                store::load_cached_price_at(paths, ticker, current_ms).map(|p| p.price)
            });
        let trigger_opt = match price_opt {
            Some(price) => {
                let trig = valuation_plan::evaluate_plan_trigger_checked(
                    paths, ticker, latest, price, current_ms,
                )?;
                let (willing_active, alert_active) = match &trig {
                    WaitingTrigger::Triggered { .. } => (Some(true), None),
                    WaitingTrigger::AlertReached { .. } => (Some(false), Some(true)),
                    WaitingTrigger::Waiting { .. } => (Some(false), Some(false)),
                    WaitingTrigger::PausedNeedsReview { .. }
                    | WaitingTrigger::Expired { .. }
                    | WaitingTrigger::NoWillingPrice => (None, None),
                };
                if willing_active.is_some() || alert_active.is_some() {
                    episode_observations.push(PriceEpisodeObservation {
                        ticker: ticker.clone(),
                        plan_version: latest.version,
                        willing_active,
                        alert_active,
                        current_price: price,
                    });
                }
                Some(trig)
            }
            None => None,
        };
        evaluated_triggers.insert(ticker.clone(), (price_opt, trigger_opt));
    }
    let ledger = sync_price_episodes(paths, &episode_observations, current_ms)?;

    let mut dedup_items: BTreeMap<String, TodayReviewItem> = BTreeMap::new();
    let mut open_operating_change_tickers: BTreeSet<String> = BTreeSet::new();

    // 1. Scoped full-corpus filings (filter BEFORE pagination!).
    let scoped_filings = filter_scoped_filings(
        &input.corpus_filings,
        &scoped_tickers,
        input.page_offset,
        input.page_limit,
    );
    for filing in scoped_filings {
        let ticker = filing.ticker.trim().to_ascii_uppercase();
        let jv = confirmed_judgment_version(understanding_by_ticker.get(&ticker));
        let pv = valuation_by_ticker
            .get(&ticker)
            .map(|v| v.current_version)
            .unwrap_or(0);

        let has_missing = !filing.missing_fields.is_empty();
        if !filing.undermines_assumption && !has_missing {
            continue;
        }

        let (kind, category, outcome) = if filing.undermines_assumption {
            let outcome = if has_missing {
                ConditionCheckOutcome::NeedsVerification {
                    missing_items: filing.missing_fields.clone(),
                }
            } else {
                ConditionCheckOutcome::Triggered
            };
            ("operating_change", ReviewCategory::OperatingChange, outcome)
        } else {
            (
                "data_gap",
                ReviewCategory::DataGapOrStale,
                ConditionCheckOutcome::NeedsVerification {
                    missing_items: filing.missing_fields.clone(),
                },
            )
        };

        let item_key = build_item_key(
            kind,
            &ticker,
            &filing.source_id,
            &filing.source_revision,
            jv,
            pv,
        );
        let resolution = ledger.resolutions.get(&item_key).cloned();
        let is_open_operating_change =
            category == ReviewCategory::OperatingChange && resolution.is_none();
        if is_open_operating_change {
            open_operating_change_tickers.insert(ticker.clone());
        }

        let has_active_plan = valuation_by_ticker
            .get(&ticker)
            .and_then(|h| h.versions.last())
            .is_some();

        dedup_items
            .entry(item_key.clone())
            .or_insert(TodayReviewItem {
                item_key,
                category,
                ticker,
                source_id: filing.source_id,
                source_revision: filing.source_revision,
                judgment_version: jv,
                plan_version: pv,
                condition_outcome: outcome,
                headline: filing.headline,
                prior_assumption: filing.prior_assumption,
                new_evidence: Some(filing.new_evidence),
                price_vs_willing: None,
                plan_paused_for_review: is_open_operating_change && has_active_plan,
                resolution,
            });
    }

    // 2. Source coverage checks (honest quiet state enforcement).
    let mut missing_or_stale_sources: Vec<String> = Vec::new();
    let mut checked_source_names: Vec<String> = Vec::new();
    let mut latest_sync_ms: u64 = 0;

    for src in &input.source_coverage {
        if let Some(ts) = src.last_success_ms {
            latest_sync_ms = latest_sync_ms.max(ts);
        }
        if let Some(reason) = source_gap_reason(src, current_ms) {
            if src.required {
                missing_or_stale_sources.push(format!("{}: {reason}", src.source_name));
                let item_key =
                    build_item_key("coverage_gap", "WORKSPACE", &src.source_name, &reason, 0, 0);
                let resolution = ledger.resolutions.get(&item_key).cloned();
                dedup_items
                    .entry(item_key.clone())
                    .or_insert(TodayReviewItem {
                        item_key,
                        category: ReviewCategory::DataGapOrStale,
                        ticker: "WORKSPACE".to_owned(),
                        source_id: src.source_name.clone(),
                        source_revision: reason.clone(),
                        judgment_version: 0,
                        plan_version: 0,
                        condition_outcome: ConditionCheckOutcome::NeedsVerification {
                            missing_items: vec![format!("{} ({})", src.source_name, reason)],
                        },
                        headline: format!(
                            "Required source `{}` incomplete or stale",
                            src.source_name
                        ),
                        prior_assumption: Some(src.checked_scope.clone()),
                        new_evidence: Some(reason),
                        price_vs_willing: None,
                        plan_paused_for_review: false,
                        resolution,
                    });
            }
        } else {
            checked_source_names.push(src.source_name.clone());
        }
    }

    // 3. Valuation waiting plans (expired, paused for review, alert price, or willing price).
    for (ticker, history) in &valuation_by_ticker {
        let Some(latest) = history.versions.last() else {
            continue;
        };
        let jv = confirmed_judgment_version(understanding_by_ticker.get(ticker));
        let pv = latest.version;
        let has_open_operating_change = open_operating_change_tickers.contains(ticker);

        let (price_opt, trigger_opt) = evaluated_triggers
            .get(ticker)
            .cloned()
            .unwrap_or((None, None));

        let Some(price) = price_opt else {
            if let Some(wp) = latest.waiting_plan.willing_price {
                if let Some(exp) = latest.waiting_plan.expires_at_ms
                    && current_ms >= exp
                {
                    let item_key =
                        build_item_key("plan_due", ticker, "valuation_plan", "expired", jv, pv);
                    let resolution = ledger.resolutions.get(&item_key).cloned();
                    dedup_items
                        .entry(item_key.clone())
                        .or_insert(TodayReviewItem {
                            item_key,
                            category: ReviewCategory::PlanDueOrPriceReached,
                            ticker: ticker.clone(),
                            source_id: "valuation_plan".to_owned(),
                            source_revision: "expired".to_owned(),
                            judgment_version: jv,
                            plan_version: pv,
                            condition_outcome: ConditionCheckOutcome::Triggered,
                            headline: format!(
                                "{ticker} waiting plan (willing {}) expired; renew or revise",
                                wp.normalize()
                            ),
                            prior_assumption: Some(latest.waiting_plan.waiting_reason.clone()),
                            new_evidence: Some(format!("expired_at_ms={exp}")),
                            price_vs_willing: None,
                            plan_paused_for_review: has_open_operating_change
                                || latest.waiting_plan.needs_review,
                            resolution,
                        });
                } else {
                    let gap_msg = format!(
                        "price_quote:{ticker}: missing or stale quote; willing {} unchecked",
                        wp.normalize()
                    );
                    missing_or_stale_sources.push(gap_msg.clone());
                    let item_key = build_item_key(
                        "price_gap",
                        ticker,
                        "market_prices",
                        "missing_quote",
                        jv,
                        pv,
                    );
                    let resolution = ledger.resolutions.get(&item_key).cloned();
                    dedup_items
                        .entry(item_key.clone())
                        .or_insert(TodayReviewItem {
                            item_key,
                            category: ReviewCategory::DataGapOrStale,
                            ticker: ticker.clone(),
                            source_id: "market_prices".to_owned(),
                            source_revision: "missing_quote".to_owned(),
                            judgment_version: jv,
                            plan_version: pv,
                            condition_outcome: ConditionCheckOutcome::NeedsVerification {
                                missing_items: vec![gap_msg],
                            },
                            headline: format!(
                                "{ticker} quote missing or stale (willing {} unchecked)",
                                wp.normalize()
                            ),
                            prior_assumption: (!latest.waiting_plan.waiting_reason.is_empty())
                                .then(|| latest.waiting_plan.waiting_reason.clone()),
                            new_evidence: Some("quote absent or failed session check".to_owned()),
                            price_vs_willing: None,
                            plan_paused_for_review: has_open_operating_change
                                || latest.waiting_plan.needs_review,
                            resolution,
                        });
                }
            }
            continue;
        };

        let Some(trigger) = trigger_opt else {
            continue;
        };
        if let Some(item) = build_plan_trigger_item(
            ticker,
            latest,
            trigger,
            price,
            jv,
            has_open_operating_change,
            &ledger,
        ) {
            dedup_items.entry(item.item_key.clone()).or_insert(item);
        }
    }

    // 4. Open P2 research questions (`resume_next_question`).
    for (ticker, record) in &understanding_by_ticker {
        let Some(next_q) = understanding::resume_next_question(record) else {
            continue;
        };
        let jv = record.current_version;
        let pv = valuation_by_ticker
            .get(ticker)
            .map(|v| v.current_version)
            .unwrap_or(0);
        let item_key = build_item_key(
            "open_question",
            ticker,
            "understanding",
            &format!("v{jv}"),
            jv,
            pv,
        );
        let resolution = ledger.resolutions.get(&item_key).cloned();
        dedup_items
            .entry(item_key.clone())
            .or_insert(TodayReviewItem {
                item_key,
                category: ReviewCategory::OpenResearchQuestion,
                ticker: ticker.clone(),
                source_id: "understanding".to_owned(),
                source_revision: format!("v{jv}"),
                judgment_version: jv,
                plan_version: pv,
                condition_outcome: ConditionCheckOutcome::NeedsVerification {
                    missing_items: vec![next_q.to_owned()],
                },
                headline: format!("{ticker} open research question"),
                prior_assumption: None,
                new_evidence: Some(next_q.to_owned()),
                price_vs_willing: None,
                plan_paused_for_review: false,
                resolution,
            });
    }

    // 5. P1 discovery candidates (lowest priority).
    for cand in &input.discovery_candidates {
        let ticker = cand.ticker.trim().to_ascii_uppercase();
        let item_key = build_item_key("discovery", &ticker, &cand.source_id, "v1", 0, 0);
        let resolution = ledger.resolutions.get(&item_key).cloned();
        dedup_items
            .entry(item_key.clone())
            .or_insert(TodayReviewItem {
                item_key,
                category: ReviewCategory::NewDiscovery,
                ticker,
                source_id: cand.source_id.clone(),
                source_revision: "v1".to_owned(),
                judgment_version: 0,
                plan_version: 0,
                condition_outcome: ConditionCheckOutcome::Triggered,
                headline: cand.headline.clone(),
                prior_assumption: None,
                new_evidence: Some(cand.summary.clone()),
                price_vs_willing: None,
                plan_paused_for_review: false,
                resolution,
            });
    }

    let mut pending_items = Vec::new();
    let mut resolved_items = Vec::new();
    for item in dedup_items.into_values() {
        let has_pending_pause = ledger.pending_plan_pauses.contains_key(&item.item_key)
            || item
                .resolution
                .as_ref()
                .is_some_and(|r| ledger.pending_plan_pauses.contains_key(&r.item_key));
        if item.resolution.is_some() && !has_pending_pause {
            resolved_items.push(item);
        } else {
            pending_items.push(item);
        }
    }

    pending_items.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| a.ticker.cmp(&b.ticker))
            .then_with(|| a.item_key.cmp(&b.item_key))
    });
    resolved_items.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| a.ticker.cmp(&b.ticker))
            .then_with(|| a.item_key.cmp(&b.item_key))
    });

    // Honest quiet state: NEVER claim AllQuietVerified if required coverage is incomplete or missing.
    let quiet_state = if !missing_or_stale_sources.is_empty() {
        let has_non_coverage_pending = pending_items
            .iter()
            .any(|i| i.category != ReviewCategory::DataGapOrStale);
        if has_non_coverage_pending {
            TodayQuietState::HasPendingItems {
                pending_count: pending_items.len(),
            }
        } else {
            TodayQuietState::CoverageIncomplete {
                missing_or_stale_sources,
            }
        }
    } else if !pending_items.is_empty() {
        TodayQuietState::HasPendingItems {
            pending_count: pending_items.len(),
        }
    } else if checked_source_names.is_empty() {
        TodayQuietState::CoverageIncomplete {
            missing_or_stale_sources: vec!["no verified source coverage recorded yet".to_owned()],
        }
    } else {
        TodayQuietState::AllQuietVerified {
            checked_sources: checked_source_names,
            last_sync_ms: latest_sync_ms,
        }
    };

    Ok(TodayReviewQueue {
        generated_at_ms: current_ms,
        quiet_state,
        pending_items,
        resolved_items,
        checked_sources: input.source_coverage.clone(),
        company_coverage: input.company_coverage.clone(),
    })
}

/// Builds a [`TodayReviewQueue`] directly from the persisted local workspace state
/// (`watchlist.json`, `sync_status.json`, `m3.duckdb` L1 filing events,
/// `workbench/understanding/`, `workbench/valuation_plans/`).
pub fn build_today_review_from_workspace(
    paths: &WorkspacePaths,
    current_ms: u64,
) -> Result<TodayReviewQueue> {
    build_today_review_from_workspace_inner(paths, current_ms, true)
}

fn build_today_review_from_workspace_inner(
    paths: &WorkspacePaths,
    current_ms: u64,
    persist_operating_pauses: bool,
) -> Result<TodayReviewQueue> {
    replay_pending_plan_pauses(paths)?;
    let ts = if current_ms == 0 {
        now_ms()
    } else {
        current_ms
    };
    let scoped_tickers = resolve_scoped_tickers(paths, &[]);
    let sync_status: Option<SyncStatusFile> = read_json(&paths.sync_status_path()).ok();
    let stale_7d_ms = 7 * 24 * 60 * 60 * 1000;

    let mut sync_gaps: Vec<String> = Vec::new();
    if let Some(ref st) = sync_status {
        if let Some(ref err) = st.benchmark_error
            && !err.trim().is_empty()
        {
            sync_gaps.push(format!("benchmark: {}", err.trim()));
        }
        let by_ticker: BTreeMap<String, &crate::model::SyncTickerStatus> = st
            .tickers
            .iter()
            .map(|t| (t.ticker.trim().to_ascii_uppercase(), t))
            .collect();
        for ticker in &scoped_tickers {
            match by_ticker.get(ticker) {
                None => sync_gaps.push(format!("{ticker}: unchecked in sync_status")),
                Some(entry) if !entry.financials_ok || !entry.price_ok || entry.error.is_some() => {
                    let detail = entry
                        .error
                        .as_deref()
                        .filter(|e| !e.trim().is_empty())
                        .unwrap_or("financials_ok or price_ok false");
                    sync_gaps.push(format!("{ticker}: {detail}"));
                }
                Some(_) => {}
            }
        }
    }

    let mut active_plan_tickers: BTreeSet<String> = BTreeSet::new();
    for ticker in &scoped_tickers {
        if let Some(hist) = valuation_plan::load_valuation_history(paths, ticker)?
            && let Some(latest) = hist.versions.last()
            && latest.waiting_plan.willing_price.is_some()
            && !latest.waiting_plan.needs_review
        {
            active_plan_tickers.insert(ticker.clone());
        }
    }
    let coverage_ledger = load_company_coverage(paths)?;
    let (company_cov, latest_sec_cov_ms, latest_price_cov_ms) = coverage::evaluate_company_coverage(
        &coverage_ledger,
        &scoped_tickers,
        &active_plan_tickers,
        ts,
        stale_7d_ms,
    );

    const SEC_FILING_FORMS: &[&str] = &[
        "10-K", "10-K/A", "10-Q", "10-Q/A", "8-K", "8-K/A", "20-F", "20-F/A", "6-K", "DEF 14A",
    ];
    let mut corpus_filings: Vec<ReviewFilingSignal> =
        episodes::load_operating_monitor_signals(paths, &scoped_tickers)?;
    let mut query_err: Option<String> = None;
    let mut lake_sec_ts: Option<u64> = None;
    match crate::lake::LakeDb::open_read_only_if_exists(paths) {
        Ok(Some(db)) => {
            'outer: for ticker in &scoped_tickers {
                let incorporated_filing_end =
                    valuation_plan::load_valuation_history(paths, ticker)?
                        .and_then(|h| {
                            h.versions
                                .last()
                                .and_then(|v| v.waiting_plan.evidence_snapshot_id.clone())
                        })
                        .and_then(|id| {
                            crate::evidence_snapshot::load_evidence_snapshot(paths, &id).ok()
                        })
                        .and_then(|snap| snap.report_summary.latest_filing_end);
                for form in SEC_FILING_FORMS {
                    match db.list_events(Some(ticker), Some(form), false, usize::MAX) {
                        Ok(events) => {
                            for ev in events {
                                if !ev.source.eq_ignore_ascii_case("sec_edgar") {
                                    continue;
                                }
                                if let (Some(bound_end), Some(ev_date)) = (
                                    incorporated_filing_end.as_deref(),
                                    ev.filing_date
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|d| !d.is_empty()),
                                ) && ev_date <= bound_end
                                {
                                    continue;
                                }
                                let rev = ev
                                    .filing_date
                                    .clone()
                                    .filter(|d| !d.trim().is_empty())
                                    .unwrap_or_else(|| ev.occurred_at_ms.to_string());
                                corpus_filings.push(ReviewFilingSignal {
                                    ticker: ticker.clone(),
                                    source_id: ev.event_id,
                                    source_revision: rev.clone(),
                                    headline: ev.title,
                                    new_evidence: ev.summary,
                                    prior_assumption: None,
                                    undermines_assumption: false,
                                    missing_fields: vec![format!(
                                        "Compare {} ({rev}) against saved understanding & valuation premises",
                                        ev.event_type
                                    )],
                                    global_rank: None,
                                    published_at_ms: ev.occurred_at_ms,
                                });
                            }
                        }
                        Err(err) => {
                            query_err = Some(format!("query {form} events for {ticker}: {err}"));
                            break 'outer;
                        }
                    }
                }
            }
            let b_ts = db
                .read_watermark(crate::events::WM_L1_BOOTSTRAP)
                .ok()
                .flatten()
                .map(|w| w.synced_at_ms);
            let c_ts = db
                .read_watermark(crate::events::WM_L1_CATCHUP)
                .ok()
                .flatten()
                .map(|w| w.synced_at_ms);
            lake_sec_ts = b_ts.into_iter().chain(c_ts).max();
        }
        Ok(None) => {}
        Err(err) => {
            query_err = Some(format!("failed to open L1 SEC filing database: {err}"));
        }
    }

    let sec_gaps: Vec<String> = company_cov
        .missing_or_failed_tickers
        .iter()
        .filter(|g| g.source == CoverageSource::SecFilingEvents)
        .map(|g| format!("{} ({}): {}", g.ticker, g.source, g.reason))
        .collect();
    let sec_gap_reason = query_err.or_else(|| {
        if !sec_gaps.is_empty() {
            Some(sec_gaps.join("; "))
        } else if scoped_tickers.is_empty() && lake_sec_ts.is_none() {
            Some("L1 SEC EDGAR filing sync has not completed yet".to_owned())
        } else {
            None
        }
    });
    let filing_coverage = SourceCoverageStatus {
        source_name: "sec_filing_events".to_owned(),
        checked_scope: "per-company SEC EDGAR filing events".to_owned(),
        last_success_ms: latest_sec_cov_ms.or(lake_sec_ts),
        required: true,
        stale_after_ms: Some(stale_7d_ms),
        gap_reason: sec_gap_reason,
    };

    let mut source_coverage = Vec::new();
    if sync_status.is_some() || scoped_tickers.is_empty() {
        source_coverage.push(SourceCoverageStatus {
            source_name: "workspace_sync".to_owned(),
            checked_scope: "SEC EDGAR XBRL + daily prices".to_owned(),
            last_success_ms: sync_status.as_ref().map(|s| s.synced_at_ms),
            required: true,
            stale_after_ms: Some(stale_7d_ms),
            gap_reason: (!sync_gaps.is_empty()).then(|| sync_gaps.join("; ")),
        });
    }
    source_coverage.push(filing_coverage);
    if !active_plan_tickers.is_empty() {
        let price_gaps: Vec<String> = company_cov
            .missing_or_failed_tickers
            .iter()
            .filter(|g| g.source == CoverageSource::DailyPrice)
            .map(|g| format!("{} ({}): {}", g.ticker, g.source, g.reason))
            .collect();
        source_coverage.push(SourceCoverageStatus {
            source_name: "daily_price".to_owned(),
            checked_scope: "per-company daily prices for active waiting plans".to_owned(),
            last_success_ms: latest_price_cov_ms,
            required: true,
            stale_after_ms: Some(stale_7d_ms),
            gap_reason: (!price_gaps.is_empty()).then(|| price_gaps.join("; ")),
        });
    }

    let input = TodayReviewInput {
        now_ms: ts,
        scoped_tickers: scoped_tickers.into_iter().collect(),
        corpus_filings,
        source_coverage,
        company_coverage: Some(company_cov),
        ..TodayReviewInput::default()
    };
    let queue = build_today_review_queue(paths, &input)?;
    if !persist_operating_pauses {
        return Ok(queue);
    }
    // Durably persist `needs_review = true` on any active valuation plan affected by an open
    // operating change so `m3 valuation show` enforces the exact same pause gate.
    let mut paused_any = false;
    for item in &queue.pending_items {
        if item.category == ReviewCategory::OperatingChange && item.plan_paused_for_review {
            let prior_ver = valuation_plan::load_valuation_history(paths, &item.ticker)?
                .map(|h| h.current_version)
                .unwrap_or(0);
            if let Some(updated) =
                pause_valuation_plan_for_review(paths, &item.ticker, &item.headline)?
                && updated.version != prior_ver
            {
                paused_any = true;
            }
        }
    }
    if paused_any {
        build_today_review_queue(paths, &input)
    } else {
        Ok(queue)
    }
}

#[cfg(test)]
#[path = "today_review_tests.rs"]
mod tests;

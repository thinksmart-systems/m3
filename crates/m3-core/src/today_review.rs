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
use crate::model::{SyncStatusFile, parse_decimal_token};
use crate::store::{self, WorkspacePaths, now_ms, read_json, write_json_atomic};
use crate::understanding;
use crate::valuation_plan::{
    self, SaveValuationPlanRequest, ValuationPlanVersion, ValuationScenarioInput, WaitingTrigger,
};

/// Current schema version for persisted `workbench/today_reviews.json`.
pub const TODAY_REVIEWS_SCHEMA_VERSION: u32 = 1;
/// Protected filename under `workbench/` storing durable review resolutions.
pub const TODAY_REVIEWS_FILENAME: &str = "today_reviews.json";

static TODAY_REVIEWS_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();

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
}

/// Persisted durable ledger under `workbench/today_reviews.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodayReviewLedger {
    pub schema_version: u32,
    #[serde(default)]
    pub resolutions: BTreeMap<String, ReviewResolutionRecord>,
}

impl Default for TodayReviewLedger {
    fn default() -> Self {
        Self {
            schema_version: TODAY_REVIEWS_SCHEMA_VERSION,
            resolutions: BTreeMap::new(),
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
}

/// Deterministic output of the P4 "Today" review engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodayReviewQueue {
    pub generated_at_ms: u64,
    pub quiet_state: TodayQuietState,
    pub pending_items: Vec<TodayReviewItem>,
    pub resolved_items: Vec<TodayReviewItem>,
    pub checked_sources: Vec<SourceCoverageStatus>,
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
            Ok(meta) => {
                ensure!(
                    !meta.file_type().is_symlink(),
                    "refusing to follow symlink at {}",
                    cursor.display()
                );
            }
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

/// Persists an owner's resolution for `item_key` atomically under `workbench/today_reviews.json`.
pub fn resolve_today_review_item(
    paths: &WorkspacePaths,
    item_key: &str,
    ticker: &str,
    resolution: ReviewResolution,
    note: &str,
) -> Result<ReviewResolutionRecord> {
    let trimmed_key = item_key.trim();
    ensure!(!trimmed_key.is_empty(), "item_key must not be empty");
    let parsed_ticker = Ticker::parse(ticker).map_err(|e| anyhow::anyhow!("{e}"))?;
    if let ReviewResolution::WaitNextFiling { ref reason } = resolution {
        ensure!(
            !reason.trim().is_empty(),
            "wait_next_filing resolution requires a non-empty reason"
        );
    }

    with_today_reviews_lock(paths, || {
        let mut ledger = load_today_review_ledger(paths)?;
        let record = ReviewResolutionRecord {
            item_key: trimmed_key.to_owned(),
            ticker: parsed_ticker.as_str().to_owned(),
            resolution,
            note: note.trim().to_owned(),
            resolved_at_ms: now_ms(),
        };
        ledger
            .resolutions
            .insert(trimmed_key.to_owned(), record.clone());
        let path = today_reviews_path(paths);
        write_json_atomic(&path, &ledger)?;
        Ok(record)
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

/// Builds the canonical deduplication key binding `(kind, ticker, source_id, source_revision, judgment_version, plan_version)`.
pub fn build_item_key(
    kind: &str,
    ticker: &str,
    source_id: &str,
    source_revision: &str,
    judgment_version: u64,
    plan_version: u64,
) -> String {
    format!(
        "{}:{}:{}:{}:jv{}:pv{}",
        kind.trim(),
        ticker.trim().to_ascii_uppercase(),
        source_id.trim(),
        source_revision.trim(),
        judgment_version,
        plan_version
    )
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
        ticker: parsed.as_str().to_owned(),
        expected_version: history.current_version,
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
    let ledger = load_today_review_ledger(paths)?;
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
        let jv = understanding_by_ticker
            .get(&ticker)
            .map(|u| u.current_version)
            .unwrap_or(0);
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

    // 3. Valuation waiting plans (expired, paused for review, or price reached willing price).
    for (ticker, history) in &valuation_by_ticker {
        let Some(latest) = history.versions.last() else {
            continue;
        };
        let jv = understanding_by_ticker
            .get(ticker)
            .map(|u| u.current_version)
            .unwrap_or(0);
        let pv = latest.version;
        let has_open_operating_change = open_operating_change_tickers.contains(ticker);

        let price_opt = input.current_prices.get(ticker).copied().or_else(|| {
            store::load_cached_price(paths, ticker)
                .filter(|p| crate::market::validate_quote_session(p, current_ms).is_ok())
                .map(|p| p.price)
        });

        let Some(price) = price_opt else {
            if let Some(exp) = latest.waiting_plan.expires_at_ms
                && current_ms >= exp
                && let Some(wp) = latest.waiting_plan.willing_price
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
            }
            continue;
        };

        let trigger = valuation_plan::evaluate_plan_trigger(latest, price, current_ms)?;
        let (should_emit, rev_tag, headline, price_summary, paused) = match trigger {
            WaitingTrigger::Triggered {
                willing_price,
                current_price,
                ..
            } => {
                let paused = has_open_operating_change || latest.waiting_plan.needs_review;
                let headline = if paused {
                    format!(
                        "{ticker} reached {} (willing {}), PAUSED pending operating-change review",
                        current_price.normalize(),
                        willing_price.normalize()
                    )
                } else {
                    format!(
                        "{ticker} reached {} (at or below willing {})",
                        current_price.normalize(),
                        willing_price.normalize()
                    )
                };
                (
                    true,
                    if paused {
                        "price_reached_paused"
                    } else {
                        "price_reached"
                    },
                    headline,
                    Some(PriceVsWillingSummary {
                        current_price,
                        willing_price,
                        trigger_state: if paused {
                            "paused_needs_review".to_owned()
                        } else {
                            "triggered".to_owned()
                        },
                    }),
                    paused,
                )
            }
            WaitingTrigger::PausedNeedsReview {
                willing_price,
                current_price,
            } => (
                true,
                "paused_needs_review",
                format!(
                    "{ticker} plan paused for review (price {}, prior willing {})",
                    current_price.normalize(),
                    willing_price.normalize()
                ),
                Some(PriceVsWillingSummary {
                    current_price,
                    willing_price,
                    trigger_state: "paused_needs_review".to_owned(),
                }),
                true,
            ),
            WaitingTrigger::Expired {
                willing_price,
                expires_at_ms,
            } => (
                true,
                "expired",
                format!(
                    "{ticker} waiting plan expired (expires_at_ms={expires_at_ms}, willing {})",
                    willing_price.normalize()
                ),
                Some(PriceVsWillingSummary {
                    current_price: price,
                    willing_price,
                    trigger_state: "expired".to_owned(),
                }),
                has_open_operating_change || latest.waiting_plan.needs_review,
            ),
            WaitingTrigger::NoWillingPrice | WaitingTrigger::Waiting { .. } => {
                (false, "", String::new(), None, false)
            }
        };

        if should_emit {
            let item_key = build_item_key("plan_due", ticker, "valuation_plan", rev_tag, jv, pv);
            let resolution = ledger.resolutions.get(&item_key).cloned();
            dedup_items.entry(item_key.clone()).or_insert(TodayReviewItem {
                item_key,
                category: ReviewCategory::PlanDueOrPriceReached,
                ticker: ticker.clone(),
                source_id: "valuation_plan".to_owned(),
                source_revision: rev_tag.to_owned(),
                judgment_version: jv,
                plan_version: pv,
                condition_outcome: if paused {
                    ConditionCheckOutcome::NeedsVerification {
                        missing_items: vec![
                            "Re-confirm understanding and valuation premises before paper allocation"
                                .to_owned(),
                        ],
                    }
                } else {
                    ConditionCheckOutcome::Triggered
                },
                headline,
                prior_assumption: if latest.waiting_plan.waiting_reason.is_empty() {
                    None
                } else {
                    Some(latest.waiting_plan.waiting_reason.clone())
                },
                new_evidence: Some(format!("current_price={}", price.normalize())),
                price_vs_willing: price_summary,
                plan_paused_for_review: paused,
                resolution,
            });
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
        if item.resolution.is_some() {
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
    })
}

/// Builds a [`TodayReviewQueue`] directly from the persisted local workspace state
/// (`watchlist.json`, `sync_status.json`, `workbench/understanding/`, `workbench/valuation_plans/`).
pub fn build_today_review_from_workspace(
    paths: &WorkspacePaths,
    current_ms: u64,
) -> Result<TodayReviewQueue> {
    let ts = if current_ms == 0 {
        now_ms()
    } else {
        current_ms
    };
    let sync_status: Option<SyncStatusFile> = read_json(&paths.sync_status_path()).ok();
    let stale_7d_ms = 7 * 24 * 60 * 60 * 1000;
    let source_coverage = vec![SourceCoverageStatus {
        source_name: "workspace_sync".to_owned(),
        checked_scope: "SEC EDGAR XBRL + daily prices".to_owned(),
        last_success_ms: sync_status.as_ref().map(|s| s.synced_at_ms),
        required: true,
        stale_after_ms: Some(stale_7d_ms),
        gap_reason: sync_status
            .as_ref()
            .and_then(|s| s.benchmark_error.clone())
            .filter(|e| !e.trim().is_empty()),
    }];

    let input = TodayReviewInput {
        now_ms: ts,
        source_coverage,
        ..TodayReviewInput::default()
    };
    build_today_review_queue(paths, &input)
}

/// Parses a CLI resolution action string (`maintain|revise|reject|wait`).
pub fn parse_resolution_action(action: &str, reason: &str) -> Result<ReviewResolution> {
    match action.trim().to_ascii_lowercase().as_str() {
        "maintain" => Ok(ReviewResolution::Maintain),
        "revise" => Ok(ReviewResolution::Revise),
        "reject" => Ok(ReviewResolution::Reject),
        "wait" | "wait_next_filing" => {
            ensure!(
                !reason.trim().is_empty(),
                "--action wait requires --note <REASON> explaining what filing/event to wait for"
            );
            Ok(ReviewResolution::WaitNextFiling {
                reason: reason.trim().to_owned(),
            })
        }
        other => bail!("invalid resolution action `{other}`; expected maintain|revise|reject|wait"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::valuation_plan::OwnerWaitingPlan;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-today-review-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    fn seed_qinghe_plan(paths: &WorkspacePaths) -> Result<ValuationPlanVersion> {
        valuation_plan::save_valuation_plan(
            paths,
            &SaveValuationPlanRequest {
                ticker: "QINGHE".to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(3)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: Some("Assumed new CapEx is expansion".to_owned()),
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    alert_price: Some(Decimal::from(40)),
                    waiting_reason: "Wait for 40".to_owned(),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )
    }

    #[test]
    fn qinghe_operating_change_precedes_price_trigger_and_pauses_plan() -> Result<()> {
        let paths = temp_ws("qinghe-order");
        let _ = seed_qinghe_plan(&paths)?;

        let mut prices = BTreeMap::new();
        prices.insert("QINGHE".to_owned(), Decimal::from(39));

        let now = 2_000_000_000_000u64;
        let input = TodayReviewInput {
            now_ms: now,
            scoped_tickers: vec!["QINGHE".to_owned()],
            corpus_filings: vec![ReviewFilingSignal {
                ticker: "QINGHE".to_owned(),
                source_id: "10-K-2026".to_owned(),
                source_revision: "rev1".to_owned(),
                headline: "Older store renovation CapEx sharply higher".to_owned(),
                new_evidence: "Maintenance CapEx now consumes 40% of OCF".to_owned(),
                prior_assumption: Some("Assumed new CapEx is mostly expansion".to_owned()),
                undermines_assumption: true,
                missing_fields: Vec::new(),
                global_rank: Some(1),
                published_at_ms: now - 1000,
            }],
            current_prices: prices,
            source_coverage: vec![SourceCoverageStatus {
                source_name: "sec_filings".to_owned(),
                checked_scope: "watched tickers".to_owned(),
                last_success_ms: Some(now - 500),
                required: true,
                stale_after_ms: Some(86_400_000),
                gap_reason: None,
            }],
            ..TodayReviewInput::default()
        };

        let queue = build_today_review_queue(&paths, &input)?;
        assert_eq!(queue.pending_items.len(), 2);
        // OperatingChange MUST precede PlanDueOrPriceReached.
        assert_eq!(
            queue.pending_items[0].category,
            ReviewCategory::OperatingChange
        );
        assert_eq!(
            queue.pending_items[1].category,
            ReviewCategory::PlanDueOrPriceReached
        );
        assert!(queue.pending_items[0].plan_paused_for_review);
        assert!(queue.pending_items[1].plan_paused_for_review);

        // Durable helper flags the valuation plan with needs_review = true without mutating v1.
        let paused_ver = pause_valuation_plan_for_review(
            &paths,
            "QINGHE",
            "Maintenance CapEx undermines conservative scenario",
        )?
        .context("expected paused plan version")?;
        assert_eq!(paused_ver.version, 2);
        assert!(paused_ver.waiting_plan.needs_review);
        let trigger = valuation_plan::evaluate_plan_trigger(&paused_ver, Decimal::from(39), now)?;
        assert!(matches!(trigger, WaitingTrigger::PausedNeedsReview { .. }));

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn scoped_query_surfaces_rank_201_filing_and_dedups_until_revision_or_version_bump()
    -> Result<()> {
        let paths = temp_ws("rank-201-dedup");
        let _ = seed_qinghe_plan(&paths)?;
        let now = 2_000_000_000_000u64;

        // Build 250 global filings; the ONLY relevant QINGHE filing is at global index 200 (rank #201).
        let mut filings = Vec::with_capacity(250);
        for idx in 1..=250usize {
            let is_target = idx == 201;
            filings.push(ReviewFilingSignal {
                ticker: if is_target {
                    "QINGHE".to_owned()
                } else {
                    format!("OTH{idx}")
                },
                source_id: format!("8-K-{idx}"),
                source_revision: "rev1".to_owned(),
                headline: if is_target {
                    "Sole relevant QINGHE filing at global rank #201".to_owned()
                } else {
                    format!("Unrelated filing #{idx}")
                },
                new_evidence: "Evidence body".to_owned(),
                prior_assumption: Some("Prior assumption".to_owned()),
                undermines_assumption: true,
                missing_fields: Vec::new(),
                global_rank: Some(idx),
                published_at_ms: now - 1000,
            });
        }
        // Duplicate the target filing to verify deduplication on repeated syncs.
        let dup = filings[200].clone();
        filings.push(dup);

        let input = TodayReviewInput {
            now_ms: now,
            scoped_tickers: vec!["QINGHE".to_owned()],
            corpus_filings: filings.clone(),
            page_offset: 0,
            page_limit: Some(20), // Small page limit AFTER scoping must still include rank #201!
            source_coverage: vec![SourceCoverageStatus {
                source_name: "sec_filings".to_owned(),
                checked_scope: "QINGHE".to_owned(),
                last_success_ms: Some(now - 100),
                required: true,
                stale_after_ms: Some(86_400_000),
                gap_reason: None,
            }],
            ..TodayReviewInput::default()
        };

        let q1 = build_today_review_queue(&paths, &input)?;
        assert_eq!(q1.pending_items.len(), 1);
        assert_eq!(q1.pending_items[0].ticker, "QINGHE");
        assert_eq!(q1.pending_items[0].source_id, "8-K-201");
        let first_key = q1.pending_items[0].item_key.clone();

        // Resolve the item -> persists across reload; re-syncing same revision stays resolved.
        let _ = resolve_today_review_item(
            &paths,
            &first_key,
            "QINGHE",
            ReviewResolution::WaitNextFiling {
                reason: "Wait for Q2 footnote breakdown".to_owned(),
            },
            "Checked footnote 12",
        )?;
        let q2 = build_today_review_queue(&paths, &input)?;
        assert!(q2.pending_items.is_empty());
        assert_eq!(q2.resolved_items.len(), 1);
        assert!(matches!(
            q2.quiet_state,
            TodayQuietState::AllQuietVerified { .. }
        ));

        // Amended filing (source_revision changes to rev2) MUST produce a fresh pending item.
        let mut amended_input = input.clone();
        amended_input.corpus_filings[200].source_revision = "rev2".to_owned();
        amended_input.corpus_filings.pop();
        let q3 = build_today_review_queue(&paths, &amended_input)?;
        assert_eq!(q3.pending_items.len(), 1);
        assert_ne!(q3.pending_items[0].item_key, first_key);
        assert_eq!(q3.pending_items[0].source_revision, "rev2");

        // Bumping valuation plan version on original revision ALSO produces a fresh pending item.
        let _ = pause_valuation_plan_for_review(&paths, "QINGHE", "Re-check after revision")?;
        let q4 = build_today_review_queue(&paths, &input)?;
        assert!(
            q4.pending_items.iter().any(|i| i.source_id == "8-K-201"
                && i.plan_version == 2
                && i.item_key != first_key)
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn incomplete_or_stale_coverage_never_claims_all_quiet() -> Result<()> {
        let paths = temp_ws("honest-quiet");
        let now = 2_000_000_000_000u64;

        let input = TodayReviewInput {
            now_ms: now,
            scoped_tickers: vec!["COST".to_owned()],
            source_coverage: vec![
                SourceCoverageStatus {
                    source_name: "sec_filings".to_owned(),
                    checked_scope: "COST".to_owned(),
                    last_success_ms: Some(now - 1_000),
                    required: true,
                    stale_after_ms: Some(86_400_000),
                    gap_reason: None,
                },
                SourceCoverageStatus {
                    source_name: "market_prices".to_owned(),
                    checked_scope: "COST".to_owned(),
                    last_success_ms: None,
                    required: true,
                    stale_after_ms: Some(86_400_000),
                    gap_reason: Some("Yahoo quote feed timed out".to_owned()),
                },
            ],
            ..TodayReviewInput::default()
        };

        let queue = build_today_review_queue(&paths, &input)?;
        match &queue.quiet_state {
            TodayQuietState::CoverageIncomplete {
                missing_or_stale_sources,
            } => {
                assert_eq!(missing_or_stale_sources.len(), 1);
                assert!(missing_or_stale_sources[0].contains("market_prices"));
            }
            other => bail!("expected CoverageIncomplete, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }
}

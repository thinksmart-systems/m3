//! Idempotent research-task and model-usage ledger under protected
//! `workbench/research_store/usage_ledger.json`.
//!
//! Enforces P0 accounting invariants:
//! - Every LLM-bearing task (`DeepResearch`, `SignalTriage`, `BriefingSummary`, `Companion`) is keyed by a
//!   stable `request_id` (`run_id` / `signal_id` / briefing request ID) so restarts, retries,
//!   and duplicate settlements never create duplicate ledger rows or double-count tokens/USD.
//! - Lifecycle phases (`reserved` -> `running` -> `completed` / `failed` / `blocked_budget`)
//!   are tracked explicitly.
//! - Missing/unreported provider token telemetry is flagged as
//!   [`UsageStatus::UnknownPendingReconciliation`] rather than silently treated as `$0`.
//! - Stale `reserved`/`running` tasks reclaimed after a crash preserve any already-recorded
//!   usage and flag unknown mid-flight consumption for reconciliation.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Result;
use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::durable_research::{self, with_store_write_lock};
use crate::lake_l2::{DEFAULT_STALE_RESEARCH_RUN_MS, ResearchRunStatus};
use crate::model::serde_decimal;
use crate::proactive::{BriefingPeriod, CircleBriefing, SignalTriageRecord};
use crate::store::{self, WorkspacePaths};

const USAGE_LEDGER_SCHEMA_VERSION: u32 = 1;

/// Category of AI task recorded in the durable usage ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageTaskKind {
    DeepResearch,
    SignalTriage,
    BriefingSummary,
    Companion,
}

/// Lifecycle phase of a durable usage ledger entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageLifecycleState {
    Reserved,
    Running,
    Completed,
    Failed,
    BlockedBudget,
}

impl UsageLifecycleState {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::BlockedBudget)
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Reserved | Self::Running)
    }
}

impl From<ResearchRunStatus> for UsageLifecycleState {
    fn from(value: ResearchRunStatus) -> Self {
        match value {
            ResearchRunStatus::Reserved => Self::Reserved,
            ResearchRunStatus::Running => Self::Running,
            ResearchRunStatus::Completed => Self::Completed,
            ResearchRunStatus::Failed => Self::Failed,
            ResearchRunStatus::BlockedBudget => Self::BlockedBudget,
        }
    }
}

/// Reconciliation state for model token/USD usage on a ledger entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UsageStatus {
    /// Budget reserved / execution in progress; final settlement not yet recorded.
    Reserved,
    /// Exact provider token/USD telemetry settled (or deterministic zero-LLM block/dry-run).
    #[default]
    Settled,
    /// Task completed or crashed without provider telemetry; flagged for reconciliation
    /// instead of silently assuming `$0`.
    UnknownPendingReconciliation,
}

/// Outcome of an idempotent reservation attempt keyed by `request_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReserveOutcome {
    /// A new reservation/active entry was created.
    ReservedNew,
    /// The same `request_id` was already active (`reserved`/`running`).
    AlreadyActive,
    /// The same `request_id` was already settled in a terminal state (not overwritten).
    AlreadySettled,
}

/// Outcome of an idempotent settlement attempt keyed by `request_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettleOutcome {
    /// Entry transitioned into its terminal settled state.
    Settled,
    /// Duplicate settlement for an already-terminal `request_id` was ignored without double-counting.
    DuplicateIgnored,
    /// Target `request_id` was not found when an update-only settlement was requested.
    NotFound,
}

/// Single idempotent ledger entry persisted in `workbench/research_store/usage_ledger.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLedgerEntry {
    pub request_id: String,
    pub kind: UsageTaskKind,
    pub subject: String,
    pub model: String,
    pub lifecycle: UsageLifecycleState,
    pub usage_status: UsageStatus,
    pub reserved_at_ms: u64,
    pub started_at_ms: Option<u64>,
    pub settled_at_ms: Option<u64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(with = "serde_decimal")]
    pub cost_usd: Decimal,
    pub reclaimed_after_crash: bool,
    #[serde(default)]
    pub note: Option<String>,
}

impl UsageLedgerEntry {
    pub(crate) fn accounted_at_ms(&self) -> u64 {
        self.settled_at_ms.unwrap_or(self.reserved_at_ms)
    }
}

/// Aggregated monthly usage & reconciliation summary across `usage_ledger.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLedgerSummary {
    pub month_utc: String,
    pub total_entries: usize,
    pub reserved_entries: usize,
    pub running_entries: usize,
    pub settled_entries: usize,
    pub unknown_usage_entries: usize,
    pub reclaimed_entries: usize,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    #[serde(with = "serde_decimal")]
    pub total_cost_usd: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UsageLedgerFile {
    schema_version: u32,
    entries: BTreeMap<String, UsageLedgerEntry>,
}

/// Protected path for the idempotent usage ledger JSON file.
pub fn usage_ledger_path(paths: &WorkspacePaths) -> PathBuf {
    durable_research::research_store_dir(paths).join("usage_ledger.json")
}

fn normalize_usd(value: Decimal) -> Decimal {
    if value <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    value.round_dp(6).normalize()
}

fn is_zero_llm_model(model: &str) -> bool {
    matches!(
        model.trim().to_ascii_lowercase().as_str(),
        "" | "dry_run" | "deterministic" | "gate" | "none"
    )
}

fn load_ledger_map(paths: &WorkspacePaths) -> Result<BTreeMap<String, UsageLedgerEntry>> {
    let path = usage_ledger_path(paths);
    if !path.try_exists()? {
        return Ok(BTreeMap::new());
    }
    let file: UsageLedgerFile = store::read_json(&path)?;
    anyhow::ensure!(
        file.schema_version == USAGE_LEDGER_SCHEMA_VERSION,
        "unsupported usage ledger schema"
    );
    Ok(file.entries)
}

fn save_ledger_map(
    paths: &WorkspacePaths,
    entries: &BTreeMap<String, UsageLedgerEntry>,
) -> Result<()> {
    let file = UsageLedgerFile {
        schema_version: USAGE_LEDGER_SCHEMA_VERSION,
        entries: entries.clone(),
    };
    store::write_json_atomic(&usage_ledger_path(paths), &file)
}

fn infer_settled_usage_status(
    lifecycle: UsageLifecycleState,
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: Decimal,
    explicit_unknown: bool,
) -> UsageStatus {
    if explicit_unknown {
        return UsageStatus::UnknownPendingReconciliation;
    }
    if lifecycle == UsageLifecycleState::BlockedBudget || is_zero_llm_model(model) {
        return UsageStatus::Settled;
    }
    if matches!(
        lifecycle,
        UsageLifecycleState::Completed | UsageLifecycleState::Failed
    ) && input_tokens == 0
        && output_tokens == 0
        && cost_usd <= Decimal::ZERO
    {
        return UsageStatus::UnknownPendingReconciliation;
    }
    UsageStatus::Settled
}

/// Idempotently records a reservation or start event in `usage_ledger.json` (caller holds lock).
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_research_run_insert_unlocked(
    paths: &WorkspacePaths,
    run_id: &str,
    ticker: &str,
    model: &str,
    status: ResearchRunStatus,
    started_at_ms: u64,
    finished_at_ms: Option<u64>,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: Decimal,
    note: Option<&str>,
) -> Result<ReserveOutcome> {
    let mut map = load_ledger_map(paths)?;
    let lifecycle = UsageLifecycleState::from(status);
    let cost = normalize_usd(cost_usd);

    if let Some(existing) = map.get_mut(run_id) {
        if existing.lifecycle.is_terminal() {
            return Ok(ReserveOutcome::AlreadySettled);
        }
        if lifecycle == UsageLifecycleState::Running
            && existing.lifecycle == UsageLifecycleState::Reserved
        {
            existing.lifecycle = UsageLifecycleState::Running;
            existing.started_at_ms = Some(started_at_ms);
            if !model.trim().is_empty() {
                existing.model = model.to_owned();
            }
            save_ledger_map(paths, &map)?;
        }
        return Ok(ReserveOutcome::AlreadyActive);
    }

    let usage_status = if lifecycle.is_active() {
        UsageStatus::Reserved
    } else {
        infer_settled_usage_status(lifecycle, model, input_tokens, output_tokens, cost, false)
    };

    map.insert(
        run_id.to_owned(),
        UsageLedgerEntry {
            request_id: run_id.to_owned(),
            kind: UsageTaskKind::DeepResearch,
            subject: ticker.trim().to_ascii_uppercase(),
            model: model.to_owned(),
            lifecycle,
            usage_status,
            reserved_at_ms: started_at_ms,
            started_at_ms: (lifecycle != UsageLifecycleState::Reserved).then_some(started_at_ms),
            settled_at_ms: lifecycle
                .is_terminal()
                .then(|| finished_at_ms.unwrap_or(started_at_ms)),
            input_tokens,
            output_tokens,
            cost_usd: cost,
            reclaimed_after_crash: false,
            note: note.map(ToOwned::to_owned),
        },
    );
    save_ledger_map(paths, &map)?;
    Ok(ReserveOutcome::ReservedNew)
}

/// Idempotently settles a `DeepResearch` ledger entry (caller holds lock).
#[allow(clippy::too_many_arguments)]
pub(crate) fn settle_research_run_unlocked(
    paths: &WorkspacePaths,
    run_id: &str,
    ticker: &str,
    model: &str,
    status: ResearchRunStatus,
    started_at_ms: u64,
    finished_at_ms: u64,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: Decimal,
    usage_unknown: bool,
    note: Option<&str>,
) -> Result<SettleOutcome> {
    let mut map = load_ledger_map(paths)?;
    let lifecycle = UsageLifecycleState::from(status);
    let cost = normalize_usd(cost_usd);

    if let Some(existing) = map.get_mut(run_id) {
        if existing.lifecycle.is_terminal() {
            return Ok(SettleOutcome::DuplicateIgnored);
        }
        existing.lifecycle = lifecycle;
        existing.settled_at_ms = Some(finished_at_ms);
        existing.input_tokens = existing.input_tokens.max(input_tokens);
        existing.output_tokens = existing.output_tokens.max(output_tokens);
        existing.cost_usd = existing.cost_usd.max(cost).normalize();
        existing.usage_status = infer_settled_usage_status(
            lifecycle,
            &existing.model,
            existing.input_tokens,
            existing.output_tokens,
            existing.cost_usd,
            usage_unknown,
        );
        if let Some(n) = note {
            existing.note = Some(n.to_owned());
        }
        save_ledger_map(paths, &map)?;
        return Ok(SettleOutcome::Settled);
    }

    let usage_status = infer_settled_usage_status(
        lifecycle,
        model,
        input_tokens,
        output_tokens,
        cost,
        usage_unknown,
    );
    map.insert(
        run_id.to_owned(),
        UsageLedgerEntry {
            request_id: run_id.to_owned(),
            kind: UsageTaskKind::DeepResearch,
            subject: ticker.trim().to_ascii_uppercase(),
            model: model.to_owned(),
            lifecycle,
            usage_status,
            reserved_at_ms: started_at_ms,
            started_at_ms: Some(started_at_ms),
            settled_at_ms: Some(finished_at_ms),
            input_tokens,
            output_tokens,
            cost_usd: cost,
            reclaimed_after_crash: false,
            note: note.map(ToOwned::to_owned),
        },
    );
    save_ledger_map(paths, &map)?;
    Ok(SettleOutcome::Settled)
}

/// Repairs a ledger entry when `research_runs.json` already persisted a terminal row
/// (for example after a crash between saving `research_runs.json` and `usage_ledger.json`).
pub(crate) fn reconcile_terminal_run_unlocked(
    paths: &WorkspacePaths,
    row: &crate::lake_l2::ResearchRunRow,
    usage_unknown: bool,
) -> Result<()> {
    if !row.status.is_terminal() {
        return Ok(());
    }
    let map = load_ledger_map(paths)?;
    if let Some(existing) = map.get(&row.run_id)
        && existing.lifecycle.is_terminal()
    {
        return Ok(());
    }
    let _ = settle_research_run_unlocked(
        paths,
        &row.run_id,
        &row.ticker,
        &row.model,
        row.status,
        row.started_at_ms,
        row.finished_at_ms.unwrap_or(row.started_at_ms),
        row.input_tokens,
        row.output_tokens,
        row.cost_usd,
        usage_unknown,
        row.error.as_deref(),
    )?;
    Ok(())
}

/// Records crash-recovery reclamation in `usage_ledger.json`, preserving any previously
/// recorded tokens/cost and flagging zero-telemetry mid-flight crashes as unknown (caller holds lock).
#[allow(clippy::too_many_arguments)]
pub(crate) fn mark_reclaimed_research_run_unlocked(
    paths: &WorkspacePaths,
    run_id: &str,
    ticker: &str,
    model: &str,
    started_at_ms: u64,
    now_ms: u64,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: Decimal,
    note: &str,
) -> Result<()> {
    let mut map = load_ledger_map(paths)?;
    let cost = normalize_usd(cost_usd);
    let entry = map
        .entry(run_id.to_owned())
        .or_insert_with(|| UsageLedgerEntry {
            request_id: run_id.to_owned(),
            kind: UsageTaskKind::DeepResearch,
            subject: ticker.trim().to_ascii_uppercase(),
            model: model.to_owned(),
            lifecycle: UsageLifecycleState::Running,
            usage_status: UsageStatus::Reserved,
            reserved_at_ms: started_at_ms,
            started_at_ms: Some(started_at_ms),
            settled_at_ms: None,
            input_tokens,
            output_tokens,
            cost_usd: cost,
            reclaimed_after_crash: false,
            note: None,
        });
    if entry.lifecycle.is_terminal() {
        return Ok(());
    }
    entry.lifecycle = UsageLifecycleState::Failed;
    entry.settled_at_ms = Some(now_ms);
    entry.input_tokens = entry.input_tokens.max(input_tokens);
    entry.output_tokens = entry.output_tokens.max(output_tokens);
    entry.cost_usd = entry.cost_usd.max(cost).normalize();
    entry.reclaimed_after_crash = true;
    entry.usage_status = if entry.input_tokens == 0
        && entry.output_tokens == 0
        && entry.cost_usd <= Decimal::ZERO
        && !is_zero_llm_model(&entry.model)
    {
        UsageStatus::UnknownPendingReconciliation
    } else {
        UsageStatus::Settled
    };
    entry.note = Some(note.to_owned());
    save_ledger_map(paths, &map)
}

pub(crate) fn triage_request_id(signal_id: &str) -> String {
    format!("triage:{signal_id}")
}

/// Idempotently mirrors a settled [`SignalTriageRecord`] into `usage_ledger.json` (caller holds lock).
pub(crate) fn sync_signal_triage_unlocked(
    paths: &WorkspacePaths,
    record: &SignalTriageRecord,
) -> Result<SettleOutcome> {
    let mut map = load_ledger_map(paths)?;
    let key = triage_request_id(&record.signal_id);
    if map.contains_key(&key) {
        return Ok(SettleOutcome::DuplicateIgnored);
    }
    let cost = normalize_usd(record.cost_usd);
    let usage_status = infer_settled_usage_status(
        UsageLifecycleState::Completed,
        &record.model_used,
        record.tokens_used,
        0,
        cost,
        false,
    );
    map.insert(
        key.clone(),
        UsageLedgerEntry {
            request_id: key,
            kind: UsageTaskKind::SignalTriage,
            subject: record.ticker.trim().to_ascii_uppercase(),
            model: record.model_used.clone(),
            lifecycle: UsageLifecycleState::Completed,
            usage_status,
            reserved_at_ms: record.created_at_ms,
            started_at_ms: Some(record.created_at_ms),
            settled_at_ms: Some(record.created_at_ms),
            input_tokens: record.tokens_used,
            output_tokens: 0,
            cost_usd: cost,
            reclaimed_after_crash: false,
            note: None,
        },
    );
    save_ledger_map(paths, &map)?;
    Ok(SettleOutcome::Settled)
}

/// Idempotently mirrors a briefing summary LLM call into `usage_ledger.json` (caller holds lock).
pub(crate) fn sync_briefing_summary_unlocked(
    paths: &WorkspacePaths,
    request_id: &str,
    briefing: &CircleBriefing,
    usage_unknown: bool,
) -> Result<SettleOutcome> {
    let has_summary = briefing
        .executive_summary
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let cost = normalize_usd(briefing.summary_cost_usd);
    if !has_summary && briefing.summary_tokens_used == 0 && cost <= Decimal::ZERO && !usage_unknown
    {
        return Ok(SettleOutcome::DuplicateIgnored);
    }

    let mut map = load_ledger_map(paths)?;
    if map.contains_key(request_id) {
        return Ok(SettleOutcome::DuplicateIgnored);
    }
    let usage_status = if usage_unknown
        || (has_summary && briefing.summary_tokens_used == 0 && cost <= Decimal::ZERO)
    {
        UsageStatus::UnknownPendingReconciliation
    } else {
        UsageStatus::Settled
    };
    map.insert(
        request_id.to_owned(),
        UsageLedgerEntry {
            request_id: request_id.to_owned(),
            kind: UsageTaskKind::BriefingSummary,
            subject: format!("{}:{}", briefing.period.as_str(), briefing.period_key),
            model: "alan-briefing".to_owned(),
            lifecycle: UsageLifecycleState::Completed,
            usage_status,
            reserved_at_ms: briefing.generated_at_ms,
            started_at_ms: Some(briefing.generated_at_ms),
            settled_at_ms: Some(briefing.generated_at_ms),
            input_tokens: briefing.summary_tokens_used,
            output_tokens: 0,
            cost_usd: cost,
            reclaimed_after_crash: false,
            note: None,
        },
    );
    save_ledger_map(paths, &map)?;
    Ok(SettleOutcome::Settled)
}

/// Explicitly records a briefing summary usage event keyed by `request_id` (strictly idempotent
/// across replays/restarts), syncing both `usage_ledger.json` and `briefing_usage.json`.
#[allow(clippy::too_many_arguments)]
pub fn record_briefing_summary_usage(
    paths: &WorkspacePaths,
    request_id: &str,
    briefing_id: &str,
    period: BriefingPeriod,
    period_key: &str,
    recorded_at_ms: u64,
    tokens_used: u64,
    cost_usd: Decimal,
    usage_unknown: bool,
) -> Result<SettleOutcome> {
    with_store_write_lock(paths, || {
        let mut map = load_ledger_map(paths)?;
        if let Some(existing) = map.get(request_id) {
            durable_research::record_briefing_usage_entry_unlocked(
                paths,
                request_id,
                briefing_id,
                period,
                period_key,
                existing.accounted_at_ms(),
                existing.input_tokens,
                existing.cost_usd,
            )?;
            return Ok(SettleOutcome::DuplicateIgnored);
        }
        let cost = normalize_usd(cost_usd);
        let usage_status = if usage_unknown || (tokens_used == 0 && cost <= Decimal::ZERO) {
            UsageStatus::UnknownPendingReconciliation
        } else {
            UsageStatus::Settled
        };
        map.insert(
            request_id.to_owned(),
            UsageLedgerEntry {
                request_id: request_id.to_owned(),
                kind: UsageTaskKind::BriefingSummary,
                subject: format!("{}:{}", period.as_str(), period_key),
                model: "alan-briefing".to_owned(),
                lifecycle: UsageLifecycleState::Completed,
                usage_status,
                reserved_at_ms: recorded_at_ms,
                started_at_ms: Some(recorded_at_ms),
                settled_at_ms: Some(recorded_at_ms),
                input_tokens: tokens_used,
                output_tokens: 0,
                cost_usd: cost,
                reclaimed_after_crash: false,
                note: None,
            },
        );
        save_ledger_map(paths, &map)?;
        durable_research::record_briefing_usage_entry_unlocked(
            paths,
            request_id,
            briefing_id,
            period,
            period_key,
            recorded_at_ms,
            tokens_used,
            cost,
        )?;
        Ok(SettleOutcome::Settled)
    })
}

fn stale_companion(row: &UsageLedgerEntry, now: u64) -> bool {
    row.kind == UsageTaskKind::Companion
        && row.lifecycle == UsageLifecycleState::Reserved
        && row.usage_status == UsageStatus::Reserved
        && now.saturating_sub(row.reserved_at_ms) >= DEFAULT_STALE_RESEARCH_RUN_MS
}

/// Companion calls have no research_runs.json row. Recover under the store lock
/// and persist before the quota gate rejects the next request.
fn load_and_recover_companions_unlocked(
    paths: &WorkspacePaths,
    now: u64,
) -> Result<BTreeMap<String, UsageLedgerEntry>> {
    let mut map = load_ledger_map(paths)?;
    let mut changed = false;
    for row in map.values_mut().filter(|row| stale_companion(row, now)) {
        row.lifecycle = UsageLifecycleState::Failed;
        row.usage_status = UsageStatus::UnknownPendingReconciliation;
        row.settled_at_ms = Some(now);
        row.reclaimed_after_crash = true;
        row.note
            .get_or_insert_with(|| "Interrupted companion call. Recorded amounts may be reservation bounds. Reconcile provider usage.".into());
        changed = true;
    }
    if changed {
        save_ledger_map(paths, &map)?;
    }
    Ok(map)
}

/// Check and reserve under the same cross-process lock. An interrupted or
/// unmetered call blocks further submissions until reconciled.
pub(crate) fn reserve_companion(
    paths: &WorkspacePaths,
    id: &str,
    ticker: &str,
    model: &str,
    input_bound: u64,
    output_bound: u64,
) -> Result<Option<crate::budget::BudgetConfig>> {
    use crate::budget;
    with_store_write_lock(paths, || {
        let now = store::now_ms();
        let mut map = load_and_recover_companions_unlocked(paths, now)?;
        anyhow::ensure!(
            !map.contains_key(id)
                && map
                    .values()
                    .all(|e| e.usage_status == UsageStatus::Settled && !e.lifecycle.is_active()),
            "unsettled AI usage"
        );
        let raw = std::fs::read(budget::budget_path(paths))?;
        let limits: serde_json::Value = serde_json::from_slice(&raw)?;
        anyhow::ensure!(
            [
                "monthly_budget_usd",
                "per_run_budget_usd",
                "monthly_token_limit",
                "per_run_token_limit"
            ]
            .iter()
            .all(|key| limits.get(key).is_some()),
            "missing explicit budget limits"
        );
        let cfg: budget::BudgetConfig = serde_json::from_slice(&raw)?;
        anyhow::ensure!(
            cfg.schema_version == budget::BUDGET_SCHEMA_VERSION
                && cfg.input_usd_per_1m_tokens > Decimal::ZERO
                && cfg.output_usd_per_1m_tokens > Decimal::ZERO,
            "unknown budget rates"
        );
        if cfg.monthly_budget_usd <= Decimal::ZERO {
            return Ok(None);
        }
        let usage = summarize_entries(map.values(), now);
        let (extra_tokens, extra_usd) =
            durable_research::unmirrored_monthly_usage(paths, &map, now)?;
        let gate = budget::evaluate_budget_gate(
            &cfg,
            usage
                .total_input_tokens
                .saturating_add(usage.total_output_tokens)
                .saturating_add(extra_tokens),
            usage.total_cost_usd.saturating_add(extra_usd),
            0,
            false,
        );
        let tokens = input_bound.saturating_add(output_bound);
        let cost = budget::estimate_cost_usd(&cfg, input_bound, output_bound);
        if !gate.allowed
            || tokens > cfg.per_run_token_limit.min(gate.remaining_monthly_tokens)
            || cost > cfg.per_run_budget_usd.min(gate.remaining_monthly_usd)
        {
            return Ok(None);
        }
        map.insert(
            id.to_owned(),
            UsageLedgerEntry {
                request_id: id.to_owned(),
                kind: UsageTaskKind::Companion,
                subject: ticker.to_owned(),
                model: model.to_owned(),
                lifecycle: UsageLifecycleState::Reserved,
                usage_status: UsageStatus::Reserved,
                reserved_at_ms: now,
                started_at_ms: None,
                settled_at_ms: None,
                // Hold the checked bounds while in flight. Settlement replaces
                // them with provider usage or releases an undispatched call.
                input_tokens: input_bound,
                output_tokens: output_bound,
                cost_usd: cost,
                reclaimed_after_crash: false,
                note: None,
            },
        );
        save_ledger_map(paths, &map)?;
        Ok(Some(cfg))
    })
}

pub(crate) fn settle_companion(
    paths: &WorkspacePaths,
    id: &str,
    cfg: &crate::budget::BudgetConfig,
    dispatched: bool,
    completed: bool,
    usage: Option<(u64, u64)>,
) -> Result<()> {
    with_store_write_lock(paths, || {
        let mut map = load_ledger_map(paths)?;
        let Some(row) = map.get_mut(id) else {
            anyhow::bail!("missing companion reservation")
        };
        anyhow::ensure!(
            row.kind == UsageTaskKind::Companion && row.usage_status == UsageStatus::Reserved,
            "invalid companion reservation"
        );
        row.started_at_ms = dispatched.then_some(row.reserved_at_ms);
        row.settled_at_ms = Some(store::now_ms());
        row.lifecycle = if completed {
            UsageLifecycleState::Completed
        } else {
            UsageLifecycleState::Failed
        };
        if dispatched && usage.is_none_or(|(input, output)| input == 0 || output == 0) {
            // Shared budget gates read numeric totals. Keep the hold until
            // reconciliation, increasing it if partial telemetry exceeds a bound.
            row.usage_status = UsageStatus::UnknownPendingReconciliation;
            row.note = Some(
                "Incomplete provider usage. Reservation retained pending reconciliation.".into(),
            );
            if let Some((input, output)) = usage {
                row.input_tokens = row.input_tokens.max(input);
                row.output_tokens = row.output_tokens.max(output);
                row.cost_usd = row.cost_usd.max(crate::budget::estimate_cost_usd(
                    cfg,
                    row.input_tokens,
                    row.output_tokens,
                ));
            }
        } else {
            let (input, output) = usage.unwrap_or_default();
            row.input_tokens = input;
            row.output_tokens = output;
            row.cost_usd = crate::budget::estimate_cost_usd(cfg, input, output);
            row.usage_status = UsageStatus::Settled;
        }
        save_ledger_map(paths, &map)
    })
}

/// Returns all durable [`UsageLedgerEntry`] rows sorted newest-first.
pub fn list_usage_entries(paths: &WorkspacePaths) -> Result<Vec<UsageLedgerEntry>> {
    Ok(newest_first(load_ledger_map(paths)?))
}

fn newest_first(entries: BTreeMap<String, UsageLedgerEntry>) -> Vec<UsageLedgerEntry> {
    let mut rows: Vec<_> = entries.into_values().collect();
    rows.sort_by(|a, b| {
        b.reserved_at_ms
            .cmp(&a.reserved_at_ms)
            .then_with(|| b.request_id.cmp(&a.request_id))
    });
    rows
}

/// Fetches a single [`UsageLedgerEntry`] by `request_id`.
pub fn get_usage_entry(
    paths: &WorkspacePaths,
    request_id: &str,
) -> Result<Option<UsageLedgerEntry>> {
    Ok(load_ledger_map(paths)?.remove(request_id))
}

/// Recovers stale companion reservations and lists all usage pending reconciliation.
pub fn list_unknown_usage_entries(paths: &WorkspacePaths) -> Result<Vec<UsageLedgerEntry>> {
    let mut map = load_ledger_map(paths)?;
    let now = store::now_ms();
    if map.values().any(|row| stale_companion(row, now)) {
        // Recheck under lock in case the original caller settled in the meantime.
        map = with_store_write_lock(paths, || load_and_recover_companions_unlocked(paths, now))?;
    }
    map.retain(|_, row| row.usage_status == UsageStatus::UnknownPendingReconciliation);
    Ok(newest_first(map))
}

/// Computes monthly UTC totals and reconciliation counts from `usage_ledger.json`.
pub fn summarize_monthly_ledger(
    paths: &WorkspacePaths,
    as_of_ms: u64,
) -> Result<UsageLedgerSummary> {
    Ok(summarize_entries(
        load_ledger_map(paths)?.values(),
        as_of_ms,
    ))
}

/// Only companion calls lack a separate durable usage store. Research, triage,
/// and briefing ledger rows mirror amounts already included by their readers.
pub(crate) fn companion_monthly_usage(
    paths: &WorkspacePaths,
    as_of_ms: u64,
) -> Result<UsageLedgerSummary> {
    let entries = load_ledger_map(paths)?;
    let companions = entries
        .values()
        .filter(|row| row.kind == UsageTaskKind::Companion);
    Ok(summarize_entries(companions, as_of_ms))
}

fn summarize_entries<'a>(
    entries: impl Iterator<Item = &'a UsageLedgerEntry>,
    as_of_ms: u64,
) -> UsageLedgerSummary {
    let (month_utc, start_ms, end_ms) = utc_month_bounds_ms(as_of_ms);
    let mut summary = UsageLedgerSummary {
        month_utc,
        total_entries: 0,
        reserved_entries: 0,
        running_entries: 0,
        settled_entries: 0,
        unknown_usage_entries: 0,
        reclaimed_entries: 0,
        total_input_tokens: 0,
        total_output_tokens: 0,
        total_cost_usd: Decimal::ZERO,
    };

    for entry in entries {
        let ts = entry.accounted_at_ms();
        if ts < start_ms || ts >= end_ms {
            continue;
        }
        summary.total_entries += 1;
        match entry.lifecycle {
            UsageLifecycleState::Reserved => summary.reserved_entries += 1,
            UsageLifecycleState::Running => summary.running_entries += 1,
            UsageLifecycleState::Completed
            | UsageLifecycleState::Failed
            | UsageLifecycleState::BlockedBudget => {}
        }
        match entry.usage_status {
            UsageStatus::Settled => summary.settled_entries += 1,
            UsageStatus::UnknownPendingReconciliation => summary.unknown_usage_entries += 1,
            UsageStatus::Reserved => {}
        }
        if entry.reclaimed_after_crash {
            summary.reclaimed_entries += 1;
        }
        summary.total_input_tokens = summary
            .total_input_tokens
            .saturating_add(entry.input_tokens);
        summary.total_output_tokens = summary
            .total_output_tokens
            .saturating_add(entry.output_tokens);
        summary.total_cost_usd = summary
            .total_cost_usd
            .saturating_add(entry.cost_usd.max(Decimal::ZERO));
    }
    summary.total_cost_usd = normalize_usd(summary.total_cost_usd);
    summary
}

pub(crate) fn utc_month_bounds_ms(as_of_ms: u64) -> (String, u64, u64) {
    let clamped = i64::try_from(as_of_ms).unwrap_or(i64::MAX);
    let Some(dt) = Utc.timestamp_millis_opt(clamped).single() else {
        return ("1970-01".to_owned(), 0, 2_678_400_000);
    };
    let year = dt.year();
    let month = dt.month();
    let month_utc = format!("{year:04}-{month:02}");

    let start_date = NaiveDate::from_ymd_opt(year, month, 1);
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next_date = NaiveDate::from_ymd_opt(next_year, next_month, 1);

    let start_ms = start_date
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|ndt| Utc.from_utc_datetime(&ndt).timestamp_millis().max(0) as u64)
        .unwrap_or(0);
    let next_ms = next_date
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|ndt| Utc.from_utc_datetime(&ndt).timestamp_millis().max(0) as u64)
        .unwrap_or_else(|| start_ms.saturating_add(31 * 86_400_000));

    (month_utc, start_ms, next_ms)
}

#[cfg(test)]
#[path = "usage_ledger_tests.rs"]
mod tests;

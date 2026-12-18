#![deny(clippy::float_arithmetic)]

//! P7 deterministic 4-way opportunity-cost comparison engine (`m3-core::capital_compare`).
//!
//! Compares four strictly mutually exclusive deployments of the exact same capital amount,
//! start date, end date, and optional cashflow schedule using pure `rust_decimal::Decimal`:
//! 1. [`CapitalOptionKind::HoldCash`] — hold cash with explicit risk-free yield (or 0%) and zero fees.
//! 2. [`CapitalOptionKind::OriginalPlanA`] — follow the historical waiting plan only on a verified
//!    willing-price hit with a valid bound confirmation. Paused plans remain in cash.
//! 3. [`CapitalOptionKind::AlternativeCompanyB`] — active confirmed `HumanDirect` understanding
//!    (unconfirmed, revoked, `NotYet`, or `No` companies are rejected fail-closed).
//! 4. [`CapitalOptionKind::BroadIndexBenchmark`] — fixed broad-index ETF reference (e.g. `SPY` /
//!    `VOO`), strictly `allocation_eligible = false` (yardstick only, never grants investability).
//!
//! All calculations are 100% read-only: this module never mutates cash balance, positions,
//! decision journal, or watchlist.

use crate::domain_types::{Currency, DomainTypeError, Money, Ticker};
use crate::store::{WorkspacePaths, now_ms};
use crate::understanding::{self, CompanyUnderstandingRecord, JudgmentStatus};
use crate::valuation_plan::{self, PlanQuote, PlanValidityReason, evaluate_plan_status};
use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Schema version for [`CapitalCompareReport`].
pub const CAPITAL_COMPARE_SCHEMA_VERSION: u32 = 2;

const BPS_DIVISOR: i64 = 10_000;
const PCT_MULTIPLIER: i64 = 100;
const DAYS_PER_YEAR: i64 = 365;

/// The four strictly mutually exclusive capital deployment alternatives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapitalOptionKind {
    HoldCash,
    OriginalPlanA,
    AlternativeCompanyB,
    BroadIndexBenchmark,
}

/// One shared cashflow event applied identically to all four alternatives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CashflowEvent {
    /// Canonical `YYYY-MM-DD` date strictly after `start_date` and `<= end_date`.
    pub date: String,
    /// Signed USD cashflow (`> 0` contribution, `< 0` withdrawal).
    pub amount_usd: Decimal,
    #[serde(default)]
    pub note: Option<String>,
}

/// One dated per-share cash dividend distribution for an equity/ETF alternative.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DividendEvent {
    /// Canonical `YYYY-MM-DD` ex-dividend date within `[start_date, end_date]`.
    pub ex_date: String,
    /// Non-negative cash dividend per share entitled to holders before `ex_date` cashflows.
    pub amount_per_share: Decimal,
}

/// Market and friction inputs for one equity/ETF alternative over `[start_date, end_date]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetPeriodInput {
    #[serde(default)]
    pub start_price: Option<Decimal>,
    #[serde(default)]
    pub end_price: Option<Decimal>,
    /// Verified intermediate observations, keyed by canonical YYYY-MM-DD (Plan A only).
    #[serde(default)]
    pub price_path: BTreeMap<String, Decimal>,
    /// Execution prices for dates referenced in [`CapitalCompareInputFile::cashflows`].
    #[serde(default)]
    pub price_at_cashflow: BTreeMap<String, Decimal>,
    /// Aggregate cash dividends per share over `[start_date, end_date]` (valid when share count
    /// is constant, or `Some(0)` when zero dividends were verified). When `cashflows` change the
    /// share count and dividends are non-zero, supply `dividend_events` instead.
    #[serde(default)]
    pub dividends_per_share: Option<Decimal>,
    /// Optional dated dividend schedule used to credit distributions strictly against shares held
    /// on each `ex_date`. Required whenever `cashflows` are non-empty and dividends are positive.
    #[serde(default)]
    pub dividend_events: Vec<DividendEvent>,
    #[serde(default)]
    pub entry_fee_bps: Decimal,
    #[serde(default)]
    pub entry_fee_flat_usd: Decimal,
    #[serde(default)]
    pub exit_fee_bps: Decimal,
    #[serde(default)]
    pub exit_fee_flat_usd: Decimal,
    #[serde(default)]
    pub end_quote_stale: bool,
    #[serde(default)]
    pub end_quote_timestamp_ms: Option<u64>,
    #[serde(default)]
    pub source_note: Option<String>,
}

/// Yield assumptions for the [`CapitalOptionKind::HoldCash`] alternative.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CashOptionInput {
    /// Annualized cash yield percentage (e.g. `4.5` for 4.5% APR; defaults to `0`).
    #[serde(default)]
    pub annual_yield_pct: Decimal,
    #[serde(default)]
    pub source_note: Option<String>,
}

/// JSON input payload supplying shared cashflows, cash yield, and per-ticker period inputs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapitalCompareInputFile {
    #[serde(default)]
    pub cash: CashOptionInput,
    #[serde(default)]
    pub assets: BTreeMap<String, AssetPeriodInput>,
    #[serde(default)]
    pub cashflows: Vec<CashflowEvent>,
    /// Optional maximum allowed age (in ms) for `end_quote_timestamp_ms` relative to `as_of_ms`.
    #[serde(default)]
    pub max_quote_age_ms: Option<u64>,
    /// Optional evaluation clock (ms since Unix epoch); defaults to current time.
    #[serde(default)]
    pub as_of_ms: Option<u64>,
}

/// Parameters for a deterministic 4-way capital comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapitalCompareRequest {
    pub capital_amount_usd: Decimal,
    pub start_date: String,
    pub end_date: String,
    pub plan_a_ticker: String,
    /// Defaults to the last plan available on start_date (UTC).
    #[serde(default)]
    pub plan_a_version: Option<u64>,
    pub alt_b_ticker: String,
    pub benchmark_ticker: String,
    pub inputs: CapitalCompareInputFile,
}

/// Deterministic outcome for one alternative — never substitutes cost for missing/stale quotes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OptionOutcome {
    Complete {
        starting_capital_usd: Decimal,
        gross_contributed_capital_usd: Decimal,
        net_contributed_capital_usd: Decimal,
        #[serde(default)]
        shares_held: Option<Decimal>,
        fees_paid_usd: Decimal,
        dividends_received_usd: Decimal,
        cash_yield_earned_usd: Decimal,
        ending_value_usd: Decimal,
        net_gain_usd: Decimal,
        total_return_pct: Decimal,
    },
    Incomplete {
        starting_capital_usd: Decimal,
        gross_contributed_capital_usd: Decimal,
        net_contributed_capital_usd: Decimal,
        data_gaps: Vec<String>,
    },
}

/// The trigger decision is independent of whether the ending valuation is complete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PlanExecutionStatus {
    PausedNoPurchase,
    NeverReachedWillingPrice,
    Incomplete,
    Triggered {
        trigger_date: String,
        trigger_price: Decimal,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanExecution {
    #[serde(flatten)]
    pub status: PlanExecutionStatus,
    pub willing_price: Option<Decimal>,
    pub plan_created_at_ms: u64,
    pub judgment_confirmed_at_ms: Option<u64>,
    pub plan_evidence_snapshot_id: Option<String>,
    pub paused_by_plan_version: Option<u64>,
    /// Positive dated prices used for the decision. Excludes stale end quotes.
    pub observations: BTreeMap<String, Decimal>,
}

/// Result for one of the four mutually exclusive alternatives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapitalCompareOptionResult {
    pub kind: CapitalOptionKind,
    pub ticker: Option<String>,
    pub label: String,
    /// `false` for [`CapitalOptionKind::BroadIndexBenchmark`] (reference yardstick only).
    pub allocation_eligible: bool,
    pub eligibility_note: String,
    #[serde(default)]
    pub judgment_version: Option<u64>,
    #[serde(default)]
    pub evidence_snapshot_id: Option<String>,
    #[serde(default)]
    pub plan_version: Option<u64>,
    #[serde(default)]
    pub plan_validity_reason: Option<PlanValidityReason>,
    #[serde(default)]
    pub plan_investment_eligible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_execution: Option<PlanExecution>,
    #[serde(default)]
    pub source_note: Option<String>,
    pub outcome: OptionOutcome,
}

/// Pairwise ending-value differences between mutually exclusive complete alternatives.
///
/// Only computes differences (`A - B`), never sums or stacks two alternatives' returns.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpportunityCostSummary {
    #[serde(default)]
    pub plan_a_minus_cash_usd: Option<Decimal>,
    #[serde(default)]
    pub alt_b_minus_cash_usd: Option<Decimal>,
    #[serde(default)]
    pub alt_b_minus_plan_a_usd: Option<Decimal>,
    #[serde(default)]
    pub plan_a_minus_benchmark_usd: Option<Decimal>,
    #[serde(default)]
    pub alt_b_minus_benchmark_usd: Option<Decimal>,
}

/// Complete read-only 4-way capital comparison report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapitalCompareReport {
    pub schema_version: u32,
    /// Always `true`: each alternative consumes 100% of `capital_amount_usd` independently.
    pub mutually_exclusive: bool,
    /// Always `true`: comparison never mutates cash, positions, journal, or watchlist.
    pub read_only_verified: bool,
    /// Always `true`: returns across alternatives are never summed or stacked.
    pub combined_return_prohibited: bool,
    pub capital_amount_usd: Decimal,
    pub start_date: String,
    pub end_date: String,
    pub cashflows: Vec<CashflowEvent>,
    pub options: Vec<CapitalCompareOptionResult>,
    pub opportunity_cost_summary: OpportunityCostSummary,
}

/// Runs a deterministic, read-only 4-way opportunity-cost comparison for the exact same capital,
/// start/end dates, and cashflow schedule.
pub fn compare_four_way_capital(
    paths: &WorkspacePaths,
    request: &CapitalCompareRequest,
) -> Result<CapitalCompareReport> {
    ensure!(
        request.capital_amount_usd > Decimal::ZERO,
        "capital_amount_usd must be positive, got {}",
        request.capital_amount_usd
    );
    let start_date = parse_canonical_date(&request.start_date, "start_date")?;
    let end_date = parse_canonical_date(&request.end_date, "end_date")?;
    ensure!(
        end_date >= start_date,
        "end_date ({}) must be on or after start_date ({})",
        request.end_date,
        request.start_date
    );

    let plan_a = Ticker::parse(&request.plan_a_ticker)
        .map_err(|e| anyhow::anyhow!("invalid plan_a ticker: {e}"))?;
    let alt_b = Ticker::parse(&request.alt_b_ticker)
        .map_err(|e| anyhow::anyhow!("invalid alt_b ticker: {e}"))?;
    let benchmark = Ticker::parse(&request.benchmark_ticker)
        .map_err(|e| anyhow::anyhow!("invalid benchmark ticker: {e}"))?;

    ensure!(
        plan_a.as_str() != alt_b.as_str(),
        "plan_a and alt_b must be distinct tickers (both are {})",
        plan_a.as_str()
    );
    ensure!(
        plan_a.as_str() != benchmark.as_str(),
        "plan_a and benchmark must be distinct tickers (both are {})",
        plan_a.as_str()
    );
    ensure!(
        alt_b.as_str() != benchmark.as_str(),
        "alt_b and benchmark must be distinct tickers (both are {})",
        alt_b.as_str()
    );

    ensure!(
        request.inputs.cash.annual_yield_pct >= Decimal::ZERO,
        "cash.annual_yield_pct must be non-negative, got {}",
        request.inputs.cash.annual_yield_pct
    );

    let normalized_assets = normalize_assets(&request.inputs.assets)?;
    let sorted_cashflows =
        validate_and_sort_cashflows(&request.inputs.cashflows, start_date, end_date)?;
    let eval_ms = request.inputs.as_of_ms.unwrap_or_else(now_ms);

    let start_ms = day_end_ms(start_date)?;
    let b_record = historical_understanding(paths, alt_b.as_str(), start_ms)?
        .context("alt_b has no understanding record")?;
    let u_b_ver = b_record
        .history
        .last()
        .context("missing alt_b judgment at start_date")?;
    ensure!(
        understanding::is_owner_eligible(&b_record)
            && u_b_ver.confirmed_at_ms.is_some_and(|t| t <= start_ms),
        "alt_b ({}) requires active Confirmed + HumanDirect + Understood + Yes understanding at start_date",
        alt_b.as_str()
    );

    // Option 1: Hold Cash
    let cash_outcome = evaluate_cash_option(
        request.capital_amount_usd,
        start_date,
        end_date,
        &sorted_cashflows,
        request.inputs.cash.annual_yield_pct,
    );
    let cash_result = CapitalCompareOptionResult {
        kind: CapitalOptionKind::HoldCash,
        ticker: None,
        label: format!(
            "Hold Cash ({}% APR)",
            request.inputs.cash.annual_yield_pct.normalize()
        ),
        allocation_eligible: true,
        eligibility_note: "Always available baseline; zero trading fees.".to_owned(),
        judgment_version: None,
        evidence_snapshot_id: None,
        plan_version: None,
        plan_validity_reason: None,
        plan_investment_eligible: None,
        plan_execution: None,
        source_note: request.inputs.cash.source_note.clone(),
        outcome: cash_outcome,
    };

    // Option 2: Original Plan A
    let plan_a_result = evaluate_original_plan(
        paths,
        request,
        plan_a.as_str(),
        start_date,
        end_date,
        &sorted_cashflows,
        normalized_assets.get(plan_a.as_str()),
        eval_ms,
        &cash_result.outcome,
    )?;

    // Option 3: Alternative Company B
    let alt_b_input = normalized_assets.get(alt_b.as_str());
    let alt_b_outcome = evaluate_equity_option(
        alt_b.as_str(),
        request.capital_amount_usd,
        start_date,
        end_date,
        &sorted_cashflows,
        alt_b_input,
        request.inputs.max_quote_age_ms,
        eval_ms,
        None,
    )?;
    let alt_b_result = CapitalCompareOptionResult {
        kind: CapitalOptionKind::AlternativeCompanyB,
        ticker: Some(alt_b.as_str().to_owned()),
        label: format!("Confirmed Company B ({})", alt_b.as_str()),
        allocation_eligible: true,
        eligibility_note: format!(
            "Verified active confirmed HumanDirect understanding v{}.",
            u_b_ver.version
        ),
        judgment_version: Some(u_b_ver.version),
        evidence_snapshot_id: u_b_ver.evidence_snapshot_id.clone(),
        plan_version: None,
        plan_validity_reason: None,
        plan_investment_eligible: None,
        plan_execution: None,
        source_note: alt_b_input.and_then(|i| i.source_note.clone()),
        outcome: alt_b_outcome,
    };

    // Option 4: Fixed Broad-Index ETF Benchmark (NEVER allocation-eligible)
    let bench_input = normalized_assets.get(benchmark.as_str());
    let bench_outcome = evaluate_equity_option(
        benchmark.as_str(),
        request.capital_amount_usd,
        start_date,
        end_date,
        &sorted_cashflows,
        bench_input,
        request.inputs.max_quote_age_ms,
        eval_ms,
        None,
    )?;
    let bench_result = CapitalCompareOptionResult {
        kind: CapitalOptionKind::BroadIndexBenchmark,
        ticker: Some(benchmark.as_str().to_owned()),
        label: format!("Broad-Index Benchmark ({})", benchmark.as_str()),
        allocation_eligible: false,
        eligibility_note: "Reference yardstick only; never grants allocation eligibility."
            .to_owned(),
        judgment_version: None,
        evidence_snapshot_id: None,
        plan_version: None,
        plan_validity_reason: None,
        plan_investment_eligible: None,
        plan_execution: None,
        source_note: bench_input.and_then(|i| i.source_note.clone()),
        outcome: bench_outcome,
    };

    let summary = build_opportunity_cost_summary(
        &cash_result.outcome,
        &plan_a_result.outcome,
        &alt_b_result.outcome,
        &bench_result.outcome,
    );

    Ok(CapitalCompareReport {
        schema_version: CAPITAL_COMPARE_SCHEMA_VERSION,
        mutually_exclusive: true,
        read_only_verified: true,
        combined_return_prohibited: true,
        capital_amount_usd: request.capital_amount_usd,
        start_date: start_date.format("%Y-%m-%d").to_string(),
        end_date: end_date.format("%Y-%m-%d").to_string(),
        cashflows: sorted_cashflows,
        options: vec![cash_result, plan_a_result, alt_b_result, bench_result],
        opportunity_cost_summary: summary,
    })
}

fn parse_canonical_date(raw: &str, field: &str) -> Result<NaiveDate> {
    let trimmed = raw.trim();
    let parsed = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .with_context(|| format!("{field} must be YYYY-MM-DD, got `{raw}`"))?;
    ensure!(
        parsed.format("%Y-%m-%d").to_string() == trimmed,
        "{field} must use canonical zero-padded YYYY-MM-DD, got `{raw}`"
    );
    Ok(parsed)
}

fn normalize_assets(
    raw: &BTreeMap<String, AssetPeriodInput>,
) -> Result<BTreeMap<String, AssetPeriodInput>> {
    let mut out = BTreeMap::new();
    for (k, v) in raw {
        let ticker = Ticker::parse(k)
            .map_err(|e| anyhow::anyhow!("invalid asset ticker `{k}` in inputs: {e}"))?;
        ensure!(
            out.insert(ticker.as_str().to_owned(), v.clone()).is_none(),
            "duplicate asset input for ticker `{}`",
            ticker.as_str()
        );
    }
    Ok(out)
}

fn validate_and_sort_cashflows(
    raw: &[CashflowEvent],
    start_date: NaiveDate,
    end_date: NaiveDate,
) -> Result<Vec<CashflowEvent>> {
    let mut dated: Vec<(NaiveDate, usize, CashflowEvent)> = Vec::with_capacity(raw.len());
    for (idx, cf) in raw.iter().enumerate() {
        let d = parse_canonical_date(&cf.date, "cashflow.date")?;
        ensure!(
            d > start_date && d <= end_date,
            "cashflow date {} must satisfy start_date ({}) < date <= end_date ({})",
            cf.date,
            start_date.format("%Y-%m-%d"),
            end_date.format("%Y-%m-%d")
        );
        ensure!(
            !cf.amount_usd.is_zero(),
            "cashflow amount_usd on {} must be non-zero",
            cf.date
        );
        dated.push((
            d,
            idx,
            CashflowEvent {
                date: d.format("%Y-%m-%d").to_string(),
                amount_usd: cf.amount_usd,
                note: cf.note.clone(),
            },
        ));
    }
    dated.sort_by_key(|(d, idx, _)| (*d, *idx));
    Ok(dated.into_iter().map(|(_, _, cf)| cf).collect())
}

fn day_end_ms(date: NaiveDate) -> Result<u64> {
    let time = date
        .and_hms_milli_opt(23, 59, 59, 999)
        .context("invalid UTC date")?;
    u64::try_from(time.and_utc().timestamp_millis()).context("date predates Unix epoch")
}

fn historical_understanding(
    paths: &WorkspacePaths,
    ticker: &str,
    until: u64,
) -> Result<Option<CompanyUnderstandingRecord>> {
    let mut record = understanding::load_understanding(paths, ticker)?;
    if let Some(r) = &mut record {
        // Confirmation and revocation mark the preceding confirmation
        // Superseded in place. Undo only a later replacement in this local view.
        let replaced_later = r.history.last().is_some_and(|v| v.created_at_ms > until);
        r.history.retain(|v| v.created_at_ms <= until);
        if replaced_later
            && let Some(last) = r.history.last_mut()
            && last.status == JudgmentStatus::Superseded
            && last.confirmed_at_ms.is_some_and(|ms| ms <= until)
            && last.revoked_at_ms.is_none()
        {
            last.status = JudgmentStatus::Confirmed;
        }
        r.current_version = r.history.last().map_or(0, |v| v.version);
    }
    Ok(record)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_original_plan(
    paths: &WorkspacePaths,
    request: &CapitalCompareRequest,
    ticker: &str,
    start: NaiveDate,
    end: NaiveDate,
    flows: &[CashflowEvent],
    input: Option<&AssetPeriodInput>,
    eval_ms: u64,
    cash: &OptionOutcome,
) -> Result<CapitalCompareOptionResult> {
    use PlanExecutionStatus as Execution;
    use PlanValidityReason as Reason;
    let start_ms = day_end_ms(start)?;
    let end_ms = day_end_ms(end)?;
    let history = valuation_plan::load_valuation_history(paths, ticker)?
        .with_context(|| format!("plan_a ({ticker}) has no saved valuation plan"))?;
    let plan = history
        .versions
        .iter()
        .rev()
        .find(|v| {
            v.created_at_ms <= start_ms && request.plan_a_version.is_none_or(|pin| v.version == pin)
        })
        .with_context(|| {
            format!(
                "plan_a ({ticker}): no matching plan for --plan-a-version {:?} as of {start}",
                request.plan_a_version
            )
        })?;
    let waiting = &plan.waiting_plan;
    // A later pause in the window must block even a pinned earlier revision.
    let pause = history.versions.iter().find(|v| {
        v.version >= plan.version && v.created_at_ms <= end_ms && v.waiting_plan.needs_review
    });
    let record = historical_understanding(paths, ticker, end_ms)?;
    let bound = record.as_ref().and_then(|r| {
        r.history.iter().find(|v| {
            Some(v.version) == waiting.linked_judgment_version
                && v.created_at_ms <= plan.created_at_ms
                && v.confirmed_at_ms.is_some_and(|ms| ms <= plan.created_at_ms)
        })
    });
    // The bound confirmation must still be active through the window. A newer
    // confirmation cannot retroactively qualify the pinned plan.
    let status = evaluate_plan_status(plan, record.as_ref(), &PlanQuote::Missing, end_ms)?;
    let mut reason = if waiting.linked_judgment_version.is_none() {
        Reason::Unlinked
    } else if bound.is_none() || status.validity_reason == Reason::InvalidJudgment {
        Reason::InvalidJudgment
    } else if pause.is_some() {
        Reason::NeedsReview
    } else if waiting.willing_price.is_none() {
        Reason::NoThreshold
    } else {
        status.validity_reason
    };
    let mut observations = BTreeMap::new();
    let mut gaps = Vec::new();
    let mut decision = Execution::PausedNoPurchase;
    if reason == Reason::MissingQuote {
        let empty = AssetPeriodInput::default();
        let inp = input.unwrap_or(&empty);
        let mut end_gaps = Vec::new();
        let end_price = verified_end_price(
            ticker,
            inp,
            request.inputs.max_quote_age_ms,
            eval_ms,
            &mut end_gaps,
        );
        observations = plan_observations(ticker, inp, start, end, end_price, flows, &mut gaps)?;
        let limit = waiting.willing_price.context("missing plan threshold")?;
        let hit = observations.iter().find(|(_, p)| **p <= limit);
        if start < end
            && inp.price_path.is_empty()
            && inp.start_price.is_some_and(|p| p > limit)
            && hit.is_none_or(|(date, _)| *date == end.to_string())
        {
            gaps.push(format!(
                "missing_intermediate_price_path:{ticker}:cannot confirm whether willing_price {limit} was reached"
            ));
        }
        // A stale closing mark precludes a return, but cannot erase a
        // verified earlier trigger. The equity valuation reports its own gaps.
        if hit.is_none() || !gaps.is_empty() {
            gaps.extend(end_gaps);
        }
        if gaps.is_empty() {
            let (date, &price) = hit
                .or_else(|| observations.last_key_value())
                .context("missing observation")?;
            let check = evaluate_plan_status(
                plan,
                record.as_ref(),
                &PlanQuote::Current(price),
                day_end_ms(parse_canonical_date(date, "observation")?)?,
            )?;
            reason = check.validity_reason;
            decision = if check.investment_eligible {
                Execution::Triggered {
                    trigger_date: date.clone(),
                    trigger_price: price,
                }
            } else {
                Execution::NeverReachedWillingPrice
            };
        } else {
            decision = Execution::Incomplete;
        }
    }
    let execution = PlanExecution {
        status: decision,
        willing_price: waiting.willing_price,
        plan_created_at_ms: plan.created_at_ms,
        judgment_confirmed_at_ms: bound.and_then(|v| v.confirmed_at_ms),
        plan_evidence_snapshot_id: waiting.evidence_snapshot_id.clone(),
        paused_by_plan_version: pause.map(|v| v.version),
        observations,
    };
    let outcome = match execution.status {
        Execution::PausedNoPurchase | Execution::NeverReachedWillingPrice => {
            let mut outcome = cash.clone();
            if let OptionOutcome::Complete { shares_held, .. } = &mut outcome {
                *shares_held = Some(Decimal::ZERO);
            }
            outcome
        }
        Execution::Incomplete => {
            let (gross, net) = capital_totals(request.capital_amount_usd, flows);
            OptionOutcome::Incomplete {
                starting_capital_usd: request.capital_amount_usd,
                gross_contributed_capital_usd: gross,
                net_contributed_capital_usd: net,
                data_gaps: gaps,
            }
        }
        Execution::Triggered { .. } => evaluate_equity_option(
            ticker,
            request.capital_amount_usd,
            start,
            end,
            flows,
            input,
            request.inputs.max_quote_age_ms,
            eval_ms,
            Some((&execution, request.inputs.cash.annual_yield_pct)),
        )?,
    };
    Ok(CapitalCompareOptionResult {
        kind: CapitalOptionKind::OriginalPlanA,
        ticker: Some(ticker.to_owned()),
        label: format!("Follow Original Plan A ({ticker})"),
        allocation_eligible: reason == Reason::Eligible,
        eligibility_note: format!("Plan v{} as of {start}: {reason:?}.", plan.version),
        judgment_version: waiting.linked_judgment_version,
        evidence_snapshot_id: bound.and_then(|v| v.evidence_snapshot_id.clone()),
        plan_version: Some(plan.version),
        plan_validity_reason: Some(reason),
        plan_investment_eligible: Some(reason == Reason::Eligible),
        plan_execution: Some(execution),
        source_note: input.and_then(|i| i.source_note.clone()),
        outcome,
    })
}

fn plan_observations(
    ticker: &str,
    input: &AssetPeriodInput,
    start: NaiveDate,
    end: NaiveDate,
    end_price: Option<Decimal>,
    flows: &[CashflowEvent],
    gaps: &mut Vec<String>,
) -> Result<BTreeMap<String, Decimal>> {
    let mut prices = BTreeMap::new();
    if let Some(p) = input.start_price.filter(|p| *p > Decimal::ZERO) {
        prices.insert(start.to_string(), p);
    } else {
        gaps.push(format!("missing_start_price:{ticker}"));
    }
    for (key, &price) in &input.price_path {
        let date = parse_canonical_date(key, "price_path")?;
        ensure!(
            key == &date.to_string() && start < date && date < end && price > Decimal::ZERO,
            "{ticker}: price_path requires a positive price strictly inside the window ({key})"
        );
        prices.insert(key.clone(), price);
    }
    if let Some(p) = end_price {
        ensure!(
            prices.insert(end.to_string(), p).is_none_or(|v| v == p),
            "{ticker}: conflicting prices for {end}"
        );
    }
    let last = end.to_string();
    for cf in flows {
        if cf.date == last && end_price.is_none() {
            continue;
        }
        if let Some(&p) = input.price_at_cashflow.get(&cf.date) {
            ensure!(
                p > Decimal::ZERO && prices.insert(cf.date.clone(), p).is_none_or(|v| v == p),
                "{ticker}: invalid or conflicting price for {}",
                cf.date
            );
        }
    }
    Ok(prices)
}

fn verified_end_price(
    ticker: &str,
    input: &AssetPeriodInput,
    max_age: Option<u64>,
    eval_ms: u64,
    gaps: &mut Vec<String>,
) -> Option<Decimal> {
    let price = input.end_price.filter(|p| *p > Decimal::ZERO);
    if price.is_none() {
        gaps.push(format!("missing_end_price:{ticker}"));
    }
    let issue = match (max_age, input.end_quote_timestamp_ms) {
        _ if input.end_quote_stale => "stale_end_quote",
        (Some(_), None) => "missing_end_quote_timestamp",
        (Some(max), Some(ts)) if eval_ms.saturating_sub(ts) > max => "stale_end_quote",
        _ => return price,
    };
    gaps.push(format!("{issue}:{ticker}"));
    None
}

fn capital_totals(starting_capital: Decimal, cashflows: &[CashflowEvent]) -> (Decimal, Decimal) {
    let mut gross = starting_capital;
    let mut net = starting_capital;
    for cf in cashflows {
        if cf.amount_usd > Decimal::ZERO {
            gross += cf.amount_usd;
        }
        net += cf.amount_usd;
    }
    (gross, net)
}

/// Simple interest accrues only on unspent principal. Withdrawing interest
/// or using it for an entry never reduces lifetime earned yield.
#[derive(Default)]
struct WaitingCash {
    principal: Decimal,
    interest: Decimal,
    earned: Decimal,
}

impl WaitingCash {
    fn accrue(&mut self, from: NaiveDate, to: NaiveDate, apr: Decimal) {
        let rate = apr / Decimal::from(PCT_MULTIPLIER);
        let yield_usd = self.principal * rate * Decimal::from((to - from).num_days())
            / Decimal::from(DAYS_PER_YEAR);
        self.interest += yield_usd;
        self.earned += yield_usd;
    }

    fn balance(&self) -> Decimal {
        self.principal + self.interest
    }

    /// Return the portion of a withdrawal that must be funded by selling shares.
    fn apply(&mut self, amount: Decimal) -> Decimal {
        let principal = self.principal + amount;
        self.principal = principal.max(Decimal::ZERO);
        let interest = self.interest + principal.min(Decimal::ZERO);
        self.interest = interest.max(Decimal::ZERO);
        interest.min(Decimal::ZERO)
    }
}

fn evaluate_cash_option(
    starting_capital: Decimal,
    start_date: NaiveDate,
    end_date: NaiveDate,
    cashflows: &[CashflowEvent],
    annual_yield_pct: Decimal,
) -> OptionOutcome {
    let (gross_contributed, net_contributed) = capital_totals(starting_capital, cashflows);
    let mut cash = WaitingCash {
        principal: starting_capital,
        ..Default::default()
    };
    let mut prev_date = start_date;

    for cf in cashflows {
        let Ok(cf_date) = NaiveDate::parse_from_str(&cf.date, "%Y-%m-%d") else {
            return OptionOutcome::Incomplete {
                starting_capital_usd: starting_capital,
                gross_contributed_capital_usd: gross_contributed,
                net_contributed_capital_usd: net_contributed,
                data_gaps: vec![format!("invalid_cashflow_date:{}", cf.date)],
            };
        };
        cash.accrue(prev_date, cf_date, annual_yield_pct);
        if cash.apply(cf.amount_usd) < Decimal::ZERO {
            return OptionOutcome::Incomplete {
                starting_capital_usd: starting_capital,
                gross_contributed_capital_usd: gross_contributed,
                net_contributed_capital_usd: net_contributed,
                data_gaps: vec![format!("insufficient_cash_for_withdrawal:{}", cf.date)],
            };
        }
        prev_date = cf_date;
    }
    cash.accrue(prev_date, end_date, annual_yield_pct);
    let ending_value_usd = cash.balance().round_dp(4);
    let cash_yield_earned_usd = cash.earned.round_dp(4);
    let net_gain_usd = (ending_value_usd - net_contributed).round_dp(4);
    let total_return_pct = if gross_contributed > Decimal::ZERO {
        (net_gain_usd * Decimal::from(PCT_MULTIPLIER) / gross_contributed).round_dp(4)
    } else {
        Decimal::ZERO
    };

    OptionOutcome::Complete {
        starting_capital_usd: starting_capital,
        gross_contributed_capital_usd: gross_contributed,
        net_contributed_capital_usd: net_contributed,
        shares_held: None,
        fees_paid_usd: Decimal::ZERO,
        dividends_received_usd: Decimal::ZERO,
        cash_yield_earned_usd,
        ending_value_usd,
        net_gain_usd,
        total_return_pct,
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_equity_option(
    ticker: &str,
    starting_capital: Decimal,
    start_date: NaiveDate,
    end_date: NaiveDate,
    cashflows: &[CashflowEvent],
    asset_input: Option<&AssetPeriodInput>,
    max_quote_age_ms: Option<u64>,
    eval_ms: u64,
    plan: Option<(&PlanExecution, Decimal)>,
) -> Result<OptionOutcome> {
    let (gross_contributed, net_contributed) = capital_totals(starting_capital, cashflows);
    let Some(inp) = asset_input else {
        return Ok(OptionOutcome::Incomplete {
            starting_capital_usd: starting_capital,
            gross_contributed_capital_usd: gross_contributed,
            net_contributed_capital_usd: net_contributed,
            data_gaps: vec![format!("missing_asset_input:{ticker}")],
        });
    };

    let max_bps = Decimal::from(BPS_DIVISOR);
    ensure!(
        inp.entry_fee_bps >= Decimal::ZERO && inp.entry_fee_bps <= max_bps,
        "{ticker}: entry_fee_bps must be in 0..=10000, got {}",
        inp.entry_fee_bps
    );
    ensure!(
        inp.exit_fee_bps >= Decimal::ZERO && inp.exit_fee_bps <= max_bps,
        "{ticker}: exit_fee_bps must be in 0..=10000, got {}",
        inp.exit_fee_bps
    );
    ensure!(
        inp.entry_fee_flat_usd >= Decimal::ZERO && inp.exit_fee_flat_usd >= Decimal::ZERO,
        "{ticker}: flat fees must be non-negative"
    );
    if let Some(div) = inp.dividends_per_share {
        ensure!(
            div >= Decimal::ZERO,
            "{ticker}: dividends_per_share must be non-negative, got {div}"
        );
    }
    let mut dated_dividends: Vec<(NaiveDate, usize, Decimal)> =
        Vec::with_capacity(inp.dividend_events.len());
    for (idx, ev) in inp.dividend_events.iter().enumerate() {
        let d = parse_canonical_date(&ev.ex_date, "dividend_events.ex_date")?;
        ensure!(
            d >= start_date && d <= end_date,
            "{ticker}: dividend ex_date {} must be within [{}..={}]",
            ev.ex_date,
            start_date.format("%Y-%m-%d"),
            end_date.format("%Y-%m-%d")
        );
        ensure!(
            ev.amount_per_share >= Decimal::ZERO,
            "{ticker}: dividend amount_per_share on {} must be non-negative, got {}",
            ev.ex_date,
            ev.amount_per_share
        );
        dated_dividends.push((d, idx, ev.amount_per_share));
    }
    dated_dividends.sort_by_key(|(d, idx, _)| (*d, *idx));
    if !dated_dividends.is_empty() {
        ensure!(
            inp.dividends_per_share.is_none_or(|d| d.is_zero()),
            "{ticker}: specify either dividend_events or non-zero dividends_per_share, not both"
        );
    }

    let mut data_gaps = Vec::new();
    let mut waiting = WaitingCash::default();
    let mut orders = Vec::new();
    let mut entry_capital = starting_capital;
    let mut entry_date = start_date;
    let mut entry_price = inp.start_price;
    let mut prices = &inp.price_at_cashflow;
    if let Some((execution, apr)) = plan {
        let PlanExecutionStatus::Triggered {
            trigger_date,
            trigger_price,
        } = &execution.status
        else {
            bail!("plan requires a verified trigger");
        };
        entry_date = parse_canonical_date(trigger_date, "trigger_date")?;
        entry_price = Some(*trigger_price);
        prices = &execution.observations;
        let limit = execution.willing_price.context("missing willing price")?;
        // Merge shared flows with observed dates. Cash waits until the first
        // eligible observation, including for subsequent contributions.
        waiting.principal = starting_capital;
        let mut prev = start_date;
        let mut pending = cashflows.iter().peekable();
        for (date, &price) in prices {
            let day = parse_canonical_date(date, "observation")?;
            while let Some(cf) = pending.next_if(|cf| cf.date <= *date) {
                let cf_date = parse_canonical_date(&cf.date, "cashflow.date")?;
                waiting.accrue(prev, cf_date, apr);
                prev = cf_date;
                let deficit = waiting.apply(cf.amount_usd);
                if deficit < Decimal::ZERO {
                    if cf_date <= entry_date {
                        data_gaps.push(format!("insufficient_cash_for_withdrawal:{}", cf.date));
                    } else {
                        orders.push(CashflowEvent {
                            amount_usd: deficit,
                            ..cf.clone()
                        });
                    }
                }
            }
            if price <= limit || day == end_date {
                waiting.accrue(prev, day, apr);
                prev = day;
                if price <= limit {
                    let amount = waiting.balance();
                    waiting.apply(-amount);
                    if day == entry_date {
                        entry_capital = amount;
                    } else if amount > Decimal::ZERO {
                        orders.push(CashflowEvent {
                            date: date.clone(),
                            amount_usd: amount,
                            note: None,
                        });
                    }
                }
            }
        }
    }
    let start_price = entry_price.filter(|p| *p > Decimal::ZERO);
    if start_price.is_none() {
        data_gaps.push(format!("missing_start_price:{ticker}"));
    }
    let end_price = verified_end_price(ticker, inp, max_quote_age_ms, eval_ms, &mut data_gaps);
    let aggregate_dps = if !dated_dividends.is_empty() {
        Some(Decimal::ZERO)
    } else {
        match inp.dividends_per_share {
            Some(d) if (!cashflows.is_empty() || entry_date > start_date) && d > Decimal::ZERO => {
                data_gaps.push(format!("missing_dated_dividend_schedule:{ticker}"));
                None
            }
            Some(d) => Some(d),
            None => {
                data_gaps.push(format!("missing_dividend_data:{ticker}"));
                None
            }
        }
    };
    let cashflows = if plan.is_some() {
        dated_dividends.retain(|(day, _, _)| *day > entry_date);
        orders.as_slice()
    } else {
        cashflows
    };
    for cf in cashflows {
        let ok = prices.get(&cf.date).is_some_and(|p| *p > Decimal::ZERO);
        if !ok {
            data_gaps.push(format!("missing_cashflow_price:{ticker}:{}", cf.date));
        }
    }

    if !data_gaps.is_empty() {
        return Ok(OptionOutcome::Incomplete {
            starting_capital_usd: starting_capital,
            gross_contributed_capital_usd: gross_contributed,
            net_contributed_capital_usd: net_contributed,
            data_gaps,
        });
    }

    let (Some(sp), Some(ep), Some(dps)) = (start_price, end_price, aggregate_dps) else {
        return Ok(OptionOutcome::Incomplete {
            starting_capital_usd: starting_capital,
            gross_contributed_capital_usd: gross_contributed,
            net_contributed_capital_usd: net_contributed,
            data_gaps: vec![format!("missing_required_inputs:{ticker}")],
        });
    };

    let bps_div = Decimal::from(BPS_DIVISOR);
    let mut shares = Decimal::ZERO;
    let mut total_fees = Decimal::ZERO;
    // A withdrawal can exhaust waiting cash before the first hit. Later orders still apply.
    if entry_capital > Decimal::ZERO {
        let init_fee = (entry_capital * inp.entry_fee_bps / bps_div) + inp.entry_fee_flat_usd;
        if init_fee >= entry_capital {
            return Ok(OptionOutcome::Incomplete {
                starting_capital_usd: starting_capital,
                gross_contributed_capital_usd: gross_contributed,
                net_contributed_capital_usd: net_contributed,
                data_gaps: vec![format!("entry_fee_exceeds_capital:{ticker}")],
            });
        }
        shares = (entry_capital - init_fee) / sp;
        total_fees = init_fee;
    }
    let mut lifetime_dividends_received = Decimal::ZERO;
    let mut available_dividend_cash = Decimal::ZERO;
    let mut div_idx = 0usize;

    for cf in cashflows {
        let cf_date = parse_canonical_date(&cf.date, "cashflow.date")?;
        // Credit all distributions with ex_date <= cf_date before mutating shares on cf_date.
        while div_idx < dated_dividends.len() && dated_dividends[div_idx].0 <= cf_date {
            let div_cash = shares * dated_dividends[div_idx].2;
            lifetime_dividends_received += div_cash;
            available_dividend_cash += div_cash;
            div_idx += 1;
        }
        let Some(&cf_price) = prices.get(&cf.date) else {
            return Ok(OptionOutcome::Incomplete {
                starting_capital_usd: starting_capital,
                gross_contributed_capital_usd: gross_contributed,
                net_contributed_capital_usd: net_contributed,
                data_gaps: vec![format!("missing_cashflow_price:{ticker}:{}", cf.date)],
            });
        };
        if cf.amount_usd > Decimal::ZERO {
            let cf_fee = (cf.amount_usd * inp.entry_fee_bps / bps_div) + inp.entry_fee_flat_usd;
            if cf_fee >= cf.amount_usd {
                return Ok(OptionOutcome::Incomplete {
                    starting_capital_usd: starting_capital,
                    gross_contributed_capital_usd: gross_contributed,
                    net_contributed_capital_usd: net_contributed,
                    data_gaps: vec![format!(
                        "cashflow_fee_exceeds_contribution:{ticker}:{}",
                        cf.date
                    )],
                });
            }
            shares += (cf.amount_usd - cf_fee) / cf_price;
            total_fees += cf_fee;
        } else {
            let withdraw_abs = cf.amount_usd.abs();
            // Consume unspent credited dividend cash before selling shares.
            let from_div = available_dividend_cash.min(withdraw_abs);
            available_dividend_cash -= from_div;
            let remaining_withdraw = withdraw_abs - from_div;
            if remaining_withdraw > Decimal::ZERO {
                let exit_rate = inp.exit_fee_bps / bps_div;
                if exit_rate >= Decimal::ONE {
                    return Ok(OptionOutcome::Incomplete {
                        starting_capital_usd: starting_capital,
                        gross_contributed_capital_usd: gross_contributed,
                        net_contributed_capital_usd: net_contributed,
                        data_gaps: vec![format!("withdrawal_fee_infeasible:{ticker}:{}", cf.date)],
                    });
                }
                let gross_proceeds =
                    (remaining_withdraw + inp.exit_fee_flat_usd) / (Decimal::ONE - exit_rate);
                let cf_fee = gross_proceeds - remaining_withdraw;
                let shares_needed = gross_proceeds / cf_price;
                if shares_needed > shares {
                    return Ok(OptionOutcome::Incomplete {
                        starting_capital_usd: starting_capital,
                        gross_contributed_capital_usd: gross_contributed,
                        net_contributed_capital_usd: net_contributed,
                        data_gaps: vec![format!(
                            "insufficient_shares_for_withdrawal:{ticker}:{}",
                            cf.date
                        )],
                    });
                }
                shares -= shares_needed;
                total_fees += cf_fee;
            }
        }
    }

    while div_idx < dated_dividends.len() {
        let div_cash = shares * dated_dividends[div_idx].2;
        lifetime_dividends_received += div_cash;
        available_dividend_cash += div_cash;
        div_idx += 1;
    }
    if dated_dividends.is_empty() {
        let div_cash = shares * dps;
        lifetime_dividends_received += div_cash;
        available_dividend_cash += div_cash;
    }
    let gross_equity_value = shares * ep;
    let exit_fee = if shares > Decimal::ZERO {
        (gross_equity_value * inp.exit_fee_bps / bps_div) + inp.exit_fee_flat_usd
    } else {
        Decimal::ZERO
    };
    total_fees += exit_fee;

    let ending_value_usd =
        (gross_equity_value + available_dividend_cash + waiting.balance() - exit_fee).round_dp(4);
    let fees_paid_usd = total_fees.round_dp(4);
    let dividends_received_usd = lifetime_dividends_received.round_dp(4);
    let net_gain_usd = (ending_value_usd - net_contributed).round_dp(4);
    let total_return_pct = if gross_contributed > Decimal::ZERO {
        (net_gain_usd * Decimal::from(PCT_MULTIPLIER) / gross_contributed).round_dp(4)
    } else {
        Decimal::ZERO
    };

    Ok(OptionOutcome::Complete {
        starting_capital_usd: starting_capital,
        gross_contributed_capital_usd: gross_contributed,
        net_contributed_capital_usd: net_contributed,
        shares_held: Some(shares.round_dp(6)),
        fees_paid_usd,
        dividends_received_usd,
        cash_yield_earned_usd: waiting.earned.round_dp(4),
        ending_value_usd,
        net_gain_usd,
        total_return_pct,
    })
}

fn ending_value_money(outcome: &OptionOutcome) -> Option<Money> {
    match outcome {
        OptionOutcome::Complete {
            ending_value_usd, ..
        } => Some(Money::new(*ending_value_usd, Currency::usd())),
        OptionOutcome::Incomplete { .. } => None,
    }
}

/// Computes a currency-safe opportunity-cost difference (`lhs - rhs`) rounded to 4 decimal places.
pub fn checked_opportunity_cost_diff(lhs: &Money, rhs: &Money) -> Result<Money, DomainTypeError> {
    let diff = lhs.checked_sub(rhs)?;
    Ok(Money::new(
        diff.amount().round_dp(4),
        diff.currency().clone(),
    ))
}

fn build_opportunity_cost_summary(
    cash: &OptionOutcome,
    plan_a: &OptionOutcome,
    alt_b: &OptionOutcome,
    bench: &OptionOutcome,
) -> OpportunityCostSummary {
    let diff = |lhs: &OptionOutcome, rhs: &OptionOutcome| -> Option<Decimal> {
        let lhs_m = ending_value_money(lhs)?;
        let rhs_m = ending_value_money(rhs)?;
        checked_opportunity_cost_diff(&lhs_m, &rhs_m)
            .ok()
            .map(|m| m.amount())
    };
    OpportunityCostSummary {
        plan_a_minus_cash_usd: diff(plan_a, cash),
        alt_b_minus_cash_usd: diff(alt_b, cash),
        alt_b_minus_plan_a_usd: diff(alt_b, plan_a),
        plan_a_minus_benchmark_usd: diff(plan_a, bench),
        alt_b_minus_benchmark_usd: diff(alt_b, bench),
    }
}

#[cfg(test)]
#[path = "capital_compare_tests.rs"]
mod tests;

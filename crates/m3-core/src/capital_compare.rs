#![deny(clippy::float_arithmetic)]

//! P7 deterministic 4-way opportunity-cost comparison engine (`m3-core::capital_compare`).
//!
//! Compares four strictly mutually exclusive deployments of the exact same capital amount,
//! start date, end date, and optional cashflow schedule using pure `rust_decimal::Decimal`:
//! 1. [`CapitalOptionKind::HoldCash`] — hold cash with explicit risk-free yield (or 0%) and zero fees.
//! 2. [`CapitalOptionKind::OriginalPlanA`] — active confirmed `HumanDirect` understanding + bound
//!    [`ValuationPlanVersion`](crate::valuation_plan::ValuationPlanVersion).
//! 3. [`CapitalOptionKind::AlternativeCompanyB`] — active confirmed `HumanDirect` understanding
//!    (unconfirmed, revoked, `NotYet`, or `No` companies are rejected fail-closed).
//! 4. [`CapitalOptionKind::BroadIndexBenchmark`] — fixed broad-index ETF reference (e.g. `SPY` /
//!    `VOO`), strictly `allocation_eligible = false` (yardstick only, never grants investability).
//!
//! All calculations are 100% read-only: this module never mutates cash balance, positions,
//! decision journal, or watchlist.

use crate::domain_types::Ticker;
use crate::store::{WorkspacePaths, now_ms};
use crate::understanding::{self, CompanyUnderstandingRecord, UnderstandingVersion};
use crate::valuation_plan::{
    self, PlanQuote, PlanValidityReason, ValuationPlanVersion, evaluate_plan_status,
};
use anyhow::{Context, Result, bail, ensure};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Schema version for [`CapitalCompareReport`].
pub const CAPITAL_COMPARE_SCHEMA_VERSION: u32 = 1;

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

/// Market and friction inputs for one equity/ETF alternative over `[start_date, end_date]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetPeriodInput {
    #[serde(default)]
    pub start_price: Option<Decimal>,
    #[serde(default)]
    pub end_price: Option<Decimal>,
    /// Execution prices for dates referenced in [`CapitalCompareInputFile::cashflows`].
    #[serde(default)]
    pub price_at_cashflow: BTreeMap<String, Decimal>,
    /// Total cash dividends per share over `[start_date, end_date]`.
    /// `None` is treated as an explicit data gap (`missing_dividend_data`); pass `Some(0)` when
    /// zero dividends were verified.
    #[serde(default)]
    pub dividends_per_share: Option<Decimal>,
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

    // Fail-closed gate 1: Original Plan A must have active confirmed HumanDirect understanding
    // AND a ValuationPlanVersion bound to that active judgment version.
    let (u_a_record, u_a_ver) =
        require_confirmed_owner_understanding(paths, plan_a.as_str(), "plan_a")?;
    let plan_a_ver = require_bound_valuation_plan(paths, plan_a.as_str(), u_a_ver.version)?;

    // Fail-closed gate 2: Alternative Company B must also have active confirmed HumanDirect
    // understanding (`Confirmed + HumanDirect + Understood + Yes`).
    let (_u_b_record, u_b_ver) =
        require_confirmed_owner_understanding(paths, alt_b.as_str(), "alt_b")?;

    // Evaluate Plan A's valuation plan status against its fresh end price (or Missing if gap/stale).
    let plan_a_input = normalized_assets.get(plan_a.as_str());
    let plan_a_quote = match plan_a_input {
        Some(inp) if !is_end_quote_stale(inp, request.inputs.max_quote_age_ms, eval_ms) => inp
            .end_price
            .filter(|p| *p > Decimal::ZERO)
            .map(PlanQuote::Current)
            .unwrap_or(PlanQuote::Missing),
        _ => PlanQuote::Missing,
    };
    let plan_a_status =
        evaluate_plan_status(&plan_a_ver, Some(&u_a_record), &plan_a_quote, eval_ms)?;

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
        source_note: request.inputs.cash.source_note.clone(),
        outcome: cash_outcome,
    };

    // Option 2: Original Plan A
    let plan_a_outcome = evaluate_equity_option(
        plan_a.as_str(),
        request.capital_amount_usd,
        &sorted_cashflows,
        plan_a_input,
        request.inputs.max_quote_age_ms,
        eval_ms,
    )?;
    let plan_a_result = CapitalCompareOptionResult {
        kind: CapitalOptionKind::OriginalPlanA,
        ticker: Some(plan_a.as_str().to_owned()),
        label: format!("Original Plan A ({})", plan_a.as_str()),
        allocation_eligible: true,
        eligibility_note: format!(
            "Verified active confirmed understanding v{} bound to valuation plan v{}.",
            u_a_ver.version, plan_a_ver.version
        ),
        judgment_version: Some(u_a_ver.version),
        evidence_snapshot_id: u_a_ver.evidence_snapshot_id.clone(),
        plan_version: Some(plan_a_ver.version),
        plan_validity_reason: Some(plan_a_status.validity_reason),
        plan_investment_eligible: Some(plan_a_status.investment_eligible),
        source_note: plan_a_input.and_then(|i| i.source_note.clone()),
        outcome: plan_a_outcome,
    };

    // Option 3: Alternative Company B
    let alt_b_input = normalized_assets.get(alt_b.as_str());
    let alt_b_outcome = evaluate_equity_option(
        alt_b.as_str(),
        request.capital_amount_usd,
        &sorted_cashflows,
        alt_b_input,
        request.inputs.max_quote_age_ms,
        eval_ms,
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
        source_note: alt_b_input.and_then(|i| i.source_note.clone()),
        outcome: alt_b_outcome,
    };

    // Option 4: Fixed Broad-Index ETF Benchmark (NEVER allocation-eligible)
    let bench_input = normalized_assets.get(benchmark.as_str());
    let bench_outcome = evaluate_equity_option(
        benchmark.as_str(),
        request.capital_amount_usd,
        &sorted_cashflows,
        bench_input,
        request.inputs.max_quote_age_ms,
        eval_ms,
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

fn require_confirmed_owner_understanding(
    paths: &WorkspacePaths,
    ticker: &str,
    role: &str,
) -> Result<(CompanyUnderstandingRecord, UnderstandingVersion)> {
    let record = understanding::load_understanding(paths, ticker)?.with_context(|| {
        format!(
            "{role} ({ticker}) is not eligible for capital comparison: no understanding record exists"
        )
    })?;
    if !understanding::is_owner_eligible(&record) {
        let detail = record
            .history
            .last()
            .map(|v| {
                format!(
                    "latest v{} is status={:?}, origin={:?}, understanding={:?}, willing_to_own={:?}",
                    v.version, v.status, v.origin, v.understanding, v.willing_to_own
                )
            })
            .unwrap_or_else(|| "no confirmed understanding history exists".to_owned());
        bail!(
            "{role} ({ticker}) is not eligible for capital comparison: requires active Confirmed + HumanDirect + Understood + Yes understanding ({detail})"
        );
    }
    let latest =
        record.history.last().cloned().with_context(|| {
            format!("{role} ({ticker}) missing confirmed understanding version")
        })?;
    Ok((record, latest))
}

fn require_bound_valuation_plan(
    paths: &WorkspacePaths,
    ticker: &str,
    active_judgment_version: u64,
) -> Result<ValuationPlanVersion> {
    let history = valuation_plan::load_valuation_history(paths, ticker)?.with_context(|| {
        format!(
            "plan_a ({ticker}) has no saved valuation plan; save a ValuationPlanVersion bound to understanding v{active_judgment_version} first"
        )
    })?;
    let latest = history.versions.last().cloned().with_context(|| {
        format!(
            "plan_a ({ticker}) has no saved valuation plan; save a ValuationPlanVersion bound to understanding v{active_judgment_version} first"
        )
    })?;
    ensure!(
        latest.waiting_plan.linked_judgment_version == Some(active_judgment_version),
        "plan_a ({ticker}) valuation plan v{} is linked to judgment {:?}, expected active confirmed understanding v{active_judgment_version}",
        latest.version,
        latest.waiting_plan.linked_judgment_version
    );
    Ok(latest)
}

fn is_end_quote_stale(
    input: &AssetPeriodInput,
    max_quote_age_ms: Option<u64>,
    eval_ms: u64,
) -> bool {
    if input.end_quote_stale {
        return true;
    }
    if let Some(max_age) = max_quote_age_ms {
        match input.end_quote_timestamp_ms {
            None => return true,
            Some(ts) => {
                if eval_ms.saturating_sub(ts) > max_age {
                    return true;
                }
            }
        }
    }
    false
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

fn evaluate_cash_option(
    starting_capital: Decimal,
    start_date: NaiveDate,
    end_date: NaiveDate,
    cashflows: &[CashflowEvent],
    annual_yield_pct: Decimal,
) -> OptionOutcome {
    let (gross_contributed, net_contributed) = capital_totals(starting_capital, cashflows);
    let yield_rate = annual_yield_pct / Decimal::from(PCT_MULTIPLIER);
    let days_per_year = Decimal::from(DAYS_PER_YEAR);

    let mut balance = starting_capital;
    let mut total_yield = Decimal::ZERO;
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
        let elapsed_days = (cf_date - prev_date).num_days().max(0);
        let segment_yield = balance * yield_rate * Decimal::from(elapsed_days) / days_per_year;
        total_yield += segment_yield;
        balance += segment_yield + cf.amount_usd;
        if balance < Decimal::ZERO {
            return OptionOutcome::Incomplete {
                starting_capital_usd: starting_capital,
                gross_contributed_capital_usd: gross_contributed,
                net_contributed_capital_usd: net_contributed,
                data_gaps: vec![format!("insufficient_cash_for_withdrawal:{}", cf.date)],
            };
        }
        prev_date = cf_date;
    }

    let tail_days = (end_date - prev_date).num_days().max(0);
    let tail_yield = balance * yield_rate * Decimal::from(tail_days) / days_per_year;
    total_yield += tail_yield;
    balance += tail_yield;

    let ending_value_usd = balance.round_dp(4);
    let cash_yield_earned_usd = total_yield.round_dp(4);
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

fn evaluate_equity_option(
    ticker: &str,
    starting_capital: Decimal,
    cashflows: &[CashflowEvent],
    asset_input: Option<&AssetPeriodInput>,
    max_quote_age_ms: Option<u64>,
    eval_ms: u64,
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

    let mut data_gaps = Vec::new();
    let start_price = match inp.start_price {
        Some(p) if p > Decimal::ZERO => Some(p),
        _ => {
            data_gaps.push(format!("missing_start_price:{ticker}"));
            None
        }
    };
    let end_price = match inp.end_price {
        Some(p) if p > Decimal::ZERO => Some(p),
        _ => {
            data_gaps.push(format!("missing_end_price:{ticker}"));
            None
        }
    };
    let dividends_per_share = match inp.dividends_per_share {
        Some(d) => Some(d),
        None => {
            data_gaps.push(format!("missing_dividend_data:{ticker}"));
            None
        }
    };
    if inp.end_quote_stale {
        data_gaps.push(format!("stale_end_quote:{ticker}"));
    } else if let Some(max_age) = max_quote_age_ms {
        match inp.end_quote_timestamp_ms {
            None => data_gaps.push(format!("missing_end_quote_timestamp:{ticker}")),
            Some(ts) if eval_ms.saturating_sub(ts) > max_age => {
                data_gaps.push(format!("stale_end_quote:{ticker}"));
            }
            Some(_) => {}
        }
    }
    for cf in cashflows {
        let ok = inp
            .price_at_cashflow
            .get(&cf.date)
            .is_some_and(|p| *p > Decimal::ZERO);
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

    let (Some(sp), Some(ep), Some(dps)) = (start_price, end_price, dividends_per_share) else {
        return Ok(OptionOutcome::Incomplete {
            starting_capital_usd: starting_capital,
            gross_contributed_capital_usd: gross_contributed,
            net_contributed_capital_usd: net_contributed,
            data_gaps: vec![format!("missing_required_inputs:{ticker}")],
        });
    };

    let bps_div = Decimal::from(BPS_DIVISOR);
    let init_fee = (starting_capital * inp.entry_fee_bps / bps_div) + inp.entry_fee_flat_usd;
    if init_fee >= starting_capital {
        return Ok(OptionOutcome::Incomplete {
            starting_capital_usd: starting_capital,
            gross_contributed_capital_usd: gross_contributed,
            net_contributed_capital_usd: net_contributed,
            data_gaps: vec![format!("entry_fee_exceeds_capital:{ticker}")],
        });
    }
    let mut shares = (starting_capital - init_fee) / sp;
    let mut total_fees = init_fee;

    for cf in cashflows {
        let Some(&cf_price) = inp.price_at_cashflow.get(&cf.date) else {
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
            let cf_fee = (withdraw_abs * inp.exit_fee_bps / bps_div) + inp.exit_fee_flat_usd;
            let shares_needed = (withdraw_abs + cf_fee) / cf_price;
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

    let gross_equity_value = shares * ep;
    let dividends_received = shares * dps;
    let exit_fee = (gross_equity_value * inp.exit_fee_bps / bps_div) + inp.exit_fee_flat_usd;
    total_fees += exit_fee;

    let ending_value_usd = (gross_equity_value + dividends_received - exit_fee).round_dp(4);
    let fees_paid_usd = total_fees.round_dp(4);
    let dividends_received_usd = dividends_received.round_dp(4);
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
        cash_yield_earned_usd: Decimal::ZERO,
        ending_value_usd,
        net_gain_usd,
        total_return_pct,
    })
}

fn ending_value(outcome: &OptionOutcome) -> Option<Decimal> {
    match outcome {
        OptionOutcome::Complete {
            ending_value_usd, ..
        } => Some(*ending_value_usd),
        OptionOutcome::Incomplete { .. } => None,
    }
}

fn build_opportunity_cost_summary(
    cash: &OptionOutcome,
    plan_a: &OptionOutcome,
    alt_b: &OptionOutcome,
    bench: &OptionOutcome,
) -> OpportunityCostSummary {
    let diff = |lhs: &OptionOutcome, rhs: &OptionOutcome| -> Option<Decimal> {
        Some((ending_value(lhs)? - ending_value(rhs)?).round_dp(4))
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
mod tests {
    use super::*;
    use crate::understanding::{
        ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
        UnderstandingLevel, confirm_understanding, revoke_understanding,
    };
    use crate::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput, save_valuation_plan,
    };
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static CMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = CMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-capital-cmp-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    fn sample_notes() -> SixQuestionNotes {
        SixQuestionNotes {
            how_it_makes_money: "Membership renewals and wholesale scale".to_owned(),
            why_customers_stay: "Low markup trust".to_owned(),
            why_competitors_cant_replace: "Warehouse scale + buying power".to_owned(),
            where_cash_goes: "New clubs and special dividends".to_owned(),
            management_trust: "Long-tenured disciplined operators".to_owned(),
            missing_knowledge: Some("International saturation risk".to_owned()),
            ..SixQuestionNotes::default()
        }
    }

    fn seed_confirmed_company(
        paths: &WorkspacePaths,
        ticker: &str,
        snapshot_id: Option<&str>,
    ) -> Result<u64> {
        let rec = confirm_understanding(
            paths,
            &ConfirmUnderstandingRequest {
                ticker: ticker.to_owned(),
                expected_version: 0,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: sample_notes(),
                origin: JudgmentOrigin::HumanDirect,
                evidence_snapshot_id: snapshot_id.map(str::to_owned),
                change_summary: "Confirmed for capital comparison test".to_owned(),
            },
        )?;
        Ok(rec.current_version)
    }

    fn seed_bound_plan(paths: &WorkspacePaths, ticker: &str, judgment_version: u64) -> Result<u64> {
        let ver = save_valuation_plan(
            paths,
            &SaveValuationPlanRequest {
                ticker: ticker.to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(Decimal::from(5)),
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "FY2025 10-K".to_owned(),
                    maintenance_capex_note: None,
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(100)),
                    alert_price: Some(Decimal::from(105)),
                    waiting_reason: "Margin of safety".to_owned(),
                    linked_judgment_version: Some(judgment_version),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;
        Ok(ver.version)
    }

    fn asset_input(start: i64, end: i64, div: i64, fee_bps: i64) -> AssetPeriodInput {
        AssetPeriodInput {
            start_price: Some(Decimal::from(start)),
            end_price: Some(Decimal::from(end)),
            price_at_cashflow: BTreeMap::new(),
            dividends_per_share: Some(Decimal::from(div)),
            entry_fee_bps: Decimal::from(fee_bps),
            entry_fee_flat_usd: Decimal::ZERO,
            exit_fee_bps: Decimal::from(fee_bps),
            exit_fee_flat_usd: Decimal::ZERO,
            end_quote_stale: false,
            end_quote_timestamp_ms: Some(1_767_225_600_000),
            source_note: Some("test fixture".to_owned()),
        }
    }

    fn seed_evidence_snapshot(paths: &WorkspacePaths, ticker: &str) -> Result<String> {
        let report: crate::model::MungerReport = serde_json::from_value(serde_json::json!({
            "schema_version": crate::calculator::REPORT_SCHEMA_VERSION,
            "computed_at_ms": now_ms(),
            "ticker": ticker,
            "name": format!("{ticker} Corp"),
            "bucket": "core",
            "source": "sec_edgar",
            "currency": "USD",
            "circle": "Quality",
            "assumptions": {
                "multiple_low": "12",
                "multiple_high": "18",
                "target_return_pct": "15",
                "expected_growth_pct": "8"
            },
            "annual_rows": [],
            "warnings": [],
            "status": "wait",
            "provenance_summary": [],
        }))?;
        let snap = crate::evidence_snapshot::capture_evidence_snapshot(paths, &report)?;
        Ok(snap.snapshot_id)
    }

    #[test]
    fn four_way_comparison_applies_identical_capital_cashflows_fees_dividends_and_stays_read_only()
    -> Result<()> {
        let paths = temp_ws("four-way-complete");
        let snap_a = seed_evidence_snapshot(&paths, "COST")?;
        let snap_b = seed_evidence_snapshot(&paths, "BRK.B")?;
        let jv_a = seed_confirmed_company(&paths, "COST", Some(&snap_a))?;
        let pv_a = seed_bound_plan(&paths, "COST", jv_a)?;
        let jv_b = seed_confirmed_company(&paths, "BRK.B", Some(&snap_b))?;

        let journal_before = fs::read(paths.journal_path()).ok();
        let watchlist_before = fs::read(paths.watchlist_path()).ok();

        let mut cost_in = asset_input(100, 120, 4, 10); // 10 bps entry/exit
        cost_in
            .price_at_cashflow
            .insert("2025-07-01".to_owned(), Decimal::from(110));
        let mut brk_in = asset_input(200, 250, 0, 10);
        brk_in
            .price_at_cashflow
            .insert("2025-07-01".to_owned(), Decimal::from(220));
        let mut spy_in = asset_input(500, 550, 6, 5);
        spy_in
            .price_at_cashflow
            .insert("2025-07-01".to_owned(), Decimal::from(525));

        let mut assets = BTreeMap::new();
        assets.insert("COST".to_owned(), cost_in);
        assets.insert("BRK.B".to_owned(), brk_in);
        assets.insert("SPY".to_owned(), spy_in);

        let report = compare_four_way_capital(
            &paths,
            &CapitalCompareRequest {
                capital_amount_usd: Decimal::from(10_000),
                start_date: "2025-01-01".to_owned(),
                end_date: "2026-01-01".to_owned(),
                plan_a_ticker: "COST".to_owned(),
                alt_b_ticker: "BRK.B".to_owned(),
                benchmark_ticker: "SPY".to_owned(),
                inputs: CapitalCompareInputFile {
                    cash: CashOptionInput {
                        annual_yield_pct: Decimal::from(4),
                        source_note: Some("T-bill 4%".to_owned()),
                    },
                    assets,
                    cashflows: vec![CashflowEvent {
                        date: "2025-07-01".to_owned(),
                        amount_usd: Decimal::from(2_000),
                        note: Some("Mid-year contribution".to_owned()),
                    }],
                    max_quote_age_ms: Some(86_400_000),
                    as_of_ms: Some(1_767_225_600_000),
                },
            },
        )?;

        assert!(report.mutually_exclusive);
        assert!(report.read_only_verified);
        assert!(report.combined_return_prohibited);
        assert_eq!(report.options.len(), 4);

        // Every option starts with the exact same 10,000 + 2,000 = 12,000 contributed capital.
        for opt in &report.options {
            match &opt.outcome {
                OptionOutcome::Complete {
                    starting_capital_usd,
                    gross_contributed_capital_usd,
                    net_contributed_capital_usd,
                    ending_value_usd,
                    ..
                } => {
                    assert_eq!(*starting_capital_usd, Decimal::from(10_000));
                    assert_eq!(*gross_contributed_capital_usd, Decimal::from(12_000));
                    assert_eq!(*net_contributed_capital_usd, Decimal::from(12_000));
                    assert!(*ending_value_usd > Decimal::from(12_000));
                }
                OptionOutcome::Incomplete { data_gaps, .. } => {
                    bail!(
                        "unexpected incomplete option {:?}: {:?}",
                        opt.kind,
                        data_gaps
                    );
                }
            }
        }

        // Plan A carries bound plan version + snapshot + explicit fees & dividends.
        let plan_a = &report.options[1];
        assert_eq!(plan_a.kind, CapitalOptionKind::OriginalPlanA);
        assert!(plan_a.allocation_eligible);
        assert_eq!(plan_a.judgment_version, Some(jv_a));
        assert_eq!(plan_a.plan_version, Some(pv_a));
        assert_eq!(
            plan_a.evidence_snapshot_id.as_deref(),
            Some(snap_a.as_str())
        );
        if let OptionOutcome::Complete {
            fees_paid_usd,
            dividends_received_usd,
            ..
        } = &plan_a.outcome
        {
            assert!(
                *fees_paid_usd > Decimal::ZERO,
                "fees must be accounted separately"
            );
            assert!(
                *dividends_received_usd > Decimal::ZERO,
                "dividends must be accounted separately"
            );
        }

        // Company B carries confirmed understanding version + snapshot.
        let alt_b = &report.options[2];
        assert_eq!(alt_b.kind, CapitalOptionKind::AlternativeCompanyB);
        assert!(alt_b.allocation_eligible);
        assert_eq!(alt_b.judgment_version, Some(jv_b));
        assert_eq!(alt_b.evidence_snapshot_id.as_deref(), Some(snap_b.as_str()));

        // Benchmark is strictly NOT allocation-eligible.
        let bench = &report.options[3];
        assert_eq!(bench.kind, CapitalOptionKind::BroadIndexBenchmark);
        assert!(!bench.allocation_eligible);

        // Opportunity cost summary computes pairwise differences (never stacked sums).
        assert!(
            report
                .opportunity_cost_summary
                .plan_a_minus_cash_usd
                .is_some()
        );
        assert!(
            report
                .opportunity_cost_summary
                .alt_b_minus_plan_a_usd
                .is_some()
        );
        assert!(
            report
                .opportunity_cost_summary
                .plan_a_minus_benchmark_usd
                .is_some()
        );

        // Strict read-only invariant: journal and watchlist files are completely untouched.
        assert_eq!(fs::read(paths.journal_path()).ok(), journal_before);
        assert_eq!(fs::read(paths.watchlist_path()).ok(), watchlist_before);

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn rejects_unconfirmed_or_revoked_company_a_or_b() -> Result<()> {
        let paths = temp_ws("reject-unconfirmed");
        let jv_a = seed_confirmed_company(&paths, "COST", None)?;
        let _ = seed_bound_plan(&paths, "COST", jv_a)?;

        // Company B has NO confirmed understanding -> must fail closed.
        let mut assets = BTreeMap::new();
        assets.insert("COST".to_owned(), asset_input(100, 110, 1, 0));
        assets.insert("MSFT".to_owned(), asset_input(300, 330, 2, 0));
        assets.insert("SPY".to_owned(), asset_input(500, 520, 5, 0));

        let req = CapitalCompareRequest {
            capital_amount_usd: Decimal::from(5_000),
            start_date: "2025-01-01".to_owned(),
            end_date: "2025-12-31".to_owned(),
            plan_a_ticker: "COST".to_owned(),
            alt_b_ticker: "MSFT".to_owned(),
            benchmark_ticker: "SPY".to_owned(),
            inputs: CapitalCompareInputFile {
                assets: assets.clone(),
                ..CapitalCompareInputFile::default()
            },
        };
        let err_b = compare_four_way_capital(&paths, &req);
        assert!(err_b.is_err(), "unconfirmed alt_b must be rejected");

        // Confirm MSFT, then revoke COST -> Plan A must now be rejected.
        let _ = seed_confirmed_company(&paths, "MSFT", None)?;
        let _ = revoke_understanding(
            &paths,
            "COST",
            jv_a,
            JudgmentOrigin::HumanDirect,
            "Thesis invalidated",
        )?;
        let err_a = compare_four_way_capital(&paths, &req);
        assert!(err_a.is_err(), "revoked plan_a must be rejected");

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn missing_or_stale_quote_returns_incomplete_with_explicit_gaps_without_substituting_cost()
    -> Result<()> {
        let paths = temp_ws("incomplete-gaps");
        let jv_a = seed_confirmed_company(&paths, "COST", None)?;
        let _ = seed_bound_plan(&paths, "COST", jv_a)?;
        let _ = seed_confirmed_company(&paths, "BRK.B", None)?;

        let mut stale_cost = asset_input(100, 115, 2, 0);
        stale_cost.end_quote_timestamp_ms = Some(1_000); // far older than max_quote_age_ms
        let missing_end_brk = AssetPeriodInput {
            start_price: Some(Decimal::from(200)),
            end_price: None,
            dividends_per_share: None,
            ..AssetPeriodInput::default()
        };
        let mut assets = BTreeMap::new();
        assets.insert("COST".to_owned(), stale_cost);
        assets.insert("BRK.B".to_owned(), missing_end_brk);
        assets.insert("SPY".to_owned(), asset_input(500, 540, 5, 0));

        let report = compare_four_way_capital(
            &paths,
            &CapitalCompareRequest {
                capital_amount_usd: Decimal::from(10_000),
                start_date: "2025-01-01".to_owned(),
                end_date: "2025-12-31".to_owned(),
                plan_a_ticker: "COST".to_owned(),
                alt_b_ticker: "BRK.B".to_owned(),
                benchmark_ticker: "SPY".to_owned(),
                inputs: CapitalCompareInputFile {
                    assets,
                    max_quote_age_ms: Some(3_600_000),
                    as_of_ms: Some(1_767_225_600_000),
                    ..CapitalCompareInputFile::default()
                },
            },
        )?;

        match &report.options[1].outcome {
            OptionOutcome::Incomplete { data_gaps, .. } => {
                assert!(
                    data_gaps.iter().any(|g| g.contains("stale_end_quote:COST")),
                    "expected stale_end_quote gap, got {data_gaps:?}"
                );
            }
            OptionOutcome::Complete { .. } => bail!("stale COST quote must be Incomplete"),
        }
        match &report.options[2].outcome {
            OptionOutcome::Incomplete { data_gaps, .. } => {
                assert!(
                    data_gaps
                        .iter()
                        .any(|g| g.contains("missing_end_price:BRK.B"))
                );
                assert!(
                    data_gaps
                        .iter()
                        .any(|g| g.contains("missing_dividend_data:BRK.B"))
                );
            }
            OptionOutcome::Complete { .. } => bail!("missing BRK.B quote must be Incomplete"),
        }
        assert!(
            report
                .opportunity_cost_summary
                .alt_b_minus_plan_a_usd
                .is_none()
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }
}

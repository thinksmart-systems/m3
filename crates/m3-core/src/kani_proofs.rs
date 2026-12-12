//! Kani bounded model-checking proof harnesses for `crate::calculator`.
//!
//! Run with `cargo kani --package m3-core` when Kani (`cargo-kani`) is installed.
//! Compiled only under `#[cfg(kani)]` so standard builds and tests remain unaffected.

use rust_decimal::Decimal;

use crate::calculator::{
    ValuationGuards, compute_valuation, decimal_sqrt, evaluate_sandbox, from_annual,
};
use crate::model::{AnnualFinancials, PriceSnapshot, ValuationAssumptions};

/// Bounded integer-dollar range covering negative, zero, and positive corporate
/// figures while keeping CBMC bit-blasting of 96-bit `Decimal` arithmetic tractable.
const BOUND: i32 = 10_000;

fn bounded_decimal(min: i32, max: i32) -> Decimal {
    let raw: i32 = kani::any();
    kani::assume(raw >= min && raw <= max);
    Decimal::from(raw)
}

#[kani::proof]
fn proof_strict_owner_earnings_identity_and_no_panic() {
    let ocf = bounded_decimal(-BOUND, BOUND);
    let capex = bounded_decimal(-BOUND, BOUND);
    let sbc = bounded_decimal(-BOUND, BOUND);
    let revenue = bounded_decimal(-BOUND, BOUND);
    let gross_profit = bounded_decimal(-BOUND, BOUND);
    let ebit = bounded_decimal(-BOUND, BOUND);
    let tax_expense = bounded_decimal(-BOUND, BOUND);
    let pretax_income = bounded_decimal(-BOUND, BOUND);
    let buybacks = bounded_decimal(-BOUND, BOUND);
    let total_debt = bounded_decimal(-BOUND, BOUND);
    let equity = bounded_decimal(-BOUND, BOUND);
    let diluted_shares = bounded_decimal(-BOUND, BOUND);
    let has_cash: bool = kani::any();
    let cash_and_st = if has_cash {
        Some(bounded_decimal(-BOUND, BOUND))
    } else {
        None
    };

    let annual = AnnualFinancials {
        fiscal_year: 2024,
        period_end: String::new(),
        filed: None,
        revenue,
        gross_profit,
        ebit,
        tax_expense,
        pretax_income,
        ocf,
        capex,
        sbc,
        buybacks,
        cash_and_st,
        total_debt,
        equity,
        diluted_shares,
        ending_shares: diluted_shares,
        provenance: Vec::new(),
    };

    let row = from_annual(&annual);

    // Core Munger accounting identities:
    //   FCF = OCF - CapEx
    //   Strict Owner Earnings = OCF - CapEx - SBC = FCF - SBC
    let expected_fcf = ocf - capex;
    let expected_strict_oe = ocf - capex - sbc;
    assert_eq!(row.fcf, expected_fcf);
    assert_eq!(row.strict_owner_earnings, Some(expected_strict_oe));
    assert_eq!(row.strict_owner_earnings, Some(row.fcf - sbc));

    // Zero/non-positive denominators must cleanly produce None instead of dividing by zero.
    if revenue <= Decimal::ZERO {
        assert!(row.gross_margin_pct.is_none());
    }
    if ocf <= Decimal::ZERO {
        assert!(row.sbc_to_ocf_pct.is_none());
    }
}

#[kani::proof]
fn proof_evaluate_sandbox_no_div_zero_or_panic() {
    let has_oe: bool = kani::any();
    let oe_per_share = if has_oe {
        Some(bounded_decimal(-1_000, 1_000))
    } else {
        None
    };
    let has_price: bool = kani::any();
    let price = if has_price {
        Some(bounded_decimal(-1_000, 1_000))
    } else {
        None
    };
    let multiple = bounded_decimal(-50, 50);
    let target_return_pct = bounded_decimal(-50, 50);
    let expected_growth_pct = bounded_decimal(-50, 50);

    let res = evaluate_sandbox(
        oe_per_share,
        price,
        multiple,
        target_return_pct,
        expected_growth_pct,
    );

    if oe_per_share.is_none_or(|v| v <= Decimal::ZERO) {
        assert!(res.fair_value.is_none());
        assert!(res.distance_to_strike_pct.is_none());
    }
    if price.is_none_or(|p| p <= Decimal::ZERO) {
        assert!(res.strict_fcf_yield_pct.is_none());
        assert!(res.implied_growth_for_target_pct.is_none());
        assert!(res.expected_total_return_pct.is_none());
    }
    if let Some(y) = res.strict_fcf_yield_pct {
        assert_eq!(
            res.implied_growth_for_target_pct,
            Some(target_return_pct - y)
        );
        assert_eq!(res.expected_total_return_pct, Some(y + expected_growth_pct));
    }
}

#[kani::proof]
fn proof_decimal_sqrt_domain_and_no_panic() {
    // Check negative/zero domain boundaries symbolically; positive Newton-Raphson
    // convergence across wide domains is covered by `proptest_arithmetic.rs`.
    let value = bounded_decimal(-100, 1);
    let result = decimal_sqrt(value);

    if value < Decimal::ZERO {
        assert!(result.is_none());
    } else if value.is_zero() {
        assert_eq!(result, Some(Decimal::ZERO));
    } else {
        assert!(result.is_some_and(|root| root >= Decimal::ZERO));
    }
}

#[kani::proof]
fn proof_compute_valuation_no_div_zero_or_panic() {
    let ocf = bounded_decimal(-1_000, 1_000);
    let capex = bounded_decimal(-1_000, 1_000);
    let sbc = bounded_decimal(-1_000, 1_000);
    let diluted_shares = bounded_decimal(-1_000, 1_000);
    let price_val = bounded_decimal(-1_000, 1_000);

    let annual = AnnualFinancials {
        fiscal_year: 2024,
        period_end: String::new(),
        filed: None,
        revenue: Decimal::ZERO,
        gross_profit: Decimal::ZERO,
        ebit: Decimal::ZERO,
        tax_expense: Decimal::ZERO,
        pretax_income: Decimal::ZERO,
        ocf,
        capex,
        sbc,
        buybacks: Decimal::ZERO,
        cash_and_st: Some(Decimal::ZERO),
        total_debt: Decimal::ZERO,
        equity: Decimal::ZERO,
        diluted_shares,
        ending_shares: diluted_shares,
        provenance: Vec::new(),
    };
    let row = from_annual(&annual);

    let price = PriceSnapshot {
        schema_version: 1,
        symbol: String::new(),
        price: price_val,
        previous_close: None,
        currency: String::new(),
        exchange: String::new(),
        market_time_ms: None,
        fetched_at_ms: 0,
        source_url: String::new(),
    };
    let assumptions = ValuationAssumptions {
        multiple_low: bounded_decimal(0, 50),
        multiple_high: bounded_decimal(0, 50),
        target_return_pct: Decimal::from(15),
        expected_growth_pct: Decimal::from(5),
        strike_price_override: None,
    };

    let snap = compute_valuation(
        "FY2024",
        &row,
        Some(&price),
        &assumptions,
        ValuationGuards::default(),
    );

    if diluted_shares <= Decimal::ZERO {
        assert!(snap.owner_earnings_per_share.is_none());
        assert!(snap.market_cap.is_none());
        assert!(snap.strict_fcf_yield_mcap_pct.is_none());
    }
}

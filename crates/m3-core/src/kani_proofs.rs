//! Bounded proofs of cash-flow arithmetic and valuation refusal paths.
//! `cargo kani --package m3-core` checks these harnesses. The integration suite
//! `proptest_arithmetic` exercises positive Decimal division and square-root iteration.

use rust_decimal::Decimal;

use crate::calculator::{
    ValuationGuards, cash_flow_metrics, compute_valuation, evaluate_sandbox, from_annual,
};
use crate::model::{AnnualFinancials, PriceSnapshot, ValuationAssumptions};

#[kani::proof]
fn proof_owner_earnings_exact_and_absent_without_sbc() {
    let ocf = i32::from(kani::any::<i16>());
    let capex = i32::from(kani::any::<u16>());
    let sbc = i32::from(kani::any::<u16>());
    let has_sbc: bool = kani::any();
    let (fcf, earnings) = cash_flow_metrics(
        Decimal::from(ocf),
        Decimal::from(capex),
        has_sbc.then_some(Decimal::from(sbc)),
    );
    assert_eq!(fcf, Decimal::from(ocf - capex));
    assert_eq!(
        earnings,
        has_sbc.then_some(Decimal::from(ocf - capex - sbc))
    );
}

#[kani::proof]
fn proof_sandbox_refuses_nonpositive_or_missing_inputs() {
    let has_earnings: bool = kani::any();
    let has_price: bool = kani::any();
    let earnings = -i32::from(kani::any::<u8>());
    let price = -i32::from(kani::any::<u8>());
    let result = evaluate_sandbox(
        has_earnings.then_some(Decimal::from(earnings)),
        has_price.then_some(Decimal::from(price)),
        Decimal::from(15),
        Decimal::from(10),
        Decimal::from(5),
    );
    assert!(result.fair_value.is_none());
    assert!(result.distance_to_strike_pct.is_none());
    assert!(result.strict_fcf_yield_pct.is_none());
    assert!(result.implied_growth_for_target_pct.is_none());
    assert!(result.expected_total_return_pct.is_none());
}

#[kani::proof]
fn proof_valuation_with_invalid_share_basis_refuses_per_share_metrics() {
    let annual = AnnualFinancials {
        fiscal_year: 2024,
        period_end: String::new(),
        filed: None,
        revenue: Decimal::ZERO,
        gross_profit: Decimal::ZERO,
        ebit: Decimal::ZERO,
        tax_expense: Decimal::ZERO,
        pretax_income: Decimal::ZERO,
        ocf: Decimal::from(20),
        capex: Decimal::from(3),
        sbc: Decimal::from(2),
        buybacks: Decimal::ZERO,
        cash_and_st: Some(Decimal::ZERO),
        total_debt: Decimal::ZERO,
        equity: Decimal::ZERO,
        diluted_shares: Decimal::from(1 + i32::from(kani::any::<u16>())),
        ending_shares: Decimal::ONE,
        provenance: Vec::new(),
    };
    let row = from_annual(&annual);
    let price = PriceSnapshot {
        schema_version: 1,
        symbol: String::new(),
        price: Decimal::ONE,
        previous_close: None,
        currency: String::new(),
        exchange: String::new(),
        market_time_ms: None,
        fetched_at_ms: 0,
        source_url: String::new(),
    };
    let assumptions = ValuationAssumptions {
        multiple_low: Decimal::from(15),
        multiple_high: Decimal::from(20),
        target_return_pct: Decimal::from(10),
        expected_growth_pct: Decimal::from(5),
        strike_price_override: Some(Decimal::ONE),
    };
    let guards = ValuationGuards {
        share_basis_valid: false,
        strict_oe_available: kani::any(),
        ..ValuationGuards::default()
    };
    let snapshot = compute_valuation("FY2024", &row, Some(&price), &assumptions, guards);
    assert!(snapshot.owner_earnings_per_share.is_none());
    assert!(snapshot.market_cap.is_none());
    assert!(snapshot.strict_fcf_yield_mcap_pct.is_none());
    assert!(snapshot.strict_fcf_yield_ev_pct.is_none());
    assert!(snapshot.fair_value_low.is_none());
    assert!(snapshot.fair_value_high.is_none());
    assert!(snapshot.strike_price.is_none());
    assert!(snapshot.distance_to_strike_pct.is_none());
}

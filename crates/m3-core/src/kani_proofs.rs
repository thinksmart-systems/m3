//! Bounded symbolic checks for the cash-flow arithmetic used by `compute_row`.
//! `proptest_arithmetic` and calculator tests cover valuation and Decimal sqrt.

use rust_decimal::Decimal;

use crate::calculator::cash_flow_metrics;

#[kani::proof]
#[kani::unwind(64)]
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
    assert!(fcf == Decimal::from(ocf - capex));
    assert!(earnings == has_sbc.then_some(Decimal::from(ocf - capex - sbc)));
}

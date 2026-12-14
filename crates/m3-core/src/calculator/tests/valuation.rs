use super::*;

pub(super) fn quote(price: i64) -> PriceSnapshot {
    PriceSnapshot {
        schema_version: 1,
        symbol: "TEST".into(),
        price: Decimal::from(price),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: None,
        fetched_at_ms: 2,
        source_url: "https://price.test".into(),
    }
}

fn value(row: &AnnualMetricRow, price: i64, strike: Option<Decimal>) -> ValuationSnapshot {
    let mut assumptions = sample_company().assumptions;
    assumptions.strike_price_override = strike;
    let guards = ValuationGuards::default();
    compute_valuation("FY", row, Some(&quote(price)), &assumptions, guards)
}

#[test]
fn valuation_separates_market_cap_from_ev_and_applies_the_strike_override() {
    let row = from_annual(&annual_row(2025, 100, 310, 70, 40));
    let v = value(&row, 8, Some(Decimal::from(10)));
    assert_eq!(v.owner_earnings_per_share, Some(Decimal::from(2)));
    assert_eq!(v.market_cap, Some(Decimal::from(800)));
    assert_eq!(v.enterprise_value, Some(Decimal::from(1000)));
    assert_eq!(v.strict_fcf_yield_mcap_pct, Some(Decimal::from(25)));
    assert_eq!(v.strict_fcf_yield_ev_pct, Some(Decimal::from(20)));
    assert_eq!(v.fair_value_low, Some(Decimal::from(40)));
    assert_eq!(v.fair_value_high, Some(Decimal::from(50)));
    assert_eq!(v.strike_price, Some(Decimal::from(10)));
    assert_eq!(v.distance_to_strike_pct, Some(Decimal::from(-20)));
    assert_eq!(v.implied_growth_for_target_pct, Some(Decimal::from(-15)));
    assert_eq!(v.expected_total_return_pct, Some(Decimal::from(32)));
}

#[test]
fn zero_or_negative_denominators_do_not_produce_yields() {
    for shares in [0, -100] {
        let row = from_annual(&annual_row(2025, shares, 310, 70, 40));
        let v = value(&row, 8, None);
        assert_eq!(v.owner_earnings_per_share, None);
        assert_eq!(v.market_cap, None);
    }
    let mut row = from_annual(&annual_row(2025, 100, 310, 70, 40));
    row.net_debt = Some(Decimal::from(-800));
    let v = value(&row, 8, None);
    assert_eq!(v.enterprise_value, Some(Decimal::ZERO));
    assert_eq!(v.strict_fcf_yield_ev_pct, None);
    let v = value(&row, 0, None);
    assert_eq!(v.market_cap, Some(Decimal::ZERO));
    assert_eq!(v.strict_fcf_yield_mcap_pct, None);
}

#[test]
fn zero_owner_earnings_have_no_fair_value_and_zero_strike_has_no_distance() {
    let row = from_annual(&annual_row(2025, 100, 110, 70, 40));
    let v = value(&row, 8, Some(Decimal::ZERO));
    assert_eq!(v.owner_earnings_per_share, Some(Decimal::ZERO));
    assert_eq!(v.fair_value_low, None);
    assert_eq!(v.fair_value_high, None);
    assert_eq!(v.distance_to_strike_pct, None);

    let assumptions = sample_company().assumptions;
    let sandbox = evaluate_sandbox(
        Some(Decimal::ZERO),
        Some(Decimal::from(8)),
        assumptions.multiple_low,
        assumptions.target_return_pct,
        assumptions.expected_growth_pct,
    );
    assert_eq!(sandbox.fair_value, None);
    assert_eq!(sandbox.strict_fcf_yield_pct, Some(Decimal::ZERO));
}

#[test]
fn strike_status_includes_the_price_and_the_near_zone_ceiling() {
    let row = from_annual(&annual_row(2025, 100, 310, 70, 40));
    for (price, expected) in [
        (100, StrikeZoneStatus::InStrikeZone),
        (101, StrikeZoneStatus::NearStrikeZone),
        (115, StrikeZoneStatus::NearStrikeZone),
        (116, StrikeZoneStatus::Wait),
    ] {
        let v = value(&row, price, Some(Decimal::from(100)));
        assert_eq!(
            derive_strike_status(Bucket::Core, true, true, &[], Some(&v), None),
            expected
        );
    }
}

#[test]
fn sandbox_reports_distance_only_for_positive_fair_value_and_yield_only_for_positive_price() {
    let oe = Some(Decimal::from(4));
    let price = Some(Decimal::from(50));
    let sandbox = |price, multiple| {
        evaluate_sandbox(
            oe,
            price,
            Decimal::from(multiple),
            Decimal::from(10),
            Decimal::from(7),
        )
    };
    assert_eq!(
        sandbox(price, 10).distance_to_strike_pct,
        Some(Decimal::from(25))
    );
    for multiple in [0, -10] {
        assert_eq!(sandbox(price, multiple).distance_to_strike_pct, None);
    }
    for amount in [0, -50] {
        assert_eq!(
            sandbox(Some(Decimal::from(amount)), 10).strict_fcf_yield_pct,
            None
        );
    }
}

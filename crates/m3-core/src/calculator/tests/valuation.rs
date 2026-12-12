use super::{
    Bucket, Decimal, PriceSnapshot, StrikeZoneStatus, ValuationGuards, annual_row,
    compute_valuation, derive_strike_status, evaluate_sandbox, from_annual, sample_company,
};

fn quote(price: i64) -> PriceSnapshot {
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

#[test]
fn valuation_separates_market_cap_from_ev_and_applies_the_strike_override() {
    let row = from_annual(&annual_row(2025, 100, 310, 70, 40));
    let mut assumptions = sample_company().assumptions;
    assumptions.strike_price_override = Some(Decimal::from(10));
    let v = compute_valuation(
        "FY",
        &row,
        Some(&quote(8)),
        &assumptions,
        ValuationGuards::default(),
    );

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
fn valuation_requires_both_debt_and_cash_for_enterprise_value() {
    let row = from_annual(&annual_row(2025, 100, 310, 70, 40));
    let assumptions = sample_company().assumptions;
    for (debt_available, cash_available) in [(false, true), (true, false)] {
        let guards = ValuationGuards {
            debt_available,
            cash_available,
            ..ValuationGuards::default()
        };
        let v = compute_valuation("FY", &row, Some(&quote(8)), &assumptions, guards);
        assert_eq!(v.market_cap, Some(Decimal::from(800)));
        assert_eq!(v.strict_fcf_yield_mcap_pct, Some(Decimal::from(25)));
        assert_eq!(v.enterprise_value, None);
        assert_eq!(v.strict_fcf_yield_ev_pct, None);
    }
}

#[test]
fn valuation_does_not_use_zero_shares_or_nonpositive_yield_denominators() {
    let assumptions = sample_company().assumptions;
    for shares in [0, -100] {
        let row = from_annual(&annual_row(2025, shares, 310, 70, 40));
        let v = compute_valuation(
            "FY",
            &row,
            Some(&quote(8)),
            &assumptions,
            ValuationGuards::default(),
        );
        assert_eq!(v.owner_earnings_per_share, None);
        assert_eq!(v.market_cap, None);
    }

    let mut row = from_annual(&annual_row(2025, 100, 310, 70, 40));
    row.net_debt = Some(Decimal::from(-800));
    let v = compute_valuation(
        "FY",
        &row,
        Some(&quote(8)),
        &assumptions,
        ValuationGuards::default(),
    );
    assert_eq!(v.enterprise_value, Some(Decimal::ZERO));
    assert_eq!(v.strict_fcf_yield_ev_pct, None);
    let v = compute_valuation(
        "FY",
        &row,
        Some(&quote(0)),
        &assumptions,
        ValuationGuards::default(),
    );
    assert_eq!(v.market_cap, Some(Decimal::ZERO));
    assert_eq!(v.strict_fcf_yield_mcap_pct, None);
}

#[test]
fn zero_owner_earnings_have_no_fair_value_and_zero_strike_has_no_distance() {
    let row = from_annual(&annual_row(2025, 100, 110, 70, 40));
    let mut assumptions = sample_company().assumptions;
    assumptions.strike_price_override = Some(Decimal::ZERO);
    let v = compute_valuation(
        "FY",
        &row,
        Some(&quote(8)),
        &assumptions,
        ValuationGuards::default(),
    );
    assert_eq!(v.owner_earnings_per_share, Some(Decimal::ZERO));
    assert_eq!(v.fair_value_low, None);
    assert_eq!(v.fair_value_high, None);
    assert_eq!(v.distance_to_strike_pct, None);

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
    let mut assumptions = sample_company().assumptions;
    assumptions.strike_price_override = Some(Decimal::from(100));
    for (price, expected) in [
        (100, StrikeZoneStatus::InStrikeZone),
        (101, StrikeZoneStatus::NearStrikeZone),
        (115, StrikeZoneStatus::NearStrikeZone),
        (116, StrikeZoneStatus::Wait),
    ] {
        let v = compute_valuation(
            "FY",
            &row,
            Some(&quote(price)),
            &assumptions,
            ValuationGuards::default(),
        );
        assert_eq!(
            derive_strike_status(Bucket::Core, true, true, &[], Some(&v), None),
            expected
        );
    }
}

#[test]
fn sandbox_recalculates_reverse_growth_correctly() {
    let res = evaluate_sandbox(
        Some(Decimal::from(5)),
        Some(Decimal::from(100)),
        Decimal::from(18),
        Decimal::from(10),
        Decimal::from(7),
    );
    // yield = 5/100 = 5%; target 10% -> implied growth = 5%; expected = 5 + 7 = 12%
    assert_eq!(res.fair_value, Some(Decimal::from(90)));
    assert_eq!(res.strict_fcf_yield_pct, Some(Decimal::from(5)));
    assert_eq!(res.implied_growth_for_target_pct, Some(Decimal::from(5)));
    assert_eq!(res.expected_total_return_pct, Some(Decimal::from(12)));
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

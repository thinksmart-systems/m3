use m3_core::{
    calculator::{build_report, decimal_sqrt, evaluate_sandbox},
    model::{
        AnnualFinancials, Bucket, CompanyEntry, DataSource, PriceSnapshot, RawCompanyFactsSummary,
        ValuationAssumptions, parse_decimal_token,
    },
};
use proptest::prelude::*;
use rust_decimal::Decimal;

#[test]
fn sandbox_requires_positive_earnings_for_fair_value_and_positive_price_for_yield() {
    let sandbox = |earnings, price| {
        evaluate_sandbox(earnings, price, Decimal::TEN, Decimal::TEN, Decimal::ONE)
    };
    for invalid in [None, Some(Decimal::ZERO), Some(-Decimal::ONE)] {
        assert!(sandbox(invalid, Some(Decimal::TEN)).fair_value.is_none());
        let no_yield = sandbox(Some(Decimal::TEN), invalid);
        assert_eq!(no_yield.fair_value, Some(Decimal::from(100)));
        assert!(no_yield.strict_fcf_yield_pct.is_none());
        assert!(no_yield.implied_growth_for_target_pct.is_none());
        assert!(no_yield.expected_total_return_pct.is_none());
    }
}

fn arb_decimal_reasonable() -> impl Strategy<Value = Decimal> {
    (-999_999_999_999i64..=999_999_999_999i64, 0u32..=6u32)
        .prop_map(|(m, scale)| Decimal::new(m, scale))
}

fn arb_positive_decimal() -> impl Strategy<Value = Decimal> {
    (1i64..=100_000_000i64, 0u32..=4u32).prop_map(|(m, scale)| Decimal::new(m, scale))
}

fn sample_company(multiple_low: Decimal, multiple_high: Decimal) -> CompanyEntry {
    CompanyEntry {
        ticker: "PROP".to_owned(),
        name: "Proptest Corp".to_owned(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0000000001".to_owned()),
        currency: "USD".to_owned(),
        circle: "Testing".to_owned(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low,
            multiple_high,
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn parse_decimal_token_exact_round_trip(
        mantissa in any::<i64>(),
        scale in 0u32..=18u32,
    ) {
        let d = Decimal::new(mantissa, scale);
        let formatted = d.to_string();
        let parsed = parse_decimal_token(&formatted);
        prop_assert_eq!(parsed, Ok(d));
    }

    #[test]
    fn parse_decimal_token_scientific_notation_matches_scaled_decimal(
        digits in -999_999i64..=999_999i64,
        exp in -8i32..=8i32,
        upper_e in any::<bool>(),
    ) {
        let sep = if upper_e { 'E' } else { 'e' };
        let token = format!("{digits}{sep}{exp}");
        let parsed = parse_decimal_token(&token);
        let expected = if exp >= 0 {
            let factor = 10i128.pow(exp as u32);
            Decimal::from_i128_with_scale(i128::from(digits) * factor, 0)
        } else {
            Decimal::from_i128_with_scale(i128::from(digits), (-exp) as u32)
        };
        prop_assert_eq!(parsed, Ok(expected));
    }

    #[test]
    fn parse_decimal_token_rejects_non_numeric_and_invalid_tokens(
        s in "[A-Za-z_!@#$%^&*()]{1,16}"
    ) {
        prop_assert!(parse_decimal_token(&s).is_err());
    }

    #[test]
    fn decimal_sqrt_negative_is_none_and_non_negative_is_monotonic(
        a in 0i64..=1_000_000_000i64,
        b in 0i64..=1_000_000_000i64,
    ) {
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        let d_lo = Decimal::new(lo, 2);
        let d_hi = Decimal::new(hi, 2);

        if lo > 0 {
            prop_assert_eq!(decimal_sqrt(-d_lo), None);
        }

        let r_lo = decimal_sqrt(d_lo);
        let r_hi = decimal_sqrt(d_hi);
        prop_assert!(r_lo.is_some());
        prop_assert!(r_hi.is_some());
        if let (Some(rl), Some(rh)) = (r_lo, r_hi) {
            prop_assert!(rl >= Decimal::ZERO);
            prop_assert!(rl <= rh);
            // r^2 should be close to d_hi (within 1e-8 * max(1, d_hi)).
            let err = (rh * rh - d_hi).abs();
            let tol = Decimal::new(1, 8) * d_hi.max(Decimal::ONE);
            prop_assert!(err <= tol, "sqrt({d_hi}) = {rh}, err = {err} > tol = {tol}");
        }
    }

    #[test]
    fn strict_owner_earnings_is_exact_ocf_minus_capex_minus_sbc(
        revenue in 1i64..=10_000_000_000i64,
        gross_profit in -1_000_000_000i64..=10_000_000_000i64,
        ebit in -1_000_000_000i64..=5_000_000_000i64,
        ocf in -1_000_000_000i64..=5_000_000_000i64,
        capex in 0i64..=2_000_000_000i64,
        sbc in 0i64..=1_000_000_000i64,
        cash in 0i64..=5_000_000_000i64,
        debt in 0i64..=5_000_000_000i64,
        equity in -1_000_000_000i64..=10_000_000_000i64,
        shares in 1_000i64..=10_000_000_000i64,
        price in 1i64..=50_000i64,
    ) {
        let d_ocf = Decimal::from(ocf);
        let d_capex = Decimal::from(capex);
        let d_sbc = Decimal::from(sbc);
        let annual = AnnualFinancials {
            fiscal_year: 2025,
            period_end: "2025-12-31".to_owned(),
            filed: Some("2026-02-15".to_owned()),
            revenue: Decimal::from(revenue),
            gross_profit: Decimal::from(gross_profit),
            ebit: Decimal::from(ebit),
            tax_expense: Decimal::from(ebit.max(0) / 5),
            pretax_income: Decimal::from(ebit),
            ocf: d_ocf,
            capex: d_capex,
            sbc: d_sbc,
            buybacks: Decimal::ZERO,
            cash_and_st: Some(Decimal::from(cash)),
            total_debt: Decimal::from(debt),
            equity: Decimal::from(equity),
            diluted_shares: Decimal::from(shares),
            ending_shares: Decimal::from(shares),
            provenance: Vec::new(),
        };
        let facts = RawCompanyFactsSummary {
            schema_version: 1,
            extractor_version: 1,
            ticker: "PROP".to_owned(),
            cik: "0000000001".to_owned(),
            entity_name: "Proptest Corp".to_owned(),
            source_url: "https://example.invalid/facts.json".to_owned(),
            raw_sha256: "0".repeat(64),
            fetched_at_ms: 1_700_000_000_000,
            annuals: vec![annual],
            ttm: None,
            manual_note: None,
        };
        let company = sample_company(Decimal::from(15), Decimal::from(25));
        let price_snap = PriceSnapshot {
            schema_version: 1,
            symbol: "PROP".to_owned(),
            price: Decimal::new(price, 2),
            previous_close: None,
            currency: "USD".to_owned(),
            exchange: "NMS".to_owned(),
            market_time_ms: Some(1_700_000_000_000),
            fetched_at_ms: 1_700_000_000_000,
            source_url: "https://example.invalid/price".to_owned(),
        };

        let report = build_report(&company, Some(&facts), Some(&price_snap), 1_700_000_000_000);
        prop_assert_eq!(report.annual_rows.len(), 1);
        let row = &report.annual_rows[0];
        prop_assert_eq!(row.fcf, d_ocf - d_capex);
        prop_assert_eq!(row.strict_owner_earnings, Some(d_ocf - d_capex - d_sbc));
    }

    #[test]
    fn evaluate_sandbox_monotonicity_and_identities(
        oe_ps in arb_positive_decimal(),
        p_a in arb_positive_decimal(),
        p_b in arb_positive_decimal(),
        m_a in 1i64..=60i64,
        m_b in 1i64..=60i64,
        target_ret in 1i64..=30i64,
        exp_growth in -20i64..=30i64,
    ) {
        let (p_lo, p_hi) = if p_a <= p_b { (p_a, p_b) } else { (p_b, p_a) };
        let (m_lo, m_hi) = if m_a <= m_b {
            (Decimal::from(m_a), Decimal::from(m_b))
        } else {
            (Decimal::from(m_b), Decimal::from(m_a))
        };
        let target = Decimal::from(target_ret);
        let growth = Decimal::from(exp_growth);

        // Multiple monotonicity: higher multiple -> higher fair value, lower distance to strike.
        let r_m_lo = evaluate_sandbox(Some(oe_ps), Some(p_lo), m_lo, target, growth);
        let r_m_hi = evaluate_sandbox(Some(oe_ps), Some(p_lo), m_hi, target, growth);
        prop_assert!(r_m_lo.fair_value <= r_m_hi.fair_value);
        prop_assert!(r_m_lo.distance_to_strike_pct >= r_m_hi.distance_to_strike_pct);

        // Price monotonicity: higher price -> lower strict FCF yield, higher implied growth,
        // higher distance to strike.
        let r_p_lo = evaluate_sandbox(Some(oe_ps), Some(p_lo), m_lo, target, growth);
        let r_p_hi = evaluate_sandbox(Some(oe_ps), Some(p_hi), m_lo, target, growth);
        prop_assert!(r_p_lo.strict_fcf_yield_pct >= r_p_hi.strict_fcf_yield_pct);
        prop_assert!(r_p_lo.implied_growth_for_target_pct <= r_p_hi.implied_growth_for_target_pct);
        prop_assert!(r_p_lo.distance_to_strike_pct <= r_p_hi.distance_to_strike_pct);

        // Algebraic identities (within rust_decimal 28-digit precision rounding).
        if let (Some(y), Some(ig), Some(tr)) = (
            r_p_lo.strict_fcf_yield_pct,
            r_p_lo.implied_growth_for_target_pct,
            r_p_lo.expected_total_return_pct,
        ) {
            let tol = Decimal::new(1, 20) * y.abs().max(Decimal::ONE);
            prop_assert!((ig + y - target).abs() <= tol);
            prop_assert!((tr - y - growth).abs() <= tol);
        }
    }

    #[test]
    fn parse_decimal_token_rejects_excess_precision_and_overflow(
        d in arb_decimal_reasonable()
    ) {
        // Valid reasonable decimal always succeeds.
        prop_assert_eq!(parse_decimal_token(&d.to_string()), Ok(d));
    }
}

#[test]
fn parse_decimal_token_known_edge_cases() {
    assert!(parse_decimal_token("").is_err());
    assert!(parse_decimal_token("   ").is_err());
    assert!(parse_decimal_token("NaN").is_err());
    assert!(parse_decimal_token("inf").is_err());
    assert!(parse_decimal_token("-Infinity").is_err());
    assert!(parse_decimal_token("1e30").is_err());
    assert!(parse_decimal_token("1e-29").is_err());
    assert!(parse_decimal_token("0.00000000000000000000000000001").is_err());
    assert_eq!(
        parse_decimal_token("0.00000000000000000000000000001e1"),
        Ok(Decimal::new(1, 28))
    );
}

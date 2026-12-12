use super::{
    AnnualReportBasis, Decimal, MetricReportInputs, annual_row, build_report_from_metrics,
    decimal_sqrt, from_annual, mean_and_stddev, sample_company,
};

fn quality_history(roic: i64, last_margin_drop: i64) -> MetricReportInputs {
    MetricReportInputs {
        raw_sha256: None,
        annuals: (2020..=2024)
            .map(|year| {
                let mut annual = annual_row(year, 100, 400, 70, 60);
                // With 20% tax and 1000 of capital, EBIT of 12.5 per point gives exact ROIC.
                annual.ebit = Decimal::from(roic) * Decimal::new(125, 1);
                let drop = if year == 2024 { last_margin_drop } else { 0 };
                annual.gross_profit = Decimal::from((50 - drop) * 10);
                AnnualReportBasis {
                    row: from_annual(&annual),
                    ending_shares: annual.ending_shares,
                    provenance: Vec::new(),
                }
            })
            .collect(),
        ttm: None,
    }
}

#[test]
fn annual_quality_warnings_use_strict_roic_and_margin_spread_thresholds() {
    for (roic, drop, margin_spread, low_roic, unstable_margin) in [
        (14, 9, Decimal::new(36, 1), true, false),
        (15, 10, Decimal::from(4), false, false),
        (16, 11, Decimal::new(44, 1), false, true),
    ] {
        let inputs = quality_history(roic, drop);
        let report = build_report_from_metrics(&sample_company(), &inputs, None, 1);
        assert_eq!(report.roic_5y_avg_pct, Some(Decimal::from(roic)));
        assert_eq!(report.gross_margin_5y_stddev_pct, Some(margin_spread));
        assert_eq!(
            report.warnings.iter().any(|w| w.code == "LOW_ROIC"),
            low_roic
        );
        assert_eq!(
            report
                .warnings
                .iter()
                .any(|w| w.code == "UNSTABLE_GROSS_MARGIN"),
            unstable_margin
        );
    }
}

#[test]
fn annual_quality_uses_only_the_latest_five_consecutive_rows() {
    let mut inputs = quality_history(15, 10);
    let old = annual_row(2010, 100, 400, 70, 60);
    inputs.annuals.insert(
        0,
        AnnualReportBasis {
            row: from_annual(&old),
            ending_shares: old.ending_shares,
            provenance: Vec::new(),
        },
    );
    let company = sample_company();
    let report = build_report_from_metrics(&company, &inputs, None, 1);
    assert_eq!(report.roic_5y_avg_pct, Some(Decimal::from(15)));
    assert_eq!(report.gross_margin_5y_stddev_pct, Some(Decimal::from(4)));

    inputs.annuals.remove(2);
    let report = build_report_from_metrics(&company, &inputs, None, 1);
    assert_eq!(report.roic_5y_avg_pct, None);
    assert_eq!(report.gross_margin_5y_stddev_pct, None);
}

#[test]
fn square_root_resolves_exact_squares_at_both_decimal_scales() {
    assert_eq!(decimal_sqrt(Decimal::NEGATIVE_ONE), None);
    for (square, expected) in [
        (Decimal::ZERO, Decimal::ZERO),
        (Decimal::ONE, Decimal::ONE),
        (Decimal::new(1, 28), Decimal::new(1, 14)),
        (Decimal::new(25, 2), Decimal::new(5, 1)),
        (Decimal::new(49, 0), Decimal::new(7, 0)),
        (
            Decimal::new(1_000_000_000_000_000_000, 0),
            Decimal::new(1_000_000_000, 0),
        ),
    ] {
        assert_eq!(decimal_sqrt(square), Some(expected), "sqrt({square})");
    }
    let largest_root = decimal_sqrt(Decimal::MAX).expect("positive decimal has a root");
    assert!((largest_root - Decimal::new(281_474_976_710_656, 0)).abs() < Decimal::new(1, 12));
}

#[test]
fn population_spread_uses_centered_squared_differences() {
    let samples = [Decimal::new(-1, 0), Decimal::new(5, 0)];
    assert_eq!(
        mean_and_stddev(&samples),
        Some((Decimal::new(2, 0), Decimal::new(3, 0)))
    );
    assert_eq!(mean_and_stddev(&[]), None);
    assert_eq!(
        mean_and_stddev(&[Decimal::new(5, 1)]),
        Some((Decimal::new(5, 1), Decimal::ZERO))
    );
}

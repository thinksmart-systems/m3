use super::{
    Decimal, build_report_from_metrics, decimal_sqrt, mean_and_stddev, row::annual_history,
    sample_company,
};

#[test]
fn annual_quality_warnings_use_strict_roic_and_margin_spread_thresholds() {
    for (roic, drop, margin_spread, low_roic, unstable_margin) in [
        (14, 9, Decimal::new(36, 1), true, false),
        (15, 10, Decimal::from(4), false, false),
        (16, 11, Decimal::new(44, 1), false, true),
    ] {
        let mut inputs = annual_history();
        for annual in &mut inputs.annuals {
            annual.row.roic_pct = Some(Decimal::from(roic));
            annual.row.gross_margin_pct = Some(Decimal::from(50));
        }
        inputs.annuals.last_mut().unwrap().row.gross_margin_pct = Some(Decimal::from(50 - drop));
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
    let mut inputs = annual_history();
    inputs.annuals[0].row.period_end = "2010-12-31".into();
    inputs.annuals[0].row.roic_pct = None;
    inputs.annuals[0].row.gross_margin_pct = None;
    let company = sample_company();
    let report = build_report_from_metrics(&company, &inputs, None, 1);
    assert_eq!(report.roic_5y_avg_pct, Some(Decimal::from(24)));
    assert_eq!(report.gross_margin_5y_stddev_pct, Some(Decimal::ZERO));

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

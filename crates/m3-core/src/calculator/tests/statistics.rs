use super::{Decimal, decimal_sqrt, mean_and_stddev};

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

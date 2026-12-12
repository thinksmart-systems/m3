use rust_decimal::Decimal;

pub fn decimal_sqrt(value: Decimal) -> Option<Decimal> {
    if value < Decimal::ZERO {
        return None;
    }
    if value.is_zero() {
        return Some(Decimal::ZERO);
    }
    let two = Decimal::from(2);
    let mut guess = if value > Decimal::ONE {
        value / two
    } else {
        Decimal::ONE
    };
    for _ in 0..24 {
        if guess.is_zero() {
            return Some(Decimal::ZERO);
        }
        let next = (guess + value / guess) / two;
        if (next - guess).abs() <= Decimal::new(1, 14) {
            return Some(next);
        }
        guess = next;
    }
    Some(guess)
}

pub(super) fn mean_and_stddev(values: &[Decimal]) -> Option<(Decimal, Decimal)> {
    if values.is_empty() {
        return None;
    }
    let count = Decimal::from(values.len() as u64);
    let sum: Decimal = values.iter().copied().sum();
    let mean = sum / count;
    let var = values
        .iter()
        .map(|v| {
            let diff = *v - mean;
            diff * diff
        })
        .sum::<Decimal>()
        / count;
    let stddev = decimal_sqrt(var).unwrap_or(Decimal::ZERO);
    Some((mean, stddev))
}

pub(crate) fn cash_flow_metrics(
    ocf: Decimal,
    capex: Decimal,
    sbc: Option<Decimal>,
) -> (Decimal, Option<Decimal>) {
    let fcf = ocf - capex;
    (fcf, sbc.map(|amount| fcf - amount))
}

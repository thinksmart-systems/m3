#![deny(clippy::float_arithmetic)]

use crate::edgar;
use crate::model::{
    AnnualFinancials, AnnualMetricRow, Bucket, FieldProvenance, PriceSnapshot, SandboxResult,
    StrikeZoneStatus, TtmFinancials, ValuationAssumptions, ValuationSnapshot, WarningFlag,
    WarningSeverity,
};
use rust_decimal::Decimal;

pub const REPORT_SCHEMA_VERSION: u32 = 1;

fn hundred() -> Decimal {
    Decimal::from(100)
}

pub fn decimal_sqrt(value: Decimal) -> Option<Decimal> {
    if value < Decimal::ZERO {
        return None;
    }
    if value.is_zero() {
        return Some(Decimal::ZERO);
    }
    let mut guess = value.max(Decimal::TWO) / Decimal::TWO;
    // Extreme decimal magnitudes can take nearly 47 halvings to reach the root's scale.
    for _ in 0..64 {
        let next = (guess + value / guess) / Decimal::TWO;
        if next == guess {
            break;
        }
        guess = next;
    }
    debug_assert!(guess >= Decimal::ZERO, "decimal_sqrt must be non-negative");
    Some(guess)
}

fn mean_and_stddev(values: &[Decimal]) -> Option<(Decimal, Decimal)> {
    if values.is_empty() {
        return None;
    }
    let count = Decimal::from(values.len() as u64);
    let mean = values.iter().copied().sum::<Decimal>() / count;
    let var = values
        .iter()
        .map(|v| (*v - mean) * (*v - mean))
        .sum::<Decimal>()
        / count;
    let stddev = decimal_sqrt(var).unwrap_or(Decimal::ZERO);
    Some((mean, stddev))
}

struct RowInputs {
    label: String,
    period_end: String,
    revenue: Decimal,
    gross_profit: Decimal,
    ebit: Decimal,
    tax_expense: Decimal,
    pretax_income: Decimal,
    ocf: Decimal,
    capex: Decimal,
    sbc: Decimal,
    buybacks: Decimal,
    cash_and_st: Option<Decimal>,
    total_debt: Decimal,
    equity: Decimal,
    diluted_shares: Decimal,
    tax_unavailable: bool,
    sbc_unavailable: bool,
    buybacks_unavailable: bool,
    debt_unavailable: bool,
}

fn compute_row(inp: RowInputs) -> AnnualMetricRow {
    let gross_margin_pct = if inp.revenue > Decimal::ZERO {
        Some((inp.gross_profit / inp.revenue) * hundred())
    } else {
        None
    };

    let effective_tax_rate = if inp.pretax_income > Decimal::ZERO {
        (inp.tax_expense / inp.pretax_income).clamp(Decimal::ZERO, Decimal::new(35, 2))
    } else {
        Decimal::new(21, 2)
    };

    let cash_unavailable = inp.cash_and_st.is_none();
    let cash_val = inp.cash_and_st.unwrap_or(Decimal::ZERO);
    let nopat_val = inp.ebit * (Decimal::ONE - effective_tax_rate);
    let invested_capital_val = inp.total_debt + inp.equity - cash_val;
    let (roic_pct, roic_note) = if inp.tax_unavailable {
        (None, Some("tax_expense_unavailable".to_owned()))
    } else if inp.debt_unavailable {
        (None, Some("total_debt_unavailable".to_owned()))
    } else if cash_unavailable {
        (None, Some("cash_and_st_unavailable".to_owned()))
    } else if invested_capital_val > Decimal::ZERO {
        (Some((nopat_val / invested_capital_val) * hundred()), None)
    } else {
        (None, Some("net_cash_exceeds_book_capital".to_owned()))
    };

    let total_capital = inp.total_debt + inp.equity;
    let roic_total_capital_pct =
        if !inp.tax_unavailable && !inp.debt_unavailable && total_capital > Decimal::ZERO {
            Some((nopat_val / total_capital) * hundred())
        } else {
            None
        };

    let fcf = inp.ocf - inp.capex;
    let strict_oe_val = inp.ocf - inp.capex - inp.sbc;
    let sbc_to_ocf_pct = if !inp.sbc_unavailable && inp.ocf > Decimal::ZERO {
        Some((inp.sbc / inp.ocf) * hundred())
    } else {
        None
    };
    let net_debt_val = inp.total_debt - cash_val;

    AnnualMetricRow {
        label: inp.label,
        period_end: inp.period_end,
        revenue: inp.revenue,
        gross_profit: inp.gross_profit,
        gross_margin_pct,
        ebit: inp.ebit,
        nopat: (!inp.tax_unavailable).then_some(nopat_val),
        invested_capital: (!inp.debt_unavailable && !cash_unavailable)
            .then_some(invested_capital_val),
        roic_pct,
        roic_note,
        roic_total_capital_pct,
        ocf: inp.ocf,
        capex: inp.capex,
        fcf,
        sbc: (!inp.sbc_unavailable).then_some(inp.sbc),
        strict_owner_earnings: (!inp.sbc_unavailable).then_some(strict_oe_val),
        sbc_to_ocf_pct,
        buybacks: (!inp.buybacks_unavailable).then_some(inp.buybacks),
        cash_and_st: inp.cash_and_st,
        total_debt: (!inp.debt_unavailable).then_some(inp.total_debt),
        net_debt: (!inp.debt_unavailable && !cash_unavailable).then_some(net_debt_val),
        equity: inp.equity,
        diluted_shares: inp.diluted_shares,
    }
}

pub(crate) fn has_absent_provenance(prov: &[FieldProvenance], fields: &[&str]) -> bool {
    prov.iter()
        .any(|p| fields.contains(&p.field.as_str()) && p.source_tag == "absent")
}

pub(crate) fn prov_has_share_mismatch(prov: &[FieldProvenance]) -> bool {
    prov.iter().any(|p| {
        matches!(p.field.as_str(), "diluted_shares" | "ttm_diluted_shares")
            && p.note
                .as_deref()
                .is_some_and(|n| n.contains("share_basis_magnitude_mismatch"))
    })
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ValuationGuards {
    pub strict_oe_available: bool,
    pub share_basis_valid: bool,
    pub debt_available: bool,
    pub cash_available: bool,
}

impl Default for ValuationGuards {
    fn default() -> Self {
        Self {
            strict_oe_available: true,
            share_basis_valid: true,
            debt_available: true,
            cash_available: true,
        }
    }
}

pub(crate) fn guards_from_provenance(
    ticker: &str,
    prov: &[FieldProvenance],
    diluted_shares: Decimal,
    ending_shares: Option<Decimal>,
) -> ValuationGuards {
    let strict_oe_available = !has_absent_provenance(prov, &["ttm_sbc", "sbc"]);
    let share_basis_valid = !is_share_basis_mismatched(ticker, false)
        && !prov_has_share_mismatch(prov)
        && !ending_shares
            .is_some_and(|ending| edgar::has_share_magnitude_mismatch(diluted_shares, ending));
    let debt_available = !has_absent_provenance(prov, &["ttm_total_debt", "total_debt"]);
    let cash_available = !has_absent_provenance(prov, &["ttm_cash_and_st", "cash_and_st"]);
    ValuationGuards {
        strict_oe_available,
        share_basis_valid,
        debt_available,
        cash_available,
    }
}

fn are_consecutive_fiscal_rows(rows_asc: &[AnnualMetricRow]) -> bool {
    for pair in rows_asc.windows(2) {
        let (Ok(d0), Ok(d1)) = (
            edgar::parse_date_days(&pair[0].period_end),
            edgar::parse_date_days(&pair[1].period_end),
        ) else {
            return false;
        };
        if !(300..=430).contains(&(d1 - d0)) {
            return false;
        }
    }
    true
}

pub(crate) fn last_consecutive_five_years(
    rows: &[AnnualMetricRow],
) -> Option<&[AnnualMetricRow; 5]> {
    rows.last_chunk::<5>()
        .filter(|last_five| are_consecutive_fiscal_rows(last_five.as_slice()))
}

pub(crate) fn from_annual(a: &AnnualFinancials) -> AnnualMetricRow {
    let cash_unavailable = has_absent_provenance(&a.provenance, &["cash_and_st"]);
    compute_row(RowInputs {
        label: format!("FY{}", a.fiscal_year),
        period_end: a.period_end.clone(),
        revenue: a.revenue,
        gross_profit: a.gross_profit,
        ebit: a.ebit,
        tax_expense: a.tax_expense,
        pretax_income: a.pretax_income,
        ocf: a.ocf,
        capex: a.capex,
        sbc: a.sbc,
        buybacks: a.buybacks,
        cash_and_st: (!cash_unavailable).then_some(a.cash_and_st).flatten(),
        total_debt: a.total_debt,
        equity: a.equity,
        diluted_shares: a.diluted_shares,
        tax_unavailable: has_absent_provenance(&a.provenance, &["tax_expense"]),
        sbc_unavailable: has_absent_provenance(&a.provenance, &["sbc"]),
        buybacks_unavailable: has_absent_provenance(&a.provenance, &["buybacks"]),
        debt_unavailable: has_absent_provenance(&a.provenance, &["total_debt"]),
    })
}

fn from_ttm(t: &TtmFinancials) -> AnnualMetricRow {
    let cash_unavailable =
        has_absent_provenance(&t.provenance, &["ttm_cash_and_st", "cash_and_st"]);
    compute_row(RowInputs {
        label: t.label.clone(),
        period_end: t.as_of_end.clone(),
        revenue: t.revenue,
        gross_profit: t.gross_profit,
        ebit: t.ebit,
        tax_expense: t.tax_expense,
        pretax_income: t.pretax_income,
        ocf: t.ocf,
        capex: t.capex,
        sbc: t.sbc,
        buybacks: t.buybacks,
        cash_and_st: (!cash_unavailable).then_some(t.cash_and_st).flatten(),
        total_debt: t.total_debt,
        equity: t.equity,
        diluted_shares: t.diluted_shares,
        tax_unavailable: has_absent_provenance(&t.provenance, &["ttm_tax_expense", "tax_expense"]),
        sbc_unavailable: has_absent_provenance(&t.provenance, &["ttm_sbc", "sbc"]),
        buybacks_unavailable: has_absent_provenance(&t.provenance, &["ttm_buybacks", "buybacks"]),
        debt_unavailable: has_absent_provenance(&t.provenance, &["ttm_total_debt", "total_debt"]),
    })
}

pub(crate) fn compute_valuation(
    basis_label: &str,
    row: &AnnualMetricRow,
    price_opt: Option<&PriceSnapshot>,
    assumptions: &ValuationAssumptions,
    guards: ValuationGuards,
) -> ValuationSnapshot {
    let shares = row.diluted_shares;
    let oe_opt = guards
        .strict_oe_available
        .then_some(row.strict_owner_earnings)
        .flatten();
    let per_share_allowed = guards.strict_oe_available && guards.share_basis_valid;
    let oe_per_share = if per_share_allowed && shares > Decimal::ZERO {
        oe_opt.map(|oe| oe / shares)
    } else {
        None
    };

    let fair_value_low = oe_per_share
        .filter(|v| *v > Decimal::ZERO)
        .map(|v| v * assumptions.multiple_low);
    let fair_value_high = oe_per_share
        .filter(|v| *v > Decimal::ZERO)
        .map(|v| v * assumptions.multiple_high);
    let strike_price = if per_share_allowed {
        assumptions.strike_price_override.or(fair_value_low)
    } else {
        None
    };

    let (
        market_cap,
        enterprise_value,
        yield_mcap,
        yield_ev,
        distance,
        implied_growth,
        expected_ret,
    ) = if let Some(p) = price_opt {
        let mcap = if guards.share_basis_valid && shares > Decimal::ZERO {
            Some(p.price * shares)
        } else {
            None
        };
        let ev = if guards.debt_available && guards.cash_available {
            match (mcap, row.net_debt) {
                (Some(m), Some(nd)) => Some(m + nd),
                _ => None,
            }
        } else {
            None
        };
        let ym = if per_share_allowed {
            match (oe_opt, mcap.filter(|m| *m > Decimal::ZERO)) {
                (Some(oe), Some(m)) => Some((oe / m) * hundred()),
                _ => None,
            }
        } else {
            None
        };
        let ye = if per_share_allowed {
            match (oe_opt, ev.filter(|e| *e > Decimal::ZERO)) {
                (Some(oe), Some(e)) => Some((oe / e) * hundred()),
                _ => None,
            }
        } else {
            None
        };
        let dist = strike_price
            .filter(|s| *s > Decimal::ZERO)
            .map(|s| ((p.price - s) / s) * hundred());
        let imp = ym.map(|y| assumptions.target_return_pct - y);
        let exp = ym.map(|y| y + assumptions.expected_growth_pct);
        (mcap, ev, ym, ye, dist, imp, exp)
    } else {
        (None, None, None, None, None, None, None)
    };

    ValuationSnapshot {
        basis_label: basis_label.to_owned(),
        period_end: row.period_end.clone(),
        strict_owner_earnings: oe_opt,
        shares_basis: shares,
        owner_earnings_per_share: oe_per_share,
        market_cap,
        enterprise_value,
        strict_fcf_yield_mcap_pct: yield_mcap,
        strict_fcf_yield_ev_pct: yield_ev,
        fair_value_low,
        fair_value_high,
        strike_price,
        distance_to_strike_pct: distance,
        implied_growth_for_target_pct: implied_growth,
        expected_total_return_pct: expected_ret,
    }
}

pub fn derive_strike_status(
    bucket: Bucket,
    has_annuals: bool,
    has_valid_price: bool,
    warnings: &[WarningFlag],
    fy_valuation: Option<&ValuationSnapshot>,
    ttm_valuation: Option<&ValuationSnapshot>,
) -> StrikeZoneStatus {
    if bucket == Bucket::TooHard {
        StrikeZoneStatus::TooHard
    } else if bucket == Bucket::Out {
        StrikeZoneStatus::Out
    } else if !has_annuals {
        StrikeZoneStatus::NoFinancials
    } else if warnings.iter().any(|w| w.severity == WarningSeverity::Red) {
        StrikeZoneStatus::WarningBlocked
    } else if !has_valid_price {
        StrikeZoneStatus::Wait
    } else {
        let primary = ttm_valuation.as_ref().or(fy_valuation.as_ref());
        match primary
            .filter(|v| v.strike_price.is_some())
            .and_then(|v| v.distance_to_strike_pct)
        {
            Some(dist) if dist <= Decimal::ZERO => StrikeZoneStatus::InStrikeZone,
            Some(dist) if dist <= Decimal::from(15) => StrikeZoneStatus::NearStrikeZone,
            _ => StrikeZoneStatus::Wait,
        }
    }
}

pub fn evaluate_sandbox(
    owner_earnings_per_share: Option<Decimal>,
    price: Option<Decimal>,
    multiple: Decimal,
    target_return_pct: Decimal,
    expected_growth_pct: Decimal,
) -> SandboxResult {
    let fair_value = owner_earnings_per_share
        .filter(|v| *v > Decimal::ZERO)
        .map(|v| v * multiple);
    let distance_to_strike_pct = match (price, fair_value) {
        (Some(p), Some(fv)) if fv > Decimal::ZERO => Some(((p - fv) / fv) * hundred()),
        _ => None,
    };
    let strict_fcf_yield_pct = match (owner_earnings_per_share, price) {
        (Some(oe), Some(p)) if p > Decimal::ZERO => Some((oe / p) * hundred()),
        _ => None,
    };
    let implied_growth_for_target_pct = strict_fcf_yield_pct.map(|y| target_return_pct - y);
    let expected_total_return_pct = strict_fcf_yield_pct.map(|y| y + expected_growth_pct);
    debug_assert!(fair_value.is_none_or(|fv| multiple <= Decimal::ZERO || fv > Decimal::ZERO));
    SandboxResult {
        fair_value,
        distance_to_strike_pct,
        strict_fcf_yield_pct,
        implied_growth_for_target_pct,
        expected_total_return_pct,
    }
}

mod report;
mod share_basis;
#[cfg(test)]
mod tests;

pub use report::build_report;
pub(crate) use report::{
    AnnualReportBasis, MetricReportInputs, TtmReportBasis, build_report_from_metrics,
};
#[cfg(test)]
use share_basis::is_non_common_syntax_only;
pub(crate) use share_basis::{
    UNRESOLVED_SHARE_BASIS_TITLE, are_verified_common_share_class_siblings, is_non_common_ticker,
    is_non_us_exchange_ticker, is_share_basis_mismatched, is_supplemental_security_ticker,
    is_unresolved_facts_ticker, latest_summary_filing_end, share_basis_mismatch_warning,
    ticker_matches_issuer_name, unresolved_share_basis_warning,
};

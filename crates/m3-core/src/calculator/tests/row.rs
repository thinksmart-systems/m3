use super::{AnnualFinancials, Decimal, FieldProvenance, from_annual};

pub(super) fn annual_row(yr: i32, shares: i64, ocf: i64, capex: i64, sbc: i64) -> AnnualFinancials {
    AnnualFinancials {
        fiscal_year: yr,
        period_end: format!("{yr}-12-31"),
        filed: None,
        revenue: Decimal::from(1000),
        gross_profit: Decimal::from(700),
        ebit: Decimal::from(300),
        tax_expense: Decimal::from(60),
        pretax_income: Decimal::from(300),
        ocf: Decimal::from(ocf),
        capex: Decimal::from(capex),
        sbc: Decimal::from(sbc),
        buybacks: Decimal::from(50),
        cash_and_st: Some(Decimal::from(200)),
        total_debt: Decimal::from(400),
        equity: Decimal::from(800),
        diluted_shares: Decimal::from(shares),
        ending_shares: Decimal::from(shares),
        provenance: Vec::new(),
    }
}

#[test]
fn annual_row_preserves_the_distinct_denominators_and_cash_flow_deductions() {
    let row = from_annual(&annual_row(2025, 100, 400, 70, 60));
    assert_eq!(row.gross_margin_pct, Some(Decimal::from(70)));
    assert_eq!(row.nopat, Some(Decimal::from(240)));
    assert_eq!(row.invested_capital, Some(Decimal::from(1000)));
    assert_eq!(row.roic_pct, Some(Decimal::from(24)));
    assert_eq!(row.roic_total_capital_pct, Some(Decimal::from(20)));
    assert_eq!(row.roic_note, None);
    assert_eq!(row.sbc_to_ocf_pct, Some(Decimal::from(15)));
    assert_eq!(row.fcf, Decimal::from(330));
    assert_eq!(row.strict_owner_earnings, Some(Decimal::from(270)));
    assert_eq!(row.net_debt, Some(Decimal::from(200)));
    assert_eq!(row.cash_and_st, Some(Decimal::from(200)));
}

#[test]
fn zero_denominators_are_not_ratios_and_tax_uses_the_fallback() {
    let mut annual = annual_row(2025, 100, 0, 70, 60);
    annual.revenue = Decimal::ZERO;
    annual.pretax_income = Decimal::ZERO;
    annual.total_debt = Decimal::ZERO;
    annual.equity = Decimal::ZERO;
    annual.cash_and_st = Some(Decimal::ZERO);
    let row = from_annual(&annual);
    assert_eq!(row.gross_margin_pct, None);
    assert_eq!(row.nopat, Some(Decimal::from(237)));
    assert_eq!(row.invested_capital, Some(Decimal::ZERO));
    assert_eq!(row.roic_pct, None);
    assert_eq!(row.roic_total_capital_pct, None);
    assert_eq!(
        row.roic_note.as_deref(),
        Some("net_cash_exceeds_book_capital")
    );
    assert_eq!(row.sbc_to_ocf_pct, None);
    assert_eq!(row.fcf, Decimal::from(-70));
}

#[test]
fn pretax_profit_uses_tax_bounds_but_a_loss_uses_the_fallback() {
    let mut annual = annual_row(2025, 100, 400, 70, 60);
    for (pretax, expense, nopat) in [(300, 180, 195), (300, -30, 300), (-300, 60, 237)] {
        annual.pretax_income = Decimal::from(pretax);
        annual.tax_expense = Decimal::from(expense);
        assert_eq!(from_annual(&annual).nopat, Some(Decimal::from(nopat)));
    }
}

#[test]
fn missing_fact_suppresses_only_its_dependent_metrics() {
    for (field, note, total_capital_roic) in [
        ("tax_expense", "tax_expense_unavailable", None),
        ("total_debt", "total_debt_unavailable", None),
        (
            "cash_and_st",
            "cash_and_st_unavailable",
            Some(Decimal::from(20)),
        ),
    ] {
        let mut annual = annual_row(2025, 100, 400, 70, 60);
        annual.provenance.push(FieldProvenance {
            field: field.into(),
            source_tag: "absent".into(),
            filed: None,
            period_end: annual.period_end.clone(),
            note: None,
        });
        let row = from_annual(&annual);
        assert_eq!(row.roic_pct, None, "{field}");
        assert_eq!(row.roic_note.as_deref(), Some(note), "{field}");
        assert_eq!(row.roic_total_capital_pct, total_capital_roic, "{field}");
        assert_eq!(row.invested_capital.is_some(), field == "tax_expense");
        assert_eq!(row.net_debt.is_some(), field == "tax_expense");
        assert_eq!(row.cash_and_st.is_none(), field == "cash_and_st");
        assert_eq!(row.nopat.is_none(), field == "tax_expense");
        assert_eq!(row.strict_owner_earnings, Some(Decimal::from(270)));
    }

    let mut annual = annual_row(2025, 100, 400, 70, 60);
    annual.cash_and_st = None;
    let row = from_annual(&annual);
    assert_eq!(row.roic_note.as_deref(), Some("cash_and_st_unavailable"));
    assert_eq!(row.net_debt, None);
    assert_eq!(row.roic_total_capital_pct, Some(Decimal::from(20)));
}

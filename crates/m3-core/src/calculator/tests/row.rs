use super::{
    AnnualFinancials, AnnualReportBasis, Decimal, FieldProvenance, MetricReportInputs,
    build_report_from_metrics, from_annual, sample_company,
};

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

pub(super) fn annual_history() -> MetricReportInputs {
    let shares = [160, 140, 120, 110, 100, 90];
    MetricReportInputs {
        raw_sha256: None,
        annuals: (2020..)
            .zip(shares)
            .map(|(year, shares)| {
                let annual = annual_row(year, shares, 400, 70, 60);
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
fn share_change_uses_distinct_three_and_five_year_bases() {
    let company = sample_company();
    let mut history = annual_history();
    let report = build_report_from_metrics(&company, &history, None, 1);
    assert_eq!(report.share_change_3y_pct, Some(Decimal::from(-25)));
    assert_eq!(report.share_change_5y_pct, Some(Decimal::new(-4375, 2)));

    history.annuals.remove(0);
    let report = build_report_from_metrics(&company, &history, None, 1);
    assert_eq!(report.share_change_3y_pct, Some(Decimal::from(-25)));
    assert_eq!(report.share_change_5y_pct, None);
}

#[test]
fn zero_share_bases_suppress_only_the_comparison_using_them() {
    let company = sample_company();
    for (start, three_year_change, five_year_change) in [
        (0, Some(Decimal::from(-25)), None),
        (2, None, Some(Decimal::new(-4375, 2))),
    ] {
        let mut history = annual_history();
        history.annuals[start].row.diluted_shares = Decimal::ZERO;
        history.annuals[start].ending_shares = Decimal::ZERO;
        let report = build_report_from_metrics(&company, &history, None, 1);
        assert_eq!(report.share_change_3y_pct, three_year_change);
        assert_eq!(report.share_change_5y_pct, five_year_change);
    }
}

#[test]
fn either_endpoint_can_make_a_share_comparison_unreliable() {
    let company = sample_company();
    for index in [0, 5] {
        for flagged_in_provenance in [false, true] {
            let mut history = annual_history();
            let annual = &mut history.annuals[index];
            if flagged_in_provenance {
                annual.provenance.push(FieldProvenance {
                    field: "diluted_shares".into(),
                    source_tag: "us-gaap:WeightedAverageNumberOfDilutedSharesOutstanding".into(),
                    filed: None,
                    period_end: annual.row.period_end.clone(),
                    note: Some("share_basis_magnitude_mismatch".into()),
                });
            } else {
                annual.ending_shares *= Decimal::from(1000);
            }
            let report = build_report_from_metrics(&company, &history, None, 1);
            assert_eq!(report.share_change_5y_pct, None);
            assert_eq!(
                report.share_change_3y_pct,
                (index == 0).then_some(Decimal::from(-25))
            );
        }
    }
}

#[test]
fn consecutive_rows_outside_the_calendar_window_are_not_five_year_changes() {
    let company = sample_company();
    let start = chrono::NaiveDate::from_ymd_opt(2020, 1, 1).expect("valid date");
    for (step, expected) in [
        (329, None),
        (330, Some(Decimal::new(-4375, 2))),
        (400, Some(Decimal::new(-4375, 2))),
        (401, None),
    ] {
        let mut history = annual_history();
        for (index, annual) in history.annuals.iter_mut().enumerate() {
            annual.row.period_end = (start + chrono::Days::new(index as u64 * step)).to_string();
        }
        let report = build_report_from_metrics(&company, &history, None, 1);
        assert_eq!(report.share_change_5y_pct, expected, "{step} days per row");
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

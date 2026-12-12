use super::valuation::quote;
use super::*;

const YTD_CAPEX: &str = "YTD_CAPEX_EXCEEDS_OCF";
const QUARTER_CAPEX: &str = "LATEST_Q_CAPEX_EXCEEDS_OCF";

fn has(report: &MungerReport, code: &str) -> bool {
    report.warnings.iter().any(|w| w.code == code)
}

fn absent(field: &str, end: &str) -> FieldProvenance {
    FieldProvenance {
        field: field.into(),
        source_tag: "absent".into(),
        period_end: end.into(),
        filed: None,
        note: None,
    }
}

fn report(annual: AnnualFinancials, missing: Option<&str>) -> MungerReport {
    let mut provenance = vec![FieldProvenance {
        field: "diluted_shares".into(),
        source_tag: "us-gaap:WeightedAverageNumberOfDilutedSharesOutstanding".into(),
        period_end: annual.period_end.clone(),
        filed: None,
        note: None,
    }];
    provenance.extend(missing.map(|field| absent(field, &annual.period_end)));
    let inputs = MetricReportInputs {
        raw_sha256: None,
        annuals: vec![AnnualReportBasis {
            row: from_annual(&annual),
            ending_shares: annual.ending_shares,
            provenance,
        }],
        ttm: None,
    };
    build_report_from_metrics(&sample_company(), &inputs, Some(&quote(8)), 1)
}

#[test]
fn restored_metrics_do_not_override_missing_fact_provenance() {
    let annual = annual_row(2025, 100, 310, 70, 40);
    for (field, debt) in [
        ("total_debt", None),
        ("cash_and_st", None),
        ("sbc", Some(Decimal::from(200))),
    ] {
        // The report builder may receive previously calculated rows from the lake.
        let report = report(annual.clone(), Some(field));
        let fy = report.fy_valuation.as_ref().unwrap();
        assert_eq!(fy.market_cap, Some(Decimal::from(800)));
        assert_eq!(fy.enterprise_value, debt.map(|nd| Decimal::from(800) + nd));
        assert_eq!(fy.strict_fcf_yield_ev_pct, None);
        let yield_pct = (field != "sbc").then(|| Decimal::from(25));
        assert_eq!(fy.strict_fcf_yield_mcap_pct, yield_pct);
        assert_eq!(report.net_debt, debt, "{field}");
        assert_eq!(report.net_debt_to_owner_earnings, None, "{field}");
        assert!(has(&report, "DATA_UNAVAILABLE"), "{field}");
    }
}

#[test]
fn net_debt_warnings_distinguish_a_high_multiple_from_nonpositive_earnings() {
    for (ocf, net_debt, ratio, high, negative_earnings, debt_warning) in [
        (310, 600, Some(3), false, false, false),
        (310, 800, Some(4), true, false, false),
        (310, 0, Some(0), false, false, false),
        (110, 200, None, false, true, true),
        (110, 0, None, false, true, false),
        (90, -100, None, false, true, false),
    ] {
        let mut annual = annual_row(2025, 100, ocf, 70, 40);
        annual.total_debt = Decimal::from(net_debt + 200);
        let report = report(annual, None);
        assert_eq!(report.net_debt, Some(Decimal::from(net_debt)));
        assert_eq!(report.net_debt_to_owner_earnings, ratio.map(Decimal::from));
        assert_eq!(has(&report, "HIGH_NET_DEBT"), high);
        assert_eq!(has(&report, "NEGATIVE_STRICT_OE"), negative_earnings);
        assert_eq!(has(&report, "NET_DEBT_WITH_NEG_OE"), debt_warning);
    }
}

#[test]
fn dilution_warning_requires_more_than_two_percent_growth_over_three_years() {
    let mut inputs = row::annual_history();
    inputs.annuals[2].row.diluted_shares = Decimal::from(100);
    for (shares, expected) in [(102, false), (103, true)] {
        inputs.annuals[5].row.diluted_shares = Decimal::from(shares);
        let report = build_report_from_metrics(&sample_company(), &inputs, None, 1);
        assert_eq!(has(&report, "SHARE_DILUTION"), expected);
    }
}

#[test]
fn listing_mismatches_are_reported_even_before_financials_arrive() {
    let mut company = sample_company();
    for (ticker, mismatch) in [("TEST", false), ("brk-b", true), ("BRK.B", true)] {
        company.ticker = ticker.into();
        let report = build_report(&company, None, None, 1);
        assert_eq!(report.status, StrikeZoneStatus::NoFinancials);
        assert_eq!(has(&report, "SHARE_BASIS_MISMATCH"), mismatch, "{ticker}");
    }
}

#[test]
fn the_sbc_warning_requires_more_than_a_quarter_of_operating_cash_flow() {
    for (sbc, expected) in [(100, false), (101, true)] {
        let annual = annual_row(2025, 100, 400, 70, sbc);
        let report = report(annual, None);
        assert_eq!(has(&report, "HIGH_SBC_BURDEN"), expected);
    }
}

#[test]
fn capex_warns_only_above_ocf_and_prioritizes_the_ytd_period() {
    for (ytd, quarter, missing, expected) in [
        (132, 51, None, Some(YTD_CAPEX)),
        (127, 51, None, Some(QUARTER_CAPEX)),
        (126, 42, None, None),
        (126, 41, None, None),
        (132, 51, Some("ytd_capex"), None),
        (126, 51, Some("ytd_ocf"), None),
    ] {
        let mut facts = quarterly_facts();
        let ttm = facts.ttm.as_mut().unwrap();
        ttm.latest_ytd.capex = Some(Decimal::from(ytd));
        ttm.latest_ytd.latest_quarter_capex = Some(Decimal::from(quarter));
        ttm.provenance
            .extend(missing.map(|field| absent(field, &ttm.as_of_end)));
        let report = build_report(&sample_company(), Some(&facts), None, 3);
        for code in [YTD_CAPEX, QUARTER_CAPEX] {
            assert_eq!(
                has(&report, code),
                expected == Some(code),
                "{code}: YTD {ytd}, Q3 {quarter}, {missing:?}"
            );
        }
        let blocked = report.status == StrikeZoneStatus::WarningBlocked;
        assert_eq!(blocked, expected.is_some());
    }
}

#[test]
fn buybacks_halted_requires_reported_positive_annual_and_zero_ytd_buybacks() {
    for (annual, ytd, abs_fy, abs_ytd, expected) in [
        (10, Some(0), false, false, true),
        (0, Some(0), false, false, false),
        (10, Some(1), false, false, false),
        (10, None, false, false, false),
        (10, Some(0), true, false, false),
        (10, Some(0), false, true, false),
    ] {
        let mut inputs = row::annual_history();
        let fy = inputs.annuals.last_mut().unwrap();
        fy.row.buybacks = Some(Decimal::from(annual));
        fy.provenance
            .extend(abs_fy.then(|| absent("buybacks", &fy.row.period_end)));
        let mut ttm = quarterly_facts().ttm.unwrap();
        ttm.latest_ytd.buybacks = ytd.map(Decimal::from);
        let missing = abs_ytd.then(|| absent("ytd_buybacks", &ttm.as_of_end));
        inputs.ttm = Some(TtmReportBasis {
            row: from_ttm(&ttm),
            ending_shares: Some(ttm.ending_shares),
            latest_ytd: ttm.latest_ytd,
            provenance: missing.into_iter().collect(),
        });
        let report = build_report_from_metrics(&sample_company(), &inputs, None, 3);
        assert_eq!(
            has(&report, "BUYBACKS_HALTED"),
            expected,
            "FY {annual}, YTD {ytd:?}, absent FY {abs_fy}, absent YTD {abs_ytd}"
        );
    }
}

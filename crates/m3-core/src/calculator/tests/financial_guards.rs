use super::{
    AnnualFinancials, AnnualReportBasis, Decimal, FieldProvenance, MetricReportInputs,
    MungerReport, PriceSnapshot, RawCompanyFactsSummary, annual_row, build_report,
    build_report_from_metrics, from_annual, sample_company,
};

fn report(annual: AnnualFinancials, absent: Option<&str>) -> MungerReport {
    let row = from_annual(&annual);
    let provenance = absent
        .map(|field| FieldProvenance {
            field: field.into(),
            source_tag: "absent".into(),
            filed: None,
            period_end: annual.period_end,
            note: None,
        })
        .into_iter()
        .collect();
    let inputs = MetricReportInputs {
        raw_sha256: None,
        annuals: vec![AnnualReportBasis {
            row,
            ending_shares: annual.ending_shares,
            provenance,
        }],
        ttm: None,
    };
    build_report_from_metrics(&sample_company(), &inputs, None, 1)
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
        assert_eq!(report.net_debt, debt, "{field}");
        assert_eq!(report.net_debt_to_owner_earnings, None, "{field}");
        assert!(
            report.warnings.iter().any(|w| w.code == "DATA_UNAVAILABLE"),
            "{field}"
        );
    }
}

#[test]
fn net_debt_warnings_distinguish_a_high_multiple_from_nonpositive_earnings() {
    for (ocf, net_debt, ratio, high, negative_earnings, debt_with_negative_earnings) in [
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
        let has = |code| report.warnings.iter().any(|w| w.code == code);
        assert_eq!(has("HIGH_NET_DEBT"), high, "OCF {ocf}, debt {net_debt}");
        assert_eq!(
            has("NEGATIVE_STRICT_OE"),
            negative_earnings,
            "OCF {ocf}, debt {net_debt}"
        );
        assert_eq!(
            has("NET_DEBT_WITH_NEG_OE"),
            debt_with_negative_earnings,
            "OCF {ocf}, debt {net_debt}"
        );
    }
}

#[test]
fn the_sbc_warning_requires_more_than_a_quarter_of_operating_cash_flow() {
    for (sbc, expected) in [(100, false), (101, true)] {
        let annual = annual_row(2025, 100, 400, 70, sbc);
        let report = report(annual, None);
        assert_eq!(
            report.warnings.iter().any(|w| w.code == "HIGH_SBC_BURDEN"),
            expected
        );
    }
}

#[test]
fn absent_sbc_or_debt_suppresses_dependent_metrics_and_strike() {
    let company = sample_company();
    let mut ann = annual_row(2025, 100, 350, 50, 20);
    ann.provenance = vec![
        FieldProvenance {
            field: "sbc".to_owned(),
            source_tag: "absent".to_owned(),
            filed: None,
            period_end: "2025-12-31".to_owned(),
            note: None,
        },
        FieldProvenance {
            field: "total_debt".to_owned(),
            source_tag: "absent".to_owned(),
            filed: None,
            period_end: "2025-12-31".to_owned(),
            note: None,
        },
    ];
    let facts = RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: "AIT".into(),
        entity_name: "Test Co".into(),
        cik: "0000109563".into(),
        source_url: "https://sec.test".into(),
        raw_sha256: "abc".into(),
        fetched_at_ms: 1,
        annuals: vec![ann],
        ttm: None,
        manual_note: None,
    };
    let price = PriceSnapshot {
        schema_version: 1,
        symbol: "AIT".into(),
        price: Decimal::from(50),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NYQ".into(),
        market_time_ms: Some(1_760_000_000_000),
        fetched_at_ms: 10,
        source_url: "https://price.test".into(),
    };
    let report = build_report(&company, Some(&facts), Some(&price), 10);
    assert!(report.annual_rows[0].roic_pct.is_none());
    assert_eq!(
        report.annual_rows[0].roic_note.as_deref(),
        Some("total_debt_unavailable")
    );
    assert!(report.annual_rows[0].roic_total_capital_pct.is_none());
    assert!(report.annual_rows[0].sbc.is_none());
    assert!(report.annual_rows[0].strict_owner_earnings.is_none());
    assert!(report.annual_rows[0].total_debt.is_none());
    assert!(report.annual_rows[0].net_debt.is_none());
    assert!(report.annual_rows[0].invested_capital.is_none());
    assert!(report.roic_5y_avg_pct.is_none());
    let fy = report.fy_valuation.unwrap();
    assert!(fy.strict_owner_earnings.is_none());
    assert!(fy.strike_price.is_none());
    assert!(fy.strict_fcf_yield_mcap_pct.is_none());
}

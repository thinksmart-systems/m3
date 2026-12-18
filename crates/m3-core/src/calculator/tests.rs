use super::*;
use crate::model::{CompanyEntry, MungerReport, RawCompanyFactsSummary};
use crate::model::{DataSource, YtdPeriodFinancials};

fn sample_company() -> CompanyEntry {
    CompanyEntry {
        ticker: "TEST".into(),
        name: "Test Co".into(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0000000001".into()),
        currency: "USD".into(),
        circle: "软件".into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(20),
            multiple_high: Decimal::from(25),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(7),
            strike_price_override: None,
        },
    }
}

mod financial_guards;
mod row;
mod share_classes;
mod statistics;
mod ticker_classification;
mod valuation;
use row::annual_row;

#[test]
fn calculates_strict_oe_roic_strike_and_warnings() {
    let company = sample_company();
    let facts = RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: "TEST".into(),
        entity_name: "Test Co".into(),
        cik: "0000000001".into(),
        source_url: "https://test".into(),
        raw_sha256: "abc".into(),
        fetched_at_ms: 1,
        annuals: vec![
            annual_row(2021, 102, 290, 50, 30),
            annual_row(2022, 100, 300, 50, 30),
            annual_row(2023, 98, 310, 50, 30),
            annual_row(2024, 95, 320, 50, 30),
            annual_row(2025, 90, 350, 50, 100), // strict OE = 200; SBC/OCF = 28.57% -> Amber
        ],
        ttm: None,
        manual_note: None,
    };
    let price = PriceSnapshot {
        schema_version: 1,
        symbol: "TEST".into(),
        price: Decimal::from(40),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: None,
        fetched_at_ms: 2,
        source_url: "https://price".into(),
    };
    let report = build_report(&company, Some(&facts), Some(&price), 3);
    let fy = report.fy_valuation.unwrap();
    // strict OE = 200, shares = 90 -> OE/share = 2.2222...
    // fair_value_low (20x) = 44.4444... -> price 40 is IN STRIKE ZONE!
    assert_eq!(fy.strict_owner_earnings, Some(Decimal::from(200)));
    assert_eq!(report.status, StrikeZoneStatus::InStrikeZone);
    assert!(report.warnings.iter().any(|w| w.code == "HIGH_SBC_BURDEN"));
    // 3Y shares: (90 - 100) / 100 = -10%
    assert_eq!(report.share_change_3y_pct, Some(Decimal::from(-10)));
    // ROIC check: tax = 20%, NOPAT = 240, IC = 400 + 800 - 200 = 1000 => ROIC = 24%
    assert_eq!(report.roic_5y_avg_pct, Some(Decimal::from(24)));
}

fn quarterly_facts() -> RawCompanyFactsSummary {
    RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: "TEST".into(),
        entity_name: "Test Co".into(),
        cik: "0000000001".into(),
        source_url: "https://test".into(),
        raw_sha256: "abc".into(),
        fetched_at_ms: 1,
        annuals: vec![annual_row(2025, 100, 350, 50, 20)],
        ttm: Some(TtmFinancials {
            as_of_end: "2026-09-30".into(),
            label: "TTM (2026-09-30)".into(),
            revenue: Decimal::from(1100),
            gross_profit: Decimal::from(750),
            ebit: Decimal::from(310),
            tax_expense: Decimal::from(60),
            pretax_income: Decimal::from(310),
            ocf: Decimal::from(340),
            capex: Decimal::from(280),
            sbc: Decimal::from(30),
            buybacks: Decimal::ZERO,
            cash_and_st: Some(Decimal::from(200)),
            total_debt: Decimal::from(500),
            equity: Decimal::from(900),
            diluted_shares: Decimal::from(100),
            ending_shares: Decimal::from(100),
            latest_ytd: YtdPeriodFinancials {
                period_label: "2026 Q3 YTD".into(),
                start: "2026-01-01".into(),
                end: "2026-09-30".into(),
                filed: None,
                revenue: Some(Decimal::from(800)),
                ocf: Some(Decimal::from(127)),
                capex: Some(Decimal::from(132)),
                sbc: Some(Decimal::from(23)),
                buybacks: Some(Decimal::ZERO),
                latest_quarter_label: Some("Q3".into()),
                latest_quarter_ocf: Some(Decimal::from(42)),
                latest_quarter_capex: Some(Decimal::from(51)),
                latest_quarter_sbc: Some(Decimal::from(8)),
                latest_quarter_buybacks: Some(Decimal::ZERO),
            },
            provenance: Vec::new(),
        }),
        manual_note: None,
    }
}

#[test]
fn capex_exceeding_ocf_in_ytd_triggers_warning_blocked() {
    let report = build_report(&sample_company(), Some(&quarterly_facts()), None, 3);
    assert_eq!(report.status, StrikeZoneStatus::WarningBlocked);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == "YTD_CAPEX_EXCEEDS_OCF")
    );
    assert!(report.warnings.iter().any(|w| w.code == "BUYBACKS_HALTED"));
}

#[test]
fn sandbox_recalculates_reverse_growth_correctly() {
    let res = evaluate_sandbox(
        Some(Decimal::from(5)),
        Some(Decimal::from(100)),
        Decimal::from(18),
        Decimal::from(10),
        Decimal::from(7),
    );
    // yield = 5/100 = 5%; target 10% -> implied growth = 5%; expected = 5 + 7 = 12%
    // fair value = 5 * 18 = 90 -> distance = (100 - 90)/90 = 11.111...%
    assert_eq!(res.fair_value, Some(Decimal::from(90)));
    assert_eq!(res.strict_fcf_yield_pct, Some(Decimal::from(5)));
    assert_eq!(res.implied_growth_for_target_pct, Some(Decimal::from(5)));
    assert_eq!(res.expected_total_return_pct, Some(Decimal::from(12)));
}

#[test]
fn out_bucket_sets_out_strike_status() {
    let mut company = sample_company();
    company.bucket = Bucket::Out;
    let report = build_report(&company, None, None, 10);
    assert_eq!(report.bucket, Bucket::Out);
    assert_eq!(report.status, StrikeZoneStatus::Out);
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

#[test]
fn non_consecutive_fiscal_years_and_share_magnitude_mismatch_suppress_metrics() {
    let mut company = sample_company();
    company.ticker = "GTEC".into();
    let mut gapped = vec![
        annual_row(2018, 100, 300, 50, 10),
        annual_row(2019, 100, 310, 50, 10),
        annual_row(2023, 100, 320, 50, 10),
        annual_row(2024, 100, 330, 50, 10),
        annual_row(2025, 100, 340, 50, 10),
    ];
    // Also simulate CIX-like thousandfold share mismatch on latest annual
    gapped[4].diluted_shares = Decimal::from(12_337);
    gapped[4].ending_shares = Decimal::from(12_336_657);
    let facts = RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: "GTEC".into(),
        entity_name: "Gap Corp".into(),
        cik: "0001735041".into(),
        source_url: "https://sec.test".into(),
        raw_sha256: "gap".into(),
        fetched_at_ms: 1,
        annuals: gapped,
        ttm: None,
        manual_note: None,
    };
    let price = PriceSnapshot {
        schema_version: 1,
        symbol: "GTEC".into(),
        price: Decimal::from(40),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: Some(1_760_000_000_000),
        fetched_at_ms: 10,
        source_url: "https://price.test".into(),
    };
    let report = build_report(&company, Some(&facts), Some(&price), 10);
    assert!(report.roic_5y_avg_pct.is_none());
    assert!(report.gross_margin_5y_avg_pct.is_none());
    assert!(report.share_change_3y_pct.is_none());
    let fy = report.fy_valuation.unwrap();
    assert!(fy.strike_price.is_none());
    assert!(fy.strict_fcf_yield_mcap_pct.is_none());
    assert!(report.warnings.iter().any(|w| {
        w.code == "SHARE_BASIS_MISMATCH" && w.title == "财报稀释股本与流通股本口径异常"
    }));
}

#[test]
fn partial_5y_null_roic_and_absent_debt_suppress_5y_average_and_ev() {
    let company = sample_company();
    let mut sfm = vec![
        annual_row(2021, 100, 300, 50, 10),
        annual_row(2022, 100, 310, 50, 10),
        annual_row(2023, 100, 320, 50, 10),
        annual_row(2024, 100, 330, 50, 10),
        annual_row(2025, 100, 340, 50, 10),
    ];
    for row in &mut sfm[3..5] {
        row.total_debt = Decimal::ZERO;
        row.provenance.push(FieldProvenance {
            field: "total_debt".into(),
            source_tag: "absent".into(),
            filed: None,
            period_end: row.period_end.clone(),
            note: Some("absent_in_xbrl_assumed_zero".into()),
        });
    }
    let facts = RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: "SFM".into(),
        entity_name: "Sprouts Test".into(),
        cik: "0001575515".into(),
        source_url: "https://sec.test".into(),
        raw_sha256: "sfm".into(),
        fetched_at_ms: 1,
        annuals: sfm,
        ttm: None,
        manual_note: None,
    };
    let price = PriceSnapshot {
        schema_version: 1,
        symbol: "SFM".into(),
        price: Decimal::from(50),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: Some(1_760_000_000_000),
        fetched_at_ms: 10,
        source_url: "https://price.test".into(),
    };
    let report = build_report(&company, Some(&facts), Some(&price), 10);
    assert!(report.roic_5y_avg_pct.is_none());
    assert!(report.roic_5y_stddev_pct.is_none());
    // Gross profit is present in all 5 consecutive years, so GM 5Y remains available.
    assert!(report.gross_margin_5y_avg_pct.is_some());
    assert!(report.net_debt.is_none());
    assert!(report.net_debt_to_owner_earnings.is_none());
    let fy = report.fy_valuation.unwrap();
    assert!(fy.enterprise_value.is_none());
    assert!(fy.strict_fcf_yield_ev_pct.is_none());
}

#[test]
fn absent_ytd_buybacks_does_not_issue_buybacks_halted() {
    let company = sample_company();
    let fy = annual_row(2025, 100, 350, 50, 20);
    let facts = RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: "BDX".into(),
        entity_name: "Becton Test".into(),
        cik: "0000010795".into(),
        source_url: "https://sec.test".into(),
        raw_sha256: "bdx".into(),
        fetched_at_ms: 1,
        annuals: vec![fy],
        ttm: Some(TtmFinancials {
            as_of_end: "2026-03-31".into(),
            label: "TTM (2026-03-31)".into(),
            revenue: Decimal::from(1000),
            gross_profit: Decimal::from(700),
            ebit: Decimal::from(300),
            tax_expense: Decimal::from(60),
            pretax_income: Decimal::from(300),
            ocf: Decimal::from(350),
            capex: Decimal::from(50),
            sbc: Decimal::from(20),
            buybacks: Decimal::from(50),
            cash_and_st: Some(Decimal::from(200)),
            total_debt: Decimal::from(400),
            equity: Decimal::from(800),
            diluted_shares: Decimal::from(100),
            ending_shares: Decimal::from(100),
            latest_ytd: YtdPeriodFinancials {
                period_label: "2026 Q2 YTD".into(),
                start: "2025-10-01".into(),
                end: "2026-03-31".into(),
                filed: None,
                revenue: Some(Decimal::from(500)),
                ocf: Some(Decimal::from(180)),
                capex: Some(Decimal::from(25)),
                sbc: Some(Decimal::from(10)),
                buybacks: None,
                latest_quarter_label: None,
                latest_quarter_ocf: None,
                latest_quarter_capex: None,
                latest_quarter_sbc: None,
                latest_quarter_buybacks: None,
            },
            provenance: vec![FieldProvenance {
                field: "ytd_buybacks".into(),
                source_tag: "absent".into(),
                filed: None,
                period_end: "2026-03-31".into(),
                note: Some("absent_in_10q_assumed_zero".into()),
            }],
        }),
        manual_note: None,
    };
    let report = build_report(&company, Some(&facts), None, 10);
    assert!(
        report
            .latest_ytd
            .as_ref()
            .is_some_and(|y| y.buybacks.is_none())
    );
    assert!(
        !report.warnings.iter().any(|w| w.code == "BUYBACKS_HALTED"),
        "absent ytd_buybacks must never trigger BUYBACKS_HALTED"
    );
}

#[test]
fn non_common_warrant_and_absent_cash_suppress_valuation_and_roic_uniformly() {
    let mut warrant = sample_company();
    warrant.ticker = "SBCWW".into();
    let fy = annual_row(2025, 100, 350, 50, 20);
    let mut facts = RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: "SBCWW".into(),
        entity_name: "SBC Warrant Co".into(),
        cik: "0000000099".into(),
        source_url: "https://sec.test".into(),
        raw_sha256: "warrant".into(),
        fetched_at_ms: 1,
        annuals: vec![fy.clone()],
        ttm: Some(TtmFinancials {
            as_of_end: "2026-09-30".into(),
            label: "TTM (2026-09-30)".into(),
            revenue: Decimal::from(1000),
            gross_profit: Decimal::from(700),
            ebit: Decimal::from(300),
            tax_expense: Decimal::from(60),
            pretax_income: Decimal::from(300),
            ocf: Decimal::from(350),
            capex: Decimal::from(50),
            sbc: Decimal::from(20),
            buybacks: Decimal::from(10),
            cash_and_st: Some(Decimal::from(200)),
            total_debt: Decimal::from(400),
            equity: Decimal::from(800),
            diluted_shares: Decimal::from(100),
            ending_shares: Decimal::from(100),
            latest_ytd: YtdPeriodFinancials {
                period_label: "2026 Q3 YTD".into(),
                start: "2026-01-01".into(),
                end: "2026-09-30".into(),
                filed: None,
                revenue: Some(Decimal::from(700)),
                ocf: Some(Decimal::from(250)),
                capex: Some(Decimal::from(30)),
                sbc: Some(Decimal::from(15)),
                buybacks: Some(Decimal::from(5)),
                latest_quarter_label: None,
                latest_quarter_ocf: None,
                latest_quarter_capex: None,
                latest_quarter_sbc: None,
                latest_quarter_buybacks: None,
            },
            provenance: vec![FieldProvenance {
                field: "ttm_cash_and_st".into(),
                source_tag: "absent".into(),
                filed: None,
                period_end: "2026-09-30".into(),
                note: Some("ambiguous_marketable_securities".into()),
            }],
        }),
        manual_note: None,
    };
    let snap = PriceSnapshot {
        schema_version: 1,
        symbol: "SBCWW".into(),
        price: Decimal::from(5),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NASDAQ".into(),
        market_time_ms: Some(10),
        fetched_at_ms: 10,
        source_url: "https://test".into(),
    };
    let rep = build_report(&warrant, Some(&facts), Some(&snap), 10);
    assert_eq!(rep.latest_filing_end.as_deref(), Some("2026-09-30"));
    assert_eq!(
        latest_summary_filing_end(&facts),
        rep.latest_filing_end.as_deref()
    );
    assert!(rep.warnings.iter().any(|w| {
        w.code == "SHARE_BASIS_MISMATCH" && w.title == "股本口径与报价类别不一致"
    }));
    assert!(rep.warnings.iter().any(|w| w.code == "DATA_UNAVAILABLE"));
    assert_eq!(rep.fy_valuation.as_ref().unwrap().strike_price, None);
    assert_eq!(rep.ttm_valuation.as_ref().unwrap().strike_price, None);
    assert_eq!(
        rep.ttm_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );
    assert_eq!(rep.ttm_row.as_ref().unwrap().roic_pct, None);
    assert_eq!(rep.ttm_row.as_ref().unwrap().invested_capital, None);
    assert_eq!(rep.ttm_row.as_ref().unwrap().cash_and_st, None);
    assert_eq!(rep.net_debt, None);
    assert_eq!(rep.net_debt_to_owner_earnings, None);

    let company = sample_company();
    facts.ticker.clone_from(&company.ticker);
    let report = build_report(&company, Some(&facts), None, 10);
    let strike = Some(Decimal::from(56));
    assert_eq!(report.net_debt, None);
    assert_eq!(report.ttm_valuation.unwrap().strike_price, strike);

    facts.ttm.as_mut().unwrap().provenance.clear();
    let report = build_report(&company, Some(&facts), None, 10);
    assert_eq!(report.net_debt, Some(Decimal::from(200)));
    assert_eq!(report.ttm_valuation.unwrap().strike_price, strike);
}

#[test]
fn international_exchange_dot_suffixes_stay_common_while_warrants_and_preferreds_separate() {
    assert!(!is_non_common_ticker("DSY.PA", &[]));
    assert!(!is_supplemental_security_ticker("DSY.PA", ""));
    assert!(!is_non_common_ticker("1810.HK", &[]));
    assert!(!is_supplemental_security_ticker("1810.HK", ""));
    assert!(!is_non_common_ticker("BRK.B", &[]));
    assert!(!is_supplemental_security_ticker("BRK.B", "BRK.B"));

    assert!(is_non_common_ticker("ALB-PA", &[]));
    assert!(is_supplemental_security_ticker("ALB-PA", "ALB"));
    assert!(is_supplemental_security_ticker("ALB.PRA", "ALB"));
    assert!(is_non_common_ticker("PGYWW", &["PGY".to_owned()]));
    assert!(is_supplemental_security_ticker("PGYWW", ""));
    assert!(is_supplemental_security_ticker("PGYWW", "PGY"));
}

#[test]
fn round14_supplemental_debenture_against_common_facts_suppresses_valuation() {
    assert!(is_supplemental_security_ticker("CCZ", "CMCSA"));
    assert!(is_supplemental_security_ticker("DTB", "DTE"));
    assert!(is_supplemental_security_ticker("AMJB", "JPM"));
    assert!(!is_supplemental_security_ticker("GOOGL", "GOOG"));
    assert!(!are_verified_common_share_class_siblings(
        "CCZ",
        "CMCSA",
        &["CMCSA".into(), "CCZ".into()]
    ));
    assert!(are_verified_common_share_class_siblings(
        "GOOGL",
        "GOOG",
        &["GOOG".into(), "GOOGL".into()]
    ));

    let mut ccz = sample_company();
    ccz.ticker = "CCZ".into();
    ccz.cik = Some("0001166691".into());
    let fy = annual_row(2025, 1000, 3500, 500, 100);
    let facts = RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: "CMCSA".into(),
        entity_name: "COMCAST CORP".into(),
        cik: "0001166691".into(),
        source_url: "https://sec.test".into(),
        raw_sha256: "cmcsa".into(),
        fetched_at_ms: 1,
        annuals: vec![fy],
        ttm: None,
        manual_note: None,
    };
    let snap = PriceSnapshot {
        schema_version: 1,
        symbol: "CCZ".into(),
        price: Decimal::from(25),
        previous_close: None,
        currency: "NYSE".into(),
        exchange: "NYSE".into(),
        market_time_ms: Some(10),
        fetched_at_ms: 10,
        source_url: "https://test".into(),
    };
    let rep = build_report(&ccz, Some(&facts), Some(&snap), 10);
    assert!(rep.warnings.iter().any(|w| {
        w.code == "SHARE_BASIS_MISMATCH" && w.title == "股本口径与报价类别不一致"
    }));
    assert_eq!(rep.fy_valuation.as_ref().unwrap().strike_price, None);
    assert_eq!(
        rep.fy_valuation.as_ref().unwrap().strict_fcf_yield_mcap_pct,
        None
    );

    assert!(is_non_common_ticker("CCZ", &["CCZ".into(), "CMCSA".into()]));
    assert!(is_non_common_ticker("CCZ", &["CMCSA".into(), "CCZ".into()]));
    assert!(!is_non_common_ticker(
        "CMCSA",
        &["CCZ".into(), "CMCSA".into()]
    ));
    assert!(ticker_matches_issuer_name("CMCSA", "COMCAST CORP"));
    assert!(!ticker_matches_issuer_name("CCZ", "COMCAST CORP"));
    assert!(ticker_matches_issuer_name("DTE", "DTE ENERGY CO"));
    assert!(!ticker_matches_issuer_name("DTB", "DTE ENERGY CO"));

    for bad_ticker in [crate::edgar::UNRESOLVED_CANONICAL_TICKER, ""] {
        let mut unresolved_facts = facts.clone();
        unresolved_facts.ticker = bad_ticker.into();
        let unresolved_rep = build_report(&ccz, Some(&unresolved_facts), Some(&snap), 10);
        assert!(
            unresolved_rep.warnings.iter().any(
                |w| w.code == "SHARE_BASIS_MISMATCH" && w.title == UNRESOLVED_SHARE_BASIS_TITLE
            )
        );
        assert_eq!(
            unresolved_rep.fy_valuation.as_ref().unwrap().strike_price,
            None
        );
        assert_eq!(
            unresolved_rep
                .fy_valuation
                .as_ref()
                .unwrap()
                .strict_fcf_yield_mcap_pct,
            None
        );
    }
}

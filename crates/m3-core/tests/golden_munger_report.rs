use anyhow::Result;
use m3_core::{
    calculator::{build_report, evaluate_sandbox},
    model::{
        AnnualFinancials, Bucket, CompanyEntry, DataSource, FieldProvenance, PriceSnapshot,
        RawCompanyFactsSummary, ValuationAssumptions,
    },
};
use rust_decimal::Decimal;
use serde::Deserialize;

#[derive(Deserialize)]
struct XbrlSampleCase {
    computed_at_ms: u64,
    company: CompanyEntry,
    price: PriceSnapshot,
    facts: RawCompanyFactsSummary,
}

#[test]
fn golden_munger_report_xbrl_sample() -> Result<()> {
    let raw = include_str!("fixtures/xbrl_sample_case.json");
    let case: XbrlSampleCase = serde_json::from_str(raw)?;
    let report = build_report(
        &case.company,
        Some(&case.facts),
        Some(&case.price),
        case.computed_at_ms,
    );
    insta::assert_json_snapshot!("munger_report_xbrl_sample", report);
    Ok(())
}

#[test]
fn golden_munger_report_negative_oe_and_absent_sbc() {
    let company = CompanyEntry {
        ticker: "WARN".to_owned(),
        name: "Warning Edge Corp".to_owned(),
        bucket: Bucket::Watch,
        source: DataSource::SecEdgar,
        cik: Some("0000000099".to_owned()),
        currency: "USD".to_owned(),
        circle: "Edge Case".to_owned(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(20),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(5),
            strike_price_override: None,
        },
    };
    let facts = RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: 1,
        ticker: "WARN".to_owned(),
        entity_name: "Warning Edge Corp".to_owned(),
        cik: "0000000099".to_owned(),
        source_url: "https://example.invalid/warn.json".to_owned(),
        raw_sha256: "b".repeat(64),
        fetched_at_ms: 1_740_000_000_000,
        annuals: vec![AnnualFinancials {
            fiscal_year: 2025,
            period_end: "2025-12-31".to_owned(),
            filed: Some("2026-02-20".to_owned()),
            revenue: Decimal::from(1_000_000_000i64),
            gross_profit: Decimal::from(400_000_000i64),
            ebit: Decimal::from(-50_000_000i64),
            tax_expense: Decimal::ZERO,
            pretax_income: Decimal::from(-60_000_000i64),
            ocf: Decimal::from(20_000_000i64),
            capex: Decimal::from(80_000_000i64),
            sbc: Decimal::ZERO,
            buybacks: Decimal::ZERO,
            cash_and_st: Some(Decimal::from(500_000_000i64)),
            total_debt: Decimal::from(100_000_000i64),
            equity: Decimal::from(300_000_000i64),
            diluted_shares: Decimal::from(100_000_000i64),
            ending_shares: Decimal::from(100_000_000i64),
            provenance: vec![FieldProvenance {
                field: "sbc".to_owned(),
                source_tag: "absent".to_owned(),
                filed: None,
                period_end: "2025-12-31".to_owned(),
                note: Some("sbc_not_reported".to_owned()),
            }],
        }],
        ttm: None,
        manual_note: None,
    };
    let price = PriceSnapshot {
        schema_version: 1,
        symbol: "WARN".to_owned(),
        price: Decimal::from(25),
        previous_close: None,
        currency: "USD".to_owned(),
        exchange: "NMS".to_owned(),
        market_time_ms: Some(1_740_000_000_000),
        fetched_at_ms: 1_740_000_000_000,
        source_url: "https://example.invalid/yahoo/WARN".to_owned(),
    };

    let report = build_report(&company, Some(&facts), Some(&price), 1_740_000_000_000);
    insta::assert_json_snapshot!("munger_report_negative_oe_and_absent_sbc", report);
}

#[test]
fn golden_sandbox_valuation() {
    let result = evaluate_sandbox(
        Some(Decimal::new(1741, 2)), // $17.41 OE/share
        Some(Decimal::from(780)),    // $780 price
        Decimal::from(24),           // 24x multiple
        Decimal::from(10),           // 10% target return
        Decimal::from(8),            // 8% expected growth
    );
    insta::assert_json_snapshot!("sandbox_valuation_golden", result);
}

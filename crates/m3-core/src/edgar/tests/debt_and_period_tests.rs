use super::super::debt::extract_total_debt;
use super::super::extract::FactNamespace;
use super::super::*;

#[test]
fn on_pahc_lcut_tsla_adbe_debt_and_tdg_non_double_count_work() {
    // 1. ON FY25: sub-component DebtAndCapitalLeaseObligations ($0.9M) must be rejected in favor
    // of verified LongTermDebtNoncurrent ($2,980.5M).
    let on_raw = br#"{
        "entityName": "ON SEMICONDUCTOR CORP",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":6000000000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":2500000000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":1100000000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":1400000000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":400000000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2025-12-31","val":2000000000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "DebtAndCapitalLeaseObligations": { "units": { "USD": [
                {"end":"2025-12-31","val":900000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "LongTermDebtNoncurrent": { "units": { "USD": [
                {"end":"2025-12-31","val":2980500000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "DebtInstrumentCarryingAmount": { "units": { "USD": [
                {"end":"2025-12-31","val":3004900000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2025-12-31","val":8500000000,"form":"10-K","filed":"2026-02-09"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2025-01-01","end":"2025-12-31","val":420000000,"form":"10-K","filed":"2026-02-09"}
            ]}}
        }}
    }"#;
    let on_facts =
        parse_companyfacts_bytes(on_raw, "ON", "0001097864", "https://sec.test", 1).unwrap();
    assert_eq!(
        on_facts.annuals[0].total_debt,
        Decimal::from(2_980_500_000i64)
    );

    // 2. PAHC FY26 (10-K): LongTermLoansPayable ($591.769M) + LongTermLineOfCredit ($116M)
    // + LoansPayableCurrent ($25.025M) = $732.794M; and Q1'27 TTM preserves revolver ($734.877M).
    let pahc_raw = br#"{
        "entityName": "PHIBRO ANIMAL HEALTH CORP",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2025-07-01","end":"2026-06-30","val":1200000000,"form":"10-K","filed":"2026-08-26"},
                {"start":"2025-07-01","end":"2025-09-30","val":290000000,"fp":"Q1","form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-07-01","end":"2026-09-30","val":310000000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2025-07-01","end":"2026-06-30","val":400000000,"form":"10-K","filed":"2026-08-26"},
                {"start":"2025-07-01","end":"2025-09-30","val":95000000,"fp":"Q1","form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-07-01","end":"2026-09-30","val":105000000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2025-07-01","end":"2026-06-30","val":140000000,"form":"10-K","filed":"2026-08-26"},
                {"start":"2025-07-01","end":"2025-09-30","val":32000000,"fp":"Q1","form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-07-01","end":"2026-09-30","val":38000000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2025-07-01","end":"2026-06-30","val":120000000,"form":"10-K","filed":"2026-08-26"},
                {"start":"2025-07-01","end":"2025-09-30","val":25000000,"fp":"Q1","form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-07-01","end":"2026-09-30","val":30000000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2025-07-01","end":"2026-06-30","val":40000000,"form":"10-K","filed":"2026-08-26"},
                {"start":"2025-07-01","end":"2025-09-30","val":9000000,"fp":"Q1","form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-07-01","end":"2026-09-30","val":10000000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2026-06-30","val":90000000,"form":"10-K","filed":"2026-08-26"},
                {"end":"2026-09-30","val":95000000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "LongTermLoansPayable": { "units": { "USD": [
                {"end":"2026-06-30","val":591769000,"form":"10-K","filed":"2026-08-26"},
                {"end":"2026-09-30","val":585852000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "LongTermDebtNoncurrent": { "units": { "USD": [
                {"end":"2026-09-30","val":585852000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "LoansPayableCurrent": { "units": { "USD": [
                {"end":"2026-06-30","val":25025000,"form":"10-K","filed":"2026-08-26"},
                {"end":"2026-09-30","val":25025000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "LongTermLineOfCredit": { "units": { "USD": [
                {"end":"2026-06-30","val":116000000,"form":"10-K","filed":"2026-08-26"},
                {"end":"2026-09-30","val":124000000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "DebtInstrumentCarryingAmount": { "units": { "USD": [
                {"end":"2026-06-30","val":737875000,"form":"10-K","filed":"2026-08-26"},
                {"end":"2026-09-30","val":615619000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2026-06-30","val":300000000,"form":"10-K","filed":"2026-08-26"},
                {"end":"2026-09-30","val":310000000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2025-07-01","end":"2026-06-30","val":40500000,"form":"10-K","filed":"2026-08-26"},
                {"start":"2026-07-01","end":"2026-09-30","val":40500000,"fp":"Q1","form":"10-Q","filed":"2026-11-04"}
            ]}}
        }}
    }"#;
    let pahc =
        parse_companyfacts_bytes(pahc_raw, "PAHC", "0001069899", "https://sec.test", 1).unwrap();
    assert_eq!(pahc.annuals[0].total_debt, Decimal::from(732_794_000i64));
    assert_eq!(
        pahc.ttm.as_ref().unwrap().total_debt,
        Decimal::from(734_877_000i64)
    );

    // 3. LCUT Q3'26 TTM: LongTermLoansPayable ($58.351M) + LongTermLineOfCredit ($89.858M) = $148.209M.
    let lcut_raw = br#"{
        "entityName": "LIFETIME BRANDS INC",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":680000000,"form":"10-K","filed":"2026-03-12"},
                {"start":"2025-01-01","end":"2025-09-30","val":490000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":500000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":250000000,"form":"10-K","filed":"2026-03-12"},
                {"start":"2025-01-01","end":"2025-09-30","val":180000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":185000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":40000000,"form":"10-K","filed":"2026-03-12"},
                {"start":"2025-01-01","end":"2025-09-30","val":25000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":27000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":50000000,"form":"10-K","filed":"2026-03-12"},
                {"start":"2025-01-01","end":"2025-09-30","val":30000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":32000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-03-12"},
                {"start":"2025-01-01","end":"2025-09-30","val":7000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":8000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2025-12-31","val":15000000,"form":"10-K","filed":"2026-03-12"},
                {"end":"2026-09-30","val":12000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "LongTermLoansPayable": { "units": { "USD": [
                {"end":"2025-12-31","val":125927000,"form":"10-K","filed":"2026-03-12"},
                {"end":"2026-09-30","val":58351000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "LongTermLineOfCredit": { "units": { "USD": [
                {"end":"2025-12-31","val":54105000,"form":"10-K","filed":"2026-03-12"},
                {"end":"2026-09-30","val":89858000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "LongTermDebtCurrent": { "units": { "USD": [
                {"end":"2025-12-31","val":5022000,"form":"10-K","filed":"2026-03-12"},
                {"end":"2026-09-30","val":0,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2025-12-31","val":200000000,"form":"10-K","filed":"2026-03-12"},
                {"end":"2026-09-30","val":210000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2025-01-01","end":"2025-12-31","val":22000000,"form":"10-K","filed":"2026-03-12"},
                {"start":"2026-01-01","end":"2026-09-30","val":22000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}}
        }}
    }"#;
    let lcut =
        parse_companyfacts_bytes(lcut_raw, "LCUT", "0000874396", "https://sec.test", 1).unwrap();
    assert_eq!(lcut.annuals[0].total_debt, Decimal::from(185_054_000i64));
    assert_eq!(
        lcut.ttm.as_ref().unwrap().total_debt,
        Decimal::from(148_209_000i64)
    );

    // 4. TSLA Q3'26 TTM & ADBE FY24/Q3'26: LongTermDebt excludes DebtCurrent -> must add DebtCurrent,
    // while TDG combined LongTermDebt > LongTermDebtAndCapitalLeaseObligations must NOT double count current.
    let tsla_raw = br#"{
        "entityName": "TESLA INC",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":97000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":70000000000,"fp":"Q3","form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":75000000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":17000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":12000000000,"fp":"Q3","form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":13000000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":7000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":5000000000,"fp":"Q3","form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":5500000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":14000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":10000000000,"fp":"Q3","form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":11000000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":9000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":6000000000,"fp":"Q3","form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":6500000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2025-12-31","val":16000000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":18000000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "LongTermDebt": { "units": { "USD": [
                {"end":"2025-12-31","val":6584000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":7956000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "DebtCurrent": { "units": { "USD": [
                {"end":"2025-12-31","val":1569000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":1311000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "DebtInstrumentCarryingAmount": { "units": { "USD": [
                {"end":"2025-12-31","val":8177000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":9284000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2025-12-31","val":73000000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":79000000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2025-01-01","end":"2025-12-31","val":3400000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2026-01-01","end":"2026-09-30","val":3400000000,"fp":"Q3","form":"10-Q","filed":"2026-10-22"}
            ]}}
        }}
    }"#;
    let tsla =
        parse_companyfacts_bytes(tsla_raw, "TSLA", "0001318605", "https://sec.test", 1).unwrap();
    assert_eq!(tsla.annuals[0].total_debt, Decimal::from(8_153_000_000i64));
    assert_eq!(
        tsla.ttm.as_ref().unwrap().total_debt,
        Decimal::from(9_267_000_000i64)
    );

    let adbe_raw = br#"{
        "entityName": "ADOBE INC",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2023-12-02","end":"2024-11-29","val":21500000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2023-12-02","end":"2024-11-29","val":19000000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2023-12-02","end":"2024-11-29","val":8000000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2023-12-02","end":"2024-11-29","val":8000000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2023-12-02","end":"2024-11-29","val":200000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2024-11-29","val":7800000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "LongTermDebt": { "units": { "USD": [
                {"end":"2024-11-29","val":4129000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "DebtCurrent": { "units": { "USD": [
                {"end":"2024-11-29","val":1499000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "DebtInstrumentCarryingAmount": { "units": { "USD": [
                {"end":"2024-11-29","val":5650000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2024-11-29","val":14000000000,"form":"10-K","filed":"2025-01-13"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2023-12-02","end":"2024-11-29","val":445000000,"form":"10-K","filed":"2025-01-13"}
            ]}}
        }}
    }"#;
    let adbe =
        parse_companyfacts_bytes(adbe_raw, "ADBE", "0000796343", "https://sec.test", 1).unwrap();
    assert_eq!(adbe.annuals[0].total_debt, Decimal::from(5_628_000_000i64));

    // 5. Direct unit checks: TDG combined LongTermDebt > LongTermDebtAndCapitalLeaseObligations
    // avoids double-counting LongTermDebtCurrent, while >15% carrying shortfall fails closed.
    let tdg_ns: FactNamespace<'_> = serde_json::from_str(
        r#"{
        "LongTermDebt": { "units": { "USD": [
            {"end":"2026-09-30","val":33890000000,"form":"10-Q","filed":"2026-11-05"}
        ]}},
        "LongTermDebtAndCapitalLeaseObligations": { "units": { "USD": [
            {"end":"2026-09-30","val":33743000000,"form":"10-Q","filed":"2026-11-05"}
        ]}},
        "LongTermDebtCurrent": { "units": { "USD": [
            {"end":"2026-09-30","val":147000000,"form":"10-Q","filed":"2026-11-05"}
        ]}},
        "DebtInstrumentCarryingAmount": { "units": { "USD": [
            {"end":"2026-09-30","val":34124000000,"form":"10-Q","filed":"2026-11-05"}
        ]}}
    }"#,
    )
    .unwrap();
    let tdg_debt = extract_total_debt(
        Some(&tdg_ns),
        &["10-Q"],
        parse_date_days("2026-09-30").unwrap(),
        "2026-09-30",
    );
    assert_eq!(tdg_debt.val, Decimal::from(33_890_000_000i64));

    // Contradictory 1.167x carrying shortfall without LongTermDebt must still reject (> 1.15x).
    let short_ns: FactNamespace<'_> = serde_json::from_str(
        r#"{
        "DebtCurrent": { "units": { "USD": [
            {"end":"2026-09-30","val":7956000000,"form":"10-Q","filed":"2026-11-05"}
        ]}},
        "DebtInstrumentCarryingAmount": { "units": { "USD": [
            {"end":"2026-09-30","val":9284000000,"form":"10-Q","filed":"2026-11-05"}
        ]}}
    }"#,
    )
    .unwrap();
    let short_debt = extract_total_debt(
        Some(&short_ns),
        &["10-Q"],
        parse_date_days("2026-09-30").unwrap(),
        "2026-09-30",
    );
    assert_eq!(short_debt.tag, "absent");
}

#[test]
fn skips_incomplete_oldest_annual_without_aborting_complete_years_like_tdg() {
    // Oldest year 2018-09-30 lacks cash_and_st; 2019-09-30 only has DEI shares 48d post-end (>45d);
    // years 2020-09-30..2022-09-30 are complete and must NOT be discarded by older incomplete years.
    let tdg_like_raw = br#"{
        "entityName": "TRANSDIGM GROUP INC",
        "facts": {
            "dei": {
                "EntityCommonStockSharesOutstanding": { "units": { "shares": [
                    {"end":"2019-11-17","val":53000000,"form":"10-K","filed":"2019-11-19"}
                ]}}
            },
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2017-10-01","end":"2018-09-30","val":3800000000,"form":"10-K","filed":"2018-11-15"},
                    {"start":"2018-10-01","end":"2019-09-30","val":5200000000,"form":"10-K","filed":"2019-11-19"},
                    {"start":"2019-10-01","end":"2020-09-30","val":5100000000,"form":"10-K","filed":"2020-11-12"},
                    {"start":"2020-10-01","end":"2021-09-30","val":4800000000,"form":"10-K","filed":"2021-11-16"},
                    {"start":"2021-10-01","end":"2022-09-30","val":5400000000,"form":"10-K","filed":"2022-11-10"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2017-10-01","end":"2018-09-30","val":2100000000,"form":"10-K","filed":"2018-11-15"},
                    {"start":"2018-10-01","end":"2019-09-30","val":2900000000,"form":"10-K","filed":"2019-11-19"},
                    {"start":"2019-10-01","end":"2020-09-30","val":2800000000,"form":"10-K","filed":"2020-11-12"},
                    {"start":"2020-10-01","end":"2021-09-30","val":2600000000,"form":"10-K","filed":"2021-11-16"},
                    {"start":"2021-10-01","end":"2022-09-30","val":3100000000,"form":"10-K","filed":"2022-11-10"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2017-10-01","end":"2018-09-30","val":1500000000,"form":"10-K","filed":"2018-11-15"},
                    {"start":"2018-10-01","end":"2019-09-30","val":2000000000,"form":"10-K","filed":"2019-11-19"},
                    {"start":"2019-10-01","end":"2020-09-30","val":1900000000,"form":"10-K","filed":"2020-11-12"},
                    {"start":"2020-10-01","end":"2021-09-30","val":1800000000,"form":"10-K","filed":"2021-11-16"},
                    {"start":"2021-10-01","end":"2022-09-30","val":2200000000,"form":"10-K","filed":"2022-11-10"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2017-10-01","end":"2018-09-30","val":1000000000,"form":"10-K","filed":"2018-11-15"},
                    {"start":"2018-10-01","end":"2019-09-30","val":1100000000,"form":"10-K","filed":"2019-11-19"},
                    {"start":"2019-10-01","end":"2020-09-30","val":1200000000,"form":"10-K","filed":"2020-11-12"},
                    {"start":"2020-10-01","end":"2021-09-30","val":1000000000,"form":"10-K","filed":"2021-11-16"},
                    {"start":"2021-10-01","end":"2022-09-30","val":1400000000,"form":"10-K","filed":"2022-11-10"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2017-10-01","end":"2018-09-30","val":70000000,"form":"10-K","filed":"2018-11-15"},
                    {"start":"2018-10-01","end":"2019-09-30","val":90000000,"form":"10-K","filed":"2019-11-19"},
                    {"start":"2019-10-01","end":"2020-09-30","val":100000000,"form":"10-K","filed":"2020-11-12"},
                    {"start":"2020-10-01","end":"2021-09-30","val":110000000,"form":"10-K","filed":"2021-11-16"},
                    {"start":"2021-10-01","end":"2022-09-30","val":120000000,"form":"10-K","filed":"2022-11-10"}
                ]}},
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                    {"end":"2019-09-30","val":1400000000,"form":"10-K","filed":"2019-11-19"},
                    {"end":"2020-09-30","val":4700000000,"form":"10-K","filed":"2020-11-12"},
                    {"end":"2021-09-30","val":4780000000,"form":"10-K","filed":"2021-11-16"},
                    {"end":"2022-09-30","val":3000000000,"form":"10-K","filed":"2022-11-10"}
                ]}},
                "LongTermDebt": { "units": { "USD": [
                    {"end":"2020-09-30","val":19000000000,"form":"10-K","filed":"2020-11-12"},
                    {"end":"2021-09-30","val":19500000000,"form":"10-K","filed":"2021-11-16"},
                    {"end":"2022-09-30","val":19700000000,"form":"10-K","filed":"2022-11-10"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2018-09-30","val":-1000000000,"form":"10-K","filed":"2018-11-15"},
                    {"end":"2019-09-30","val":-2000000000,"form":"10-K","filed":"2019-11-19"},
                    {"end":"2020-09-30","val":-3500000000,"form":"10-K","filed":"2020-11-12"},
                    {"end":"2021-09-30","val":-3800000000,"form":"10-K","filed":"2021-11-16"},
                    {"end":"2022-09-30","val":-3900000000,"form":"10-K","filed":"2022-11-10"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2017-10-01","end":"2018-09-30","val":54000000,"form":"10-K","filed":"2018-11-15"},
                    {"start":"2019-10-01","end":"2020-09-30","val":56000000,"form":"10-K","filed":"2020-11-12"},
                    {"start":"2020-10-01","end":"2021-09-30","val":57000000,"form":"10-K","filed":"2021-11-16"},
                    {"start":"2021-10-01","end":"2022-09-30","val":57500000,"form":"10-K","filed":"2022-11-10"}
                ]}}
            }
        }
    }"#;
    let parsed =
        parse_companyfacts_bytes(tdg_like_raw, "TDG", "0001260221", "https://sec.test", 1).unwrap();
    assert_eq!(parsed.annuals.len(), 3);
    assert_eq!(parsed.annuals[0].period_end, "2020-09-30");
    assert_eq!(parsed.annuals[2].period_end, "2022-09-30");
    assert_eq!(
        parsed.annuals[2].total_debt,
        Decimal::from(19_700_000_000i64)
    );
}

#[test]
fn xyl_hon_carrying_debt_alsn_noncurrent_marketable_securities_and_period_keys_work() {
    // 1. XYL FY25: DebtLongtermAndShorttermCombinedAmount ($1.942B carrying) < LongTermDebt
    //    ($1.954B principal before $12M unamortized discount) and ShortTermBorrowings ($534M)
    //    already equals 12m maturity -> total_debt must be $1.942B (not $2.488B).
    let xyl_raw = br#"{
        "entityName": "Xylem Inc.",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":8500000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":3200000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":1100000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":1200000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                    {"end":"2025-12-31","val":1479000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "DebtLongtermAndShorttermCombinedAmount": { "units": { "USD": [
                    {"end":"2025-12-31","val":1942000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "LongTermDebt": { "units": { "USD": [
                    {"end":"2025-12-31","val":1954000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "LongTermDebtNoncurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":1408000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "ShortTermBorrowings": { "units": { "USD": [
                    {"end":"2025-12-31","val":534000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "LongTermDebtMaturitiesRepaymentsOfPrincipalInNextTwelveMonths": { "units": { "USD": [
                    {"end":"2025-12-31","val":534000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "DebtInstrumentUnamortizedDiscountPremiumAndDebtIssuanceCostsNet": { "units": { "USD": [
                    {"end":"2025-12-31","val":12000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":10200000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":244000000,"form":"10-K","filed":"2026-02-25"}
                ]}}
            }
        }
    }"#;
    let xyl =
        parse_companyfacts_bytes(xyl_raw, "XYL", "0001524472", "https://sec.test", 1).unwrap();
    assert_eq!(xyl.annuals[0].total_debt, Decimal::from(1_942_000_000i64));

    // 2. HON FY25: DebtLongtermAndShorttermCombinedAmount ($28.687B = LT $27.141B + cur $1.546B)
    //    is below LongTermDebt ($29.046B footnote) and omits ShortTermBorrowings ($5.893B) ->
    //    total_debt must be $34.580B (not $36.485B).
    let hon_raw = br#"{
        "entityName": "HONEYWELL INTERNATIONAL INC",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":38000000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":14500000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":7800000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":6100000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":1100000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                    {"end":"2025-12-31","val":12487000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "ShortTermInvestments": { "units": { "USD": [
                    {"end":"2025-12-31","val":443000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "DebtLongtermAndShorttermCombinedAmount": { "units": { "USD": [
                    {"end":"2025-12-31","val":28687000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "LongTermDebt": { "units": { "USD": [
                    {"end":"2025-12-31","val":29046000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "LongTermDebtAndCapitalLeaseObligations": { "units": { "USD": [
                    {"end":"2025-12-31","val":27141000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "LongTermDebtAndCapitalLeaseObligationsCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":1546000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "ShortTermBorrowings": { "units": { "USD": [
                    {"end":"2025-12-31","val":5893000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":18000000000,"form":"10-K","filed":"2026-02-17"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":650000000,"form":"10-K","filed":"2026-02-17"}
                ]}}
            }
        }
    }"#;
    let hon =
        parse_companyfacts_bytes(hon_raw, "HON", "0000773840", "https://sec.test", 1).unwrap();
    assert_eq!(hon.annuals[0].total_debt, Decimal::from(34_580_000_000i64));
    assert_eq!(
        hon.annuals[0].cash_and_st,
        Some(Decimal::from(12_930_000_000i64))
    );

    // 3. ALSN FY25: MarketableSecurities ($24M) is noncurrent (MarketableSecuritiesNoncurrent exists),
    //    so generic MarketableSecurities must NOT be added to CashAndCashEquivalents ($1.495B).
    let alsn_raw = br#"{
        "entityName": "Allison Transmission Holdings Inc",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":3200000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":1500000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":900000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":800000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":150000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                    {"end":"2025-12-31","val":1495000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "MarketableSecurities": { "units": { "USD": [
                    {"end":"2025-12-31","val":24000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "MarketableSecuritiesNoncurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":24000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "AssetsCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":2200000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "LongTermDebtNoncurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":2885000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "LongTermDebtCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":5000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":1800000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":85000000,"form":"10-K","filed":"2026-02-24"}
                ]}}
            }
        }
    }"#;
    let alsn =
        parse_companyfacts_bytes(alsn_raw, "ALSN", "0001411207", "https://sec.test", 1).unwrap();
    assert_eq!(
        alsn.annuals[0].cash_and_st,
        Some(Decimal::from(1_495_000_000i64))
    );
    assert_eq!(alsn.annuals[0].total_debt, Decimal::from(2_890_000_000i64));

    // 4. Positive current-classification evidence via AssetsCurrent balance sheet identity:
    let ms_evidenced_raw = br#"{
        "entityName": "Current Securities Evidenced Inc.",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":90000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":20000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                    {"end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "MarketableSecurities": { "units": { "USD": [
                    {"end":"2025-12-31","val":50000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "AccountsReceivableNetCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":40000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "OtherAssetsCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "AssetsCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":200000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":400000000,"form":"10-K","filed":"2026-02-24"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":25000000,"form":"10-K","filed":"2026-02-24"}
                ]}}
            }
        }
    }"#;
    let evidenced = parse_companyfacts_bytes(
        ms_evidenced_raw,
        "CURR",
        "0009999001",
        "https://sec.test",
        1,
    )
    .unwrap();
    assert_eq!(
        evidenced.annuals[0].cash_and_st,
        Some(Decimal::from(150_000_000i64))
    );

    // 5. Intermediate year loss must trigger period-key regression even when count is equal.
    let prev = vec![
        "2021-12-31".to_owned(),
        "2022-12-31".to_owned(),
        "2023-12-31".to_owned(),
        "2024-12-31".to_owned(),
    ];
    let dropped_mid = vec![
        "2021-12-31".to_owned(),
        "2023-12-31".to_owned(),
        "2024-12-31".to_owned(),
        "2025-12-31".to_owned(),
    ];
    assert!(is_annual_period_coverage_regression(
        &prev,
        None,
        &dropped_mid,
        None,
        Some("2025-12-31")
    ));

    // 6. Sliding 8-year window dropping only oldest pre-window year (2018) when adding 2026 is valid.
    let prev_8: Vec<String> = (2018..=2025).map(|y| format!("{y}-12-31")).collect();
    let next_8: Vec<String> = (2019..=2026).map(|y| format!("{y}-12-31")).collect();
    assert!(!is_annual_period_coverage_regression(
        &prev_8,
        None,
        &next_8,
        None,
        Some("2026-12-31")
    ));
}

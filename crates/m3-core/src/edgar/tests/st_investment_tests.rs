use super::super::*;

#[test]
fn round14_st_investment_aggregate_reconciliation_and_mbly_incomplete_cash() {
    // 1. FROG Sep 2026: ShortTermInvestments ($805.701M) must beat partial MarketableSecuritiesCurrent
    //    ($604.753M) so cash_and_st == $75.187M + $805.701M = $880.888M with selected provenance.
    let frog_raw = br#"{
        "entityName": "JFrog Ltd",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":360000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":430000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":400000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":290000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":345000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":40000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":25000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":35000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":110000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":75000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":95000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":5000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":4000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":4500000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":820000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":1078618000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-31","val":60000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":75187000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "MarketableSecuritiesCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":604753000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "ShortTermInvestments": {"units":{"USD":[
                {"end":"2025-12-31","val":620000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":805701000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":110000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":136951000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "PrepaidExpenseAndOtherAssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":30000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":30181000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":850000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":950000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":115000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2026-01-01","end":"2026-09-30","val":118000000,"form":"10-Q","filed":"2026-11-06"}
            ]}}
        }}
    }"#;
    let frog =
        parse_companyfacts_bytes(frog_raw, "FROG", "0001800667", "https://sec.test", 1).unwrap();
    let frog_ttm = frog.ttm.as_ref().unwrap();
    assert_eq!(frog_ttm.cash_and_st, Some(Decimal::from(880_888_000i64)));
    assert!(frog_ttm.provenance.iter().any(|p| {
        p.field == "ttm_cash_and_st"
            && p.source_tag == "CashAndCashEquivalentsAtCarryingValue + ShortTermInvestments"
    }));

    // 2. LZB Oct 2026: ShortTermInvestments ($4.275M) must beat partial MarketableSecuritiesCurrent ($30k)
    //    so cash_and_st == $246.696M + $4.275M = $250.971M with ShortTermInvestments provenance.
    let lzb_raw = br#"{
        "entityName": "LA-Z-BOY INC",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-04-27","end":"2026-04-25","val":2100000000,"form":"10-K","filed":"2026-06-16"},
                {"start":"2025-04-27","end":"2025-10-25","val":1020000000,"form":"10-Q","filed":"2025-11-18"},
                {"start":"2026-04-26","end":"2026-10-24","val":1060000000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-04-27","end":"2026-04-25","val":900000000,"form":"10-K","filed":"2026-06-16"},
                {"start":"2025-04-27","end":"2025-10-25","val":435000000,"form":"10-Q","filed":"2025-11-18"},
                {"start":"2026-04-26","end":"2026-10-24","val":455000000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-04-27","end":"2026-04-25","val":160000000,"form":"10-K","filed":"2026-06-16"},
                {"start":"2025-04-27","end":"2025-10-25","val":75000000,"form":"10-Q","filed":"2025-11-18"},
                {"start":"2026-04-26","end":"2026-10-24","val":82000000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-04-27","end":"2026-04-25","val":180000000,"form":"10-K","filed":"2026-06-16"},
                {"start":"2025-04-27","end":"2025-10-25","val":80000000,"form":"10-Q","filed":"2025-11-18"},
                {"start":"2026-04-26","end":"2026-10-24","val":90000000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-04-27","end":"2026-04-25","val":60000000,"form":"10-K","filed":"2026-06-16"},
                {"start":"2025-04-27","end":"2025-10-25","val":30000000,"form":"10-Q","filed":"2025-11-18"},
                {"start":"2026-04-26","end":"2026-10-24","val":32000000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2026-04-25","val":700000000,"form":"10-K","filed":"2026-06-16"},
                {"end":"2026-10-24","val":717473000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2026-04-25","val":240000000,"form":"10-K","filed":"2026-06-16"},
                {"end":"2026-10-24","val":246696000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "MarketableSecuritiesCurrent": {"units":{"USD":[
                {"end":"2026-04-25","val":30000,"form":"10-K","filed":"2026-06-16"},
                {"end":"2026-10-24","val":30000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "ShortTermInvestments": {"units":{"USD":[
                {"end":"2026-04-25","val":4275000,"form":"10-K","filed":"2026-06-16"},
                {"end":"2026-10-24","val":4275000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "ReceivablesNetCurrent": {"units":{"USD":[
                {"end":"2026-04-25","val":130000000,"form":"10-K","filed":"2026-06-16"},
                {"end":"2026-10-24","val":132309000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "InventoryNet": {"units":{"USD":[
                {"end":"2026-04-25","val":225000000,"form":"10-K","filed":"2026-06-16"},
                {"end":"2026-10-24","val":229186000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "OtherAssetsCurrent": {"units":{"USD":[
                {"end":"2026-04-25","val":105000000,"form":"10-K","filed":"2026-06-16"},
                {"end":"2026-10-24","val":109282000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2026-04-25","val":1000000000,"form":"10-K","filed":"2026-06-16"},
                {"end":"2026-10-24","val":1050000000,"form":"10-Q","filed":"2026-11-17"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-04-27","end":"2026-04-25","val":41000000,"form":"10-K","filed":"2026-06-16"},
                {"start":"2026-04-26","end":"2026-10-24","val":40500000,"form":"10-Q","filed":"2026-11-17"}
            ]}}
        }}
    }"#;
    let lzb =
        parse_companyfacts_bytes(lzb_raw, "LZB", "0000057131", "https://sec.test", 1).unwrap();
    let lzb_ttm = lzb.ttm.as_ref().unwrap();
    assert_eq!(lzb_ttm.cash_and_st, Some(Decimal::from(250_971_000i64)));
    assert!(lzb_ttm.provenance.iter().any(|p| {
        p.field == "ttm_cash_and_st"
            && p.source_tag == "CashAndCashEquivalentsAtCarryingValue + ShortTermInvestments"
    }));

    // 3. Disjoint component sum when ShortTermInvestments is absent and AssetsCurrent reconciles.
    let disjoint_raw = br#"{
        "entityName": "Disjoint Components Corp",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":80000000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":90000000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":1078618000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-31","val":75187000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "MarketableSecuritiesCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":604753000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "OtherShortTermInvestments": {"units":{"USD":[
                {"end":"2025-12-31","val":200948000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":197730000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":900000000,"form":"10-K","filed":"2026-02-20"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-20"}
            ]}}
        }}
    }"#;
    let disjoint =
        parse_companyfacts_bytes(disjoint_raw, "DJNT", "0000000901", "https://sec.test", 1)
            .unwrap();
    assert_eq!(
        disjoint.annuals[0].cash_and_st,
        Some(Decimal::from(880_888_000i64))
    );
    assert!(disjoint.annuals[0].provenance.iter().any(|p| {
        p.field == "cash_and_st"
            && p.source_tag
                == "CashAndCashEquivalentsAtCarryingValue + MarketableSecuritiesCurrent + OtherShortTermInvestments"
    }));

    // 4. MBLY Q3'26: omitted current marketable securities ($153M gap against AssetsCurrent = $2.106B)
    //    with missing standard ST tag + active AFS disclosures/investment flows must mark Q3'26 cash_and_st
    //    absent/None instead of falsely publishing $1.346B alone, while preserving FY25 ($1.891B).
    let mbly_q3_raw = br#"{
        "entityName": "Mobileye Global Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":1800000000,"form":"10-K","filed":"2026-02-12"},
                {"start":"2024-12-29","end":"2025-09-27","val":1400000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2025-12-28","end":"2026-09-26","val":1300000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":900000000,"form":"10-K","filed":"2026-02-12"},
                {"start":"2024-12-29","end":"2025-09-27","val":700000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2025-12-28","end":"2026-09-26","val":660000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":150000000,"form":"10-K","filed":"2026-02-12"},
                {"start":"2024-12-29","end":"2025-09-27","val":110000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2025-12-28","end":"2026-09-26","val":95000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":602000000,"form":"10-K","filed":"2026-02-12"},
                {"start":"2024-12-29","end":"2025-09-27","val":420000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2025-12-28","end":"2026-09-26","val":303000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":106000000,"form":"10-K","filed":"2026-02-12"},
                {"start":"2024-12-29","end":"2025-09-27","val":70000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2025-12-28","end":"2026-09-26","val":65000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "PaymentsToAcquireInvestments": {"units":{"USD":[
                {"start":"2025-12-28","end":"2026-09-26","val":206000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-27","val":2478000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2026-09-26","val":2106000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[
                {"end":"2025-12-27","val":131000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2026-09-26","val":202000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "InventoryNet": {"units":{"USD":[
                {"end":"2025-12-27","val":327000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2026-09-26","val":295000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "OtherAssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-27","val":184000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2026-09-26","val":110000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "Cash": {"units":{"USD":[
                {"end":"2025-12-27","val":35000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2026-09-26","val":50000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "DepositsAssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-27","val":785000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2026-09-26","val":736000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-27","val":1836000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2026-09-26","val":1346000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "MoneyMarketFundsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-27","val":1016000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "AvailableForSaleSecuritiesDebtSecuritiesCurrent": {"units":{"USD":[
                {"end":"2025-12-27","val":1071000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "AvailableForSaleDebtSecuritiesAccumulatedGrossUnrealizedGainBeforeTax": {"units":{"USD":[
                {"end":"2026-09-26","val":0,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-27","val":11881000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2026-09-26","val":11500000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-27","val":815000000,"form":"10-K","filed":"2026-02-12"},
                {"start":"2025-12-28","end":"2026-09-26","val":818000000,"form":"10-Q","filed":"2026-10-29"}
            ]}}
        }}
    }"#;
    let mbly_q3 =
        parse_companyfacts_bytes(mbly_q3_raw, "MBLY", "0001910139", "https://sec.test", 1).unwrap();
    assert_eq!(
        mbly_q3.annuals[0].cash_and_st,
        Some(Decimal::from(1_891_000_000i64))
    );
    let mbly_ttm = mbly_q3.ttm.as_ref().unwrap();
    assert_eq!(mbly_ttm.cash_and_st, None);
    assert!(mbly_ttm.provenance.iter().any(|p| {
        p.field == "ttm_cash_and_st"
            && p.source_tag == "absent"
            && p.note.as_deref()
                == Some("missing_current_st_investments_unreconciled_current_assets")
    }));

    // 5. Verified cash-only balance sheet (reconciles AssetsCurrent cleanly) must keep cash_and_st.
    let cash_only_control_raw = br#"{
        "entityName": "Balanced Cash Only Corp",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-10-01","end":"2026-09-30","val":5000000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-10-01","end":"2026-09-30","val":2800000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-10-01","end":"2026-09-30","val":2000000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-10-01","end":"2026-09-30","val":2187000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-10-01","end":"2026-09-30","val":100000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2026-09-30","val":7652000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2026-09-30","val":2279000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[
                {"end":"2026-09-30","val":2054000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "InventoryNet": {"units":{"USD":[
                {"end":"2026-09-30","val":2713000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "PrepaidExpenseAndOtherAssetsCurrent": {"units":{"USD":[
                {"end":"2026-09-30","val":606000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2026-09-30","val":3000000000,"form":"10-K","filed":"2026-11-10"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-10-01","end":"2026-09-30","val":56000000,"form":"10-K","filed":"2026-11-10"}
            ]}}
        }}
    }"#;
    let cash_ctrl = parse_companyfacts_bytes(
        cash_only_control_raw,
        "TDGX",
        "0000000902",
        "https://sec.test",
        1,
    )
    .unwrap();
    assert_eq!(
        cash_ctrl.annuals[0].cash_and_st,
        Some(Decimal::from(2_279_000_000i64))
    );

    let v1_norm = br#"{"0":{"cik_str":1166691,"ticker":"CMCSA","title":"COMCAST CORP"},"1":{"cik_str":1166691,"ticker":"CCZ","title":"COMCAST CORP"}}"#;
    let v1_rev = br#"{"0":{"cik_str":1166691,"ticker":"CCZ","title":"COMCAST CORP"},"1":{"cik_str":1166691,"ticker":"CMCSA","title":"COMCAST CORP"}}"#;
    assert_eq!(
        canonical_ticker_for_cik_from_v1_bytes(v1_norm, "0001166691").as_deref(),
        Some("CMCSA")
    );
    assert_eq!(
        canonical_ticker_for_cik_from_v1_bytes(v1_rev, "0001166691").as_deref(),
        Some("CMCSA")
    );
}

use super::super::extract::parse_raw_decimal;
use super::super::*;

#[test]
fn khc_ctkb_forr_pays_keel_cash_and_ambiguous_ms_work() {
    // 1. KHC FY25: PrepaidExpenseCurrent + OtherAssetsCurrent + AssetsOfDisposalGroupIncludingDiscontinuedOperationCurrent -> $3.675B
    let khc_raw = br#"{
        "entityName": "Kraft Heinz Co",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-27","val":25000000000,"form":"10-K","filed":"2026-02-20"}]}},
            "GrossProfit": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-27","val":8500000000,"form":"10-K","filed":"2026-02-20"}]}},
            "OperatingIncomeLoss": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-27","val":4500000000,"form":"10-K","filed":"2026-02-20"}]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-27","val":4200000000,"form":"10-K","filed":"2026-02-20"}]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-27","val":1000000000,"form":"10-K","filed":"2026-02-20"}]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[{"end":"2025-12-27","val":2615000000,"form":"10-K","filed":"2026-02-20"}]}},
            "MarketableSecurities": {"units":{"USD":[{"end":"2025-12-27","val":1060000000,"form":"10-K","filed":"2026-02-20"}]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[{"end":"2025-12-27","val":2254000000,"form":"10-K","filed":"2026-02-20"}]}},
            "InventoryNet": {"units":{"USD":[{"end":"2025-12-27","val":3167000000,"form":"10-K","filed":"2026-02-20"}]}},
            "OtherAssetsCurrent": {"units":{"USD":[{"end":"2025-12-27","val":588000000,"form":"10-K","filed":"2026-02-20"}]}},
            "PrepaidExpenseCurrent": {"units":{"USD":[{"end":"2025-12-27","val":291000000,"form":"10-K","filed":"2026-02-20"}]}},
            "AssetsOfDisposalGroupIncludingDiscontinuedOperationCurrent": {"units":{"USD":[{"end":"2025-12-27","val":152000000,"form":"10-K","filed":"2026-02-20"}]}},
            "AssetsCurrent": {"units":{"USD":[{"end":"2025-12-27","val":10127000000,"form":"10-K","filed":"2026-02-20"}]}},
            "StockholdersEquity": {"units":{"USD":[{"end":"2025-12-27","val":41664000000,"form":"10-K","filed":"2026-02-20"}]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[{"start":"2025-01-01","end":"2025-12-27","val":1200000000,"form":"10-K","filed":"2026-02-20"}]}}
        }}
    }"#;
    let khc =
        parse_companyfacts_bytes(khc_raw, "KHC", "0001637459", "https://sec.test", 1).unwrap();
    assert_eq!(
        khc.annuals[0].cash_and_st,
        Some(Decimal::from(3_675_000_000i64))
    );

    // 2. FORR FY25: stale 2013 AvailableForSaleSecuritiesNoncurrent ignored; noncurrent BS identity proves current ($127.656M).
    let forr_raw = br#"{
        "entityName": "Forrester Research Inc",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":400000000,"form":"10-K","filed":"2026-03-01"}]}},
            "GrossProfit": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":230000000,"form":"10-K","filed":"2026-03-01"}]}},
            "OperatingIncomeLoss": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":30000000,"form":"10-K","filed":"2026-03-01"}]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":25000000,"form":"10-K","filed":"2026-03-01"}]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":5000000,"form":"10-K","filed":"2026-03-01"}]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[{"end":"2025-12-31","val":63335000,"form":"10-K","filed":"2026-03-01"}]}},
            "MarketableSecurities": {"units":{"USD":[{"end":"2025-12-31","val":64321000,"form":"10-K","filed":"2026-03-01"}]}},
            "AvailableForSaleSecuritiesNoncurrent": {"units":{"USD":[{"end":"2013-09-30","val":5000000,"form":"10-Q","filed":"2013-11-08"}]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[{"end":"2025-12-31","val":50850000,"form":"10-K","filed":"2026-03-01"}]}},
            "PrepaidExpenseAndOtherAssetsCurrent": {"units":{"USD":[{"end":"2025-12-31","val":12119000,"form":"10-K","filed":"2026-03-01"}]}},
            "AssetsCurrent": {"units":{"USD":[{"end":"2025-12-31","val":212685000,"form":"10-K","filed":"2026-03-01"}]}},
            "Assets": {"units":{"USD":[{"end":"2025-12-31","val":404034000,"form":"10-K","filed":"2026-03-01"}]}},
            "Goodwill": {"units":{"USD":[{"end":"2025-12-31","val":120381000,"form":"10-K","filed":"2026-03-01"}]}},
            "FiniteLivedIntangibleAssetsNet": {"units":{"USD":[{"end":"2025-12-31","val":18730000,"form":"10-K","filed":"2026-03-01"}]}},
            "PropertyPlantAndEquipmentNet": {"units":{"USD":[{"end":"2025-12-31","val":11217000,"form":"10-K","filed":"2026-03-01"}]}},
            "OperatingLeaseRightOfUseAsset": {"units":{"USD":[{"end":"2025-12-31","val":30662000,"form":"10-K","filed":"2026-03-01"}]}},
            "OtherAssetsNoncurrent": {"units":{"USD":[{"end":"2025-12-31","val":10359000,"form":"10-K","filed":"2026-03-01"}]}},
            "StockholdersEquity": {"units":{"USD":[{"end":"2025-12-31","val":126525000,"form":"10-K","filed":"2026-03-01"}]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[{"start":"2025-01-01","end":"2025-12-31","val":19000000,"form":"10-K","filed":"2026-03-01"}]}}
        }}
    }"#;
    let forr =
        parse_companyfacts_bytes(forr_raw, "FORR", "0001023313", "https://sec.test", 1).unwrap();
    assert_eq!(
        forr.annuals[0].cash_and_st,
        Some(Decimal::from(127_656_000i64))
    );

    // 3. PAYS unrestricted "Cash" preferred over combined restricted cash fallback.
    let pays_raw = br#"{
        "entityName": "Paysign Inc",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":60000000,"form":"10-K","filed":"2026-03-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":42000000,"form":"10-Q","filed":"2025-11-10"},
                {"start":"2026-01-01","end":"2026-09-30","val":55000000,"form":"10-Q","filed":"2026-11-10"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":35000000,"form":"10-K","filed":"2026-03-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":24000000,"form":"10-Q","filed":"2025-11-10"},
                {"start":"2026-01-01","end":"2026-09-30","val":32000000,"form":"10-Q","filed":"2026-11-10"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-03-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":7000000,"form":"10-Q","filed":"2025-11-10"},
                {"start":"2026-01-01","end":"2026-09-30","val":11000000,"form":"10-Q","filed":"2026-11-10"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":52000000,"form":"10-K","filed":"2026-03-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":20000000,"form":"10-Q","filed":"2025-11-10"},
                {"start":"2026-01-01","end":"2026-09-30","val":82000000,"form":"10-Q","filed":"2026-11-10"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":5000000,"form":"10-K","filed":"2026-03-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":3000000,"form":"10-Q","filed":"2025-11-10"},
                {"start":"2026-01-01","end":"2026-09-30","val":4000000,"form":"10-Q","filed":"2026-11-10"}
            ]}},
            "Cash": {"units":{"USD":[
                {"end":"2025-12-31","val":21067651,"form":"10-K","filed":"2026-03-25"},
                {"end":"2026-09-30","val":34539557,"form":"10-Q","filed":"2026-11-10"}
            ]}},
            "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalents": {"units":{"USD":[
                {"end":"2025-12-31","val":164984711,"form":"10-K","filed":"2026-03-25"},
                {"end":"2026-09-30","val":236333714,"form":"10-Q","filed":"2026-11-10"}
            ]}},
            "RestrictedCash": {"units":{"USD":[
                {"end":"2025-12-31","val":143917060,"form":"10-K","filed":"2026-03-25"},
                {"end":"2026-09-30","val":201794157,"form":"10-Q","filed":"2026-11-10"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":45000000,"form":"10-K","filed":"2026-03-25"},
                {"end":"2026-09-30","val":52000000,"form":"10-Q","filed":"2026-11-10"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":54000000,"form":"10-K","filed":"2026-03-25"},
                {"start":"2026-01-01","end":"2026-09-30","val":55000000,"form":"10-Q","filed":"2026-11-10"}
            ]}}
        }}
    }"#;
    let pays =
        parse_companyfacts_bytes(pays_raw, "PAYS", "0001496443", "https://sec.test", 1).unwrap();
    assert_eq!(
        pays.annuals[0].cash_and_st,
        Some(Decimal::from(21_067_651i64))
    );
    assert_eq!(
        pays.ttm.as_ref().unwrap().cash_and_st,
        Some(Decimal::from(34_539_557i64))
    );

    // 4. Ambiguous generic MarketableSecurities (unreconciled current & noncurrent) sets cash_and_st = None + absent provenance.
    let ambig_raw = br#"{
        "entityName": "Ambiguous Investments Corp",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":350000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":390000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":210000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":240000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":70000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":85000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":90000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":60000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":75000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":7000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":8000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":110000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "MarketableSecurities": {"units":{"USD":[
                {"end":"2025-12-31","val":40000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":45000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":320000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "Assets": {"units":{"USD":[
                {"end":"2025-12-31","val":800000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":850000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":540000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":20000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2026-01-01","end":"2026-09-30","val":20000000,"form":"10-Q","filed":"2026-11-05"}
            ]}}
        }}
    }"#;
    let ambig =
        parse_companyfacts_bytes(ambig_raw, "AMBG", "0009999002", "https://sec.test", 1).unwrap();
    assert_eq!(ambig.annuals[0].cash_and_st, None);
    assert_eq!(ambig.ttm.as_ref().unwrap().cash_and_st, None);
    assert!(
        ambig.annuals[0]
            .provenance
            .iter()
            .any(|p| p.field == "cash_and_st" && p.source_tag == "absent")
    );
    assert!(
        ambig
            .ttm
            .as_ref()
            .unwrap()
            .provenance
            .iter()
            .any(|p| p.field == "ttm_cash_and_st" && p.source_tag == "absent")
    );

    // 5. CTKB FY25 ($261.529M) & Q3'26 ($255.899M): PrepaidTaxes & OtherAssetsCurrent sit inside
    // PrepaidExpenseAndOtherAssetsCurrent and must not double-count against AssetsCurrent.
    let ctkb_raw = br#"{
        "entityName": "Cytek Biosciences, Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":201000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":139000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":141000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":105000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":72000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":73000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":-20000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":-15000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":-14000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":5000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":2000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":4000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":6000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":4000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":3000000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "Cash": {"units":{"USD":[
                {"end":"2025-12-31","val":28983000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":21932000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-31","val":90853000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":66806000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "RestrictedCashCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":0,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":385000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "MarketableSecurities": {"units":{"USD":[
                {"end":"2025-12-31","val":170676000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":189093000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":62509000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":59190000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "InventoryNet": {"units":{"USD":[
                {"end":"2025-12-31","val":48428000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":52371000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "PrepaidExpenseAndOtherAssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":19530000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":11090000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "OtherAssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":2977000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":2693000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "PrepaidTaxes": {"units":{"USD":[
                {"end":"2025-12-31","val":2789000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":2795000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "IncomeTaxesReceivableCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":1500000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":1500000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":391996000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":378935000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "Assets": {"units":{"USD":[
                {"end":"2025-12-31","val":461542000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":446145000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":341739000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":321354000,"form":"10-Q","filed":"2026-11-05"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":130000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2026-01-01","end":"2026-09-30","val":128000000,"form":"10-Q","filed":"2026-11-05"}
            ]}}
        }}
    }"#;
    let ctkb =
        parse_companyfacts_bytes(ctkb_raw, "CTKB", "0001831915", "https://sec.test", 1).unwrap();
    assert_eq!(
        ctkb.annuals[0].cash_and_st,
        Some(Decimal::from(261_529_000i64))
    );
    assert_eq!(
        ctkb.ttm.as_ref().unwrap().cash_and_st,
        Some(Decimal::from(255_899_000i64))
    );

    // 6. YELP Q3'26 ($119.840M): zero CashCashEquivalentsAndShortTermInvestments falls back to CashAndCashEquivalentsAtCarryingValue.
    let yelp_raw = br#"{
        "entityName": "Yelp Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":1400000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":1040000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":1080000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":1280000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":950000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":990000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":180000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":130000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":145000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":220000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":240000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":12000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2025-01-01","end":"2025-09-30","val":8000000,"form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":9000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-31","val":216062000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":119840000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "CashCashEquivalentsAndShortTermInvestments": {"units":{"USD":[
                {"end":"2026-09-30","val":0,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "MarketableSecuritiesCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":103290000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":0,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":514935000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":313809000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":700000000,"form":"10-K","filed":"2026-02-20"},
                {"end":"2026-09-30","val":680000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":66000000,"form":"10-K","filed":"2026-02-20"},
                {"start":"2026-01-01","end":"2026-09-30","val":64000000,"form":"10-Q","filed":"2026-11-06"}
            ]}}
        }}
    }"#;
    let yelp =
        parse_companyfacts_bytes(yelp_raw, "YELP", "0001345016", "https://sec.test", 1).unwrap();
    assert_eq!(
        yelp.annuals[0].cash_and_st,
        Some(Decimal::from(319_352_000i64))
    );
    assert_eq!(
        yelp.ttm.as_ref().unwrap().cash_and_st,
        Some(Decimal::from(119_840_000i64))
    );

    // 7. GEN (2026-10-02): disjoint Cash ($420M) + CashEquivalentsAtCarryingValue ($163M) = $583M unrestricted;
    //    ECG Q3'26: RestrictedCashAndCashEquivalents ($19.4M) deducted from combined ($264.191M) = $244.791M.
    let gen_raw = br#"{
        "entityName": "Gen Digital Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-03-29","end":"2026-04-03","val":4100000000,"form":"10-K","filed":"2026-05-21"},
                {"start":"2025-03-29","end":"2025-09-26","val":2000000000,"form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-04-04","end":"2026-10-02","val":2200000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-03-29","end":"2026-04-03","val":3300000000,"form":"10-K","filed":"2026-05-21"},
                {"start":"2025-03-29","end":"2025-09-26","val":1600000000,"form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-04-04","end":"2026-10-02","val":1760000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-03-29","end":"2026-04-03","val":1400000000,"form":"10-K","filed":"2026-05-21"},
                {"start":"2025-03-29","end":"2025-09-26","val":680000000,"form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-04-04","end":"2026-10-02","val":760000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-03-29","end":"2026-04-03","val":1300000000,"form":"10-K","filed":"2026-05-21"},
                {"start":"2025-03-29","end":"2025-09-26","val":600000000,"form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-04-04","end":"2026-10-02","val":700000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-03-29","end":"2026-04-03","val":20000000,"form":"10-K","filed":"2026-05-21"},
                {"start":"2025-03-29","end":"2025-09-26","val":10000000,"form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-04-04","end":"2026-10-02","val":11000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "CashCashEquivalentsAndShortTermInvestments": {"units":{"USD":[
                {"end":"2026-04-03","val":411000000,"form":"10-K","filed":"2026-05-21"}
            ]}},
            "Cash": {"units":{"USD":[
                {"end":"2026-04-03","val":283000000,"form":"10-K","filed":"2026-05-21"},
                {"end":"2026-10-02","val":420000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "CashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2026-04-03","val":119000000,"form":"10-K","filed":"2026-05-21"},
                {"end":"2026-10-02","val":163000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "RestrictedCash": {"units":{"USD":[
                {"end":"2026-04-03","val":9000000,"form":"10-K","filed":"2026-05-21"},
                {"end":"2026-10-02","val":6000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalents": {"units":{"USD":[
                {"end":"2026-04-03","val":411000000,"form":"10-K","filed":"2026-05-21"},
                {"end":"2026-10-02","val":589000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2026-04-03","val":2100000000,"form":"10-K","filed":"2026-05-21"},
                {"end":"2026-10-02","val":2300000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-03-29","end":"2026-04-03","val":630000000,"form":"10-K","filed":"2026-05-21"},
                {"start":"2026-04-04","end":"2026-10-02","val":625000000,"form":"10-Q","filed":"2026-10-29"}
            ]}}
        }}
    }"#;
    let gen_rep =
        parse_companyfacts_bytes(gen_raw, "GEN", "0000849399", "https://sec.test", 1).unwrap();
    assert_eq!(
        gen_rep.annuals[0].cash_and_st,
        Some(Decimal::from(402_000_000i64))
    );
    assert_eq!(
        gen_rep.ttm.as_ref().unwrap().cash_and_st,
        Some(Decimal::from(583_000_000i64))
    );

    let ecg_raw = br#"{
        "entityName": "Everus Construction Group, Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":3000000000,"form":"10-K","filed":"2026-02-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":2200000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":2600000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":400000000,"form":"10-K","filed":"2026-02-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":290000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":350000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":210000000,"form":"10-K","filed":"2026-02-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":150000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":190000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":220000000,"form":"10-K","filed":"2026-02-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":150000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":180000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":45000000,"form":"10-K","filed":"2026-02-25"},
                {"start":"2025-01-01","end":"2025-09-30","val":30000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":38000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalents": {"units":{"USD":[
                {"end":"2025-12-31","val":170500000,"form":"10-K","filed":"2026-02-25"},
                {"end":"2026-09-30","val":264191000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "RestrictedCashAndCashEquivalents": {"units":{"USD":[
                {"end":"2025-12-31","val":17800000,"form":"10-K","filed":"2026-02-25"},
                {"end":"2026-09-30","val":19400000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":650000000,"form":"10-K","filed":"2026-02-25"},
                {"end":"2026-09-30","val":780000000,"form":"10-Q","filed":"2026-11-06"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":51000000,"form":"10-K","filed":"2026-02-25"},
                {"start":"2026-01-01","end":"2026-09-30","val":51200000,"form":"10-Q","filed":"2026-11-06"}
            ]}}
        }}
    }"#;
    let ecg =
        parse_companyfacts_bytes(ecg_raw, "ECG", "0002015845", "https://sec.test", 1).unwrap();
    assert_eq!(
        ecg.annuals[0].cash_and_st,
        Some(Decimal::from(152_700_000i64))
    );
    assert_eq!(
        ecg.ttm.as_ref().unwrap().cash_and_st,
        Some(Decimal::from(244_791_000i64))
    );

    // 8. MLSS Q3'26 & SCNX FY24: Cash and CashEquivalentsAtCarryingValue representing the same balance
    //    must NOT be double-counted even when AssetsCurrent has room; scientific raw numbers normalize cleanly.
    let mlss_raw = br#"{
        "entityName": "Milestone Scientific Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":9000000,"form":"10-K","filed":"2026-03-31"},
                {"start":"2025-01-01","end":"2025-09-30","val":6500000,"form":"10-Q","filed":"2025-11-13"},
                {"start":"2026-01-01","end":"2026-09-30","val":7200000,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":6000000,"form":"10-K","filed":"2026-03-31"},
                {"start":"2025-01-01","end":"2025-09-30","val":4300000,"form":"10-Q","filed":"2025-11-13"},
                {"start":"2026-01-01","end":"2026-09-30","val":4800000,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":-2000000,"form":"10-K","filed":"2026-03-31"},
                {"start":"2025-01-01","end":"2025-09-30","val":-1500000,"form":"10-Q","filed":"2025-11-13"},
                {"start":"2026-01-01","end":"2026-09-30","val":-1200000,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":-1800000,"form":"10-K","filed":"2026-03-31"},
                {"start":"2025-01-01","end":"2025-09-30","val":-1300000,"form":"10-Q","filed":"2025-11-13"},
                {"start":"2026-01-01","end":"2026-09-30","val":-900000,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":50000,"form":"10-K","filed":"2026-03-31"},
                {"start":"2025-01-01","end":"2025-09-30","val":30000,"form":"10-Q","filed":"2025-11-13"},
                {"start":"2026-01-01","end":"2026-09-30","val":20000,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":7477834,"form":"10-K","filed":"2026-03-31"},
                {"end":"2026-09-30","val":6765191,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "Cash": {"units":{"USD":[
                {"end":"2025-12-31","val":1112642,"form":"10-K","filed":"2026-03-31"},
                {"end":"2026-09-30","val":1315401,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "CashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-31","val":1100000,"form":"10-K","filed":"2026-03-31"},
                {"end":"2026-09-30","val":1300000,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalentsIncludingDisposalGroupAndDiscontinuedOperations": {"units":{"USD":[
                {"end":"2025-12-31","val":1112642,"form":"10-K","filed":"2026-03-31"},
                {"end":"2026-09-30","val":1315401,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":4200000,"form":"10-K","filed":"2026-03-31"},
                {"end":"2026-09-30","val":3656399,"form":"10-Q","filed":"2026-11-13"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":80000000,"form":"10-K","filed":"2026-03-31"},
                {"start":"2026-01-01","end":"2026-09-30","val":82000000,"form":"10-Q","filed":"2026-11-13"}
            ]}}
        }}
    }"#;
    let mlss =
        parse_companyfacts_bytes(mlss_raw, "MLSS", "0000855683", "https://sec.test", 1).unwrap();
    assert_eq!(
        mlss.annuals[0].cash_and_st,
        Some(Decimal::from(1_112_642i64))
    );
    assert_eq!(
        mlss.ttm.as_ref().unwrap().cash_and_st,
        Some(Decimal::from(1_315_401i64))
    );

    let scnx_raw = br#"{
        "entityName": "Scienture Holdings, Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-31","val":1200000,"form":"10-K","filed":"2025-03-26"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-31","val":400000,"form":"10-K","filed":"2025-03-26"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-31","val":-5000000,"form":"10-K","filed":"2025-03-26"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-31","val":-4000000,"form":"10-K","filed":"2025-03-26"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-31","val":10000,"form":"10-K","filed":"2025-03-26"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2024-12-31","val":6305477,"form":"10-K","filed":"2025-03-26"}
            ]}},
            "Cash": {"units":{"USD":[
                {"end":"2024-12-31","val":308096,"form":"10-K","filed":"2025-03-26"}
            ]}},
            "CashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2024-12-31","val":308096,"form":"10-K","filed":"2026-03-30"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2024-12-31","val":5000000,"form":"10-K","filed":"2025-03-26"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2024-01-01","end":"2024-12-31","val":10000000,"form":"10-K","filed":"2025-03-26"}
            ]}}
        }}
    }"#;
    let scnx =
        parse_companyfacts_bytes(scnx_raw, "SCNX", "0001382574", "https://sec.test", 1).unwrap();
    assert_eq!(scnx.annuals[0].cash_and_st, Some(Decimal::from(308_096i64)));

    // Raw XBRL scientific tokens route through exact parse_raw_json_decimal_token cleanly.
    let tiny_raw =
        serde_json::value::RawValue::from_string("0.00000000000000000000000000001e1".to_owned())
            .unwrap();
    assert_eq!(parse_raw_decimal(&tiny_raw), Some(Decimal::new(1, 28)));
    let underflow_raw = serde_json::value::RawValue::from_string("1e-29".to_owned()).unwrap();
    assert_eq!(parse_raw_decimal(&underflow_raw), None);

    // 9. Round 12 cash fixes:
    //    - GEV Q3'26 combined+restricted cash without RestrictedCash breakdown emits None/absent
    //      (while FY25 with RestrictedCash subtracts cleanly).
    //    - MBLY FY25 does not double-count MoneyMarketFunds/AFS overlap past AssetsCurrent.
    //    - IPAR FY21 avoids 1000x comparative scale outlier > AssetsCurrent (and emits None when no valid candidate exists).
    let gev_raw = br#"{
        "entityName": "GE Vernova Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":34000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":25000000000,"form":"10-Q","filed":"2025-10-22"},
                {"start":"2026-01-01","end":"2026-09-30","val":28000000000,"form":"10-Q","filed":"2026-10-28"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":6000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":4200000000,"form":"10-Q","filed":"2025-10-22"},
                {"start":"2026-01-01","end":"2026-09-30","val":5100000000,"form":"10-Q","filed":"2026-10-28"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":2000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":1300000000,"form":"10-Q","filed":"2025-10-22"},
                {"start":"2026-01-01","end":"2026-09-30","val":1700000000,"form":"10-Q","filed":"2026-10-28"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":2500000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":1800000000,"form":"10-Q","filed":"2025-10-22"},
                {"start":"2026-01-01","end":"2026-09-30","val":2300000000,"form":"10-Q","filed":"2026-10-28"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":600000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":400000000,"form":"10-Q","filed":"2025-10-22"},
                {"start":"2026-01-01","end":"2026-09-30","val":500000000,"form":"10-Q","filed":"2026-10-28"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":40216000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":51681000000,"form":"10-Q","filed":"2026-10-28"}
            ]}},
            "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalents": {"units":{"USD":[
                {"end":"2025-12-31","val":8848000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":16764000000,"form":"10-Q","filed":"2026-10-28"}
            ]}},
            "RestrictedCash": {"units":{"USD":[
                {"end":"2025-12-31","val":379000000,"form":"10-K","filed":"2026-01-29"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":10000000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":11500000000,"form":"10-Q","filed":"2026-10-28"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":275000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2026-01-01","end":"2026-09-30","val":272000000,"form":"10-Q","filed":"2026-10-28"}
            ]}}
        }}
    }"#;
    let gev =
        parse_companyfacts_bytes(gev_raw, "GEV", "0001996810", "https://sec.test", 1).unwrap();
    assert_eq!(
        gev.annuals[0].cash_and_st,
        Some(Decimal::from(8_469_000_000i64))
    );
    let gev_ttm = gev.ttm.as_ref().unwrap();
    assert_eq!(gev_ttm.cash_and_st, None);
    assert!(
        gev_ttm
            .provenance
            .iter()
            .any(|p| p.field == "ttm_cash_and_st" && p.source_tag == "absent")
    );

    let mbly_raw = br#"{
        "entityName": "Mobileye Global Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-28","val":1654000000,"form":"10-K","filed":"2025-02-20"},
                {"start":"2025-01-01","end":"2025-12-27","val":1800000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-28","val":810000000,"form":"10-K","filed":"2025-02-20"},
                {"start":"2025-01-01","end":"2025-12-27","val":900000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-28","val":110000000,"form":"10-K","filed":"2025-02-20"},
                {"start":"2025-01-01","end":"2025-12-27","val":150000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-28","val":400000000,"form":"10-K","filed":"2025-02-20"},
                {"start":"2025-01-01","end":"2025-12-27","val":602000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2024-01-01","end":"2024-12-28","val":80000000,"form":"10-K","filed":"2025-02-20"},
                {"start":"2025-01-01","end":"2025-12-27","val":106000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2024-12-28","val":2174000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":2478000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2025-12-27","val":2478000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[
                {"end":"2024-12-28","val":140000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":131000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2025-12-27","val":131000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "InventoryNet": {"units":{"USD":[
                {"end":"2024-12-28","val":487000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":327000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2025-12-27","val":327000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "OtherAssetsCurrent": {"units":{"USD":[
                {"end":"2024-12-28","val":121000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":184000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2025-12-27","val":129000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "Cash": {"units":{"USD":[
                {"end":"2024-12-28","val":56000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":35000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2025-12-27","val":35000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "DepositsAssetsCurrent": {"units":{"USD":[
                {"end":"2024-12-28","val":419000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":785000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2024-12-28","val":1426000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":1836000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2025-12-27","val":1836000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "MoneyMarketFundsAtCarryingValue": {"units":{"USD":[
                {"end":"2024-12-28","val":951000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":1016000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2025-12-27","val":1016000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "AvailableForSaleSecuritiesDebtSecuritiesCurrent": {"units":{"USD":[
                {"end":"2024-12-28","val":984000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":1071000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalents": {"units":{"USD":[
                {"end":"2024-12-28","val":1445000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":1860000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2025-12-27","val":1860000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "RestrictedCash": {"units":{"USD":[
                {"end":"2024-12-28","val":19000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":24000000,"form":"10-K","filed":"2026-02-12"},
                {"end":"2025-12-27","val":24000000,"form":"10-Q","filed":"2026-10-29"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2024-12-28","val":11600000000,"form":"10-K","filed":"2025-02-20"},
                {"end":"2025-12-27","val":11881000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2024-01-01","end":"2024-12-28","val":810000000,"form":"10-K","filed":"2025-02-20"},
                {"start":"2025-01-01","end":"2025-12-27","val":815000000,"form":"10-K","filed":"2026-02-12"}
            ]}}
        }}
    }"#;
    let mbly =
        parse_companyfacts_bytes(mbly_raw, "MBLY", "0001910139", "https://sec.test", 1).unwrap();
    assert_eq!(
        mbly.annuals[0].cash_and_st,
        Some(Decimal::from(1_459_000_000i64))
    );
    assert_eq!(
        mbly.annuals[1].cash_and_st,
        Some(Decimal::from(1_891_000_000i64))
    );
    assert!(mbly.annuals[1].provenance.iter().any(|p| {
        p.field == "cash_and_st"
            && p.source_tag.contains("derived(")
            && p.source_tag.contains("MoneyMarketFundsAtCarryingValue")
    }));

    // Unverified partial overlap exceeding AssetsCurrent (missing DepositsAssetsCurrent composition proof) must emit None/absent.
    let unverified_split_raw = br#"{
        "entityName": "Unverified Split Corp",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":1800000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":900000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":150000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":602000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-27","val":106000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-27","val":2478000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "OtherAssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-27","val":184000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "Cash": {"units":{"USD":[
                {"end":"2025-12-27","val":35000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-27","val":1836000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "MoneyMarketFundsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-27","val":1016000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "AvailableForSaleSecuritiesDebtSecuritiesCurrent": {"units":{"USD":[
                {"end":"2025-12-27","val":1071000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-27","val":11881000000,"form":"10-K","filed":"2026-02-12"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-27","val":815000000,"form":"10-K","filed":"2026-02-12"}
            ]}}
        }}
    }"#;
    let unverified = parse_companyfacts_bytes(
        unverified_split_raw,
        "UVSP",
        "0001910140",
        "https://sec.test",
        1,
    )
    .unwrap();
    assert_eq!(unverified.annuals[0].cash_and_st, None);
    assert!(
        unverified.annuals[0]
            .provenance
            .iter()
            .any(|p| p.field == "cash_and_st" && p.source_tag == "absent")
    );

    let ipar_raw = br#"{
        "entityName": "Interparfums, Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":879516000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":556000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":147000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":112000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":4000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2021-12-31","val":709715000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2021-12-31","val":159613000,"form":"10-K","filed":"2023-02-28"},
                {"end":"2021-12-31","val":159613000000,"form":"10-K","filed":"2024-02-27"}
            ]}},
            "ShortTermInvestments": {"units":{"USD":[
                {"end":"2021-12-31","val":160014000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "CashCashEquivalentsAndShortTermInvestments": {"units":{"USD":[
                {"end":"2021-12-31","val":159613000,"form":"10-K","filed":"2022-03-01"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2021-12-31","val":600000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2021-01-01","end":"2021-12-31","val":32000000,"form":"10-K","filed":"2023-02-28"}
            ]}}
        }}
    }"#;
    let ipar =
        parse_companyfacts_bytes(ipar_raw, "IPAR", "0000822663", "https://sec.test", 1).unwrap();
    assert_eq!(
        ipar.annuals[0].cash_and_st,
        Some(Decimal::from(319_627_000i64))
    );

    let over_ac_raw = br#"{
        "entityName": "Over Current Assets Corp",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":879516000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":556000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":147000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":112000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2021-01-01","end":"2021-12-31","val":4000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2021-12-31","val":709715000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2021-12-31","val":159613000000,"form":"10-K","filed":"2024-02-27"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2021-12-31","val":600000000,"form":"10-K","filed":"2023-02-28"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2021-01-01","end":"2021-12-31","val":32000000,"form":"10-K","filed":"2023-02-28"}
            ]}}
        }}
    }"#;
    let over_ac =
        parse_companyfacts_bytes(over_ac_raw, "OAC", "0000822664", "https://sec.test", 1).unwrap();
    assert_eq!(over_ac.annuals[0].cash_and_st, None);
    assert!(
        over_ac.annuals[0]
            .provenance
            .iter()
            .any(|p| p.field == "cash_and_st" && p.source_tag == "absent")
    );

    // 10. Round 13 cash fixes:
    //    - AMZN Q3'26 ($114.226B) & TSLA Q3'26 ($45.447B): overlapping RestrictedCashCurrent /
    //      PrepaidExpenseAndOtherAssetsCurrent must not block explicit ST investments or distort net debt/ROIC.
    //    - IPAR FY25 ($295.184M) & Q3'26 ($240.246M): CashEquivalentsAtCarryingValue == combined_rc
    //      reconciles zero restricted cash so ShortTermInvestments adds cleanly.
    let make_test_company = |ticker: &str, name: &str, cik: &str| crate::model::CompanyEntry {
        ticker: ticker.to_owned(),
        name: name.to_owned(),
        bucket: crate::model::Bucket::Watch,
        source: crate::model::DataSource::SecEdgar,
        cik: Some(cik.to_owned()),
        currency: "USD".to_owned(),
        circle: "Test".to_owned(),
        too_hard_reason: None,
        assumptions: crate::model::ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(20),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    };

    let amzn_raw = br#"{
        "entityName": "Amazon.com, Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":638000000000,"form":"10-K","filed":"2026-02-06"},
                {"start":"2025-01-01","end":"2025-09-30","val":450000000000,"form":"10-Q","filed":"2025-10-31"},
                {"start":"2026-01-01","end":"2026-09-30","val":505000000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":312000000000,"form":"10-K","filed":"2026-02-06"},
                {"start":"2025-01-01","end":"2025-09-30","val":220000000000,"form":"10-Q","filed":"2025-10-31"},
                {"start":"2026-01-01","end":"2026-09-30","val":250000000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":68593000000,"form":"10-K","filed":"2026-02-06"},
                {"start":"2025-01-01","end":"2025-09-30","val":50000000000,"form":"10-Q","filed":"2025-10-31"},
                {"start":"2026-01-01","end":"2026-09-30","val":58407000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":68500000000,"form":"10-K","filed":"2026-02-06"},
                {"start":"2025-01-01","end":"2025-09-30","val":49500000000,"form":"10-Q","filed":"2025-10-31"},
                {"start":"2026-01-01","end":"2026-09-30","val":58000000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "IncomeTaxExpenseBenefit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":13700000000,"form":"10-K","filed":"2026-02-06"},
                {"start":"2025-01-01","end":"2025-09-30","val":9900000000,"form":"10-Q","filed":"2025-10-31"},
                {"start":"2026-01-01","end":"2026-09-30","val":11600000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":115000000000,"form":"10-K","filed":"2026-02-06"},
                {"start":"2025-01-01","end":"2025-09-30","val":82000000000,"form":"10-Q","filed":"2025-10-31"},
                {"start":"2026-01-01","end":"2026-09-30","val":96000000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":83000000000,"form":"10-K","filed":"2026-02-06"},
                {"start":"2025-01-01","end":"2025-09-30","val":58000000000,"form":"10-Q","filed":"2025-10-31"},
                {"start":"2026-01-01","end":"2026-09-30","val":70000000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":190000000000,"form":"10-K","filed":"2026-02-06"},
                {"end":"2026-09-30","val":255100000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-31","val":78779000000,"form":"10-K","filed":"2026-02-06"},
                {"end":"2026-09-30","val":55783000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "MarketableSecuritiesCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":22423000000,"form":"10-K","filed":"2026-02-06"},
                {"end":"2026-09-30","val":58443000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":55451000000,"form":"10-K","filed":"2026-02-06"},
                {"end":"2026-09-30","val":98242000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "InventoryNet": {"units":{"USD":[
                {"end":"2025-12-31","val":34214000000,"form":"10-K","filed":"2026-02-06"},
                {"end":"2026-09-30","val":42632000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "RestrictedCashCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-06"},
                {"end":"2026-09-30","val":363000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "PrepaidExpenseAndOtherAssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":6000000000,"form":"10-K","filed":"2026-02-06"},
                {"end":"2026-09-30","val":7500000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "LongTermDebtNoncurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":52623000000,"form":"10-K","filed":"2026-02-06"},
                {"end":"2026-09-30","val":60000000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":240000000000,"form":"10-K","filed":"2026-02-06"},
                {"end":"2026-09-30","val":260000000000,"form":"10-Q","filed":"2026-10-30"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":10700000000,"form":"10-K","filed":"2026-02-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":10800000000,"form":"10-Q","filed":"2026-10-30"}
            ]}}
        }}
    }"#;
    let amzn =
        parse_companyfacts_bytes(amzn_raw, "AMZN", "0001018724", "https://sec.test", 1).unwrap();
    let amzn_ttm = amzn.ttm.as_ref().unwrap();
    assert_eq!(
        amzn_ttm.cash_and_st,
        Some(Decimal::from(114_226_000_000i64))
    );
    let amzn_rep = crate::calculator::build_report(
        &make_test_company("AMZN", "Amazon.com, Inc.", "0001018724"),
        Some(&amzn),
        None,
        0,
    );
    let amzn_ttm_row = amzn_rep.ttm_row.as_ref().unwrap();
    assert_eq!(
        amzn_ttm_row.cash_and_st,
        Some(Decimal::from(114_226_000_000i64))
    );
    assert_eq!(
        amzn_ttm_row.net_debt,
        Some(Decimal::from(-54_226_000_000i64))
    );
    assert_eq!(
        amzn_ttm_row.invested_capital,
        Some(Decimal::from(205_774_000_000i64))
    );
    assert_eq!(
        amzn_ttm_row.roic_pct,
        Some(
            (Decimal::from(61_600_000_000i64) / Decimal::from(205_774_000_000i64))
                * Decimal::from(100)
        )
    );

    let tsla_raw = br#"{
        "entityName": "Tesla, Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":97690000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":71980000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":75000000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":17450000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":12800000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":13500000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":7000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":5000000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":5500000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":7000000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":5000000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":5500000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "IncomeTaxExpenseBenefit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":1400000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":1000000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":1100000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":14900000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":10100000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":11200000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":11300000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2025-01-01","end":"2025-09-30","val":8500000000,"form":"10-Q","filed":"2025-10-23"},
                {"start":"2026-01-01","end":"2026-09-30","val":8000000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":58360000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":70402000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-31","val":16139000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":17853000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "ShortTermInvestments": {"units":{"USD":[
                {"end":"2025-12-31","val":20424000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":27594000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "AccountsReceivableNetCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":4418000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":4636000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "InventoryNet": {"units":{"USD":[
                {"end":"2025-12-31","val":12017000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":14092000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "PrepaidExpenseAndOtherAssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":5362000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":6227000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "RestrictedCashCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":390000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":489000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "LongTermDebtNoncurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":5757000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":8000000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":72913000000,"form":"10-K","filed":"2026-01-29"},
                {"end":"2026-09-30","val":75000000000,"form":"10-Q","filed":"2026-10-22"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":3498000000,"form":"10-K","filed":"2026-01-29"},
                {"start":"2026-01-01","end":"2026-09-30","val":3520000000,"form":"10-Q","filed":"2026-10-22"}
            ]}}
        }}
    }"#;
    let tsla =
        parse_companyfacts_bytes(tsla_raw, "TSLA", "0001318605", "https://sec.test", 1).unwrap();
    assert_eq!(
        tsla.ttm.as_ref().unwrap().cash_and_st,
        Some(Decimal::from(45_447_000_000i64))
    );
    let tsla_rep = crate::calculator::build_report(
        &make_test_company("TSLA", "Tesla, Inc.", "0001318605"),
        Some(&tsla),
        None,
        0,
    );
    let tsla_ttm_row = tsla_rep.ttm_row.as_ref().unwrap();
    assert_eq!(
        tsla_ttm_row.cash_and_st,
        Some(Decimal::from(45_447_000_000i64))
    );
    assert_eq!(
        tsla_ttm_row.net_debt,
        Some(Decimal::from(-37_447_000_000i64))
    );
    assert_eq!(
        tsla_ttm_row.invested_capital,
        Some(Decimal::from(37_553_000_000i64))
    );
    assert_eq!(
        tsla_ttm_row.roic_pct,
        Some(
            (Decimal::from(6_000_000_000i64) / Decimal::from(37_553_000_000i64))
                * Decimal::from(100)
        )
    );

    let ipar_q3_raw = br#"{
        "entityName": "Interparfums, Inc.",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":1490000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":1100000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":1150000000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "GrossProfit": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":950000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":700000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":735000000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "OperatingIncomeLoss": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":280000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":210000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":225000000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":210000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":130000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":145000000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[
                {"start":"2025-01-01","end":"2025-12-31","val":8000000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2025-01-01","end":"2025-09-30","val":5000000,"form":"10-Q","filed":"2025-11-05"},
                {"start":"2026-01-01","end":"2026-09-30","val":6000000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "AssetsCurrent": {"units":{"USD":[
                {"end":"2025-12-31","val":980000000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":1044277000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "CashEquivalentsAtCarryingValue": {"units":{"USD":[
                {"end":"2025-12-31","val":158091000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":131912000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalentsIncludingDisposalGroupAndDiscontinuedOperations": {"units":{"USD":[
                {"end":"2025-12-31","val":158091000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":131912000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "ShortTermInvestments": {"units":{"USD":[
                {"end":"2025-12-31","val":137093000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":108334000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "StockholdersEquity": {"units":{"USD":[
                {"end":"2025-12-31","val":790000000,"form":"10-K","filed":"2026-02-26"},
                {"end":"2026-09-30","val":840000000,"form":"10-Q","filed":"2026-11-04"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[
                {"start":"2025-01-01","end":"2025-12-31","val":32100000,"form":"10-K","filed":"2026-02-26"},
                {"start":"2026-01-01","end":"2026-09-30","val":32200000,"form":"10-Q","filed":"2026-11-04"}
            ]}}
        }}
    }"#;
    let ipar_q3 =
        parse_companyfacts_bytes(ipar_q3_raw, "IPAR", "0000822663", "https://sec.test", 1).unwrap();
    assert_eq!(
        ipar_q3.annuals[0].cash_and_st,
        Some(Decimal::from(295_184_000i64))
    );
    assert_eq!(
        ipar_q3.ttm.as_ref().unwrap().cash_and_st,
        Some(Decimal::from(240_246_000i64))
    );
}

mod cash_edge_cases;
mod debt_and_period_tests;
mod http_cache_protection;
mod st_investment_tests;

use super::*;
use crate::model::FieldProvenance;
use rust_decimal_macros_helper::*;
use std::collections::HashMap;

pub(super) mod rust_decimal_macros_helper {
    use rust_decimal::Decimal;
    pub fn dec(v: i64) -> Decimal {
        Decimal::from(v)
    }
}

#[test]
fn parses_multi_tag_merge_and_dedups_by_end_date_not_fy() {
    // Simulates GOOGL switching Revenue tag between FY2024 and FY2025, plus a restated FY2024 entry in a later 10-K.
    let sample = serde_json::json!({
        "cik": 1652044,
        "entityName": "Alphabet Test Inc.",
        "facts": {
            "us-gaap": {
                "RevenueFromContractWithCustomerExcludingAssessedTax": {
                    "units": { "USD": [
                        {"start":"2024-01-01","end":"2024-12-31","val":350000,"form":"10-K","fy":2024,"fp":"FY","filed":"2025-02-04"},
                        {"start":"2024-01-01","end":"2024-12-31","val":350018,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"}
                    ]}
                },
                "Revenues": {
                    "units": { "USD": [
                        {"start":"2025-01-01","end":"2025-12-31","val":402836,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2026-01-01","end":"2026-09-30","val":357269,"form":"10-Q","fy":2026,"fp":"Q3","filed":"2026-10-29"},
                        {"start":"2025-01-01","end":"2025-09-30","val":290000,"form":"10-Q","fy":2025,"fp":"Q3","filed":"2025-10-30"}
                    ]}
                },
                "CostOfRevenue": {
                    "units": { "USD": [
                        {"start":"2024-01-01","end":"2024-12-31","val":146306,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2025-01-01","end":"2025-12-31","val":162535,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2026-01-01","end":"2026-09-30","val":138633,"form":"10-Q","fy":2026,"fp":"Q3","filed":"2026-10-29"},
                        {"start":"2025-01-01","end":"2025-09-30","val":110000,"form":"10-Q","fy":2025,"fp":"Q3","filed":"2025-10-30"}
                    ]}
                },
                "OperatingIncomeLoss": {
                    "units": { "USD": [
                        {"start":"2024-01-01","end":"2024-12-31","val":112390,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2025-01-01","end":"2025-12-31","val":129039,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2026-01-01","end":"2026-09-30","val":121042,"form":"10-Q","fy":2026,"fp":"Q3","filed":"2026-10-29"},
                        {"start":"2025-01-01","end":"2025-09-30","val":95000,"form":"10-Q","fy":2025,"fp":"Q3","filed":"2025-10-30"}
                    ]}
                },
                "NetCashProvidedByUsedInOperatingActivities": {
                    "units": { "USD": [
                        {"start":"2024-01-01","end":"2024-12-31","val":125299,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2025-01-01","end":"2025-12-31","val":164713,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2026-01-01","end":"2026-06-30","val":84859,"form":"10-Q","fy":2026,"fp":"Q2","filed":"2026-07-30"},
                        {"start":"2026-01-01","end":"2026-09-30","val":127149,"form":"10-Q","fy":2026,"fp":"Q3","filed":"2026-10-29"},
                        {"start":"2025-01-01","end":"2025-09-30","val":100000,"form":"10-Q","fy":2025,"fp":"Q3","filed":"2025-10-30"}
                    ]}
                },
                "PaymentsToAcquirePropertyPlantAndEquipment": {
                    "units": { "USD": [
                        {"start":"2024-01-01","end":"2024-12-31","val":52535,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2025-01-01","end":"2025-12-31","val":91447,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2026-01-01","end":"2026-06-30","val":80598,"form":"10-Q","fy":2026,"fp":"Q2","filed":"2026-07-30"},
                        {"start":"2026-01-01","end":"2026-09-30","val":131953,"form":"10-Q","fy":2026,"fp":"Q3","filed":"2026-10-29"},
                        {"start":"2025-01-01","end":"2025-09-30","val":60000,"form":"10-Q","fy":2025,"fp":"Q3","filed":"2025-10-30"}
                    ]}
                },
                "ShareBasedCompensation": {
                    "units": { "USD": [
                        {"start":"2024-01-01","end":"2024-12-31","val":22785,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2025-01-01","end":"2025-12-31","val":24953,"form":"10-K","fy":2025,"fp":"FY","filed":"2026-02-05"},
                        {"start":"2026-01-01","end":"2026-09-30","val":23338,"form":"10-Q","fy":2026,"fp":"Q3","filed":"2026-10-29"},
                        {"start":"2025-01-01","end":"2025-09-30","val":18000,"form":"10-Q","fy":2025,"fp":"Q3","filed":"2025-10-30"}
                    ]}
                },
                "CashCashEquivalentsAndShortTermInvestments": {
                    "units": { "USD": [
                        {"end":"2024-12-31","val":95657,"form":"10-K","filed":"2025-02-04"},
                        {"end":"2025-12-31","val":126843,"form":"10-K","filed":"2026-02-05"}
                    ]}
                },
                "LongTermDebtNoncurrent": {
                    "units": { "USD": [
                        {"end":"2024-12-31","val":10883,"form":"10-K","filed":"2025-02-04"},
                        {"end":"2025-12-31","val":46547,"form":"10-K","filed":"2026-02-05"},
                        {"end":"2026-09-30","val":125102,"form":"10-Q","filed":"2026-10-29"}
                    ]}
                },
                "LongTermDebt": {
                    "units": { "USD": [
                        {"end":"2025-12-31","val":49085,"form":"10-K","filed":"2026-02-05"}
                    ]}
                },
                "LongTermDebtCurrent": {
                    "units": { "USD": [
                        {"end":"2025-12-31","val":1996,"form":"10-K","filed":"2026-02-05"},
                        {"end":"2026-09-30","val":1016,"form":"10-Q","filed":"2026-10-29"}
                    ]}
                },
                "StockholdersEquity": {
                    "units": { "USD": [
                        {"end":"2024-12-31","val":325084,"form":"10-K","filed":"2025-02-04"},
                        {"end":"2025-12-31","val":415265,"form":"10-K","filed":"2026-02-05"},
                        {"end":"2026-09-30","val":480000,"form":"10-Q","filed":"2026-10-29"}
                    ]}
                },
                "WeightedAverageNumberOfDilutedSharesOutstanding": {
                    "units": { "shares": [
                        {"start":"2024-01-01","end":"2024-12-31","val":12447,"form":"10-K","filed":"2026-02-05"},
                        {"start":"2025-01-01","end":"2025-12-31","val":12230,"form":"10-K","filed":"2026-02-05"},
                        {"start":"2026-07-01","end":"2026-09-30","val":12150,"form":"10-Q","filed":"2026-10-29"}
                    ]}
                }
            }
        }
    });
    let bytes = serde_json::to_vec(&sample).unwrap();
    let parsed =
        parse_companyfacts_bytes(&bytes, "GOOGL", "1652044", "https://sec.test", 123).unwrap();
    assert_eq!(parsed.annuals.len(), 2);
    // Picked restated 350018 instead of 350000
    assert_eq!(parsed.annuals[0].revenue, dec(350018));
    // Derived gross profit when GrossProfit tag absent
    assert_eq!(parsed.annuals[1].revenue, dec(402836));
    assert_eq!(parsed.annuals[1].gross_profit, dec(402836 - 162535));
    // No double counting: LongTermDebtNoncurrent (46547) + LongTermDebtCurrent (1996), NOT + LongTermDebt (49085)
    assert_eq!(parsed.annuals[1].total_debt, dec(46547 + 1996));
    // TTM = 2025 FY + 2026 Q3 YTD - 2025 Q3 YTD
    let ttm = parsed.ttm.unwrap();
    assert_eq!(ttm.ocf, dec(164713 + 127149 - 100000));
    assert_eq!(ttm.capex, dec(91447 + 131953 - 60000));
    // Standalone Q3 derived from Q3 YTD - Q2 YTD
    assert_eq!(ttm.latest_ytd.latest_quarter_ocf, Some(dec(127149 - 84859)));
    assert_eq!(
        ttm.latest_ytd.latest_quarter_capex,
        Some(dec(131953 - 80598))
    );
}

#[test]
fn parses_xbrl_decimals_without_f64_loss_and_marks_absent_provenance() {
    let raw = br#"{
        "entityName": "Precision Test Corp.",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2024-01-01","end":"2024-12-31","val":12345678901234567.89,"form":"10-K","filed":"2025-02-04"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2024-01-01","end":"2024-12-31","val":700000,"form":"10-K","filed":"2025-02-04"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2024-01-01","end":"2024-12-31","val":300000,"form":"10-K","filed":"2025-02-04"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2024-01-01","end":"2024-12-31","val":350000,"form":"10-K","filed":"2025-02-04"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2024-01-01","end":"2024-12-31","val":50000,"form":"10-K","filed":"2025-02-04"}
                ]}},
                "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [
                    {"end":"2024-12-31","val":100000,"form":"10-K","filed":"2025-02-04"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2024-12-31","val":800000,"form":"10-K","filed":"2025-02-04"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2024-01-01","end":"2024-12-31","val":1000.123456789012345,"form":"10-K","filed":"2025-02-04"}
                ]}}
            }
        }
    }"#;
    let parsed = parse_companyfacts_bytes(raw, "PREC", "123456", "https://sec.test", 999).unwrap();
    assert_eq!(
        parsed.annuals[0].revenue.to_string(),
        "12345678901234567.89"
    );
    assert_eq!(
        parsed.annuals[0].diluted_shares.to_string(),
        "1000.123456789012345"
    );
    let absent_fields: Vec<&str> = parsed.annuals[0]
        .provenance
        .iter()
        .filter(|p| p.source_tag == "absent")
        .map(|p| p.field.as_str())
        .collect();
    assert!(absent_fields.contains(&"tax_expense"));
    assert!(absent_fields.contains(&"sbc"));
    assert!(absent_fields.contains(&"total_debt"));
}

#[test]
fn extract_total_debt_handles_teva_noncurrent_notes_and_avoids_double_counting_current_debt() {
    let teva_like = br#"{
        "entityName": "TEVA-Like Corp.",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":16000000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":8000000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":3000000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":2000000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [
                    {"end":"2025-12-31","val":2000000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":7000000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "LongTermNotesAndLoans": { "units": { "USD": [
                    {"end":"2025-12-31","val":14986000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "LongTermDebtCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":1798000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "DebtCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":1820000000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":1100000000,"form":"10-K","filed":"2026-02-03"}
                ]}}
            }
        }
    }"#;
    let parsed =
        parse_companyfacts_bytes(teva_like, "TEVA", "0000818686", "https://sec.test", 1).unwrap();
    assert_eq!(
        parsed.annuals[0].total_debt,
        dec(14_986_000_000 + 1_820_000_000)
    );
    let debt_prov = parsed.annuals[0]
        .provenance
        .iter()
        .find(|p| p.field == "total_debt")
        .unwrap();
    assert_eq!(debt_prov.source_tag, "LongTermNotesAndLoans + DebtCurrent");

    // Fallback when only current debt tags exist: DebtCurrent alone, never DebtCurrent + LongTermDebtCurrent.
    let current_only = br#"{
        "entityName": "Current Debt Only Corp.",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":1000,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":500,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":200,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":250,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":50,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [
                    {"end":"2025-12-31","val":100,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":400,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "LongTermDebtCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":1798,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "DebtCurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":1820,"form":"10-K","filed":"2026-02-03"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":100,"form":"10-K","filed":"2026-02-03"}
                ]}}
            }
        }
    }"#;
    let parsed_curr =
        parse_companyfacts_bytes(current_only, "CURR", "0000000002", "https://sec.test", 1)
            .unwrap();
    assert_eq!(parsed_curr.annuals[0].total_debt, dec(1820));
}

#[test]
fn ttm_records_full_operand_and_prior_ytd_provenance_and_share_magnitude_mismatch() {
    let raw = br#"{
        "entityName": "CIX-Like Corp.",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":1000000,"form":"10-K","filed":"2026-03-01"},
                    {"start":"2025-01-01","end":"2025-09-30","val":700000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":800000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":400000,"form":"10-K","filed":"2026-03-01"},
                    {"start":"2025-01-01","end":"2025-09-30","val":280000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":320000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":150000,"form":"10-K","filed":"2026-03-01"},
                    {"start":"2025-01-01","end":"2025-09-30","val":100000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":120000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}},
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":155000,"form":"10-K","filed":"2026-03-01"},
                    {"start":"2025-01-01","end":"2025-09-30","val":102000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":125000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":200000,"form":"10-K","filed":"2026-03-01"},
                    {"start":"2025-01-01","end":"2025-09-30","val":140000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":160000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":30000,"form":"10-K","filed":"2026-03-01"},
                    {"start":"2025-01-01","end":"2025-09-30","val":20000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":25000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}},
                "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [
                    {"end":"2025-12-31","val":50000,"form":"10-K","filed":"2026-03-01"},
                    {"end":"2026-09-30","val":60000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":500000,"form":"10-K","filed":"2026-03-01"},
                    {"end":"2026-09-30","val":550000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":12321000,"form":"10-K","filed":"2026-03-01"},
                    {"start":"2026-07-01","end":"2026-09-30","val":12337,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}}
            },
            "dei": {
                "EntityCommonStockSharesOutstanding": { "units": { "shares": [
                    {"end":"2026-02-28","val":12323057,"form":"10-K","filed":"2026-03-01"},
                    {"end":"2026-10-30","val":12336657,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
                ]}}
            }
        }
    }"#;
    let parsed = parse_companyfacts_bytes(raw, "CIX", "0001049606", "https://sec.test", 1).unwrap();
    let ttm = parsed.ttm.unwrap();
    let fields: HashMap<&str, &FieldProvenance> = ttm
        .provenance
        .iter()
        .map(|p| (p.field.as_str(), p))
        .collect();
    for req in [
        "ttm_revenue",
        "ttm_gross_profit",
        "ttm_ebit",
        "ttm_tax_expense",
        "ttm_pretax_income",
        "ttm_ocf",
        "ttm_capex",
        "ttm_sbc",
        "ttm_buybacks",
        "ttm_cash_and_st",
        "ttm_total_debt",
        "ttm_equity",
        "ttm_diluted_shares",
        "ttm_ending_shares",
    ] {
        assert!(fields.contains_key(req), "missing {req} in TTM provenance");
    }
    assert!(
        fields["ttm_ebit"]
            .note
            .as_deref()
            .unwrap()
            .contains("ytd_prev=100000(end=2025-09-30,filed=2025-11-01,tag=OperatingIncomeLoss)")
    );
    assert!(
        fields["ttm_diluted_shares"]
            .note
            .as_deref()
            .unwrap()
            .contains("share_basis_magnitude_mismatch")
    );
}

#[test]
fn hei_debt_prefers_aggregate_over_partial_senior_long_term_notes() {
    let raw = br#"{
        "entityName": "HEICO CORP",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2024-11-01","end":"2025-10-31","val":4200000000,"form":"10-K","filed":"2025-12-18"},
                    {"start":"2024-11-01","end":"2025-07-31","val":3100000000,"fp":"Q3","form":"10-Q","filed":"2025-09-02"},
                    {"start":"2025-11-01","end":"2026-07-31","val":3400000000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2024-11-01","end":"2025-10-31","val":1650000000,"form":"10-K","filed":"2025-12-18"},
                    {"start":"2024-11-01","end":"2025-07-31","val":1200000000,"fp":"Q3","form":"10-Q","filed":"2025-09-02"},
                    {"start":"2025-11-01","end":"2026-07-31","val":1350000000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2024-11-01","end":"2025-10-31","val":900000000,"form":"10-K","filed":"2025-12-18"},
                    {"start":"2024-11-01","end":"2025-07-31","val":660000000,"fp":"Q3","form":"10-Q","filed":"2025-09-02"},
                    {"start":"2025-11-01","end":"2026-07-31","val":750000000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": { "units": { "USD": [
                    {"start":"2024-11-01","end":"2025-10-31","val":850000000,"form":"10-K","filed":"2025-12-18"},
                    {"start":"2024-11-01","end":"2025-07-31","val":620000000,"fp":"Q3","form":"10-Q","filed":"2025-09-02"},
                    {"start":"2025-11-01","end":"2026-07-31","val":710000000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2024-11-01","end":"2025-10-31","val":820000000,"form":"10-K","filed":"2025-12-18"},
                    {"start":"2024-11-01","end":"2025-07-31","val":600000000,"fp":"Q3","form":"10-Q","filed":"2025-09-02"},
                    {"start":"2025-11-01","end":"2026-07-31","val":690000000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2024-11-01","end":"2025-10-31","val":60000000,"form":"10-K","filed":"2025-12-18"},
                    {"start":"2024-11-01","end":"2025-07-31","val":45000000,"fp":"Q3","form":"10-Q","filed":"2025-09-02"},
                    {"start":"2025-11-01","end":"2026-07-31","val":50000000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [
                    {"end":"2025-10-31","val":200000000,"form":"10-K","filed":"2025-12-18"},
                    {"end":"2026-07-31","val":250000000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-10-31","val":3800000000,"form":"10-K","filed":"2025-12-18"},
                    {"end":"2026-07-31","val":4200000000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "DebtAndCapitalLeaseObligations": { "units": { "USD": [
                    {"end":"2025-10-31","val":2167945000,"form":"10-K","filed":"2025-12-18"},
                    {"end":"2026-07-31","val":2541173000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "LongTermDebtAndCapitalLeaseObligations": { "units": { "USD": [
                    {"end":"2025-10-31","val":2164587000,"form":"10-K","filed":"2025-12-18"},
                    {"end":"2026-07-31","val":2537660000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "SeniorLongTermNotes": { "units": { "USD": [
                    {"end":"2025-10-31","val":1190055000,"form":"10-K","filed":"2025-12-18"},
                    {"end":"2026-07-31","val":2380335000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "LongTermDebtCurrent": { "units": { "USD": [
                    {"end":"2025-10-31","val":3358000,"form":"10-K","filed":"2025-12-18"},
                    {"end":"2026-07-31","val":3513000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2024-11-01","end":"2025-10-31","val":140000000,"form":"10-K","filed":"2025-12-18"},
                    {"start":"2025-11-01","end":"2026-07-31","val":140500000,"fp":"Q3","form":"10-Q","filed":"2026-09-01"}
                ]}}
            }
        }
    }"#;
    let parsed = parse_companyfacts_bytes(raw, "HEI", "0000046619", "https://sec.test", 1).unwrap();
    assert_eq!(parsed.annuals.len(), 1);
    assert_eq!(
        parsed.annuals[0].total_debt,
        Decimal::from(2_167_945_000i64)
    );
    let ttm = parsed.ttm.unwrap();
    assert_eq!(ttm.total_debt, Decimal::from(2_541_173_000i64));
    let ttm_debt_prov = ttm
        .provenance
        .iter()
        .find(|p| p.field == "ttm_total_debt")
        .unwrap();
    assert_eq!(ttm_debt_prov.source_tag, "DebtAndCapitalLeaseObligations");
}

#[test]
fn ttm_carried_forward_debt_preserves_annual_period_end() {
    let raw = br#"{
        "entityName": "CAT TEST",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":60000000000,"form":"10-K","filed":"2026-02-15"},
                    {"start":"2025-01-01","end":"2025-09-30","val":44000000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":46000000000,"fp":"Q3","form":"10-Q","filed":"2026-11-01"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":20000000000,"form":"10-K","filed":"2026-02-15"},
                    {"start":"2025-01-01","end":"2025-09-30","val":14800000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":15600000000,"fp":"Q3","form":"10-Q","filed":"2026-11-01"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":12000000000,"form":"10-K","filed":"2026-02-15"},
                    {"start":"2025-01-01","end":"2025-09-30","val":9000000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":9500000000,"fp":"Q3","form":"10-Q","filed":"2026-11-01"}
                ]}},
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":11800000000,"form":"10-K","filed":"2026-02-15"},
                    {"start":"2025-01-01","end":"2025-09-30","val":8800000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":9300000000,"fp":"Q3","form":"10-Q","filed":"2026-11-01"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":10000000000,"form":"10-K","filed":"2026-02-15"},
                    {"start":"2025-01-01","end":"2025-09-30","val":7000000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":7500000000,"fp":"Q3","form":"10-Q","filed":"2026-11-01"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":2000000000,"form":"10-K","filed":"2026-02-15"},
                    {"start":"2025-01-01","end":"2025-09-30","val":1400000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                    {"start":"2026-01-01","end":"2026-09-30","val":1500000000,"fp":"Q3","form":"10-Q","filed":"2026-11-01"}
                ]}},
                "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [
                    {"end":"2025-12-31","val":6000000000,"form":"10-K","filed":"2026-02-15"},
                    {"end":"2026-09-30","val":6500000000,"fp":"Q3","form":"10-Q","filed":"2026-11-01"}
                ]}},
                "LongTermDebtNoncurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":30696000000,"form":"10-K","filed":"2026-02-15"}
                ]}},
                "ShortTermBorrowings": { "units": { "USD": [
                    {"end":"2025-12-31","val":5514000000,"form":"10-K","filed":"2026-02-15"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":20000000000,"form":"10-K","filed":"2026-02-15"},
                    {"end":"2026-09-30","val":21000000000,"fp":"Q3","form":"10-Q","filed":"2026-11-01"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-15"},
                    {"start":"2026-01-01","end":"2026-09-30","val":495000000,"fp":"Q3","form":"10-Q","filed":"2026-11-01"}
                ]}}
            }
        }
    }"#;
    let parsed = parse_companyfacts_bytes(raw, "CAT", "0000018230", "https://sec.test", 1).unwrap();
    assert_eq!(
        parsed.annuals[0].total_debt,
        Decimal::from(36_210_000_000i64)
    );
    let ttm = parsed.ttm.unwrap();
    assert_eq!(ttm.as_of_end, "2026-09-30");
    assert_eq!(ttm.total_debt, Decimal::from(36_210_000_000i64));
    let prov = ttm
        .provenance
        .iter()
        .find(|p| p.field == "ttm_total_debt")
        .unwrap();
    assert_eq!(prov.note.as_deref(), Some("carried_from_latest_annual"));
    assert_eq!(prov.period_end, "2025-12-31");
    assert_eq!(prov.filed.as_deref(), Some("2026-02-15"));
}

#[test]
fn cat_and_aent_incomplete_debt_mark_total_debt_absent() {
    // CAT FY25 has LongTermDebtNoncurrent + ShortTermBorrowings + $7.12B next-12M maturities
    // with no LongTermDebtCurrent or DebtCurrent in us-gaap -> must not undercount at $36.21B.
    let cat_raw = br#"{
        "entityName": "CAT INC",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":64800000000,"form":"10-K","filed":"2026-02-13"}] }},
                "GrossProfit": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":20000000000,"form":"10-K","filed":"2026-02-13"}] }},
                "OperatingIncomeLoss": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":12000000000,"form":"10-K","filed":"2026-02-13"}] }},
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":11800000000,"form":"10-K","filed":"2026-02-13"}] }},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":10000000000,"form":"10-K","filed":"2026-02-13"}] }},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":2000000000,"form":"10-K","filed":"2026-02-13"}] }},
                "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [{"end":"2025-12-31","val":6000000000,"form":"10-K","filed":"2026-02-13"}] }},
                "LongTermDebtNoncurrent": { "units": { "USD": [{"end":"2025-12-31","val":30696000000,"form":"10-K","filed":"2026-02-13"}] }},
                "ShortTermBorrowings": { "units": { "USD": [{"end":"2025-12-31","val":5514000000,"form":"10-K","filed":"2026-02-13"}] }},
                "LongTermDebtMaturitiesRepaymentsOfPrincipalInNextTwelveMonths": { "units": { "USD": [{"end":"2025-12-31","val":7120000000,"form":"10-K","filed":"2026-02-13"}] }},
                "StockholdersEquity": { "units": { "USD": [{"end":"2025-12-31","val":20000000000,"form":"10-K","filed":"2026-02-13"}] }},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [{"start":"2025-01-01","end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-13"}] }}
            }
        }
    }"#;
    let cat =
        parse_companyfacts_bytes(cat_raw, "CAT", "0000018230", "https://sec.test", 1).unwrap();
    let cat_prov = cat.annuals[0]
        .provenance
        .iter()
        .find(|p| p.field == "total_debt")
        .unwrap();
    assert_eq!(cat_prov.source_tag, "absent");

    // AENT FY25 has partial SubordinatedLongTermDebt ($10M) + LongTermLineOfCredit ($55.27M)
    // with no aggregate LT debt tag -> must mark debt absent rather than emit $10M.
    let aent_raw = br#"{
        "entityName": "AENT",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [{"start":"2024-07-01","end":"2025-06-30","val":1000000000,"form":"10-K","filed":"2025-09-10"}] }},
                "GrossProfit": { "units": { "USD": [{"start":"2024-07-01","end":"2025-06-30","val":120000000,"form":"10-K","filed":"2025-09-10"}] }},
                "OperatingIncomeLoss": { "units": { "USD": [{"start":"2024-07-01","end":"2025-06-30","val":20000000,"form":"10-K","filed":"2025-09-10"}] }},
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": { "units": { "USD": [{"start":"2024-07-01","end":"2025-06-30","val":15000000,"form":"10-K","filed":"2025-09-10"}] }},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [{"start":"2024-07-01","end":"2025-06-30","val":25000000,"form":"10-K","filed":"2025-09-10"}] }},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [{"start":"2024-07-01","end":"2025-06-30","val":2000000,"form":"10-K","filed":"2025-09-10"}] }},
                "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [{"end":"2025-06-30","val":1236000,"form":"10-K","filed":"2025-09-10"}] }},
                "SubordinatedLongTermDebt": { "units": { "USD": [{"end":"2025-06-30","val":10000000,"form":"10-K","filed":"2025-09-10"}] }},
                "LongTermLineOfCredit": { "units": { "USD": [{"end":"2025-06-30","val":55268000,"form":"10-K","filed":"2025-09-10"}] }},
                "StockholdersEquity": { "units": { "USD": [{"end":"2025-06-30","val":100000000,"form":"10-K","filed":"2025-09-10"}] }},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [{"start":"2024-07-01","end":"2025-06-30","val":50000000,"form":"10-K","filed":"2025-09-10"}] }}
            }
        }
    }"#;
    let aent =
        parse_companyfacts_bytes(aent_raw, "AENT", "0001823584", "https://sec.test", 1).unwrap();
    let aent_prov = aent.annuals[0]
        .provenance
        .iter()
        .find(|p| p.field == "total_debt")
        .unwrap();
    assert_eq!(aent_prov.source_tag, "absent");
}

#[test]
fn ttm_tracks_period_specific_ytd_sbc_and_absent_ytd_buybacks_separately() {
    // SSP-like: current Q3 YTD reports SBC $15.7M, prior Q3 YTD omits SBC, buybacks absent in 10-Q.
    let raw = br#"{
        "entityName": "SSP TEST",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":2400000000,"form":"10-K","filed":"2026-02-20"},
                    {"start":"2025-01-01","end":"2025-09-30","val":1700000000,"fp":"Q3","form":"10-Q","filed":"2025-11-05"},
                    {"start":"2026-01-01","end":"2026-09-30","val":1552130000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":900000000,"form":"10-K","filed":"2026-02-20"},
                    {"start":"2025-01-01","end":"2025-09-30","val":650000000,"fp":"Q3","form":"10-Q","filed":"2025-11-05"},
                    {"start":"2026-01-01","end":"2026-09-30","val":600000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":200000000,"form":"10-K","filed":"2026-02-20"},
                    {"start":"2025-01-01","end":"2025-09-30","val":140000000,"fp":"Q3","form":"10-Q","filed":"2025-11-05"},
                    {"start":"2026-01-01","end":"2026-09-30","val":130000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":150000000,"form":"10-K","filed":"2026-02-20"},
                    {"start":"2025-01-01","end":"2025-09-30","val":100000000,"fp":"Q3","form":"10-Q","filed":"2025-11-05"},
                    {"start":"2026-01-01","end":"2026-09-30","val":95000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":180000000,"form":"10-K","filed":"2026-02-20"},
                    {"start":"2025-01-01","end":"2025-09-30","val":120000000,"fp":"Q3","form":"10-Q","filed":"2025-11-05"},
                    {"start":"2026-01-01","end":"2026-09-30","val":148868000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":40000000,"form":"10-K","filed":"2026-02-20"},
                    {"start":"2025-01-01","end":"2025-09-30","val":30000000,"fp":"Q3","form":"10-Q","filed":"2025-11-05"},
                    {"start":"2026-01-01","end":"2026-09-30","val":28000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "ShareBasedCompensation": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":13797000,"form":"10-K","filed":"2026-02-20"},
                    {"start":"2026-01-01","end":"2026-09-30","val":15700000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "PaymentsForRepurchaseOfCommonStock": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":25000000,"form":"10-K","filed":"2026-02-20"}
                ]}},
                "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [
                    {"end":"2025-12-31","val":50000000,"form":"10-K","filed":"2026-02-20"},
                    {"end":"2026-09-30","val":60000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "LongTermDebt": { "units": { "USD": [
                    {"end":"2025-12-31","val":2500000000,"form":"10-K","filed":"2026-02-20"},
                    {"end":"2026-09-30","val":2400000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":1000000000,"form":"10-K","filed":"2026-02-20"},
                    {"end":"2026-09-30","val":1050000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":85000000,"form":"10-K","filed":"2026-02-20"},
                    {"start":"2026-01-01","end":"2026-09-30","val":86000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
                ]}}
            }
        }
    }"#;
    let parsed = parse_companyfacts_bytes(raw, "SSP", "0000832428", "https://sec.test", 1).unwrap();
    let ttm = parsed.ttm.unwrap();
    assert_eq!(ttm.latest_ytd.sbc, Some(Decimal::from(15_700_000i64)));
    assert!(ttm.latest_ytd.buybacks.is_none());
    let fields: HashMap<&str, &FieldProvenance> = ttm
        .provenance
        .iter()
        .map(|p| (p.field.as_str(), p))
        .collect();
    assert_eq!(fields["ttm_sbc"].source_tag, "absent");
    assert_eq!(fields["ytd_sbc"].source_tag, "ShareBasedCompensation");
    assert_eq!(fields["ttm_buybacks"].source_tag, "absent");
    assert_eq!(fields["ytd_buybacks"].source_tag, "absent");
}

#[test]
fn amd_axti_bio_and_qxo_debt_coverage_and_ttm_contradiction_work() {
    // 1. AMD: DebtLongtermAndShorttermCombinedAmount ($3.222B) wins before duplicate $874M current tags ($4.096B).
    let amd_raw = br#"{
        "entityName": "AMD TEST",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-27","val":25000000000,"form":"10-K","filed":"2026-02-04"}] }},
            "GrossProfit": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-27","val":13000000000,"form":"10-K","filed":"2026-02-04"}] }},
            "OperatingIncomeLoss": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-27","val":4000000000,"form":"10-K","filed":"2026-02-04"}] }},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-27","val":5000000000,"form":"10-K","filed":"2026-02-04"}] }},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-27","val":700000000,"form":"10-K","filed":"2026-02-04"}] }},
            "CashCashEquivalentsAndShortTermInvestments": { "units": { "USD": [{"end":"2025-12-27","val":5000000000,"form":"10-K","filed":"2026-02-04"}] }},
            "DebtLongtermAndShorttermCombinedAmount": { "units": { "USD": [{"end":"2025-12-27","val":3222000000,"form":"10-K","filed":"2026-02-04"}] }},
            "LongTermDebtNoncurrent": { "units": { "USD": [{"end":"2025-12-27","val":2348000000,"form":"10-K","filed":"2026-02-04"}] }},
            "LongTermDebtCurrent": { "units": { "USD": [{"end":"2025-12-27","val":874000000,"form":"10-K","filed":"2026-02-04"}] }},
            "ShortTermBorrowings": { "units": { "USD": [{"end":"2025-12-27","val":874000000,"form":"10-K","filed":"2026-02-04"}] }},
            "StockholdersEquity": { "units": { "USD": [{"end":"2025-12-27","val":55000000000,"form":"10-K","filed":"2026-02-04"}] }},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [{"start":"2025-01-01","end":"2025-12-27","val":1600000000,"form":"10-K","filed":"2026-02-04"}] }}
        }}
    }"#;
    let amd =
        parse_companyfacts_bytes(amd_raw, "AMD", "0000002488", "https://sec.test", 1).unwrap();
    assert_eq!(amd.annuals[0].total_debt, Decimal::from(3_222_000_000i64));

    // 2. AXTI FY25: DebtCurrent ($62.796M) with noncurrent LongTermLineOfCredit ($5.2M) + YearTwo ($1.179M)
    // and no LongTermDebtNoncurrent / combined tag marks total_debt absent rather than exporting $62.8M.
    let axti_raw = br#"{
        "entityName": "AXTI TEST",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-03-17"}] }},
            "GrossProfit": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":25000000,"form":"10-K","filed":"2026-03-17"}] }},
            "OperatingIncomeLoss": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":5000000,"form":"10-K","filed":"2026-03-17"}] }},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-03-17"}] }},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [{"start":"2025-01-01","end":"2025-12-31","val":4000000,"form":"10-K","filed":"2026-03-17"}] }},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [{"end":"2025-12-31","val":30000000,"form":"10-K","filed":"2026-03-17"}] }},
            "DebtCurrent": { "units": { "USD": [{"end":"2025-12-31","val":62796000,"form":"10-K","filed":"2026-03-17"}] }},
            "LongTermLineOfCredit": { "units": { "USD": [{"end":"2025-12-31","val":5200000,"form":"10-K","filed":"2026-03-17"}] }},
            "LongTermDebtMaturitiesRepaymentsOfPrincipalInYearTwo": { "units": { "USD": [{"end":"2025-12-31","val":1179000,"form":"10-K","filed":"2026-03-17"}] }},
            "StockholdersEquity": { "units": { "USD": [{"end":"2025-12-31","val":150000000,"form":"10-K","filed":"2026-03-17"}] }},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [{"start":"2025-01-01","end":"2025-12-31","val":45000000,"form":"10-K","filed":"2026-03-17"}] }}
        }}
    }"#;
    let axti =
        parse_companyfacts_bytes(axti_raw, "AXTI", "0001051627", "https://sec.test", 1).unwrap();
    let axti_debt_prov = axti.annuals[0]
        .provenance
        .iter()
        .find(|p| p.field == "total_debt")
        .unwrap();
    assert_eq!(axti_debt_prov.source_tag, "absent");

    // 3. BIO FY25 & Q3'26: extracts $1.203B FY25 and $1.204B Q3'26 via combined LongTermDebt / OtherLongTermDebtCurrent.
    let bio_raw = br#"{
        "entityName": "BIO TEST",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":2600000000,"form":"10-K","filed":"2026-02-13"},
                {"start":"2025-01-01","end":"2025-09-30","val":1900000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-01-01","end":"2026-09-30","val":1950000000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":1400000000,"form":"10-K","filed":"2026-02-13"},
                {"start":"2025-01-01","end":"2025-09-30","val":1020000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-01-01","end":"2026-09-30","val":1050000000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":350000000,"form":"10-K","filed":"2026-02-13"},
                {"start":"2025-01-01","end":"2025-09-30","val":250000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-01-01","end":"2026-09-30","val":260000000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":420000000,"form":"10-K","filed":"2026-02-13"},
                {"start":"2025-01-01","end":"2025-09-30","val":300000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-01-01","end":"2026-09-30","val":320000000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":120000000,"form":"10-K","filed":"2026-02-13"},
                {"start":"2025-01-01","end":"2025-09-30","val":85000000,"fp":"Q3","form":"10-Q","filed":"2025-11-01"},
                {"start":"2026-01-01","end":"2026-09-30","val":90000000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2025-12-31","val":1500000000,"form":"10-K","filed":"2026-02-13"},
                {"end":"2026-09-30","val":1550000000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "LongTermDebtNoncurrent": { "units": { "USD": [
                {"end":"2025-12-31","val":1201700000,"form":"10-K","filed":"2026-02-13"},
                {"end":"2026-09-30","val":803100000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "OtherLongTermDebtCurrent": { "units": { "USD": [
                {"end":"2025-12-31","val":1300000,"form":"10-K","filed":"2026-02-13"},
                {"end":"2026-09-30","val":400900000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "LongTermDebt": { "units": { "USD": [
                {"end":"2025-12-31","val":1203000000,"form":"10-K","filed":"2026-02-13"},
                {"end":"2026-09-30","val":1204000000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "LongTermDebtMaturitiesRepaymentsOfPrincipalInNextTwelveMonths": { "units": { "USD": [
                {"end":"2025-12-31","val":1300000,"form":"10-K","filed":"2026-02-13"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2025-12-31","val":6000000000,"form":"10-K","filed":"2026-02-13"},
                {"end":"2026-09-30","val":6100000000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2025-01-01","end":"2025-12-31","val":28000000,"form":"10-K","filed":"2026-02-13"},
                {"start":"2026-01-01","end":"2026-09-30","val":28000000,"fp":"Q3","form":"10-Q","filed":"2026-11-04"}
            ]}}
        }}
    }"#;
    let bio =
        parse_companyfacts_bytes(bio_raw, "BIO", "0000012208", "https://sec.test", 1).unwrap();
    assert_eq!(bio.annuals[0].total_debt, Decimal::from(1_203_000_000i64));
    assert_eq!(bio.ttm.unwrap().total_debt, Decimal::from(1_204_000_000i64));

    // 4. QXO-style TTM contradiction: when 10-Q omits combined LT balance and carries
    // incomplete noncurrent + maturities (without current portion), TTM marks ttm_total_debt
    // absent rather than stale FY25 $3.057B. When LongTermDebt ($8.978B) IS present, it uses $8.978B.
    let qxo_incomplete_raw = br#"{
        "entityName": "QXO TEST",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":6000000000,"form":"10-K","filed":"2026-02-27"},
                {"start":"2025-01-01","end":"2025-09-30","val":4200000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":7800000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":1800000000,"form":"10-K","filed":"2026-02-27"},
                {"start":"2025-01-01","end":"2025-09-30","val":1200000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":2400000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-27"},
                {"start":"2025-01-01","end":"2025-09-30","val":300000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":700000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":600000000,"form":"10-K","filed":"2026-02-27"},
                {"start":"2025-01-01","end":"2025-09-30","val":400000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":800000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-27"},
                {"start":"2025-01-01","end":"2025-09-30","val":70000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":150000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-27"},
                {"end":"2026-09-30","val":600000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}},
            "LongTermDebtNoncurrent": { "units": { "USD": [
                {"end":"2025-12-31","val":3057300000,"form":"10-K","filed":"2026-02-27"},
                {"end":"2026-09-30","val":8948000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}},
            "LongTermDebtMaturitiesRepaymentsOfPrincipalInNextTwelveMonths": { "units": { "USD": [
                {"end":"2026-09-30","val":30000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2025-12-31","val":5000000000,"form":"10-K","filed":"2026-02-27"},
                {"end":"2026-09-30","val":7000000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2025-01-01","end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-27"},
                {"start":"2026-01-01","end":"2026-09-30","val":600000000,"fp":"Q3","form":"10-Q","filed":"2026-11-13"}
            ]}}
        }}
    }"#;
    let qxo_inc = parse_companyfacts_bytes(
        qxo_incomplete_raw,
        "QXO",
        "0001236275",
        "https://sec.test",
        1,
    )
    .unwrap();
    let qxo_ttm = qxo_inc.ttm.unwrap();
    let qxo_debt_prov = qxo_ttm
        .provenance
        .iter()
        .find(|p| p.field == "ttm_total_debt")
        .unwrap();
    assert_eq!(qxo_debt_prov.source_tag, "absent");
    assert_ne!(qxo_ttm.total_debt, Decimal::from(3_057_300_000i64));
}

#[test]
fn adi_lake_cmi_eqix_debt_and_v1_ticker_validation_work() {
    // 1. ADI FY25: CommercialPaper ($446.639M) duplicates ShortTermBorrowings ($446.639M);
    // must NOT double-count ($8.145066B + $0.446639B = $8.591705B, never $9.038344B).
    let adi_raw = br#"{
        "entityName": "ANALOG DEVICES INC",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":11000000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":6800000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":3000000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":4200000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":600000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2025-11-01","val":2000000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "LongTermDebtNoncurrent": { "units": { "USD": [
                {"end":"2025-11-01","val":8145066000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "LongTermDebtCurrent": { "units": { "USD": [
                {"end":"2025-11-01","val":0,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "CommercialPaper": { "units": { "USD": [
                {"end":"2025-11-01","val":446639000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "ShortTermBorrowings": { "units": { "USD": [
                {"end":"2025-11-01","val":446639000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2025-11-01","val":35000000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2024-11-03","end":"2025-11-01","val":496000000,"form":"10-K","filed":"2025-11-25"}
            ]}}
        }}
    }"#;
    let adi =
        parse_companyfacts_bytes(adi_raw, "ADI", "0000006281", "https://sec.test", 1).unwrap();
    assert_eq!(adi.schema_version, SEC_FACTS_SCHEMA_VERSION);
    assert_eq!(adi.extractor_version, SEC_EXTRACTOR_VERSION);
    assert_eq!(adi.annuals[0].total_debt, Decimal::from(8_591_705_000i64));

    // 2. LAKE FY24: LongTermLoansPayable ($731k) + ShortTermBorrowings ($298k) = $1,029k.
    let lake_raw = br#"{
        "entityName": "LAKELAND INDUSTRIES INC",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2023-02-01","end":"2024-01-31","val":124000000,"form":"10-K","filed":"2024-04-11"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2023-02-01","end":"2024-01-31","val":50000000,"form":"10-K","filed":"2024-04-11"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2023-02-01","end":"2024-01-31","val":8000000,"form":"10-K","filed":"2024-04-11"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2023-02-01","end":"2024-01-31","val":10000000,"form":"10-K","filed":"2024-04-11"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2023-02-01","end":"2024-01-31","val":2000000,"form":"10-K","filed":"2024-04-11"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2024-01-31","val":25000000,"form":"10-K","filed":"2024-04-11"}
            ]}},
            "ShortTermBorrowings": { "units": { "USD": [
                {"end":"2024-01-31","val":298000,"form":"10-K","filed":"2024-04-11"}
            ]}},
            "LongTermLoansPayable": { "units": { "USD": [
                {"end":"2024-01-31","val":731000,"form":"10-K","filed":"2024-04-11"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2024-01-31","val":120000000,"form":"10-K","filed":"2024-04-11"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2023-02-01","end":"2024-01-31","val":7500000,"form":"10-K","filed":"2024-04-11"}
            ]}}
        }}
    }"#;
    let lake =
        parse_companyfacts_bytes(lake_raw, "LAKE", "0000798081", "https://sec.test", 1).unwrap();
    assert_eq!(lake.annuals[0].total_debt, Decimal::from(1_029_000i64));

    // 3. CMI FY25 & Q3'26: DebtAndCapitalLeaseObligations == LongTermDebtAndCapitalLeaseObligations + LongTermDebtCurrent,
    // omitting CommercialPaper ($348M) + ShortTermBankLoansAndNotesPayable ($383M); total must reconcile to $7.519B (TTM) / $7.552B (FY25).
    let cmi_raw = br#"{
        "entityName": "CUMMINS INC",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":34000000000,"form":"10-K","filed":"2026-02-10"},
                {"start":"2025-01-01","end":"2025-09-30","val":25000000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":26000000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":8500000000,"form":"10-K","filed":"2026-02-10"},
                {"start":"2025-01-01","end":"2025-09-30","val":6300000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":6600000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":3500000000,"form":"10-K","filed":"2026-02-10"},
                {"start":"2025-01-01","end":"2025-09-30","val":2600000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":2800000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":3800000000,"form":"10-K","filed":"2026-02-10"},
                {"start":"2025-01-01","end":"2025-09-30","val":2500000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":2900000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":1100000000,"form":"10-K","filed":"2026-02-10"},
                {"start":"2025-01-01","end":"2025-09-30","val":700000000,"fp":"Q3","form":"10-Q","filed":"2025-11-06"},
                {"start":"2026-01-01","end":"2026-09-30","val":750000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2025-12-31","val":2200000000,"form":"10-K","filed":"2026-02-10"},
                {"end":"2026-09-30","val":2400000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "DebtAndCapitalLeaseObligations": { "units": { "USD": [
                {"end":"2025-12-31","val":6886000000,"form":"10-K","filed":"2026-02-10"},
                {"end":"2026-09-30","val":6788000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "LongTermDebtAndCapitalLeaseObligations": { "units": { "USD": [
                {"end":"2025-12-31","val":6792000000,"form":"10-K","filed":"2026-02-10"},
                {"end":"2026-09-30","val":6634000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "LongTermDebtCurrent": { "units": { "USD": [
                {"end":"2025-12-31","val":94000000,"form":"10-K","filed":"2026-02-10"},
                {"end":"2026-09-30","val":154000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "CommercialPaper": { "units": { "USD": [
                {"end":"2025-12-31","val":353000000,"form":"10-K","filed":"2026-02-10"},
                {"end":"2026-09-30","val":348000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "ShortTermBankLoansAndNotesPayable": { "units": { "USD": [
                {"end":"2025-12-31","val":313000000,"form":"10-K","filed":"2026-02-10"},
                {"end":"2026-09-30","val":383000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "DebtInstrumentCarryingAmount": { "units": { "USD": [
                {"end":"2025-12-31","val":7552000000,"form":"10-K","filed":"2026-02-10"},
                {"end":"2026-09-30","val":7519000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2025-12-31","val":11000000000,"form":"10-K","filed":"2026-02-10"},
                {"end":"2026-09-30","val":12000000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2025-01-01","end":"2025-12-31","val":138000000,"form":"10-K","filed":"2026-02-10"},
                {"start":"2026-01-01","end":"2026-09-30","val":138000000,"fp":"Q3","form":"10-Q","filed":"2026-11-05"}
            ]}}
        }}
    }"#;
    let cmi =
        parse_companyfacts_bytes(cmi_raw, "CMI", "0000026172", "https://sec.test", 1).unwrap();
    assert_eq!(cmi.annuals[0].total_debt, Decimal::from(7_552_000_000i64));
    assert_eq!(cmi.ttm.unwrap().total_debt, Decimal::from(7_519_000_000i64));

    // 4. v1 company_tickers.json validator rejects empty/HTML/non-ticker payloads before rename.
    assert!(validate_company_tickers_v1_json(b"{}").is_err());
    assert!(validate_company_tickers_v1_json(b"<html>bad</html>").is_err());
    assert!(
        validate_company_tickers_v1_json(br#"{"0":{"cik_str":320193,"ticker":"AAPL"}}"#).is_ok()
    );
}

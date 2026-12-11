//! SEC EDGAR US-GAAP and DEI XBRL tag lists used by the deterministic extractor.

pub(super) const REV_TAGS: &[&str] = &[
    "RevenueFromContractWithCustomerExcludingAssessedTax",
    "Revenues",
    "SalesRevenueNet",
    "RevenueFromContractWithCustomerIncludingAssessedTax",
];
pub(super) const COST_TAGS: &[&str] = &[
    "CostOfRevenue",
    "CostOfGoodsAndServicesSold",
    "CostOfGoodsAndServiceExcludingDepreciationDepletionAndAmortization",
];
pub(super) const GROSS_PROFIT_TAGS: &[&str] = &["GrossProfit"];
pub(super) const EBIT_TAGS: &[&str] = &["OperatingIncomeLoss"];
pub(super) const TAX_TAGS: &[&str] = &["IncomeTaxExpenseBenefit"];
pub(super) const PRETAX_TAGS: &[&str] = &[
    "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest",
    "IncomeLossFromContinuingOperationsBeforeIncomeTaxesMinorityInterestAndIncomeLossFromEquityMethodInvestments",
];
pub(super) const OCF_TAGS: &[&str] = &["NetCashProvidedByUsedInOperatingActivities"];
pub(super) const CAPEX_TAGS: &[&str] = &[
    "PaymentsToAcquirePropertyPlantAndEquipment",
    "PaymentsToAcquireProductiveAssets",
];
pub(super) const SBC_TAGS: &[&str] = &[
    "ShareBasedCompensation",
    "AllocatedShareBasedCompensationExpense",
];
pub(super) const BUYBACK_TAGS: &[&str] = &[
    "PaymentsForRepurchaseOfCommonStock",
    "PaymentsForRepurchaseOfEquity",
];
pub(super) const DILUTED_SHARES_TAGS: &[&str] =
    &["WeightedAverageNumberOfDilutedSharesOutstanding"];
pub(super) const CASH_COMBINED_TAGS: &[&str] = &["CashCashEquivalentsAndShortTermInvestments"];
pub(super) const CASH_AND_EQUIV_TAG: &str = "CashAndCashEquivalentsAtCarryingValue";
pub(super) const CASH_ONLY_TAG: &str = "Cash";
pub(super) const CASH_EQUIVALENTS_ONLY_TAGS: &[&str] = &["CashEquivalentsAtCarryingValue"];
pub(super) const CASH_RESTRICTED_COMBINED_TAGS: &[&str] = &[
    "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalents",
    "CashCashEquivalentsRestrictedCashAndRestrictedCashEquivalentsIncludingDisposalGroupAndDiscontinuedOperations",
];
pub(super) const RESTRICTED_CASH_CURRENT_TAGS: &[&str] = &["RestrictedCashCurrent"];
pub(super) const RESTRICTED_CASH_NONCURRENT_TAGS: &[&str] = &[
    "RestrictedCashNoncurrent",
    "RestrictedCashAndCashEquivalentsNoncurrent",
];
pub(super) const RESTRICTED_CASH_TOTAL_TAGS: &[&str] = &[
    "RestrictedCashAndCashEquivalents",
    "RestrictedCash",
    "RestrictedCashAndCashEquivalentsAtCarryingValue",
];
pub(super) const ST_INVESTMENT_TAGS: &[&str] = &[
    "ShortTermInvestments",
    "MarketableSecuritiesCurrent",
    "AvailableForSaleSecuritiesDebtSecuritiesCurrent",
    "AvailableForSaleSecuritiesCurrent",
    "OtherShortTermInvestments",
];
pub(super) const AFS_DISCLOSURE_CLUE_TAGS: &[&str] = &[
    "AvailableForSaleDebtSecuritiesAccumulatedGrossUnrealizedGainBeforeTax",
    "AvailableForSaleDebtSecuritiesAccumulatedGrossUnrealizedLossBeforeTax",
    "DebtSecuritiesAvailableForSaleAmortizedCostAfterAllowanceForCreditLossCurrent",
    "DebtSecuritiesAvailableForSaleAmortizedCostExcludingAccruedInterestAfterAllowanceForCreditLossCurrent",
];
pub(super) const ST_INVESTMENT_FLOW_CLUE_TAGS: &[&str] = &[
    "PaymentsToAcquireInvestments",
    "ProceedsFromSaleMaturityAndCollectionsOfInvestments",
    "PaymentsToAcquireAvailableForSaleSecuritiesDebt",
    "ProceedsFromSaleAndMaturityOfAvailableForSaleSecurities",
    "PaymentsToAcquireShortTermInvestments",
    "ProceedsFromSaleOfShortTermInvestments",
    "ProceedsFromMaturitiesPrepaymentsAndCallsOfShorttermInvestments",
];
pub(super) const INVENTORY_SUBTOTAL_FALLBACK_TAGS: &[&str] = &[
    "InventoryFinishedGoodsNetOfReserves",
    "InventoryFinishedGoods",
];
pub(super) const AR_FALLBACK_TAGS: &[&str] = &["AccountsReceivableNet"];
pub(super) const MONEY_MARKET_FUNDS_TAGS: &[&str] = &["MoneyMarketFundsAtCarryingValue"];
pub(super) const DEPOSITS_ASSETS_CURRENT_TAGS: &[&str] = &["DepositsAssetsCurrent"];
pub(super) const GENERIC_MARKETABLE_SECURITIES_TAGS: &[&str] = &["MarketableSecurities"];
pub(super) const NONCURRENT_MARKETABLE_SECURITIES_TAGS: &[&str] = &[
    "MarketableSecuritiesNoncurrent",
    "AvailableForSaleSecuritiesDebtSecuritiesNoncurrent",
    "AvailableForSaleSecuritiesNoncurrent",
];
pub(super) const ASSETS_TOTAL_TAGS: &[&str] = &["Assets"];
pub(super) const ASSETS_CURRENT_TAGS: &[&str] = &["AssetsCurrent"];
pub(super) const AR_CURRENT_TAGS: &[&str] = &[
    "AccountsReceivableNetCurrent",
    "ReceivablesNetCurrent",
    "AccountsAndNotesReceivableNet",
];
pub(super) const INVENTORY_TAGS: &[&str] = &["InventoryNet", "Inventories"];
pub(super) const PREPAID_AND_OTHER_CURRENT_TAGS: &[&str] = &["PrepaidExpenseAndOtherAssetsCurrent"];
pub(super) const PREPAID_CURRENT_TAGS: &[&str] = &["PrepaidExpenseCurrent"];
pub(super) const OTHER_CURRENT_ONLY_TAGS: &[&str] = &["OtherAssetsCurrent"];
pub(super) const EXTRA_CURRENT_ASSET_GROUPS: &[&[&str]] = &[
    &[
        "AssetsOfDisposalGroupIncludingDiscontinuedOperationCurrent",
        "AssetsHeldForSaleNotPartOfDisposalGroupCurrent",
    ],
    &["ContractWithCustomerAssetNetCurrent"],
    &["DepositsAssetsCurrent"],
    &["DerivativeAssetsCurrent"],
    &["IncomeTaxesReceivableCurrent"],
];
pub(super) const NONCURRENT_ASSET_GROUPS: &[&[&str]] = &[
    &[
        "PropertyPlantAndEquipmentNet",
        "PropertyPlantAndEquipmentAndFinanceLeaseRightOfUseAssetAfterAccumulatedDepreciationAndAmortization",
    ],
    &["Goodwill"],
    &["OperatingLeaseRightOfUseAsset"],
    &["FinanceLeaseRightOfUseAsset"],
    &["DeferredIncomeTaxAssetsNet", "DeferredTaxAssetsNet"],
    &[
        "RestrictedCashNoncurrent",
        "RestrictedCashAndCashEquivalentsNoncurrent",
    ],
    &["OtherAssetsNoncurrent"],
    &[
        "EquityMethodInvestments",
        "LongTermInvestments",
        "OtherInvestments",
    ],
];
pub(super) const INTANGIBLE_EXCL_GW_TAGS: &[&str] = &["IntangibleAssetsNetExcludingGoodwill"];
pub(super) const INTANGIBLE_FINITE_TAGS: &[&str] = &["FiniteLivedIntangibleAssetsNet"];
pub(super) const INTANGIBLE_INDEF_TAGS: &[&str] =
    &["IndefiniteLivedIntangibleAssetsExcludingGoodwill"];
pub(super) const LT_DEBT_NONCURRENT_TAGS: &[&str] = &[
    "LongTermDebtNoncurrent",
    "LongTermDebtAndCapitalLeaseObligationsNoncurrent",
    "LongTermDebtExcludingCurrentMaturities",
    "LongTermNotesAndLoans",
    "LongTermLoansPayable",
];
pub(super) const LT_DEBT_PARTIAL_FALLBACK_TAGS: &[&str] =
    &["LongTermNotesAndLoans", "LongTermLoansPayable"];
pub(super) const DEBT_TOTAL_AGGREGATE_TAGS: &[&str] = &[
    "DebtAndCapitalLeaseObligations",
    "DebtLongtermAndShorttermCombinedAmount",
];
pub(super) const LT_DEBT_COMBINED_TAGS: &[&str] = &[
    "LongTermDebtAndCapitalLeaseObligationsIncludingCurrentMaturities",
    "LongTermDebt",
    "LongTermDebtAndCapitalLeaseObligations",
];
pub(super) const DEBT_PARTIAL_INCOMPLETE_TAGS: &[&str] = &[
    "SeniorLongTermNotes",
    "UnsecuredLongTermDebt",
    "SecuredLongTermDebt",
    "SubordinatedLongTermDebt",
    "ConvertibleLongTermNotesPayable",
    "SeniorNotes",
];
pub(super) const DEBT_LOC_TAGS: &[&str] = &["LongTermLineOfCredit", "LineOfCredit"];
pub(super) const DEBT_MATURITY_12M_TAGS: &[&str] =
    &["LongTermDebtMaturitiesRepaymentsOfPrincipalInNextTwelveMonths"];
pub(super) const DEBT_NONCURRENT_MATURITY_TAGS: &[&str] = &[
    "LongTermDebtMaturitiesRepaymentsOfPrincipalInYearTwo",
    "LongTermDebtMaturitiesRepaymentsOfPrincipalInYearThree",
    "LongTermDebtMaturitiesRepaymentsOfPrincipalInYearFour",
    "LongTermDebtMaturitiesRepaymentsOfPrincipalInYearFive",
    "LongTermDebtMaturitiesRepaymentsOfPrincipalAfterYearFive",
];
pub(super) const DEBT_NOTES_PAYABLE_CURRENT_TAGS: &[&str] = &["NotesAndLoansPayableCurrent"];
pub(super) const DEBT_CARRYING_AMOUNT_TAGS: &[&str] = &["DebtInstrumentCarryingAmount"];
pub(super) const DEBT_DISCOUNT_ISSUANCE_TAGS: &[&str] = &[
    "DebtInstrumentUnamortizedDiscountPremiumAndDebtIssuanceCostsNet",
    "UnamortizedDebtIssuanceExpense",
    "DebtInstrumentUnamortizedDiscount",
];
pub(super) const LT_DEBT_CURRENT_TAGS: &[&str] = &[
    "LongTermDebtCurrent",
    "LongTermDebtAndCapitalLeaseObligationsCurrent",
    "OtherLongTermDebtCurrent",
    "LoansPayableCurrent",
];
pub(super) const ST_BORROWINGS_PARENT_TAGS: &[&str] = &["ShortTermBorrowings"];
pub(super) const COMMERCIAL_PAPER_TAGS: &[&str] = &["CommercialPaper"];
pub(super) const DEBT_CURRENT_TAGS: &[&str] = &["DebtCurrent"];
pub(super) const EQUITY_TAGS: &[&str] = &[
    "StockholdersEquity",
    "StockholdersEquityIncludingPortionAttributableToNoncontrollingInterest",
];
pub(super) const ENDING_SHARES_GAAP_TAGS: &[&str] = &["CommonStockSharesOutstanding"];
pub(super) const ENDING_SHARES_DEI_TAGS: &[&str] = &["EntityCommonStockSharesOutstanding"];

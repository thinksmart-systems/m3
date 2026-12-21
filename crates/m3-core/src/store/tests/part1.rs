use super::super::report_cache::*;
use super::super::sync::*;
use super::super::*;

#[test]
fn resolves_and_roundtrips_watchlist_and_journal_atomically() {
    let dir = std::env::temp_dir().join(format!("m3-store-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "TEST".into(),
            name: "Test Inc.".into(),
            bucket: Bucket::Core,
            source: DataSource::Manual,
            cik: None,
            currency: "USD".into(),
            circle: "CAD".into(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(18),
                multiple_high: Decimal::from(22),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
        }],
    };
    save_watchlist(&paths, &wl).unwrap();

    let journal = DecisionJournal {
        schema_version: 1,
        account_note: "PAPER".into(),
        currency: "USD".into(),
        starting_cash: Decimal::from(100_000),
        cash_balance: Decimal::from(100_000),
        benchmark_symbol: "^GSPC".into(),
        benchmark_start_price: None,
        positions: Vec::new(),
        entries: Vec::new(),
    };
    save_journal(&paths, &journal).unwrap();

    let entry = record_journal_entry(
        &paths,
        "TEST",
        JournalAction::Wait,
        "等安全边际",
        None,
        Some("毛利率 < 60%"),
    )
    .unwrap();
    assert_eq!(entry.action, JournalAction::Wait);

    let updated = update_company_assumptions(
        &paths,
        "TEST",
        ValuationAssumptions {
            multiple_low: Decimal::from(20),
            multiple_high: Decimal::from(24),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(9),
            strike_price_override: None,
        },
    )
    .unwrap();
    assert_eq!(updated.assumptions.multiple_low, Decimal::from(20));

    let moved = update_company_bucket(&paths, "TEST", Bucket::Out).unwrap();
    assert_eq!(moved.bucket, Bucket::Out);
    assert_eq!(moved.status, crate::model::StrikeZoneStatus::Out);
    assert_eq!(
        load_watchlist(&paths).unwrap().companies[0].bucket,
        Bucket::Out
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sec_cache_versioning_reextracts_v1_facts_and_reports_and_validates_cached_quotes() {
    let dir = std::env::temp_dir().join(format!("m3-store-ver-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    let now = now_ms();

    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "ADI".into(),
            name: "Analog Devices".into(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: Some("0000006281".into()),
            currency: "USD".into(),
            circle: "Analog".into(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(18),
                multiple_high: Decimal::from(22),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
        }],
    };
    save_watchlist(&paths, &wl).unwrap();

    let raw_sec = br#"{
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
    fs::create_dir_all(paths.sec_raw_path("0000006281").parent().unwrap()).unwrap();
    fs::write(paths.sec_raw_path("0000006281"), raw_sec).unwrap();

    let mut stale_facts = edgar::parse_companyfacts_bytes(
        raw_sec,
        "ADI",
        "0000006281",
        "https://sec.test",
        now - 86_400_000,
    )
    .unwrap();
    stale_facts.schema_version = 1;
    stale_facts.extractor_version = 1;
    stale_facts.annuals[0].total_debt = Decimal::from(9_038_344_000i64);
    write_json_atomic(&paths.sec_facts_summary_path("ADI"), &stale_facts).unwrap();

    let mut stale_report =
        calculator::build_report(&wl.companies[0], Some(&stale_facts), None, now - 86_400_000);
    stale_report.schema_version = 1;
    write_json_atomic(&paths.computed_report_path("ADI"), &stale_report).unwrap();

    let stale_price = PriceSnapshot {
        schema_version: 1,
        symbol: "ADI".into(),
        price: Decimal::from(200),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: Some(now - 20 * 86_400_000),
        fetched_at_ms: now,
        source_url: "https://price.test".into(),
    };
    write_json_atomic(&paths.price_path("ADI"), &stale_price).unwrap();
    assert!(load_cached_price(&paths, "ADI").is_none());

    let fresh_price = PriceSnapshot {
        schema_version: 1,
        symbol: "ADI".into(),
        price: Decimal::from(210),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: Some(now - 3_600_000),
        fetched_at_ms: now,
        source_url: "https://price.test".into(),
    };
    write_json_atomic(&paths.price_path("ADI"), &fresh_price).unwrap();
    assert_eq!(
        load_cached_price(&paths, "ADI").unwrap().price,
        Decimal::from(210)
    );

    let reports = load_or_compute_reports(&paths).unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].schema_version, 1);
    assert_eq!(reports[0].schema_version, calculator::REPORT_SCHEMA_VERSION);
    assert_eq!(
        reports[0].annual_rows[0].total_debt,
        Some(Decimal::from(8_591_705_000i64))
    );
    let upgraded_facts = load_cached_facts(&paths, &wl.companies[0]).unwrap();
    assert_eq!(
        upgraded_facts.schema_version,
        edgar::SEC_FACTS_SCHEMA_VERSION
    );
    assert_eq!(
        upgraded_facts.extractor_version,
        edgar::SEC_EXTRACTOR_VERSION
    );

    let recomp = recompute_ticker(&paths, "ADI").unwrap();
    assert_eq!(recomp.schema_version, 1);
    assert_eq!(recomp.schema_version, calculator::REPORT_SCHEMA_VERSION);
    assert_eq!(
        recomp.annual_rows[0].total_debt,
        Some(Decimal::from(8_591_705_000i64))
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn v1_migration_matches_preserved_sha_and_never_overwrites_usable_report_on_failure() {
    let dir = std::env::temp_dir().join(format!("m3-store-v1-safe-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    let now = now_ms();

    let wl = WatchlistFile {
        schema_version: 1,
        default_target_return_pct: Decimal::from(10),
        benchmark_symbol: "^GSPC".into(),
        companies: vec![
            CompanyEntry {
                ticker: "ADI".into(),
                name: "Analog Devices".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000006281".into()),
                currency: "USD".into(),
                circle: "Analog".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(20),
                    multiple_high: Decimal::from(24),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(8),
                    strike_price_override: None,
                },
            },
            CompanyEntry {
                ticker: "KEEPV1".into(),
                name: "Legacy Co".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000999888".into()),
                currency: "USD".into(),
                circle: "Industrial".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(18),
                    multiple_high: Decimal::from(22),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(8),
                    strike_price_override: None,
                },
            },
        ],
    };
    save_watchlist(&paths, &wl).unwrap();

    let good_adi_raw = br#"{
        "entityName": "ANALOG DEVICES INC",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":10000000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":6000000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":3000000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":4000000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2024-11-03","end":"2025-11-01","val":500000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2025-11-01","val":2000000000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "LongTermDebtNoncurrent": { "units": { "USD": [
                {"end":"2025-11-01","val":8145066000,"form":"10-K","filed":"2025-11-25"}
            ]}},
            "LongTermDebtCurrent": { "units": { "USD": [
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
    let adi_sha = edgar::hex_digest(good_adi_raw);

    // Corrupt the primary raw/sec file while keeping the exact SHA-matched file in preserved/.
    fs::create_dir_all(paths.sec_raw_path("0000006281").parent().unwrap()).unwrap();
    fs::write(paths.sec_raw_path("0000006281"), b"{corrupt-raw-sec").unwrap();
    let preserved_sha_path = paths
        .lake_preserved_raw_sec_dir()
        .join(format!("CIK0000006281-{adi_sha}.json"));
    fs::create_dir_all(preserved_sha_path.parent().unwrap()).unwrap();
    fs::write(&preserved_sha_path, good_adi_raw).unwrap();

    let mut stale_adi_facts = edgar::parse_companyfacts_bytes(
        good_adi_raw,
        "ADI",
        "0000006281",
        "https://sec.test",
        now - 10_000,
    )
    .unwrap();
    stale_adi_facts.extractor_version = 1;
    stale_adi_facts.annuals[0].total_debt = Decimal::from(999);
    write_json_atomic(&paths.sec_facts_summary_path("ADI"), &stale_adi_facts).unwrap();
    let stale_adi_report =
        calculator::build_report(&wl.companies[0], Some(&stale_adi_facts), None, now - 10_000);
    write_json_atomic(&paths.computed_report_path("ADI"), &stale_adi_report).unwrap();

    // KEEPV1 has a usable v1 computed report and stale sec_facts, but raw bytes are corrupt/missing everywhere.
    let mut keep_facts = stale_adi_facts.clone();
    keep_facts.ticker = "KEEPV1".into();
    keep_facts.cik = "0000999888".into();
    keep_facts.raw_sha256 = "missing_sha".into();
    keep_facts.annuals[0].total_debt = Decimal::from(123_456_000i64);
    write_json_atomic(&paths.sec_facts_summary_path("KEEPV1"), &keep_facts).unwrap();
    let usable_v1_keep =
        calculator::build_report(&wl.companies[1], Some(&keep_facts), None, now - 10_000);
    write_json_atomic(&paths.computed_report_path("KEEPV1"), &usable_v1_keep).unwrap();
    fs::write(paths.sec_raw_path("0000999888"), b"corrupt-keep-raw").unwrap();

    let reports = load_or_compute_reports(&paths).unwrap();
    assert_eq!(reports.len(), 2);
    // ADI rescued cleanly via exact SHA candidate in preserved/.
    assert_eq!(reports[0].schema_version, 1);
    assert_eq!(
        reports[0].annual_rows[0].total_debt,
        Some(Decimal::from(8_591_705_000i64))
    );
    // KEEPV1 usable v1 report is preserved intact on failure (not overwritten with empty/corrupt).
    assert_eq!(reports[1].schema_version, 1);
    assert_eq!(reports[1].annual_rows.len(), 1);
    assert_eq!(
        reports[1].annual_rows[0].total_debt,
        Some(Decimal::from(123_456_000i64))
    );
    let disk_keep = read_json::<MungerReport>(&paths.computed_report_path("KEEPV1")).unwrap();
    assert_eq!(disk_keep.annual_rows.len(), 1);
    assert_eq!(
        disk_keep.annual_rows[0].total_debt,
        Some(Decimal::from(123_456_000i64))
    );

    // Even if sec_facts_summary disappears later, recompute_ticker must NOT overwrite usable v1 report with None-facts empty report.
    let _ = fs::remove_file(paths.sec_facts_summary_path("KEEPV1"));
    let preserved_recomp = recompute_ticker(&paths, "KEEPV1").unwrap();
    assert_eq!(preserved_recomp.annual_rows.len(), 1);
    assert_eq!(
        read_json::<MungerReport>(&paths.computed_report_path("KEEPV1"))
            .unwrap()
            .annual_rows
            .len(),
        1
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn migration_metadata_separation_quote_alignment_and_journal_valuation_freeze_work() {
    let dir = std::env::temp_dir().join(format!("m3-store-item46-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    let now = now_ms();

    let assumptions = ValuationAssumptions {
        multiple_low: Decimal::from(18),
        multiple_high: Decimal::from(22),
        target_return_pct: Decimal::from(10),
        expected_growth_pct: Decimal::from(8),
        strike_price_override: None,
    };
    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![
            CompanyEntry {
                ticker: "GEN2".into(),
                name: "Gen2 Corp".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000100001".into()),
                currency: "USD".into(),
                circle: "Tech".into(),
                too_hard_reason: None,
                assumptions: assumptions.clone(),
            },
            CompanyEntry {
                ticker: "FAILMIG".into(),
                name: "FailMig Corp".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000100002".into()),
                currency: "USD".into(),
                circle: "Tech".into(),
                too_hard_reason: None,
                assumptions: assumptions.clone(),
            },
        ],
    };
    save_watchlist(&paths, &wl).unwrap();
    write_json_atomic(
        &paths.sec_tickers_cache(),
        &serde_json::json!({
            "0": {"cik_str": 100001, "ticker": "GEN2", "title": "Gen2 Corp"}
        }),
    )
    .unwrap();
    save_journal(
        &paths,
        &DecisionJournal {
            schema_version: 1,
            account_note: "PAPER".into(),
            currency: "USD".into(),
            starting_cash: Decimal::from(100_000),
            cash_balance: Decimal::from(100_000),
            benchmark_symbol: "^GSPC".into(),
            benchmark_start_price: None,
            positions: Vec::new(),
            entries: Vec::new(),
        },
    )
    .unwrap();

    let make_raw = |rev: i64| -> Vec<u8> {
        format!(
            r#"{{
                "entityName": "Gen2 Corp",
                "facts": {{
                    "us-gaap": {{
                        "Revenues": {{ "units": {{ "USD": [
                            {{"start":"2025-01-01","end":"2025-12-31","val":{rev},"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "GrossProfit": {{ "units": {{ "USD": [
                            {{"start":"2025-01-01","end":"2025-12-31","val":600000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "OperatingIncomeLoss": {{ "units": {{ "USD": [
                            {{"start":"2025-01-01","end":"2025-12-31","val":200000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "IncomeTaxExpenseBenefit": {{ "units": {{ "USD": [
                            {{"start":"2025-01-01","end":"2025-12-31","val":40000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "NetCashProvidedByUsedInOperatingActivities": {{ "units": {{ "USD": [
                            {{"start":"2025-01-01","end":"2025-12-31","val":180000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "PaymentsToAcquirePropertyPlantAndEquipment": {{ "units": {{ "USD": [
                            {{"start":"2025-01-01","end":"2025-12-31","val":20000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "ShareBasedCompensation": {{ "units": {{ "USD": [
                            {{"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "CashAndCashEquivalentsAtCarryingValue": {{ "units": {{ "USD": [
                            {{"end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "LongTermDebtNoncurrent": {{ "units": {{ "USD": [
                            {{"end":"2025-12-31","val":50000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "StockholdersEquity": {{ "units": {{ "USD": [
                            {{"end":"2025-12-31","val":500000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "WeightedAverageNumberOfDilutedSharesOutstanding": {{ "units": {{ "shares": [
                            {{"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}},
                        "CommonStockSharesOutstanding": {{ "units": {{ "shares": [
                            {{"end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-02-01"}}
                        ]}}}}
                    }}
                }}
            }}"#
        )
        .into_bytes()
    };

    let old_raw = make_raw(1_000_000_000);
    let new_raw = make_raw(1_200_000_000);
    let mut stale_facts = edgar::parse_companyfacts_bytes(
        &old_raw,
        "GEN2",
        "0000100001",
        "https://sec.old/v1.json",
        now - 50_000,
    )
    .unwrap();
    stale_facts.extractor_version = 1;
    write_json_atomic(&paths.sec_facts_summary_path("GEN2"), &stale_facts).unwrap();

    // Put a DIFFERENT source generation (new_raw) in raw/sec while old_raw is absent.
    fs::create_dir_all(paths.sec_raw_path("0000100001").parent().unwrap()).unwrap();
    fs::write(paths.sec_raw_path("0000100001"), &new_raw).unwrap();

    // Seed FAILMIG with usable report + changed assumptions + missing/corrupt raw bytes.
    let mut fail_facts = stale_facts.clone();
    fail_facts.ticker = "FAILMIG".into();
    fail_facts.cik = "0000100002".into();
    fail_facts.extractor_version = 1;
    write_json_atomic(&paths.sec_facts_summary_path("FAILMIG"), &fail_facts).unwrap();
    let verified_fail =
        calculator::build_report(&wl.companies[1], Some(&fail_facts), None, now - 50_000);
    write_json_atomic(&paths.computed_report_path("FAILMIG"), &verified_fail).unwrap();
    let mut wl_edited = wl.clone();
    wl_edited.companies[1].assumptions.multiple_low = Decimal::from(15);
    save_watchlist(&paths, &wl_edited).unwrap();

    // Seed GEN2 price = $100 first, load reports, then update price to $200.
    let p1 = PriceSnapshot {
        schema_version: 1,
        symbol: "GEN2".into(),
        price: Decimal::from(100),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: Some(now - 3_600_000),
        fetched_at_ms: now - 3_000,
        source_url: "https://yahoo.test/1".into(),
    };
    write_json_atomic(&paths.price_path("GEN2"), &p1).unwrap();

    let reps = load_or_compute_reports(&paths).unwrap();
    // New source generation must NOT retain old summary's source_url / fetched_at_ms.
    let migrated_facts =
        read_json::<RawCompanyFactsSummary>(&paths.sec_facts_summary_path("GEN2")).unwrap();
    assert_ne!(migrated_facts.source_url, "https://sec.old/v1.json");
    assert_ne!(migrated_facts.fetched_at_ms, now - 50_000);
    assert_eq!(reps[0].price.as_ref().unwrap().price, Decimal::from(100));
    // FAILMIG failed migration must preserve last verified report even though assumptions changed.
    assert_eq!(reps[1].assumptions.multiple_low, Decimal::from(18));
    assert_eq!(
        read_json::<MungerReport>(&paths.computed_report_path("FAILMIG"))
            .unwrap()
            .assumptions
            .multiple_low,
        Decimal::from(18)
    );

    // Update GEN2 cached price to $200 WITHOUT recomputing report manually first;
    // both load_or_recompute_ticker and record_journal_entry must reflect $200 AND matching yield ($150M / $2B = 7.5%).
    let p2 = PriceSnapshot {
        price: Decimal::from(200),
        market_time_ms: Some(now - 1_800_000),
        fetched_at_ms: now - 1_000,
        ..p1
    };
    write_json_atomic(&paths.price_path("GEN2"), &p2).unwrap();
    let entry = record_journal_entry_with_gate(
        &paths,
        "GEN2",
        JournalAction::PaperBuy,
        "Aligned test",
        None,
        None,
        FeynmanGatePolicy::HumanOverride,
    )
    .unwrap();
    assert_eq!(entry.price, Some(Decimal::from(200)));
    // Strict OE = OCF 180 - capex 20 - sbc 10 = 150M; market cap = 200 * 10M = 2000M -> 7.50%.
    assert_eq!(entry.strict_fcf_yield_pct, Some(Decimal::new(750, 2)));

    // Round 8 check: TTM report cache hit must NOT rewrite computed/*.json on load_or_compute_reports,
    // and watchlisted/non-watchlisted warrants suppress strict_fcf_yield_pct in journal entries.
    let mut wl2 = load_watchlist(&paths).unwrap();
    wl2.companies.push(CompanyEntry {
        ticker: "SBCWW".into(),
        name: "SBC Warrant".into(),
        bucket: Bucket::Watch,
        source: DataSource::SecEdgar,
        cik: Some("0000009992".into()),
        currency: "USD".into(),
        circle: "Tech".into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(18),
            multiple_high: Decimal::from(22),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    });
    save_watchlist(&paths, &wl2).unwrap();
    let mut sbcww_facts = migrated_facts.clone();
    sbcww_facts.ticker = "SBCWW".into();
    sbcww_facts.cik = "0000009992".into();
    sbcww_facts.raw_sha256 = "sha-w".into();
    sbcww_facts.ttm = Some(crate::model::TtmFinancials {
        as_of_end: "2026-09-30".into(),
        label: "TTM (2026-09-30)".into(),
        revenue: Decimal::from(200),
        gross_profit: Decimal::from(140),
        ebit: Decimal::from(60),
        tax_expense: Decimal::from(12),
        pretax_income: Decimal::from(60),
        ocf: Decimal::from(180),
        capex: Decimal::from(20),
        sbc: Decimal::from(10),
        buybacks: Decimal::from(5),
        cash_and_st: Some(Decimal::from(50)),
        total_debt: Decimal::from(20),
        equity: Decimal::from(100),
        diluted_shares: Decimal::from(10),
        ending_shares: Decimal::from(10),
        latest_ytd: crate::model::YtdPeriodFinancials {
            period_label: "2026 Q3 YTD".into(),
            start: "2026-01-01".into(),
            end: "2026-09-30".into(),
            filed: None,
            revenue: Some(Decimal::from(150)),
            ocf: Some(Decimal::from(130)),
            capex: Some(Decimal::from(15)),
            sbc: Some(Decimal::from(7)),
            buybacks: Some(Decimal::from(3)),
            latest_quarter_label: None,
            latest_quarter_ocf: None,
            latest_quarter_capex: None,
            latest_quarter_sbc: None,
            latest_quarter_buybacks: None,
        },
        provenance: Vec::new(),
    });
    write_json_atomic(&paths.sec_facts_summary_path("SBCWW"), &sbcww_facts).unwrap();
    write_json_atomic(
        &paths.price_path("SBCWW"),
        &PriceSnapshot {
            symbol: "SBCWW".into(),
            price: Decimal::from(5),
            ..p2
        },
    )
    .unwrap();
    let _ = load_or_compute_reports(&paths).unwrap();
    let comp_path = paths.computed_report_path("SBCWW");
    let rep_before = fs::read(&comp_path).unwrap();
    let stamp_before = fs::read(paths.report_cache_versions_path()).unwrap();
    // Make computed report and stamp read-only to assert cache hit performs zero writes on TTM!
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&comp_path).unwrap().permissions();
        perms.set_mode(0o444);
        fs::set_permissions(&comp_path, perms).unwrap();
        let mut dir_perms = fs::metadata(comp_path.parent().unwrap())
            .unwrap()
            .permissions();
        dir_perms.set_mode(0o555);
        fs::set_permissions(comp_path.parent().unwrap(), dir_perms).unwrap();
    }
    let ro_reps = load_or_compute_reports(&paths).unwrap();
    let w_rep = ro_reps.iter().find(|r| r.ticker == "SBCWW").unwrap();
    assert_eq!(w_rep.latest_filing_end.as_deref(), Some("2026-09-30"));
    assert!(
        w_rep
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH")
    );
    assert_eq!(
        w_rep
            .ttm_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut dir_perms = fs::metadata(comp_path.parent().unwrap())
            .unwrap()
            .permissions();
        dir_perms.set_mode(0o755);
        fs::set_permissions(comp_path.parent().unwrap(), dir_perms).unwrap();
        let mut perms = fs::metadata(&comp_path).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&comp_path, perms).unwrap();
    }
    assert_eq!(fs::read(&comp_path).unwrap(), rep_before);
    assert_eq!(
        fs::read(paths.report_cache_versions_path()).unwrap(),
        stamp_before
    );

    let w_entry = record_journal_entry_with_gate(
        &paths,
        "SBCWW",
        JournalAction::PaperBuy,
        "Warrant check",
        None,
        None,
        FeynmanGatePolicy::HumanOverride,
    )
    .unwrap();
    assert_eq!(w_entry.price, Some(Decimal::from(5)));
    assert_eq!(w_entry.strict_fcf_yield_pct, None);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round10_journal_rejects_expired_quotes_and_suppresses_class_mismatch_yield() {
    let dir = std::env::temp_dir().join(format!("m3-store-round10-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    let now = now_ms();
    let stale_ms = now.saturating_sub(15 * 86_400_000);
    let fresh_ms = now.saturating_sub(3_600_000);

    let make_entry = |ticker: &str, name: &str, cik: &str| CompanyEntry {
        ticker: ticker.into(),
        name: name.into(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some(cik.into()),
        currency: "USD".into(),
        circle: "Tech".into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(20),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(10),
            strike_price_override: None,
        },
    };
    let mut wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![
            make_entry("EXPW", "Expired Watchlist Inc.", "0000009801"),
            make_entry("EXP2", "Expired Removed Inc.", "0000009802"),
            make_entry("BRK-B", "Berkshire Hathaway B", "0001067983"),
        ],
    };
    save_watchlist(&paths, &wl).unwrap();
    write_json_atomic(
        &paths.sec_tickers_cache(),
        &serde_json::json!({
            "0": {"cik_str": 100001, "ticker": "GEN2", "title": "Gen2 Corp"}
        }),
    )
    .unwrap();
    save_journal(
        &paths,
        &DecisionJournal {
            schema_version: 1,
            account_note: "PAPER".into(),
            currency: "USD".into(),
            starting_cash: Decimal::from(100_000),
            cash_balance: Decimal::from(100_000),
            benchmark_symbol: "^GSPC".into(),
            benchmark_start_price: None,
            positions: Vec::new(),
            entries: Vec::new(),
        },
    )
    .unwrap();

    let make_facts = |ticker: &str, cik: &str| RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: ticker.into(),
        entity_name: format!("{ticker} Corp"),
        cik: cik.into(),
        source_url: format!("https://sec.test/{ticker}.json"),
        raw_sha256: format!("sha-{ticker}"),
        fetched_at_ms: fresh_ms,
        annuals: (2021..=2025)
            .map(|fy| crate::model::AnnualFinancials {
                fiscal_year: fy,
                period_end: format!("{fy}-12-31"),
                filed: Some(format!("{}-02-15", fy + 1)),
                revenue: Decimal::from(500),
                gross_profit: Decimal::from(350),
                ebit: Decimal::from(150),
                tax_expense: Decimal::from(30),
                pretax_income: Decimal::from(150),
                ocf: Decimal::from(180),
                capex: Decimal::from(20),
                sbc: Decimal::from(10),
                buybacks: Decimal::ZERO,
                cash_and_st: Some(Decimal::from(50)),
                total_debt: Decimal::from(20),
                equity: Decimal::from(400),
                diluted_shares: Decimal::from(10),
                ending_shares: Decimal::from(10),
                provenance: Vec::new(),
            })
            .collect(),
        ttm: Some(crate::model::TtmFinancials {
            as_of_end: "2026-09-30".into(),
            label: "TTM (2026-09-30)".into(),
            revenue: Decimal::from(520),
            gross_profit: Decimal::from(360),
            ebit: Decimal::from(155),
            tax_expense: Decimal::from(31),
            pretax_income: Decimal::from(155),
            ocf: Decimal::from(180),
            capex: Decimal::from(20),
            sbc: Decimal::from(10),
            buybacks: Decimal::ZERO,
            cash_and_st: Some(Decimal::from(50)),
            total_debt: Decimal::from(20),
            equity: Decimal::from(410),
            diluted_shares: Decimal::from(10),
            ending_shares: Decimal::from(10),
            latest_ytd: crate::model::YtdPeriodFinancials {
                period_label: "2026 Q3 YTD".into(),
                start: "2026-01-01".into(),
                end: "2026-09-30".into(),
                filed: None,
                revenue: Some(Decimal::from(390)),
                ocf: Some(Decimal::from(130)),
                capex: Some(Decimal::from(15)),
                sbc: Some(Decimal::from(7)),
                buybacks: Some(Decimal::ZERO),
                latest_quarter_label: None,
                latest_quarter_ocf: None,
                latest_quarter_capex: None,
                latest_quarter_sbc: None,
                latest_quarter_buybacks: None,
            },
            provenance: Vec::new(),
        }),
        manual_note: None,
    };
    let make_price = |sym: &str, px: i64, mt_ms: u64| PriceSnapshot {
        schema_version: 1,
        symbol: sym.into(),
        price: Decimal::from(px),
        previous_close: Some(Decimal::from(px - 1)),
        currency: "USD".into(),
        exchange: "NASDAQ".into(),
        market_time_ms: Some(mt_ms),
        fetched_at_ms: now,
        source_url: format!("https://yahoo.test/{sym}"),
    };

    for (ticker, cik, px) in [
        ("EXPW", "0000009801", 100),
        ("EXP2", "0000009802", 100),
        ("BRK-B", "0001067983", 450),
    ] {
        write_json_atomic(
            &paths.sec_facts_summary_path(ticker),
            &make_facts(ticker, cik),
        )
        .unwrap();
        write_json_atomic(&paths.price_path(ticker), &make_price(ticker, px, fresh_ms)).unwrap();
    }
    let wl_reports = load_or_compute_reports(&paths).unwrap();
    assert_eq!(wl_reports.len(), 3);

    // 1. Expired disk + prev quote under StaleReextractFailed AND direct record_journal_entry:
    // both watchlisted (EXPW) and non-watchlisted (EXP2) must reject expired quotes.
    for ticker in ["EXPW", "EXP2"] {
        let mut prev: MungerReport = read_json(&paths.computed_report_path(ticker)).unwrap();
        prev.price = Some(make_price(ticker, 100, stale_ms));
        write_json_atomic(&paths.computed_report_path(ticker), &prev).unwrap();
        write_json_atomic(
            &paths.price_path(ticker),
            &make_price(ticker, 101, stale_ms),
        )
        .unwrap();
        fs::write(paths.sec_facts_summary_path(ticker), b"{corrupt").unwrap();
    }
    let expw_report = load_or_recompute_ticker(&paths, "EXPW").unwrap();
    assert!(expw_report.price.is_none());
    assert_eq!(
        expw_report
            .ttm_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );
    let exp2_report = load_or_recompute_ticker(&paths, "EXP2").unwrap();
    assert!(exp2_report.price.is_none());
    assert_eq!(
        exp2_report
            .ttm_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );

    // Remove EXP2 from watchlist to exercise the !in_watchlist branch in record_journal_entry.
    wl.companies.retain(|c| c.ticker != "EXP2");
    save_watchlist(&paths, &wl).unwrap();

    // Even if a pre-fix expired report + expired disk quote remained cached on disk,
    // record_journal_entry rejects the expired price & yield for both watchlist & non-watchlist.
    for ticker in ["EXPW", "EXP2"] {
        let mut prev: MungerReport = read_json(&paths.computed_report_path(ticker)).unwrap();
        prev.price = Some(make_price(ticker, 100, stale_ms));
        prev.ttm_valuation
            .as_mut()
            .unwrap()
            .strict_fcf_yield_mcap_pct = Some(Decimal::from(15));
        write_json_atomic(&paths.computed_report_path(ticker), &prev).unwrap();
        let entry = record_journal_entry_with_gate(
            &paths,
            ticker,
            JournalAction::PaperBuy,
            "Expired check",
            None,
            None,
            FeynmanGatePolicy::HumanOverride,
        )
        .unwrap();
        assert_eq!(entry.price, None);
        assert_eq!(entry.strict_fcf_yield_pct, None);
    }

    // 2. Class-mismatched BRK-B with stale unguarded cached report under StaleReextractFailed
    // AND direct !in_watchlist record_journal_entry suppresses strict_fcf_yield_pct.
    let mut brk_prev: MungerReport = read_json(&paths.computed_report_path("BRK-B")).unwrap();
    brk_prev.warnings.clear();
    brk_prev
        .ttm_valuation
        .as_mut()
        .unwrap()
        .strict_fcf_yield_mcap_pct = Some(Decimal::from(5));
    brk_prev
        .fy_valuation
        .as_mut()
        .unwrap()
        .strict_fcf_yield_mcap_pct = Some(Decimal::from(4));
    write_json_atomic(&paths.computed_report_path("BRK-B"), &brk_prev).unwrap();
    write_json_atomic(
        &paths.price_path("BRK-B"),
        &make_price("BRK-B", 451, fresh_ms),
    )
    .unwrap();
    fs::write(paths.sec_facts_summary_path("BRK-B"), b"{corrupt").unwrap();

    let brk_rep = load_or_recompute_ticker(&paths, "BRK-B").unwrap();
    assert_eq!(
        brk_rep.price.as_ref().map(|p| p.price),
        Some(Decimal::from(451))
    );
    assert_eq!(
        brk_rep
            .ttm_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );
    assert_eq!(
        brk_rep
            .fy_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );

    wl.companies.retain(|c| c.ticker == "EXPW");
    save_watchlist(&paths, &wl).unwrap();
    brk_prev.price = Some(make_price("BRK-B", 451, fresh_ms));
    brk_prev.warnings.clear();
    brk_prev
        .ttm_valuation
        .as_mut()
        .unwrap()
        .strict_fcf_yield_mcap_pct = Some(Decimal::from(5));
    write_json_atomic(&paths.computed_report_path("BRK-B"), &brk_prev).unwrap();
    let brk_entry = record_journal_entry_with_gate(
        &paths,
        "BRK-B",
        JournalAction::PaperBuy,
        "Share class guard",
        None,
        None,
        FeynmanGatePolicy::HumanOverride,
    )
    .unwrap();
    assert_eq!(brk_entry.price, Some(Decimal::from(451)));
    assert_eq!(brk_entry.strict_fcf_yield_pct, None);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round11_report_fallback_recomputes_strike_status_and_suppressed_valuations() {
    let dir = std::env::temp_dir().join(format!("m3-store-round11-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    let now = now_ms();
    let fresh_ms = now.saturating_sub(3_600_000);
    let stale_ms = now.saturating_sub(15 * 86_400_000);

    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![
            CompanyEntry {
                ticker: "STZ".into(),
                name: "Strike Co".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000009901".into()),
                currency: "USD".into(),
                circle: "Tech".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(20),
                    multiple_high: Decimal::from(25),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(10),
                    strike_price_override: None,
                },
            },
            CompanyEntry {
                ticker: "BRK-B".into(),
                name: "Berkshire B".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0001067983".into()),
                currency: "USD".into(),
                circle: "Finance".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(20),
                    multiple_high: Decimal::from(25),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(10),
                    strike_price_override: None,
                },
            },
        ],
    };
    save_watchlist(&paths, &wl).unwrap();

    let make_facts = |ticker: &str, cik: &str| RawCompanyFactsSummary {
        schema_version: 1,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: ticker.into(),
        entity_name: format!("{ticker} Corp"),
        cik: cik.into(),
        source_url: format!("https://sec.test/{ticker}.json"),
        raw_sha256: format!("sha-{ticker}"),
        fetched_at_ms: fresh_ms,
        annuals: (2021..=2025)
            .map(|fy| crate::model::AnnualFinancials {
                fiscal_year: fy,
                period_end: format!("{fy}-12-31"),
                filed: Some(format!("{}-02-15", fy + 1)),
                revenue: Decimal::from(500),
                gross_profit: Decimal::from(350),
                ebit: Decimal::from(150),
                tax_expense: Decimal::from(30),
                pretax_income: Decimal::from(150),
                ocf: Decimal::from(180),
                capex: Decimal::from(20),
                sbc: Decimal::from(10),
                buybacks: Decimal::ZERO,
                cash_and_st: Some(Decimal::from(50)),
                total_debt: Decimal::from(20),
                equity: Decimal::from(400),
                diluted_shares: Decimal::from(10),
                ending_shares: Decimal::from(10),
                provenance: Vec::new(),
            })
            .collect(),
        ttm: None,
        manual_note: None,
    };
    let make_price = |sym: &str, px: i64, mt_ms: u64| PriceSnapshot {
        schema_version: 1,
        symbol: sym.into(),
        price: Decimal::from(px),
        previous_close: Some(Decimal::from(px - 1)),
        currency: "USD".into(),
        exchange: "NASDAQ".into(),
        market_time_ms: Some(mt_ms),
        fetched_at_ms: now,
        source_url: format!("https://yahoo.test/{sym}"),
    };

    // Initial compute puts STZ in strike zone (OE = 150, shares = 10 -> OE/sh = 15, strike @20x = 300, px = 200).
    write_json_atomic(
        &paths.sec_tickers_cache(),
        &serde_json::json!({
            "0": {"cik_str": 9901, "ticker": "STZ", "title": "Strike Co"}
        }),
    )
    .unwrap();
    write_json_atomic(
        &paths.sec_facts_summary_path("STZ"),
        &make_facts("STZ", "0000009901"),
    )
    .unwrap();
    write_json_atomic(&paths.price_path("STZ"), &make_price("STZ", 200, fresh_ms)).unwrap();
    write_json_atomic(
        &paths.sec_facts_summary_path("BRK-B"),
        &make_facts("BRK-B", "0001067983"),
    )
    .unwrap();
    write_json_atomic(
        &paths.price_path("BRK-B"),
        &make_price("BRK-B", 200, fresh_ms),
    )
    .unwrap();
    let initial = load_or_compute_reports(&paths).unwrap();
    assert_eq!(
        initial[0].status,
        crate::model::StrikeZoneStatus::InStrikeZone
    );
    assert_eq!(initial[1].status, crate::model::StrikeZoneStatus::Wait);

    // 1. Corrupt/expire STZ price & force StaleReextractFailed (unmigrated summary with mutated
    //    total_debt=999 while raw/sec is corrupt); status MUST flip InStrikeZone -> Wait AND
    //    verified fundamental rows (total_debt=20) MUST NOT be overwritten by stale_facts.
    write_json_atomic(&paths.price_path("STZ"), &make_price("STZ", 200, stale_ms)).unwrap();
    let mut stale_stz_facts = make_facts("STZ", "0000009901");
    stale_stz_facts.extractor_version = 1;
    stale_stz_facts.annuals[0].total_debt = Decimal::from(999);
    write_json_atomic(&paths.sec_facts_summary_path("STZ"), &stale_stz_facts).unwrap();
    fs::create_dir_all(paths.sec_raw_path("0000009901").parent().unwrap()).unwrap();
    fs::write(paths.sec_raw_path("0000009901"), b"{corrupt-raw").unwrap();
    // Also simulate a legacy cached BRK-B report that had stale InStrikeZone + unguarded valuation.
    let mut stale_brk: MungerReport = read_json(&paths.computed_report_path("BRK-B")).unwrap();
    stale_brk.status = crate::model::StrikeZoneStatus::InStrikeZone;
    stale_brk.warnings.clear();
    stale_brk.fy_valuation.as_mut().unwrap().strike_price = Some(Decimal::from(300));
    stale_brk
        .fy_valuation
        .as_mut()
        .unwrap()
        .distance_to_strike_pct = Some(Decimal::from(-33));
    write_json_atomic(&paths.computed_report_path("BRK-B"), &stale_brk).unwrap();

    let aligned = load_or_compute_reports(&paths).unwrap();
    assert!(aligned[0].price.is_none());
    assert_eq!(
        aligned[0].annual_rows[0].total_debt,
        Some(Decimal::from(20))
    );
    assert_eq!(
        aligned[0]
            .fy_valuation
            .as_ref()
            .and_then(|v| v.distance_to_strike_pct),
        None
    );
    assert_eq!(aligned[0].status, crate::model::StrikeZoneStatus::Wait);

    assert_eq!(aligned[1].status, crate::model::StrikeZoneStatus::Wait);
    assert!(
        aligned[1]
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH")
    );
    assert_eq!(
        aligned[1]
            .fy_valuation
            .as_ref()
            .and_then(|v| v.strike_price),
        None
    );

    // 2. Interactive recompute_ticker under StaleReextractFailed with new price & assumptions
    //    MUST reprice verified fundamental rows (total_debt still 20, NOT 999 from stale summary!)
    //    and reflect new assumptions/bucket/status cleanly.
    write_json_atomic(&paths.price_path("STZ"), &make_price("STZ", 200, fresh_ms)).unwrap();
    let mut wl_edited = wl.clone();
    wl_edited.companies[0].assumptions.multiple_low = Decimal::from(30);
    save_watchlist(&paths, &wl_edited).unwrap();
    let repriced_stz = recompute_ticker(&paths, "STZ").unwrap();
    assert_eq!(
        repriced_stz.annual_rows[0].total_debt,
        Some(Decimal::from(20)),
        "verified fundamental rows must be preserved, not rebuilt from stale summary"
    );
    assert_eq!(
        repriced_stz
            .fy_valuation
            .as_ref()
            .and_then(|v| v.strike_price),
        Some(Decimal::from(450))
    );
    assert_eq!(
        repriced_stz.status,
        crate::model::StrikeZoneStatus::InStrikeZone
    );

    // 3. Bucket edit + missing/corrupt facts also aligns status & strike via recompute_ticker.
    fs::write(paths.sec_facts_summary_path("STZ"), b"{corrupt").unwrap();
    let mut wl_out = wl;
    wl_out.companies[0].bucket = Bucket::Out;
    save_watchlist(&paths, &wl_out).unwrap();
    let recomp_stz = recompute_ticker(&paths, "STZ").unwrap();
    assert_eq!(recomp_stz.bucket, Bucket::Out);
    assert_eq!(recomp_stz.status, crate::model::StrikeZoneStatus::Out);

    // 4. resolve_active_sec_raw_file prioritizes committed DuckDB WM_SEC_INPUT_GEN over stale CURRENT.json.
    let gen1 = paths.lake_raw_sec_generations_dir().join("gen-001");
    let gen2 = paths.lake_raw_sec_generations_dir().join("gen-002");
    fs::create_dir_all(&gen1).unwrap();
    fs::create_dir_all(&gen2).unwrap();
    fs::write(gen1.join("companyfacts.zip"), b"gen1-zip").unwrap();
    fs::write(gen2.join("companyfacts.zip"), b"gen2-zip").unwrap();
    write_json_atomic(
        &paths.lake_raw_sec_manifest_path(),
        &serde_json::json!({
            "schema_version": 1,
            "generation_id": "gen-001",
            "generation_dir": "gen-001",
            "committed_at_ms": 1
        }),
    )
    .unwrap();
    {
        let db = crate::lake::LakeDb::open(&paths).unwrap();
        db.write_watermark(&crate::lake::SyncWatermark {
            source_key: crate::lake::WM_SEC_INPUT_GEN.to_owned(),
            cursor: Some("gen-002".to_owned()),
            etag: None,
            last_modified: None,
            synced_at_ms: 2,
        })
        .unwrap();
    }
    assert_eq!(
        paths.resolve_active_sec_raw_file("companyfacts.zip"),
        gen2.join("companyfacts.zip")
    );

    let _ = fs::remove_dir_all(&dir);
}

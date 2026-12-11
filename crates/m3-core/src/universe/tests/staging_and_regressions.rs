use super::super::*;
use super::*;

#[test]
fn staged_zip_rollback_per_issuer_regression_and_live_watchlist_assumptions_work() {
    let dir = std::env::temp_dir().join(format!("m3-uni-guards-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.lake_raw_sec_dir()).unwrap();

    // 1. StagedSecGenerationGuard preserves active generation on rollback before finalize(),
    //    and recovers a committed generation via DuckDB WM_SEC_INPUT_GEN pointer after a crash.
    let gen1_dir = paths.lake_raw_sec_generations_dir().join("gen-001");
    fs::create_dir_all(&gen1_dir).unwrap();
    let active_zip = gen1_dir.join(COMPANYFACTS_ZIP_FILE);
    let active_tickers = gen1_dir.join(TICKERS_EXCHANGE_FILE);
    let g1_zip_bytes = make_test_zip_bytes("CIK0000320193.json", b"old-active-generation");
    let g1_tickers_bytes = minimal_valid_tickers_exchange_bytes(320193, "AAPL", "Apple Inc.");
    fs::write(&active_zip, &g1_zip_bytes).unwrap();
    fs::write(&active_tickers, &g1_tickers_bytes).unwrap();
    publish_sec_input_manifest_and_links(&paths, "gen-001", &gen1_dir, 1).unwrap();
    let resolved_g1 = ResolvedSecInputPaths {
        generation_id: Some("gen-001".into()),
        tickers_path: active_tickers.clone(),
        submissions_zip_path: gen1_dir.join(SUBMISSIONS_ZIP_FILE),
        sic_map_path: gen1_dir.join(SIC_MAP_FILE),
        facts_zip_path: active_zip.clone(),
    };
    let staged_zip = paths.lake_raw_sec_dir().join(".staged.new.zip");
    let staged_tickers = paths.lake_raw_sec_dir().join(".staged.tickers.json");
    fs::write(
        &staged_zip,
        make_test_zip_bytes("CIK0000320193.json", b"new-staged-generation"),
    )
    .unwrap();
    fs::write(
        &staged_tickers,
        minimal_valid_tickers_exchange_bytes(320193, "AAPL", "Apple Inc."),
    )
    .unwrap();
    {
        let mut guard = StagedSecGenerationGuard::new(
            &paths,
            "gen-002".into(),
            StagedSecFetch::Downloaded {
                tmp_file: StagedTempFile::new(staged_tickers),
                watermark: SyncWatermark {
                    source_key: WM_TICKERS_EXCHANGE.into(),
                    cursor: None,
                    etag: None,
                    last_modified: None,
                    synced_at_ms: 2,
                },
            },
            StagedSecFetch::NotModified,
            StagedSecFetch::Downloaded {
                tmp_file: StagedTempFile::new(staged_zip),
                watermark: SyncWatermark {
                    source_key: WM_COMPANYFACTS_ZIP.into(),
                    cursor: None,
                    etag: None,
                    last_modified: None,
                    synced_at_ms: 2,
                },
            },
            HashMap::new(),
            resolved_g1.clone(),
        );
        guard.promote_before_commit().unwrap();
        // Active files remain untouched on disk until DuckDB commits & finalize() swaps pointer!
        assert_eq!(
            fs::read(paths.resolve_active_sec_raw_file(COMPANYFACTS_ZIP_FILE)).unwrap(),
            g1_zip_bytes
        );
        assert_eq!(
            fs::read(paths.resolve_active_sec_raw_file(TICKERS_EXCHANGE_FILE)).unwrap(),
            g1_tickers_bytes
        );
        // Drop without finalize() simulates DB tx.commit() failure -> cleans gen-002 & keeps gen-001 intact!
    }
    assert_eq!(
        fs::read(paths.resolve_active_sec_raw_file(COMPANYFACTS_ZIP_FILE)).unwrap(),
        g1_zip_bytes
    );
    assert!(
        !paths
            .lake_raw_sec_generations_dir()
            .join("gen-002")
            .exists()
    );

    // Simulate crash AFTER tx.commit() (DB watermark points to gen-003) BEFORE finalize():
    // reconcile_sec_input_generation_on_disk repairs CURRENT.json and top-level hardlinks to gen-003.
    let staged_zip_3 = paths.lake_raw_sec_dir().join(".staged.3.zip");
    let g3_zip_bytes = make_test_zip_bytes("CIK0000320193.json", b"committed-gen-003");
    fs::write(&staged_zip_3, &g3_zip_bytes).unwrap();
    let mut guard3 = StagedSecGenerationGuard::new(
        &paths,
        "gen-003".into(),
        StagedSecFetch::NotModified,
        StagedSecFetch::NotModified,
        StagedSecFetch::Downloaded {
            tmp_file: StagedTempFile::new(staged_zip_3),
            watermark: SyncWatermark {
                source_key: WM_COMPANYFACTS_ZIP.into(),
                cursor: None,
                etag: None,
                last_modified: None,
                synced_at_ms: 3,
            },
        },
        HashMap::new(),
        resolved_g1,
    );
    guard3.promote_before_commit().unwrap();
    // Mark finalized without running publish/cleanup to simulate SIGKILL right after tx.commit()!
    guard3.finalized = true;
    drop(guard3);
    let recovered = reconcile_sec_input_generation_on_disk(&paths, Some("gen-003"), 3).unwrap();
    assert_eq!(recovered.generation_id.as_deref(), Some("gen-003"));
    assert_eq!(
        fs::read(paths.resolve_active_sec_raw_file(COMPANYFACTS_ZIP_FILE)).unwrap(),
        g3_zip_bytes
    );
    assert_eq!(
        fs::read(paths.lake_raw_sec_dir().join(COMPANYFACTS_ZIP_FILE)).unwrap(),
        g3_zip_bytes
    );
    assert!(!gen1_dir.exists());

    // 2. validate_parsed_bundle_coverage detects per-issuer coverage regression (5y -> 2y).
    let expected_ten: HashSet<String> = (1..=10).map(|i| format!("{i:010}")).collect();
    let make_row = |cik: String, years: usize| UniverseRow {
        ticker: format!("T{cik}"),
        cik,
        name: "Co".into(),
        exchange: "NYSE".into(),
        sic: Some(3571),
        sic_description: None,
        is_financial: false,
        latest_filing_end: Some("2025-12-31".into()),
        years_of_data: years,
        quality_score: Decimal::from(50),
        in_price_pool: false,
        in_watchlist: false,
        bucket_opt: None,
        latest_price: None,
        strike_price: None,
        distance_to_strike_pct: None,
        strict_fcf_yield_pct: None,
        roic_5y_avg_pct: None,
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: None,
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: None,
        sbc_to_ocf_pct: None,
        net_debt_to_oe: None,
        strict_owner_earnings: None,
        warnings_count: 0,
        warnings_json: "[]".into(),
        raw_sha256: Some("sha".into()),
    };
    let mut pre_state = PreSyncLakeState::default();
    for cik in &expected_ten {
        pre_state
            .prev_parsed_rows
            .insert(cik.clone(), make_row(cik.clone(), 5));
    }
    let eight_retained_two_regressed: Vec<UniverseRow> = (1..=10)
        .map(|i| make_row(format!("{i:010}"), if i <= 8 { 5 } else { 2 }))
        .collect();
    assert!(
        validate_parsed_bundle_coverage(
            &eight_retained_two_regressed,
            &[],
            &[],
            &pre_state,
            &expected_ten
        )
        .is_err()
    );

    // 3. fetch_pool_prices_lock_free reloads live watchlist.json assumptions & suppresses warrant strike.
    let now_ms = 1_795_420_000_000u64;
    let snap = PriceSnapshot {
        schema_version: 1,
        symbol: "LIVE".into(),
        price: Decimal::from(100),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: Some(now_ms - 3_600_000),
        fetched_at_ms: now_ms,
        source_url: "https://price.test".into(),
    };
    store::write_json_atomic(&paths.price_path("LIVE"), &snap).unwrap();
    let warrant_snap = PriceSnapshot {
        symbol: "WARR-WT".into(),
        ..snap.clone()
    };
    store::write_json_atomic(&paths.price_path("WARR-WT"), &warrant_snap).unwrap();
    let neww_snap = PriceSnapshot {
        symbol: "NEWW".into(),
        price: Decimal::from(80),
        ..snap
    };
    store::write_json_atomic(&paths.price_path("NEWW"), &neww_snap).unwrap();

    let initial_wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "LIVE".into(),
            name: "Live Co".into(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: Some("0000123123".into()),
            currency: "USD".into(),
            circle: "Tech".into(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(10),
                multiple_high: Decimal::from(12),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
        }],
    };
    let mut live_wl = initial_wl.clone();
    live_wl.companies[0].assumptions.multiple_low = Decimal::from(25);
    live_wl.companies.push(CompanyEntry {
        ticker: "NEWW".into(),
        name: "Newly Admitted Co".into(),
        bucket: Bucket::Watch,
        source: DataSource::SecEdgar,
        cik: Some("0000789789".into()),
        currency: "USD".into(),
        circle: "Tech".into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(18),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    });
    store::save_watchlist(&paths, &live_wl).unwrap();

    let mut live_row = make_row("0000123123".into(), 5);
    live_row.ticker = "LIVE".into();
    live_row.in_price_pool = true;
    let mut warr_row = make_row("0000456456".into(), 5);
    warr_row.ticker = "WARR-WT".into();
    warr_row.in_price_pool = true;
    let mut neww_row = make_row("0000789789".into(), 5);
    neww_row.ticker = "NEWW".into();
    neww_row.in_price_pool = false;

    let metric = crate::model::AnnualMetricRow {
        label: "TTM".into(),
        period_end: "2026-09-30".into(),
        revenue: Decimal::from(1000),
        gross_profit: Decimal::from(500),
        gross_margin_pct: Some(Decimal::from(50)),
        ebit: Decimal::from(200),
        nopat: Some(Decimal::from(160)),
        invested_capital: Some(Decimal::from(800)),
        roic_pct: Some(Decimal::from(20)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(20)),
        ocf: Decimal::from(150),
        capex: Decimal::from(20),
        fcf: Decimal::from(130),
        sbc: Some(Decimal::from(10)),
        strict_owner_earnings: Some(Decimal::from(120)),
        sbc_to_ocf_pct: Some(Decimal::new(66, 1)),
        buybacks: Some(Decimal::ZERO),
        cash_and_st: Some(Decimal::from(50)),
        total_debt: Some(Decimal::ZERO),
        net_debt: Some(Decimal::from(-50)),
        equity: Decimal::from(800),
        diluted_shares: Decimal::from(10),
    };
    let mut basis_map = HashMap::new();
    basis_map.insert(
        "0000123123".into(),
        (
            "TTM",
            metric.clone(),
            calculator::ValuationGuards::default(),
        ),
    );
    basis_map.insert(
        "0000456456".into(),
        (
            "TTM",
            metric.clone(),
            calculator::ValuationGuards::default(),
        ),
    );
    basis_map.insert(
        "0000789789".into(),
        ("TTM", metric, calculator::ValuationGuards::default()),
    );
    let init_lookup = WatchlistLookup::from_opt(Some(&initial_wl));
    let assump_revs = HashMap::new();
    let mut rep = UniverseSyncReport::default();
    let batch = fetch_pool_prices_lock_free(
        &paths,
        &[live_row, warr_row, neww_row],
        Some(&initial_wl),
        &init_lookup,
        &basis_map,
        &assump_revs,
        false,
        now_ms,
        &mut rep,
    )
    .unwrap();

    let by_cik: HashMap<&str, &QuoteSnapshotUpdate> = batch
        .updated_snapshot_rows
        .iter()
        .map(|u| (u.cik.as_str(), u))
        .collect();
    // 12 strict OE/sh * 25 (updated live watchlist) = 300, NOT 12 * 10 = 120.
    assert_eq!(by_cik["0000123123"].strike_price, Some(Decimal::from(300)));
    assert_eq!(
        batch.expected_assumptions_digests.get("0000123123"),
        Some(&valuation_assumptions_digest(
            &live_wl.companies[0].assumptions
        ))
    );
    // Newly admitted watchlist SEC row (NEWW) added during quote fetch also gets observation + strike (12 * 15 = 180).
    assert_eq!(by_cik["0000789789"].latest_price, Some(Decimal::from(80)));
    assert_eq!(by_cik["0000789789"].strike_price, Some(Decimal::from(180)));
    assert!(by_cik["0000456456"].strike_price.is_none());

    // 4. Corrupt live watchlist.json during quote sync must propagate error, never silently fall back.
    fs::write(paths.watchlist_path(), b"{broken-watchlist").unwrap();
    let empty_rows: [UniverseRow; 0] = [];
    let empty_basis = HashMap::new();
    assert!(
        fetch_pool_prices_lock_free(
            &paths,
            &empty_rows,
            Some(&initial_wl),
            &init_lookup,
            &empty_basis,
            &assump_revs,
            false,
            now_ms,
            &mut rep,
        )
        .is_err()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn multi_char_warrants_sbcww_pgyww_and_missing_preserved_source_fail_loudly() {
    // 1. Canonical picker prefers SBC/PGY over SBCWW/PGYWW; watchlist selection of warrants emits SHARE_BASIS_MISMATCH.
    let te_bytes = serde_json::to_vec(&serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": [
            [1930313, "SBC Medical Group Holdings Inc", "SBCWW", "Nasdaq"],
            [1930313, "SBC Medical Group Holdings Inc", "SBC", "Nasdaq"],
            [1883085, "Pagaya Technologies Ltd.", "PGY", "Nasdaq"],
            [1883085, "Pagaya Technologies Ltd.", "PGYWW", "Nasdaq"],
            [9991111, "Grainger Inc", "GWW", "NYSE"]
        ]
    }))
    .unwrap();
    let canonical = parse_canonical_tickers_exchange(&te_bytes, &HashMap::new()).unwrap();
    let tickers: HashMap<&str, &ListedCompany> =
        canonical.iter().map(|c| (c.ticker.as_str(), c)).collect();
    assert!(tickers.contains_key("SBC"));
    assert!(!tickers.contains_key("SBCWW"));
    assert!(tickers.contains_key("PGY"));
    assert!(!tickers.contains_key("PGYWW"));
    assert!(tickers.contains_key("GWW"));
    assert!(!tickers["GWW"].is_non_common_listing);

    let wl_pref = HashMap::from([
        ("0001930313".to_owned(), "SBCWW".to_owned()),
        ("0001883085".to_owned(), "PGYWW".to_owned()),
    ]);
    let raw_warr_bytes = serde_json::to_vec(&serde_json::json!({
        "entityName": "SBC Medical Group Holdings Inc",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":60000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":20000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":25000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":5000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                    {"end":"2025-12-31","val":15000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":80000000,"form":"10-K","filed":"2026-02-25"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-02-25"}
                ]}}
            }
        }
    }))
    .unwrap();
    let forced = parse_canonical_tickers_exchange(&te_bytes, &wl_pref).unwrap();
    for c in &forced {
        if c.ticker == "SBCWW" || c.ticker == "PGYWW" {
            assert!(c.is_non_common_listing);
            assert!(is_share_basis_mismatched(&c.ticker, false));
            let ChunkParseOutcome::Parsed { universe: urow, .. } =
                parse_single_company_bytes(c, &raw_warr_bytes, None, None, None, 1_795_400_000_000)
            else {
                panic!("expected parsed warrant company row for {}", c.ticker);
            };
            assert!(urow.warnings_json.contains("\"SHARE_BASIS_MISMATCH\""));
            assert!(urow.strike_price.is_none());
        }
    }
    assert!(is_share_basis_mismatched("XYZWS", false));
    assert!(is_share_basis_mismatched("HQWWW", false));
    assert!(!is_share_basis_mismatched("GWW", false));
    assert!(!is_share_basis_mismatched("FLWS", false));

    // 2. stage_preserved_raw_issuer_bytes must fail loudly if a required (CIK, SHA-256) lacks a readable source.
    let dir = std::env::temp_dir().join(format!("m3-u-preserve-req-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("data/munger/lake/raw/sec")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    let missing_zip = paths.lake_raw_sec_dir().join("companyfacts.zip");
    let req = HashMap::from([("0000123456".to_owned(), vec![Some("deadbeef".to_owned())])]);
    assert!(stage_preserved_raw_issuer_bytes(&paths, &missing_zip, &req).is_err());

    // 3. StagedSecGenerationGuard without pre-existing zip cleans up staged generation if dropped before finalize().
    let staged_tmp = paths.lake_raw_sec_dir().join("companyfacts.zip.tmp");
    let staged_tickers_tmp = paths.lake_raw_sec_dir().join("tickers.json.tmp");
    fs::write(
        &staged_tmp,
        make_test_zip_bytes("CIK0000320193.json", b"staged-zip"),
    )
    .unwrap();
    fs::write(
        &staged_tickers_tmp,
        minimal_valid_tickers_exchange_bytes(320193, "AAPL", "Apple Inc."),
    )
    .unwrap();
    let staged = StagedSecFetch::Downloaded {
        tmp_file: StagedTempFile::new(staged_tmp),
        watermark: SyncWatermark {
            source_key: WM_COMPANYFACTS_ZIP.into(),
            cursor: None,
            etag: None,
            last_modified: None,
            synced_at_ms: 1,
        },
    };
    let staged_tickers = StagedSecFetch::Downloaded {
        tmp_file: StagedTempFile::new(staged_tickers_tmp),
        watermark: SyncWatermark {
            source_key: WM_TICKERS_EXCHANGE.into(),
            cursor: None,
            etag: None,
            last_modified: None,
            synced_at_ms: 1,
        },
    };
    let empty_resolved = ResolvedSecInputPaths {
        generation_id: None,
        tickers_path: paths.lake_raw_sec_dir().join(TICKERS_EXCHANGE_FILE),
        submissions_zip_path: paths.lake_raw_sec_dir().join(SUBMISSIONS_ZIP_FILE),
        sic_map_path: paths.lake_raw_sec_dir().join(SIC_MAP_FILE),
        facts_zip_path: missing_zip.clone(),
    };
    {
        let mut guard = StagedSecGenerationGuard::new(
            &paths,
            "gen-empty".into(),
            staged_tickers,
            StagedSecFetch::NotModified,
            staged,
            HashMap::new(),
            empty_resolved,
        );
        guard.promote_before_commit().unwrap();
        assert!(
            paths
                .lake_raw_sec_generations_dir()
                .join("gen-empty")
                .exists()
        );
        assert!(!missing_zip.exists());
    }
    assert!(
        !paths
            .lake_raw_sec_generations_dir()
            .join("gen-empty")
            .exists()
    );
    assert!(!missing_zip.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round12_preferred_quote_isolation_reader_pin_and_ticker_304_guards_work() {
    let dir = std::env::temp_dir().join(format!("m3-uni-r12-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.lake_raw_sec_dir()).unwrap();
    let now_ms = 1_795_440_000_000u64;

    // 1. Preferred ticker sharing a CIK (ALB-PA -> ALB's CIK 0000915913) must write ALB-PA
    //    to prices_daily while NOT attaching ALB-PA's quote or assumptions onto common ALB!
    let mut alb_row = UniverseRow {
        ticker: "ALB".into(),
        cik: "0000915913".into(),
        name: "Albemarle Corp".into(),
        exchange: "NYSE".into(),
        sic: Some(2800),
        sic_description: Some("Chemicals".into()),
        is_financial: false,
        latest_filing_end: Some("2025-12-31".into()),
        years_of_data: 5,
        quality_score: Decimal::from(60),
        in_price_pool: true,
        in_watchlist: false,
        bucket_opt: None,
        latest_price: None,
        strike_price: None,
        distance_to_strike_pct: None,
        strict_fcf_yield_pct: None,
        roic_5y_avg_pct: Some(Decimal::from(15)),
        roic_5y_stddev_pct: Some(Decimal::from(2)),
        gross_margin_5y_avg_pct: Some(Decimal::from(35)),
        gross_margin_5y_stddev_pct: Some(Decimal::from(2)),
        share_change_3y_pct: Some(Decimal::ZERO),
        sbc_to_ocf_pct: Some(Decimal::from(3)),
        net_debt_to_oe: Some(Decimal::from(1)),
        strict_owner_earnings: Some(Decimal::from(200)),
        warnings_count: 0,
        warnings_json: "[]".into(),
        raw_sha256: Some("sha-alb".into()),
    };
    alb_row.in_watchlist = false;
    let alb_snap = PriceSnapshot {
        schema_version: 1,
        symbol: "ALB".into(),
        price: Decimal::from(90),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NYSE".into(),
        market_time_ms: Some(now_ms - 3_600_000),
        fetched_at_ms: now_ms,
        source_url: "https://price.test/ALB".into(),
    };
    let alb_pa_snap = PriceSnapshot {
        symbol: "ALB-PA".into(),
        price: Decimal::from(48),
        ..alb_snap.clone()
    };
    store::write_json_atomic(&paths.price_path("ALB"), &alb_snap).unwrap();
    store::write_json_atomic(&paths.price_path("ALB-PA"), &alb_pa_snap).unwrap();

    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "ALB-PA".into(),
            name: "Albemarle Pref".into(),
            bucket: Bucket::TooHard,
            source: DataSource::SecEdgar,
            cik: Some("0000915913".into()),
            currency: "USD".into(),
            circle: "Chem".into(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(12),
                multiple_high: Decimal::from(15),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
        }],
    };
    store::save_watchlist(&paths, &wl).unwrap();
    let wl_lookup = WatchlistLookup::from_opt(Some(&wl));
    assert!(wl_lookup.find("ALB", "0000915913").is_none());

    let metric = crate::model::AnnualMetricRow {
        label: "FY25".into(),
        period_end: "2025-12-31".into(),
        revenue: Decimal::from(1000),
        gross_profit: Decimal::from(350),
        gross_margin_pct: Some(Decimal::from(35)),
        ebit: Decimal::from(250),
        nopat: Some(Decimal::from(200)),
        invested_capital: Some(Decimal::from(1200)),
        roic_pct: Some(Decimal::new(1667, 2)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::new(1667, 2)),
        ocf: Decimal::from(240),
        capex: Decimal::from(30),
        fcf: Decimal::from(210),
        sbc: Some(Decimal::from(10)),
        strict_owner_earnings: Some(Decimal::from(200)),
        sbc_to_ocf_pct: Some(Decimal::from(4)),
        buybacks: Some(Decimal::ZERO),
        cash_and_st: Some(Decimal::from(100)),
        total_debt: Some(Decimal::from(200)),
        net_debt: Some(Decimal::from(100)),
        equity: Decimal::from(1000),
        diluted_shares: Decimal::from(10),
    };
    let basis = HashMap::from([(
        "0000915913".into(),
        ("FY25", metric, calculator::ValuationGuards::default()),
    )]);
    let mut rep = UniverseSyncReport::default();
    // Force ALB-PA supplemental quote ONLY (mark ALB not in pool so only extra_symbols runs for ALB-PA).
    alb_row.in_price_pool = false;
    let batch = fetch_pool_prices_lock_free(
        &paths,
        &[alb_row],
        Some(&wl),
        &wl_lookup,
        &basis,
        &HashMap::new(),
        false,
        now_ms,
        &mut rep,
    )
    .unwrap();
    assert!(batch.price_rows.iter().any(|p| p.symbol == "ALB-PA"));
    assert!(
        batch.updated_snapshot_rows.is_empty(),
        "ALB-PA preferred quote must not attach to ALB common stock"
    );

    // 2. Active reader lock pin retains older SEC generation & missing DB gen fails cleanly without deleting CURRENT.json generation.
    let g1 = paths.lake_raw_sec_generations_dir().join("gen-001");
    let g2 = paths.lake_raw_sec_generations_dir().join("gen-002");
    seed_valid_sec_gen_dir(&g1, "g1");
    seed_valid_sec_gen_dir(&g2, "g2");
    publish_sec_input_manifest_and_links(&paths, "gen-001", &g1, 1).unwrap();
    let reader_pin = paths
        .acquire_sec_generation_read_pin(&g1.join(COMPANYFACTS_ZIP_FILE))
        .expect("reader pin acquired");
    let recovered_g2 = reconcile_sec_input_generation_on_disk(&paths, Some("gen-002"), 2).unwrap();
    assert_eq!(recovered_g2.generation_id.as_deref(), Some("gen-002"));
    assert!(
        g1.exists(),
        "pinned generation must not be deleted while active reader holds shared lock"
    );
    drop(reader_pin);
    assert!(reconcile_sec_input_generation_on_disk(&paths, Some("gen-missing"), 3).is_err());
    assert!(
        g2.exists(),
        "committed generation must survive failed recovery"
    );
    let fallback_manifest = reconcile_sec_input_generation_on_disk(&paths, None, 4).unwrap();
    assert_eq!(fallback_manifest.generation_id.as_deref(), Some("gen-002"));
    assert!(g2.exists());

    // 3. Cached ticker index truncation fails integrity cursor / coverage verification before HTTP 304,
    //    and validate_parsed_bundle_coverage blocks universe shrinkage bypass even below 10 active rows.
    let te_full = serde_json::to_vec(&serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": (1..=12).map(|i| serde_json::json!([i, format!("Co {i}"), format!("T{i}"), "NYSE"])).collect::<Vec<_>>()
    }))
    .unwrap();
    let te_path = paths.lake_raw_sec_dir().join("test_tickers.json");
    fs::write(&te_path, &te_full).unwrap();
    let cursor = format_file_integrity_cursor(&te_path).unwrap();
    let all_ciks: HashSet<String> = (1..=12).map(|i| format!("{i:010}")).collect();
    assert!(is_valid_tickers_exchange_file(
        &te_path,
        &all_ciks,
        Some(&cursor)
    ));
    let te_trunc = serde_json::to_vec(&serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": [[1, "Co 1", "T1", "NYSE"]]
    }))
    .unwrap();
    fs::write(&te_path, &te_trunc).unwrap();
    assert!(!verify_file_integrity_cursor(&te_path, &cursor));
    assert!(!is_valid_tickers_exchange_file(
        &te_path,
        &all_ciks,
        Some(&cursor)
    ));

    let pre_state = PreSyncLakeState {
        parsed_ciks: (1..=12).map(|i| format!("{i:010}")).collect(),
        ..Default::default()
    };
    let active_two = HashSet::from(["0000000001".to_owned(), "0000000002".to_owned()]);
    assert!(validate_parsed_bundle_coverage(&[], &[], &[], &pre_state, &active_two).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round13_warrant_watchlist_order_gc_lock_and_zip_cursor_304_work() {
    use std::io::{BufRead, Write};
    use std::net::TcpListener;

    let dir = std::env::temp_dir().join(format!("m3-uni-r13-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.lake_raw_sec_dir()).unwrap();
    let now_ms = 1_795_440_000_000u64;

    // 1. PGY + PGYWW in BOTH watchlist orders (and PGYWW-only) must never displace PGY
    //    as canonical ticker or attach PGYWW watchlist assumptions onto PGY in pool selection.
    let pgy_sec = serde_json::to_vec(&serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": [
            [1883085, "Pagaya Technologies Ltd.", "PGYWW", "Nasdaq"],
            [1883085, "Pagaya Technologies Ltd.", "PGY", "Nasdaq"]
        ]
    }))
    .unwrap();
    let make_co = |ticker: &str, mult: i64| CompanyEntry {
        ticker: ticker.into(),
        name: format!("{ticker} Co"),
        bucket: Bucket::Watch,
        source: DataSource::SecEdgar,
        cik: Some("0001883085".into()),
        currency: "USD".into(),
        circle: "Test".into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(mult),
            multiple_high: Decimal::from(mult + 5),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    };
    for companies in [
        vec![make_co("PGYWW", 5), make_co("PGY", 20)],
        vec![make_co("PGY", 20), make_co("PGYWW", 5)],
    ] {
        let wl = WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies,
        };
        let lookup = WatchlistLookup::from_opt(Some(&wl));
        assert_eq!(
            lookup.cik_to_ticker.get("0001883085").map(String::as_str),
            Some("PGY")
        );
        let listed = parse_canonical_tickers_exchange(&pgy_sec, &lookup.cik_to_ticker).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].ticker, "PGY");
        assert!(!listed[0].is_non_common_listing);
        assert_eq!(
            lookup.find("PGY", "0001883085").map(|c| c.ticker.as_str()),
            Some("PGY")
        );
        assert_eq!(
            lookup
                .find("PGYWW", "0001883085")
                .map(|c| c.ticker.as_str()),
            Some("PGYWW")
        );

        let mut rows = vec![UniverseRow {
            ticker: listed[0].ticker.clone(),
            cik: listed[0].cik.clone(),
            name: listed[0].name.clone(),
            exchange: listed[0].exchange.clone(),
            sic: Some(7372),
            sic_description: Some("Software".into()),
            is_financial: false,
            latest_filing_end: Some("2025-12-31".into()),
            years_of_data: 5,
            quality_score: Decimal::from(40),
            in_price_pool: false,
            in_watchlist: lookup.find(&listed[0].ticker, &listed[0].cik).is_some(),
            bucket_opt: lookup
                .find(&listed[0].ticker, &listed[0].cik)
                .map(|c| c.bucket),
            latest_price: None,
            strike_price: None,
            distance_to_strike_pct: None,
            strict_fcf_yield_pct: None,
            roic_5y_avg_pct: Some(Decimal::from(15)),
            roic_5y_stddev_pct: Some(Decimal::from(2)),
            gross_margin_5y_avg_pct: Some(Decimal::from(50)),
            gross_margin_5y_stddev_pct: Some(Decimal::from(2)),
            share_change_3y_pct: Some(Decimal::ZERO),
            sbc_to_ocf_pct: Some(Decimal::from(5)),
            net_debt_to_oe: Some(Decimal::ZERO),
            strict_owner_earnings: Some(Decimal::from(100)),
            warnings_count: 0,
            warnings_json: "[]".into(),
            raw_sha256: Some("sha-pgy".into()),
        }];
        let pool_count = assign_scheme1_quality_pool(&mut rows, 1, now_ms);
        assert_eq!(pool_count, 1);
        assert!(rows[0].in_price_pool);
        assert!(rows[0].in_watchlist);
        assert_eq!(rows[0].ticker, "PGY");
    }
    // Even if caller passes PGYWW directly in cik_to_ticker override, PGY wins over warrant sibling.
    let forced = parse_canonical_tickers_exchange(
        &pgy_sec,
        &HashMap::from([("0001883085".to_owned(), "PGYWW".to_owned())]),
    )
    .unwrap();
    assert_eq!(forced[0].ticker, "PGY");
    assert!(!forced[0].is_non_common_listing);

    // 2. resolved_paths_for_gen_dir does not fall back to top_dir when a file is absent in gen_dir.
    let top_dir = paths.lake_raw_sec_dir();
    fs::write(top_dir.join(SUBMISSIONS_ZIP_FILE), b"stale-top-sub").unwrap();
    let gen1 = paths.lake_raw_sec_generations_dir().join("gen-001");
    let gen2 = paths.lake_raw_sec_generations_dir().join("gen-002");
    fs::create_dir_all(&gen1).unwrap();
    fs::create_dir_all(&gen2).unwrap();
    let gen1_resolved = resolved_paths_for_gen_dir("gen-001", &gen1);
    assert_eq!(
        gen1_resolved.submissions_zip_path,
        gen1.join(SUBMISSIONS_ZIP_FILE)
    );
    seed_valid_sec_gen_dir(&gen1, "g1-zip");
    seed_valid_sec_gen_dir(&gen2, "g2-zip");
    publish_sec_input_manifest_and_links(&paths, "gen-002", &gen2, 2).unwrap();
    // Unlocked gen-001 is moved to .deleting-* & removed under exclusive lock; reader pin returns None.
    cleanup_sec_input_generations(&paths, &paths.lake_raw_sec_generations_dir(), &["gen-002"]);
    assert!(!gen1.exists());
    assert!(
        paths
            .acquire_sec_generation_read_pin(&gen1.join(COMPANYFACTS_ZIP_FILE))
            .is_none()
    );

    // 3. Bulk ZIP fetch requires streaming len=...;sha256=... cursor before sending If-None-Match / accepting 304.
    let mut zip_bytes = Vec::new();
    {
        let cursor = std::io::Cursor::new(&mut zip_bytes);
        let mut zw = zip::ZipWriter::new(cursor);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("CIK0001883085.json", opts).unwrap();
        zw.write_all(b"{\"entityName\":\"Pagaya\"}").unwrap();
        zw.finish().unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_zip = zip_bytes.clone();
    let server_handle = thread::spawn(move || {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = io::BufReader::new(stream.try_clone().unwrap());
            let mut saw_if_none_match = false;
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap();
                if n == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                if line.to_ascii_lowercase().starts_with("if-none-match:") {
                    saw_if_none_match = true;
                }
            }
            if saw_if_none_match {
                stream
                    .write_all(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .unwrap();
            } else {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    server_zip.len()
                );
                stream.write_all(hdr.as_bytes()).unwrap();
                stream.write_all(&server_zip).unwrap();
            }
            stream.flush().unwrap();
        }
    });

    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let url = format!("http://{addr}/submissions.zip");
    let cached_zip_path = top_dir.join("test_submissions.zip");
    fs::write(&cached_zip_path, &zip_bytes).unwrap();

    // Case A: watermark lacks integrity cursor (cursor: None) -> refuses conditional 304, downloads & emits streaming cursor.
    let wm_no_cursor = SyncWatermark {
        source_key: WM_SUBMISSIONS_ZIP.into(),
        cursor: None,
        etag: Some("\"v1\"".into()),
        last_modified: None,
        synced_at_ms: 1,
    };
    let res_no_cursor = fetch_sec_file_staged(
        &client,
        &ConditionalFetchSpec {
            url: &url,
            dest_path: &cached_zip_path,
            watermark_key: WM_SUBMISSIONS_ZIP,
            cached_wm: Some(&wm_no_cursor),
            now_ms: 2,
            force_download: false,
            record_integrity_cursor: true,
        },
        validate_zip_file,
    )
    .unwrap();
    let expected_cursor = format_file_integrity_cursor(&cached_zip_path).unwrap();
    let recorded_wm = match res_no_cursor {
        StagedSecFetch::Downloaded { watermark, .. } => watermark,
        StagedSecFetch::NotModified | StagedSecFetch::Unavailable => {
            panic!("expected download when cursor is missing")
        }
    };
    assert_eq!(
        recorded_wm.cursor.as_deref(),
        Some(expected_cursor.as_str())
    );

    // Case B: valid cursor matches on-disk ZIP -> sends If-None-Match & accepts 304 Not Modified.
    let res_valid = fetch_sec_file_staged(
        &client,
        &ConditionalFetchSpec {
            url: &url,
            dest_path: &cached_zip_path,
            watermark_key: WM_SUBMISSIONS_ZIP,
            cached_wm: Some(&recorded_wm),
            now_ms: 3,
            force_download: false,
            record_integrity_cursor: true,
        },
        validate_zip_file,
    )
    .unwrap();
    assert!(matches!(res_valid, StagedSecFetch::NotModified));

    // Case C: truncated cached ZIP fails verify_file_integrity_cursor -> forces fresh download.
    fs::write(&cached_zip_path, &zip_bytes[..zip_bytes.len() / 2]).unwrap();
    let res_corrupt = fetch_sec_file_staged(
        &client,
        &ConditionalFetchSpec {
            url: &url,
            dest_path: &cached_zip_path,
            watermark_key: WM_SUBMISSIONS_ZIP,
            cached_wm: Some(&recorded_wm),
            now_ms: 4,
            force_download: false,
            record_integrity_cursor: true,
        },
        validate_zip_file,
    )
    .unwrap();
    assert!(matches!(res_corrupt, StagedSecFetch::Downloaded { .. }));
    server_handle.join().unwrap();

    let _ = fs::remove_dir_all(&dir);
}

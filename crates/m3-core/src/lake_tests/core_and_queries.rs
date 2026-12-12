use super::*;

#[test]
fn watermarks_parquet_roundtrip_screening_and_peers_work_under_100ms() {
    let paths = temp_paths("roundtrip");
    let mut db = LakeDb::open(&paths).unwrap();

    let wm = SyncWatermark {
        source_key: "sec_companyfacts_zip".to_owned(),
        cursor: Some("2026-11-23".to_owned()),
        etag: Some("\"etag-123\"".to_owned()),
        last_modified: Some("Mon, 23 Nov 2026 00:00:00 GMT".to_owned()),
        synced_at_ms: 1_795_400_000_000,
    };
    db.write_watermark(&wm).unwrap();
    assert_eq!(db.read_watermark("sec_companyfacts_zip").unwrap(), Some(wm));

    let companies = vec![
        LakeCompanyRow {
            cik: "0000769397".into(),
            ticker: "ADSK".into(),
            name: "Autodesk, Inc.".into(),
            exchange: "Nasdaq".into(),
            sic: Some(7372),
            sic_description: Some("Prepackaged Software".into()),
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0000857005".into(),
            ticker: "PTC".into(),
            name: "PTC Inc.".into(),
            exchange: "Nasdaq".into(),
            sic: Some(7372),
            sic_description: Some("Prepackaged Software".into()),
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0000883241".into(),
            ticker: "SNPS".into(),
            name: "Synopsys, Inc.".into(),
            exchange: "Nasdaq".into(),
            sic: Some(7372),
            sic_description: Some("Prepackaged Software".into()),
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0000796343".into(),
            ticker: "ADBE".into(),
            name: "Adobe Inc.".into(),
            exchange: "Nasdaq".into(),
            sic: Some(7372),
            sic_description: Some("Prepackaged Software".into()),
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0000070858".into(),
            ticker: "BAC".into(),
            name: "Bank of America".into(),
            exchange: "NYSE".into(),
            sic: Some(6021),
            sic_description: Some("National Commercial Banks".into()),
            is_financial: true,
            is_active: true,
        },
    ];

    // Preserve exact 20+ digit decimal precision across Parquet roundtrip.
    let exact_roic = Decimal::from_str("28.123456789012345678901234").unwrap();
    let annuals = vec![LakeAnnualRow {
        cik: "0000769397".into(),
        ticker: "ADSK".into(),
        fiscal_year: 2025,
        label: "FY2025".into(),
        period_end: "2025-01-31".into(),
        filed: Some("2025-03-14".into()),
        revenue: Decimal::from(6_131_000_000i64),
        gross_profit: Decimal::from(5_600_000_000i64),
        gross_margin_pct: Some(Decimal::from_str("91.339096395367802968520632").unwrap()),
        ebit: Decimal::from(1_350_000_000i64),
        nopat: Some(Decimal::from(1_080_000_000i64)),
        invested_capital: Some(Decimal::from(3_840_000_000i64)),
        roic_pct: Some(exact_roic),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(24)),
        ocf: Decimal::from(1_600_000_000i64),
        capex: Decimal::from(40_000_000i64),
        fcf: Decimal::from(1_560_000_000i64),
        sbc: Some(Decimal::from(680_000_000i64)),
        strict_owner_earnings: Some(Decimal::from(880_000_000i64)),
        sbc_to_ocf_pct: Some(Decimal::new(425, 1)),
        buybacks: Some(Decimal::from(850_000_000i64)),
        cash_and_st: Some(Decimal::from(2_000_000_000i64)),
        total_debt: Some(Decimal::from(2_300_000_000i64)),
        net_debt: Some(Decimal::from(300_000_000i64)),
        equity: Decimal::from(2_500_000_000i64),
        diluted_shares: Decimal::from(216_000_000i64),
        ending_shares: Decimal::from(214_000_000i64),
        raw_sha256: "abc123".into(),
        provenance_json: "[]".into(),
    }];

    let mut snapshot = vec![
        make_universe_row(TestRowSpec {
            ticker: "ADSK",
            cik: "0000769397",
            sic: Some(7372),
            is_financial: false,
            roic: Some(exact_roic),
            gm: Some(Decimal::from(91)),
            fcf_yield: Some(Decimal::new(420, 2)),
            sbc_ocf: Some(Decimal::from(42)),
            share_3y: Some(Decimal::from(-2)),
            dist: Some(Decimal::from(12)),
            quality: Decimal::from(82),
        }),
        make_universe_row(TestRowSpec {
            ticker: "PTC",
            cik: "0000857005",
            sic: Some(7372),
            is_financial: false,
            roic: Some(Decimal::from(22)),
            gm: Some(Decimal::from(80)),
            fcf_yield: Some(Decimal::new(510, 2)),
            sbc_ocf: Some(Decimal::from(18)),
            share_3y: Some(Decimal::from(1)),
            dist: Some(Decimal::from(-5)),
            quality: Decimal::from(86),
        }),
        make_universe_row(TestRowSpec {
            ticker: "SNPS",
            cik: "0000883241",
            sic: Some(7372),
            is_financial: false,
            roic: Some(Decimal::from(25)),
            gm: Some(Decimal::from(79)),
            fcf_yield: Some(Decimal::new(310, 2)),
            sbc_ocf: Some(Decimal::from(24)),
            share_3y: Some(Decimal::from(0)),
            dist: Some(Decimal::from(20)),
            quality: Decimal::from(84),
        }),
        make_universe_row(TestRowSpec {
            ticker: "ADBE",
            cik: "0000796343",
            sic: Some(7372),
            is_financial: false,
            roic: Some(Decimal::from(35)),
            gm: Some(Decimal::from(88)),
            fcf_yield: Some(Decimal::new(480, 2)),
            sbc_ocf: Some(Decimal::from(19)),
            share_3y: Some(Decimal::from(-5)),
            dist: Some(Decimal::from(-8)),
            quality: Decimal::from(93),
        }),
        make_universe_row(TestRowSpec {
            ticker: "BAC",
            cik: "0000070858",
            sic: Some(6021),
            is_financial: true,
            roic: Some(Decimal::from(40)),
            gm: Some(Decimal::from(95)),
            fcf_yield: Some(Decimal::new(800, 2)),
            sbc_ocf: Some(Decimal::from(5)),
            share_3y: Some(Decimal::from(-3)),
            dist: Some(Decimal::from(-10)),
            quality: Decimal::from(0),
        }),
    ];

    // Scale-test 5,000 synthetic companies for <100ms query latency verification.
    for i in 0..5_000u32 {
        let t = format!("SYN{i:04}");
        let cik = format!("{:010}", 9_000_000 + i);
        snapshot.push(make_universe_row(TestRowSpec {
            ticker: &t,
            cik: &cik,
            sic: Some(3571),
            is_financial: false,
            roic: Some(Decimal::from(i % 20)),
            gm: Some(Decimal::from(50)),
            fcf_yield: Some(Decimal::new((i % 9) as i64 + 1, 0)),
            sbc_ocf: Some(Decimal::from(i % 30)),
            share_3y: Some(Decimal::from(0)),
            dist: Some(Decimal::from((i as i64 % 30) - 10)),
            quality: Decimal::from(i % 100),
        }));
    }

    let fresh_now_ms = store::now_ms();
    let fresh_mkt_ms = fresh_now_ms.saturating_sub(86_400_000);
    let fresh_date = crate::market::civil_iso_from_unix_secs((fresh_mkt_ms / 1000) as i64);
    let quote_times: HashMap<String, u64> = snapshot
        .iter()
        .take(5)
        .map(|r| (r.cik.clone(), fresh_mkt_ms))
        .collect();
    db.replace_sec_lake_data_with_quotes_and_watermarks(
        &companies,
        &annuals,
        &[],
        &snapshot,
        &quote_times,
        &[],
    )
    .unwrap();
    let fresh_prices: Vec<LakePriceDailyRow> = ["ADSK", "PTC", "SNPS", "ADBE", "BAC"]
        .into_iter()
        .map(|sym| LakePriceDailyRow {
            symbol: sym.into(),
            trade_date: fresh_date.clone(),
            price: Decimal::from(100),
            previous_close: None,
            currency: "USD".into(),
            exchange: "Nasdaq".into(),
            market_time_ms: Some(fresh_mkt_ms),
            fetched_at_ms: fresh_now_ms,
            source_url: "https://price.test".into(),
        })
        .collect();
    db.upsert_prices_and_update_snapshot(&fresh_prices, &[], &[])
        .unwrap();
    db.export_all_parquets(&paths).unwrap();

    let manifest = LakeDb::read_parquet_manifest(&paths).unwrap().unwrap();
    assert_eq!(manifest.files.len(), 4);
    assert!(!manifest.generation_dir.is_empty());
    for entry in &manifest.files {
        assert!(paths.lake_parquet_dir().join(&entry.rel_path).exists());
    }
    assert!(!paths.lake_parquet_dir().join("companies.parquet").exists());

    // Exact decimal parity via Parquet view
    let back_annuals = db.get_annual_rows("ADSK").unwrap();
    assert_eq!(back_annuals.len(), 1);
    assert_eq!(back_annuals[0].roic_pct, Some(exact_roic));
    assert_eq!(
        back_annuals[0].strict_owner_earnings,
        Some(Decimal::from(880_000_000i64))
    );

    // Exact screening boundary check: SQL rounds exact_roic (28.123456789012345...) to 10dp (...1234567890),
    // while exact threshold > exact_roic must NOT return ADSK!
    let slightly_above_adsk = Decimal::from_str("28.123456789012345678901235").unwrap();
    let exact_bound_hits = db
        .screen_universe(&UniverseFilter {
            min_roic_5y: Some(slightly_above_adsk),
            exclude_financials: true,
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert!(!exact_bound_hits.iter().any(|r| r.ticker == "ADSK"));
    assert!(exact_bound_hits.iter().any(|r| r.ticker == "ADBE"));

    // Screen excludes financials by default, respects filters, and runs <100ms on 5,005 rows
    let t0 = Instant::now();
    let screened = db
        .screen_universe(&UniverseFilter {
            min_roic_5y: Some(Decimal::from(20)),
            max_sbc_to_ocf: Some(Decimal::from(25)),
            exclude_financials: true,
            strike_zone_only: true,
            sort_by: UniverseSortBy::Roic5yAvg,
            sort_asc: false,
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    let elapsed = t0.elapsed();
    assert!(
        elapsed.as_millis() < 100,
        "screen took too long: {elapsed:?}"
    );
    assert!(!screened.iter().any(|r| r.ticker == "BAC"));
    assert_eq!(screened[0].ticker, "ADBE");
    assert!(screened.iter().any(|r| r.ticker == "PTC"));

    // Verify broad 5,000-row query timing and coherent Parquet manifest.
    let t5000 = Instant::now();
    let broad = db
        .screen_universe(&UniverseFilter {
            exclude_financials: true,
            limit: 5_000,
            ..Default::default()
        })
        .unwrap();
    let elapsed_5000 = t5000.elapsed();
    assert_eq!(broad.len(), 5_000);
    #[cfg(not(debug_assertions))]
    assert!(
        elapsed_5000.as_millis() < 100,
        "limit=5000 release query took too long: {elapsed_5000:?}"
    );
    #[cfg(debug_assertions)]
    let _ = elapsed_5000;

    let manifest = LakeDb::read_parquet_manifest(&paths).unwrap().unwrap();
    assert_eq!(manifest.files.len(), 4);
    for entry in &manifest.files {
        assert!(entry.bytes > 0, "empty manifest entry {}", entry.file);
        assert_eq!(entry.sha256.len(), 64);
    }
    let leftover_staging: Vec<_> = fs::read_dir(paths.lake_parquet_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".staging-"))
        .collect();
    assert!(leftover_staging.is_empty());

    // Summary counts
    let summary = db.universe_summary().unwrap();
    assert_eq!(summary.total_companies, 5_005);
    assert_eq!(summary.non_financial_companies, 5_004);
    assert_eq!(summary.parsed_financial_companies, 5_005);

    // Peer percentiles on SIC 7372
    let peers = db.query_peers("ADSK", 10).unwrap();
    assert_eq!(peers.target.roic_5y_avg_pct, Some(exact_roic));
    assert_eq!(peers.peer_count, 3); // PTC, SNPS, ADBE
    assert!(peers.sic_group.contains("7372"));
    // ADSK ROIC (28.12%) > PTC (22%) and SNPS (25%), < ADBE (35%) -> 2/3 = 66.67%
    assert_eq!(peers.roic_percentile, Some(Decimal::new(6667, 2)));

    // Watchlist refresh updates flags cleanly
    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "PTC".into(),
                name: "PTC Inc.".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000857005".into()),
                currency: "USD".into(),
                circle: "CAD".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(18),
                    multiple_high: Decimal::from(22),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(9),
                    strike_price_override: None,
                },
            }],
        },
    )
    .unwrap();
    db.refresh_watchlist_flags(&paths).unwrap();
    let ptc = db.query_peers("PTC", 5).unwrap().target;
    assert!(ptc.in_watchlist);
    assert_eq!(ptc.bucket_opt, Some(Bucket::Core));

    let t_broad = Instant::now();
    let broad_one = db
        .screen_universe(&UniverseFilter {
            exclude_financials: false,
            limit: 1,
            ..Default::default()
        })
        .unwrap();
    let broad_elapsed = t_broad.elapsed();
    assert_eq!(broad_one.len(), 1);
    assert!(
        broad_elapsed.as_millis() < 100,
        "broad query took too long: {broad_elapsed:?}"
    );

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn sec_replace_rollback_quote_safety_and_pool_clearing_work() {
    let paths = temp_paths("safety");
    let mut db = LakeDb::open(&paths).unwrap();
    let comp = vec![LakeCompanyRow {
        cik: "0000320193".into(),
        ticker: "AAPL".into(),
        name: "Apple Inc.".into(),
        exchange: "Nasdaq".into(),
        sic: Some(3571),
        sic_description: Some("Computers".into()),
        is_financial: false,
        is_active: true,
    }];
    let snap_row = UniverseRow {
        ticker: "AAPL".into(),
        cik: "0000320193".into(),
        name: "Apple Inc.".into(),
        exchange: "Nasdaq".into(),
        sic: Some(3571),
        sic_description: Some("Computers".into()),
        is_financial: false,
        latest_filing_end: Some("2025-12-31".into()),
        years_of_data: 6,
        quality_score: Decimal::from(92),
        in_price_pool: true,
        in_watchlist: false,
        bucket_opt: None,
        latest_price: Some(Decimal::from(100)),
        strike_price: Some(Decimal::from(110)),
        distance_to_strike_pct: Some(Decimal::from(-5)),
        strict_fcf_yield_pct: Some(Decimal::from(4)),
        roic_5y_avg_pct: Some(Decimal::from(30)),
        roic_5y_stddev_pct: Some(Decimal::new(15, 1)),
        gross_margin_5y_avg_pct: Some(Decimal::from(45)),
        gross_margin_5y_stddev_pct: Some(Decimal::new(8, 1)),
        share_change_3y_pct: Some(Decimal::from(-3)),
        sbc_to_ocf_pct: Some(Decimal::from(10)),
        net_debt_to_oe: Some(Decimal::new(-5, 1)),
        strict_owner_earnings: Some(Decimal::from(1_000_000_000)),
        warnings_count: 0,
        warnings_json: "[]".into(),
        raw_sha256: Some("sha_v1".into()),
    };
    db.replace_sec_lake_data_with_watermarks(&comp, &[], &[], &[snap_row], &[])
        .unwrap();

    // Empty batch must fail and leave AAPL untouched.
    assert!(
        db.replace_sec_lake_data_with_watermarks(&[], &[], &[], &[], &[])
            .is_err()
    );
    assert_eq!(db.universe_summary().unwrap().total_companies, 1);

    // Stale raw_sha256 quote update must NOT overwrite newer financials.
    db.upsert_prices_and_update_snapshot(
        &[LakePriceDailyRow {
            symbol: "AAPL".into(),
            trade_date: "2026-11-23".into(), // old bogus execution date
            price: Decimal::from(99),
            previous_close: None,
            currency: "USD".into(),
            exchange: "NMS".into(),
            market_time_ms: Some(1_795_208_402_000),
            fetched_at_ms: 1_795_413_110_691,
            source_url: "https://price.test".into(),
        }],
        &[QuoteSnapshotUpdate {
            cik: "0000320193".into(),
            expected_ticker: "AAPL".into(),
            expected_raw_sha256: Some("sha_stale".into()),
            expected_latest_filing_end: Some("2025-12-31".into()),
            expected_basis_period_end: None,
            quote_market_time_ms: Some(1_795_208_402_000),
            quote_fetched_at_ms: 1_795_413_110_691,
            latest_price: Some(Decimal::from(99)),
            strike_price: Some(Decimal::from(99)),
            distance_to_strike_pct: Some(Decimal::ZERO),
            strict_fcf_yield_pct: Some(Decimal::from(1)),
        }],
        &[],
    )
    .unwrap();
    let after_stale = db.query_peers("AAPL", 1).unwrap().target;
    assert_eq!(after_stale.latest_price, Some(Decimal::from(100)));

    // Re-upserting with true Nov 20 session date deletes the bogus Nov 23 row for same market_time_ms.
    db.upsert_prices_and_update_snapshot(
        &[LakePriceDailyRow {
            symbol: "AAPL".into(),
            trade_date: "2026-11-20".into(),
            price: Decimal::from(105),
            previous_close: None,
            currency: "USD".into(),
            exchange: "NMS".into(),
            market_time_ms: Some(1_795_208_402_000),
            fetched_at_ms: 1_795_413_110_691,
            source_url: "https://price.test".into(),
        }],
        &[],
        &[],
    )
    .unwrap();
    let bogus_cnt: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM prices_daily WHERE symbol = 'AAPL' AND trade_date = '2026-11-23'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bogus_cnt, 0);

    // Removing AAPL from price pool clears stale quote fields & strike_zone screening.
    db.sync_price_pool_flags(&HashSet::new()).unwrap();
    let dropped = db.query_peers("AAPL", 1).unwrap().target;
    assert!(!dropped.in_price_pool);
    assert!(dropped.latest_price.is_none());
    assert!(dropped.distance_to_strike_pct.is_none());
    assert!(dropped.strict_fcf_yield_pct.is_none());
    let strike_hits = db
        .screen_universe(&UniverseFilter {
            strike_zone_only: true,
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert!(strike_hits.is_empty());

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn duckdb_decimal_clamping_handles_normal_and_huge_values() {
    let normal = Decimal::from_str("1234567890123.123456789012345").unwrap();
    let rounded = duckdb_dec(normal, 10, 26).unwrap();
    assert_eq!(rounded.scale(), 10);

    let huge = Decimal::from_str("999999999999999999999999999").unwrap();
    assert!(duckdb_dec(huge, 10, 26).is_none());
    assert!(duckdb_dec(-huge, 10, 26).is_none());
}

#[test]
fn absent_ttm_and_annual_inputs_stay_null_in_parquet_and_migrate_legacy_db() {
    let paths = temp_paths("nullable-parquet");
    fs::create_dir_all(paths.lake_dir()).unwrap();
    fs::create_dir_all(paths.lake_parquet_dir()).unwrap();
    fs::create_dir_all(paths.lake_raw_sec_dir()).unwrap();

    // Seed a legacy DuckDB schema with old NOT NULL constraints and a fake AIT strict_oe row.
    {
        let conn = Connection::open(paths.lake_db_path()).unwrap();
        conn.execute_batch(
            "CREATE TABLE facts_annual (
                cik VARCHAR NOT NULL, ticker VARCHAR NOT NULL, fiscal_year INTEGER NOT NULL,
                label VARCHAR NOT NULL, period_end VARCHAR NOT NULL, filed VARCHAR,
                revenue DECIMAL(38,6) NOT NULL, gross_profit DECIMAL(38,6) NOT NULL,
                gross_margin_pct DECIMAL(38,10), ebit DECIMAL(38,6) NOT NULL,
                nopat DECIMAL(38,6) NOT NULL, invested_capital DECIMAL(38,6) NOT NULL,
                roic_pct DECIMAL(38,10), roic_note VARCHAR, roic_total_capital_pct DECIMAL(38,10),
                ocf DECIMAL(38,6) NOT NULL, capex DECIMAL(38,6) NOT NULL, fcf DECIMAL(38,6) NOT NULL,
                sbc DECIMAL(38,6) NOT NULL, strict_owner_earnings DECIMAL(38,6) NOT NULL,
                sbc_to_ocf_pct DECIMAL(38,10), buybacks DECIMAL(38,6) NOT NULL,
                cash_and_st DECIMAL(38,6) NOT NULL, total_debt DECIMAL(38,6) NOT NULL,
                net_debt DECIMAL(38,6) NOT NULL, equity DECIMAL(38,6) NOT NULL,
                diluted_shares DECIMAL(38,6) NOT NULL, ending_shares DECIMAL(38,6) NOT NULL,
                raw_sha256 VARCHAR NOT NULL, provenance_json VARCHAR NOT NULL,
                exact_decimals_json VARCHAR NOT NULL,
                PRIMARY KEY (cik, fiscal_year, period_end)
            );
            CREATE TABLE facts_ttm (
                cik VARCHAR PRIMARY KEY, ticker VARCHAR NOT NULL, label VARCHAR NOT NULL,
                period_end VARCHAR NOT NULL, revenue DECIMAL(38,6) NOT NULL,
                gross_profit DECIMAL(38,6) NOT NULL, gross_margin_pct DECIMAL(38,10),
                ebit DECIMAL(38,6) NOT NULL, nopat DECIMAL(38,6) NOT NULL,
                invested_capital DECIMAL(38,6) NOT NULL, roic_pct DECIMAL(38,10),
                roic_note VARCHAR, roic_total_capital_pct DECIMAL(38,10),
                ocf DECIMAL(38,6) NOT NULL, capex DECIMAL(38,6) NOT NULL, fcf DECIMAL(38,6) NOT NULL,
                sbc DECIMAL(38,6) NOT NULL, strict_owner_earnings DECIMAL(38,6) NOT NULL,
                sbc_to_ocf_pct DECIMAL(38,10), buybacks DECIMAL(38,6) NOT NULL,
                cash_and_st DECIMAL(38,6) NOT NULL, total_debt DECIMAL(38,6) NOT NULL,
                net_debt DECIMAL(38,6) NOT NULL, equity DECIMAL(38,6) NOT NULL,
                diluted_shares DECIMAL(38,6) NOT NULL, ytd_period_label VARCHAR NOT NULL,
                ytd_start VARCHAR NOT NULL, ytd_end VARCHAR NOT NULL,
                ytd_revenue DECIMAL(38,6) NOT NULL, ytd_ocf DECIMAL(38,6) NOT NULL,
                ytd_capex DECIMAL(38,6) NOT NULL, ytd_sbc DECIMAL(38,6) NOT NULL,
                ytd_buybacks DECIMAL(38,6) NOT NULL, raw_sha256 VARCHAR NOT NULL,
                provenance_json VARCHAR NOT NULL, exact_decimals_json VARCHAR NOT NULL
            );
            INSERT INTO facts_ttm VALUES (
                '0000109563', 'AIT', 'TTM (2026-09-30)', '2026-09-30', 5000, 1500, 30,
                600, 480, 1000, 48, NULL, 40, 450, 41, 408.96,
                0, 408.96, NULL, 0, 300, 282, -18, 1200, 38,
                '2026 Q1 YTD', '2026-07-01', '2026-09-30', 1200, 110, 10, 0, 0,
                'sha_old', '[{\"field\":\"ttm_sbc\",\"source_tag\":\"absent\"}]', '{\"dummy\":1}'
            );",
        )
        .unwrap();
    }

    let mut db = LakeDb::open(&paths).unwrap();
    assert!(db.has_missing_exact_decimals().unwrap());

    let companies = vec![
        LakeCompanyRow {
            cik: "0000109563".into(),
            ticker: "AIT".into(),
            name: "Applied Industrial".into(),
            exchange: "NYSE".into(),
            sic: Some(5080),
            sic_description: Some("Machinery".into()),
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0001575515".into(),
            ticker: "SFM".into(),
            name: "Sprouts".into(),
            exchange: "Nasdaq".into(),
            sic: Some(5411),
            sic_description: Some("Grocery".into()),
            is_financial: false,
            is_active: true,
        },
    ];
    let annuals = vec![LakeAnnualRow {
        cik: "0001575515".into(),
        ticker: "SFM".into(),
        fiscal_year: 2025,
        label: "FY2025".into(),
        period_end: "2025-12-28".into(),
        filed: Some("2026-02-20".into()),
        revenue: Decimal::from(8_000_000_000i64),
        gross_profit: Decimal::from(3_000_000_000i64),
        gross_margin_pct: Some(Decimal::new(375, 1)),
        ebit: Decimal::from(600_000_000i64),
        nopat: Some(Decimal::from(450_000_000i64)),
        invested_capital: Some(Decimal::from(1_000_000_000i64)),
        roic_pct: None,
        roic_note: Some("total_debt_unavailable".into()),
        roic_total_capital_pct: None,
        ocf: Decimal::from(700_000_000i64),
        capex: Decimal::from(200_000_000i64),
        fcf: Decimal::from(500_000_000i64),
        sbc: Some(Decimal::from(25_000_000i64)),
        strict_owner_earnings: Some(Decimal::from(475_000_000i64)),
        sbc_to_ocf_pct: Some(Decimal::new(357, 2)),
        buybacks: Some(Decimal::from(200_000_000i64)),
        cash_and_st: None,
        total_debt: None,
        net_debt: None,
        equity: Decimal::from(1_228_659_000i64),
        diluted_shares: Decimal::from(100_000_000i64),
        ending_shares: Decimal::from(100_000_000i64),
        raw_sha256: "sfm_sha".into(),
        provenance_json: "[{\"field\":\"cash_and_st\",\"source_tag\":\"absent\",\"period_end\":\"2025-12-28\"},{\"field\":\"total_debt\",\"source_tag\":\"absent\",\"filed\":null,\"period_end\":\"2025-12-28\",\"note\":\"absent_in_xbrl_assumed_zero\"}]".into(),
    }];
    let ttms = vec![
        LakeTtmRow {
            cik: "0000109563".into(),
            ticker: "AIT".into(),
            label: "TTM (2026-09-30)".into(),
            period_end: "2026-09-30".into(),
            revenue: Decimal::from(4_600_000_000i64),
            gross_profit: Decimal::from(1_400_000_000i64),
            gross_margin_pct: Some(Decimal::from(30)),
            ebit: Decimal::from(500_000_000i64),
            nopat: Some(Decimal::from(380_000_000i64)),
            invested_capital: Some(Decimal::from(1_500_000_000i64)),
            roic_pct: Some(Decimal::from(25)),
            roic_note: None,
            roic_total_capital_pct: Some(Decimal::from(24)),
            ocf: Decimal::from(450_000_000i64),
            capex: Decimal::from(41_040_000i64),
            fcf: Decimal::from(408_960_000i64),
            sbc: None,
            strict_owner_earnings: None,
            sbc_to_ocf_pct: None,
            buybacks: None,
            cash_and_st: Some(Decimal::from(400_000_000i64)),
            total_debt: Some(Decimal::from(282_300_000i64)),
            net_debt: Some(Decimal::from(-117_700_000i64)),
            equity: Decimal::from(1_600_000_000i64),
            diluted_shares: Decimal::from(38_000_000i64),
            ytd_period_label: "2026 Q1 YTD".into(),
            ytd_start: "2026-07-01".into(),
            ytd_end: "2026-09-30".into(),
            ytd_revenue: Some(Decimal::from(1_200_000_000i64)),
            ytd_ocf: Some(Decimal::from(110_000_000i64)),
            ytd_capex: Some(Decimal::from(10_000_000i64)),
            ytd_sbc: Some(Decimal::from(15_700_000i64)),
            ytd_buybacks: None,
            latest_quarter_label: None,
            latest_quarter_ocf: None,
            latest_quarter_capex: None,
            raw_sha256: "ait_sha".into(),
            provenance_json: "[{\"field\":\"ttm_sbc\",\"source_tag\":\"absent\"},{\"field\":\"ttm_buybacks\",\"source_tag\":\"absent\"},{\"field\":\"ytd_buybacks\",\"source_tag\":\"absent\"}]".into(),
        },
        LakeTtmRow {
            cik: "0001575515".into(),
            ticker: "SFM".into(),
            label: "TTM (2026-09-27)".into(),
            period_end: "2026-09-27".into(),
            revenue: Decimal::from(8_500_000_000i64),
            gross_profit: Decimal::from(3_200_000_000i64),
            gross_margin_pct: Some(Decimal::from(37)),
            ebit: Decimal::from(650_000_000i64),
            nopat: Some(Decimal::from(490_000_000i64)),
            invested_capital: None,
            roic_pct: None,
            roic_note: Some("total_debt_unavailable".into()),
            roic_total_capital_pct: None,
            ocf: Decimal::from(720_000_000i64),
            capex: Decimal::from(210_000_000i64),
            fcf: Decimal::from(510_000_000i64),
            sbc: Some(Decimal::from(26_000_000i64)),
            strict_owner_earnings: Some(Decimal::from(484_000_000i64)),
            sbc_to_ocf_pct: Some(Decimal::new(361, 2)),
            buybacks: Some(Decimal::from(210_000_000i64)),
            cash_and_st: None,
            total_debt: None,
            net_debt: None,
            equity: Decimal::from(1_300_000_000i64),
            diluted_shares: Decimal::from(98_000_000i64),
            ytd_period_label: "2026 Q3 YTD".into(),
            ytd_start: "2025-12-29".into(),
            ytd_end: "2026-09-27".into(),
            ytd_revenue: Some(Decimal::from(6_400_000_000i64)),
            ytd_ocf: Some(Decimal::from(540_000_000i64)),
            ytd_capex: Some(Decimal::from(150_000_000i64)),
            ytd_sbc: Some(Decimal::from(19_000_000i64)),
            ytd_buybacks: Some(Decimal::from(160_000_000i64)),
            latest_quarter_label: None,
            latest_quarter_ocf: None,
            latest_quarter_capex: None,
            raw_sha256: "sfm_sha".into(),
            provenance_json: "[{\"field\":\"ttm_cash_and_st\",\"source_tag\":\"absent\",\"period_end\":\"2026-09-27\"},{\"field\":\"ttm_total_debt\",\"source_tag\":\"absent\",\"period_end\":\"2026-09-27\"},{\"field\":\"ytd_buybacks\",\"source_tag\":\"us-gaap:PaymentsForRepurchaseOfCommonStock\",\"period_end\":\"2026-09-27\"}]"
                .into(),
        },
    ];
    let snap = vec![
        make_universe_row(TestRowSpec {
            ticker: "AIT",
            cik: "0000109563",
            sic: Some(5080),
            is_financial: false,
            roic: Some(Decimal::from(20)),
            gm: Some(Decimal::from(30)),
            fcf_yield: None,
            sbc_ocf: None,
            share_3y: Some(Decimal::ZERO),
            dist: None,
            quality: Decimal::from(60),
        }),
        make_universe_row(TestRowSpec {
            ticker: "SFM",
            cik: "0001575515",
            sic: Some(5411),
            is_financial: false,
            roic: None,
            gm: Some(Decimal::from(37)),
            fcf_yield: Some(Decimal::from(5)),
            sbc_ocf: Some(Decimal::from(4)),
            share_3y: Some(Decimal::from(-4)),
            dist: Some(Decimal::from(10)),
            quality: Decimal::from(70),
        }),
    ];
    let now_ms = store::now_ms();
    let quote_times = HashMap::from([
        ("0000109563".to_owned(), now_ms),
        ("0001575515".to_owned(), now_ms),
    ]);
    let wms = vec![SyncWatermark {
        source_key: WM_SEC_EXTRACTOR_VERSION.to_owned(),
        cursor: Some(SEC_LAKE_EXTRACTOR_VERSION.to_owned()),
        etag: None,
        last_modified: None,
        synced_at_ms: now_ms,
    }];
    db.replace_sec_lake_data_with_quotes_and_watermarks(
        &companies,
        &annuals,
        &ttms,
        &snap,
        &quote_times,
        &wms,
    )
    .unwrap();
    db.export_all_parquets(&paths).unwrap();
    assert!(!db.has_missing_exact_decimals().unwrap());

    db.write_watermark(&SyncWatermark {
        source_key: WM_SEC_EXTRACTOR_VERSION.to_owned(),
        cursor: Some("1".to_owned()),
        etag: None,
        last_modified: None,
        synced_at_ms: now_ms,
    })
    .unwrap();
    assert!(db.has_missing_exact_decimals().unwrap());

    let manifest = LakeDb::read_parquet_manifest(&paths).unwrap().unwrap();
    let ttm_entry = manifest
        .files
        .iter()
        .find(|f| f.file == "facts_ttm.parquet")
        .unwrap();
    let ann_entry = manifest
        .files
        .iter()
        .find(|f| f.file == "facts_annual.parquet")
        .unwrap();
    let ttm_pq = paths.lake_parquet_dir().join(&ttm_entry.rel_path);
    let (ait_oe_is_null, ait_sbc_is_null, ait_buybacks_is_null, ait_ytd_bb_is_null, ait_ytd_sbc, ait_json): (
        bool,
        bool,
        bool,
        bool,
        Option<Decimal>,
        String,
    ) = db
        .conn
        .query_row(
            &format!(
                "SELECT strict_owner_earnings IS NULL, sbc IS NULL, buybacks IS NULL, ytd_buybacks IS NULL, ytd_sbc, exact_decimals_json
                 FROM read_parquet('{}') WHERE ticker = 'AIT'",
                escape_sql_literal(&ttm_pq.to_string_lossy())
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    assert!(ait_oe_is_null && ait_sbc_is_null && ait_buybacks_is_null && ait_ytd_bb_is_null);
    assert_eq!(ait_ytd_sbc, Some(Decimal::from(15_700_000i64)));
    assert!(ait_json.contains("\"strict_owner_earnings\":null"));
    assert!(ait_json.contains("\"buybacks\":null"));
    assert!(ait_json.contains("\"ytd_buybacks\":null"));
    assert!(ait_json.contains("\"ytd_sbc\":\"15700000\""));

    let (sfm_cash_null, sfm_debt_null, sfm_nd_null, sfm_ic_null, sfm_json): (
        bool,
        bool,
        bool,
        bool,
        String,
    ) = db
        .conn
        .query_row(
            &format!(
                "SELECT cash_and_st IS NULL, total_debt IS NULL, net_debt IS NULL, invested_capital IS NULL, exact_decimals_json
                 FROM read_parquet('{}') WHERE ticker = 'SFM'",
                escape_sql_literal(&ttm_pq.to_string_lossy())
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert!(sfm_cash_null && sfm_debt_null && sfm_nd_null && sfm_ic_null);
    assert!(sfm_json.contains("\"cash_and_st\":null"));
    assert!(sfm_json.contains("\"total_debt\":null"));
    assert!(sfm_json.contains("\"net_debt\":null"));
    assert!(sfm_json.contains("\"invested_capital\":null"));

    let ann_pq = paths.lake_parquet_dir().join(&ann_entry.rel_path);
    let (ann_cash_null, ann_debt_null, ann_nd_null, ann_ic_null): (bool, bool, bool, bool) = db
        .conn
        .query_row(
            &format!(
                "SELECT cash_and_st IS NULL, total_debt IS NULL, net_debt IS NULL, invested_capital IS NULL
                 FROM read_parquet('{}') WHERE ticker = 'SFM' AND fiscal_year = 2025",
                escape_sql_literal(&ann_pq.to_string_lossy())
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert!(ann_cash_null && ann_debt_null && ann_nd_null && ann_ic_null);
    let sfm_annuals = db.get_annual_rows("SFM").unwrap();
    assert_eq!(sfm_annuals.len(), 1);
    assert_eq!(sfm_annuals[0].cash_and_st, None);
    let sfm_sql_cash_null: bool = db
        .conn
        .query_row(
            "SELECT cash_and_st IS NULL FROM facts_ttm WHERE ticker = 'SFM'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(sfm_sql_cash_null);

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn screen_universe_handles_large_tie_groups_and_reconciles_legacy_prices_daily() {
    let paths = temp_paths("ties-and-prices");
    let mut db = LakeDb::open(&paths).unwrap();

    let mut companies = Vec::new();
    let mut snapshot = Vec::new();
    // 150 rows sharing the exact same primary quality_score = 88 -> exceeds old +64 cutoff!
    for i in 0..150u32 {
        let cik = format!("{:010}", 5_000_000 + i);
        let ticker = format!("TIE{i:03}");
        companies.push(LakeCompanyRow {
            cik: cik.clone(),
            ticker: ticker.clone(),
            name: ticker.clone(),
            exchange: "Nasdaq".into(),
            sic: Some(7372),
            sic_description: None,
            is_financial: false,
            is_active: true,
        });
        // Vary ticker / 11th decimal ROIC so ties resolve deterministically without cutoff loss.
        snapshot.push(make_universe_row(TestRowSpec {
            ticker: &ticker,
            cik: &cik,
            sic: Some(7372),
            is_financial: false,
            roic: Some(Decimal::from_str(&format!("25.1234567890{i:03}")).unwrap()),
            gm: Some(Decimal::from(60)),
            fcf_yield: Some(Decimal::from(5)),
            sbc_ocf: Some(Decimal::from(5)),
            share_3y: Some(Decimal::ZERO),
            dist: Some(Decimal::ZERO),
            quality: Decimal::from(88),
        }));
    }
    // Reverse order on primary tie key via QualityScore DESC (quality_score equal, ticker ASC):
    // Also test Roic5yAvg DESC where all 150 tie to 10dp (`25.1234567890`)!
    db.replace_sec_lake_data_with_watermarks(&companies, &[], &[], &snapshot, &[])
        .unwrap();

    let top_roic = db
        .screen_universe(&UniverseFilter {
            sort_by: UniverseSortBy::Roic5yAvg,
            sort_asc: false,
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(top_roic.len(), 10);
    // Since SQL stores DECIMAL(38,10), all 150 rows tie in SQL at 25.1234567890;
    // exact 28-digit ROIC sorting must select TIE149 down to TIE140!
    assert_eq!(top_roic[0].ticker, "TIE149");
    assert_eq!(top_roic[9].ticker, "TIE140");

    // Seed legacy bogus '2026-11-23' rows for a former-pool ticker OLDPOOL (never re-fetched)
    // plus TIE000, whose market_time_ms is actually Nov 20 ET (1795208402000).
    db.conn
        .execute_batch(
            "INSERT INTO prices_daily VALUES
                ('OLDPOOL', '2026-11-23', 42.0, NULL, 'USD', 'NYSE', 1795208402000, 1795413110691, 'https://p'),
                ('TIE000', '2026-11-23', 100.0, NULL, 'USD', 'NMS', 1795208402000, 1795413110691, 'https://p');",
        )
        .unwrap();
    drop(db);

    // Re-opening LakeDb reconciles ALL legacy prices_daily trade dates across the whole table.
    let mut db = LakeDb::open(&paths).unwrap();
    let remaining_bogus: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM prices_daily WHERE trade_date = '2026-11-23'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining_bogus, 0);
    let oldpool_fixed: String = db
        .conn
        .query_row(
            "SELECT trade_date FROM prices_daily WHERE symbol = 'OLDPOOL'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(oldpool_fixed, "2026-11-20");

    // Monotonic timestamp guard: an older quote must NOT overwrite newer prices_daily or universe_snapshot.
    db.upsert_prices_and_update_snapshot(
        &[LakePriceDailyRow {
            symbol: "TIE000".into(),
            trade_date: "2026-11-19".into(),
            price: Decimal::from(11),
            previous_close: None,
            currency: "USD".into(),
            exchange: "NMS".into(),
            market_time_ms: Some(1_795_122_000_000), // older than 1_795_208_402_000
            fetched_at_ms: 1_795_413_110_692,
            source_url: "https://stale.test".into(),
        }],
        &[QuoteSnapshotUpdate {
            cik: "0005000000".into(),
            expected_ticker: "TIE000".into(),
            expected_raw_sha256: Some("deadbeef".into()),
            expected_latest_filing_end: Some("2025-12-31".into()),
            expected_basis_period_end: None,
            quote_market_time_ms: Some(1_795_122_000_000),
            quote_fetched_at_ms: 1_795_413_110_692,
            latest_price: Some(Decimal::from(11)),
            strike_price: Some(Decimal::from(150)),
            distance_to_strike_pct: Some(Decimal::from(-92)),
            strict_fcf_yield_pct: Some(Decimal::from(10)),
        }],
        &[],
    )
    .unwrap();
    let snap_tie0 = db.query_peers("TIE000", 1).unwrap().target;
    assert_eq!(snap_tie0.latest_price, Some(Decimal::from(100)));

    // Also test same trade_date stale overwrite rejection.
    db.upsert_prices_and_update_snapshot(
        &[LakePriceDailyRow {
            symbol: "OLDPOOL".into(),
            trade_date: "2026-11-20".into(),
            price: Decimal::from(5),
            previous_close: None,
            currency: "USD".into(),
            exchange: "NYSE".into(),
            market_time_ms: Some(1_795_200_000_000),
            fetched_at_ms: 1_795_413_000_000,
            source_url: "https://stale.test".into(),
        }],
        &[],
        &[],
    )
    .unwrap();
    let oldpool_price: Decimal = db
        .conn
        .query_row(
            "SELECT price FROM prices_daily WHERE symbol = 'OLDPOOL' AND trade_date = '2026-11-20'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(oldpool_price, Decimal::from(42));

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn replace_sec_preserves_previously_parsed_facts_on_replacement_parse_failure() {
    let paths = temp_paths("preserve-failed-issuer");
    let mut db = LakeDb::open(&paths).unwrap();

    let companies_v1 = vec![
        LakeCompanyRow {
            cik: "0000111111".into(),
            ticker: "KEEP".into(),
            name: "Keep Corp".into(),
            exchange: "NYSE".into(),
            sic: Some(3571),
            sic_description: Some("Tech".into()),
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0000222222".into(),
            ticker: "UPDT".into(),
            name: "Update Corp".into(),
            exchange: "Nasdaq".into(),
            sic: Some(7372),
            sic_description: Some("Software".into()),
            is_financial: false,
            is_active: true,
        },
    ];
    let keep_annual = LakeAnnualRow {
        cik: "0000111111".into(),
        ticker: "KEEP".into(),
        fiscal_year: 2025,
        label: "FY2025".into(),
        period_end: "2025-12-31".into(),
        filed: Some("2026-02-20".into()),
        revenue: Decimal::from(1_000_000_000i64),
        gross_profit: Decimal::from(400_000_000i64),
        gross_margin_pct: Some(Decimal::from(40)),
        ebit: Decimal::from(200_000_000i64),
        nopat: Some(Decimal::from(150_000_000i64)),
        invested_capital: Some(Decimal::from(600_000_000i64)),
        roic_pct: Some(Decimal::from(25)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(24)),
        ocf: Decimal::from(220_000_000i64),
        capex: Decimal::from(40_000_000i64),
        fcf: Decimal::from(180_000_000i64),
        sbc: Some(Decimal::from(10_000_000i64)),
        strict_owner_earnings: Some(Decimal::from(170_000_000i64)),
        sbc_to_ocf_pct: Some(Decimal::new(455, 2)),
        buybacks: Some(Decimal::from(50_000_000i64)),
        cash_and_st: Some(Decimal::from(200_000_000i64)),
        total_debt: Some(Decimal::from(100_000_000i64)),
        net_debt: Some(Decimal::from(-100_000_000i64)),
        equity: Decimal::from(700_000_000i64),
        diluted_shares: Decimal::from(50_000_000i64),
        ending_shares: Decimal::from(50_000_000i64),
        raw_sha256: "keep_sha".into(),
        provenance_json: "[]".into(),
    };
    let mut keep_snap = make_universe_row(TestRowSpec {
        ticker: "KEEP",
        cik: "0000111111",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(25)),
        gm: Some(Decimal::from(40)),
        fcf_yield: Some(Decimal::from(4)),
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-2)),
        quality: Decimal::from(80),
    });
    keep_snap.raw_sha256 = Some("keep_sha".into());
    let updt_snap_v1 = make_universe_row(TestRowSpec {
        ticker: "UPDT",
        cik: "0000222222",
        sic: Some(7372),
        is_financial: false,
        roic: Some(Decimal::from(22)),
        gm: Some(Decimal::from(50)),
        fcf_yield: None,
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: None,
        quality: Decimal::from(75),
    });
    db.replace_sec_lake_data_with_watermarks(
        &companies_v1,
        &[keep_annual],
        &[],
        &[keep_snap, updt_snap_v1],
        &[],
    )
    .unwrap();

    let (parsed_ciks, classified_ciks) = db.load_parsed_and_classified_ciks().unwrap();
    assert!(parsed_ciks.contains("0000111111"));
    assert!(classified_ciks.contains("0000111111"));

    // Second sync: KEEP failed/skipped parsing (`years_of_data = 0, raw_sha256 = None`)
    // while gaining watchlist metadata and losing price-pool eligibility; UPDT succeeded with higher quality score.
    let mut keep_failed = make_universe_row(TestRowSpec {
        ticker: "KEEP",
        cik: "0000111111",
        sic: Some(3571),
        is_financial: false,
        roic: None,
        gm: None,
        fcf_yield: None,
        sbc_ocf: None,
        share_3y: None,
        dist: None,
        quality: Decimal::ZERO,
    });
    keep_failed.years_of_data = 0;
    keep_failed.raw_sha256 = None;
    keep_failed.in_price_pool = false;
    keep_failed.in_watchlist = true;
    keep_failed.bucket_opt = Some(Bucket::Core);
    let updt_snap_v2 = make_universe_row(TestRowSpec {
        ticker: "UPDT",
        cik: "0000222222",
        sic: Some(7372),
        is_financial: false,
        roic: Some(Decimal::from(28)),
        gm: Some(Decimal::from(55)),
        fcf_yield: None,
        sbc_ocf: Some(Decimal::from(4)),
        share_3y: Some(Decimal::ZERO),
        dist: None,
        quality: Decimal::from(95),
    });
    db.replace_sec_lake_data_with_watermarks(
        &companies_v1,
        &[],
        &[],
        &[keep_failed, updt_snap_v2],
        &[],
    )
    .unwrap();

    let keep_after = db.query_peers("KEEP", 1).unwrap().target;
    assert_eq!(keep_after.years_of_data, 6);
    assert_eq!(keep_after.raw_sha256.as_deref(), Some("keep_sha"));
    assert!(keep_after.in_watchlist);
    assert!(!keep_after.in_price_pool);
    assert!(keep_after.latest_price.is_none());
    assert!(keep_after.distance_to_strike_pct.is_none());
    assert!(keep_after.strict_fcf_yield_pct.is_none());
    assert_eq!(keep_after.bucket_opt, Some(Bucket::Core));
    assert_eq!(db.get_annual_rows("KEEP").unwrap().len(), 1);
    assert_eq!(
        db.query_peers("UPDT", 1).unwrap().target.quality_score,
        Decimal::from(95)
    );

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn parquet_generations_are_immutable_and_orphaned_staging_does_not_corrupt_views() {
    let paths = temp_paths("parquet-gen-immutable");
    let mut db = LakeDb::open(&paths).unwrap();
    let comp = vec![LakeCompanyRow {
        cik: "0000320193".into(),
        ticker: "AAPL".into(),
        name: "Apple Inc.".into(),
        exchange: "Nasdaq".into(),
        sic: Some(3571),
        sic_description: Some("Tech".into()),
        is_financial: false,
        is_active: true,
    }];
    let snap = vec![make_universe_row(TestRowSpec {
        ticker: "AAPL",
        cik: "0000320193",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(35)),
        gm: Some(Decimal::from(45)),
        fcf_yield: None,
        sbc_ocf: Some(Decimal::from(8)),
        share_3y: Some(Decimal::from(-3)),
        dist: None,
        quality: Decimal::from(92),
    })];
    db.replace_sec_lake_data_with_watermarks(&comp, &[], &[], &snap, &[])
        .unwrap();

    db.export_all_parquets(&paths).unwrap();
    let m1 = LakeDb::read_parquet_manifest(&paths).unwrap().unwrap();
    db.export_all_parquets(&paths).unwrap();
    let m2 = LakeDb::read_parquet_manifest(&paths).unwrap().unwrap();
    db.export_all_parquets(&paths).unwrap();
    let m3 = LakeDb::read_parquet_manifest(&paths).unwrap().unwrap();
    assert_ne!(m1.generation_dir, m2.generation_dir);
    assert_ne!(m2.generation_dir, m3.generation_dir);
    assert!(!paths.lake_parquet_dir().join(&m1.generation_dir).exists());
    assert!(paths.lake_parquet_dir().join(&m2.generation_dir).exists());
    assert!(paths.lake_parquet_dir().join(&m3.generation_dir).exists());

    // Plant orphaned staging & unreferenced gen dirs; active manifest & views stay intact.
    let crash_staging = paths.lake_parquet_dir().join(".staging-crash");
    fs::create_dir_all(&crash_staging).unwrap();
    fs::write(crash_staging.join("companies.parquet"), b"not parquet").unwrap();
    drop(db);

    let reopened = LakeDb::open(&paths).unwrap();
    let active = LakeDb::read_parquet_manifest(&paths).unwrap().unwrap();
    assert_eq!(active.generation_dir, m3.generation_dir);
    let cnt: i64 = reopened
        .conn
        .query_row("SELECT COUNT(*) FROM v_companies", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cnt, 1);

    drop(reopened);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

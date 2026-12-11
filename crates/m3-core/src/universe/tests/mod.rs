mod gc_and_migration_tests;
mod staging_and_regressions;

use super::*;
use std::io::Write;
use zip::{ZipWriter, write::SimpleFileOptions};

#[test]
fn canonical_tickers_dedup_filters_exchanges_and_avoids_warrants_and_preferreds() {
    let json = serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": [
            [320193, "Apple Inc.", "AAPL", "Nasdaq"],
            [320193, "Apple Inc.", "AAPL-WT", "Nasdaq"],
            [320193, "Apple Inc.", "AAPL-WTA", "Nasdaq"],
            [320193, "Apple Inc.", "AAPL.WS", "NYSE"],
            [1652044, "Alphabet Inc.", "GOOG", "Nasdaq"],
            [1652044, "Alphabet Inc.", "GOOGL", "Nasdaq"],
            [1166691, "COMCAST CORP", "CMCSA", "Nasdaq"],
            [1166691, "COMCAST CORP", "CCZ", "NYSE"],
            [936340, "DTE ENERGY CO", "DTE", "NYSE"],
            [936340, "DTE ENERGY CO", "DTB", "NYSE"],
            [936340, "DTE ENERGY CO", "DTW", "NYSE"],
            [19617, "JPMORGAN CHASE & CO", "JPM", "NYSE"],
            [19617, "JPMORGAN CHASE & CO", "JPM-PC", "NYSE"],
            [19617, "JPMORGAN CHASE & CO", "AMJB", "NYSE"],
            [70858, "BANK OF AMERICA CORP", "BAC-PB", "NYSE"],
            [70858, "BANK OF AMERICA CORP", "BAC", "NYSE"],
            [12345, "ACME SPAC INC", "ACMEW", "Nasdaq"],
            [12345, "ACME SPAC INC", "ACME", "Nasdaq"],
            [555555, "TRITON PREF ONLY", "TRTN-PA", "NYSE"],
            [99999, "OTC Penny Co", "OTCP", "OTC"],
            [88888, "Null Ex Co", "NULX", null]
        ]
    });
    let bytes = serde_json::to_vec(&json).unwrap();
    let mut wl_pref = HashMap::new();
    wl_pref.insert("0001652044".to_owned(), "GOOGL".to_owned());

    let listed = parse_canonical_tickers_exchange(&bytes, &wl_pref).unwrap();
    let map: HashMap<String, ListedCompany> =
        listed.into_iter().map(|c| (c.cik.clone(), c)).collect();

    assert_eq!(map.len(), 8);
    assert_eq!(map["0000320193"].ticker, "AAPL");
    assert!(!map["0000320193"].is_non_common_listing);
    assert_eq!(map["0001652044"].ticker, "GOOGL");
    assert_eq!(map["0001166691"].ticker, "CMCSA");
    assert_eq!(map["0000936340"].ticker, "DTE");
    assert_eq!(map["0000019617"].ticker, "JPM");
    assert_eq!(map["0000070858"].ticker, "BAC");
    assert_eq!(map["0000012345"].ticker, "ACME");
    assert_eq!(map["0000555555"].ticker, "TRTN-PA");
    assert!(map["0000555555"].is_non_common_listing);
    assert!(!map.contains_key("0000099999"));
    assert!(!map.contains_key("0000088888"));
}

#[test]
fn financial_sic_tagging_and_submission_sic_parsing_work() {
    assert!(!is_financial_sic(None));
    assert!(!is_financial_sic(Some(5999)));
    assert!(is_financial_sic(Some(6000)));
    assert!(is_financial_sic(Some(6021)));
    assert!(is_financial_sic(Some(6799)));
    assert!(!is_financial_sic(Some(6800)));
    assert!(!is_financial_sic(Some(7372)));

    let sub_str = serde_json::json!({
        "cik": "0000070858",
        "sic": "6021",
        "sicDescription": "National Commercial Banks",
        "filings": { "recent": { "form": ["10-K"] } }
    });
    let info = parse_submission_sic_bytes(&serde_json::to_vec(&sub_str).unwrap()).unwrap();
    assert_eq!(info.sic, Some(6021));
    assert_eq!(
        info.sic_description.as_deref(),
        Some("National Commercial Banks")
    );
    assert!(is_financial_sic(info.sic));

    let sub_empty = serde_json::json!({ "sic": "", "sicDescription": "" });
    assert!(parse_submission_sic_bytes(&serde_json::to_vec(&sub_empty).unwrap()).is_none());
}

pub(super) fn sample_companyfacts_json_years(
    cik: u64,
    rev_base: i64,
    years: usize,
    include_optional_tags: bool,
) -> Vec<u8> {
    let all_years = [2020_i64, 2021, 2022, 2023, 2024];
    let selected = &all_years[all_years.len() - years..];

    let dur = |y: i64, val: i64| {
        serde_json::json!({
            "start": format!("{y}-01-01"),
            "end": format!("{y}-12-31"),
            "val": val,
            "form": "10-K",
            "filed": format!("{}-02-10", y + 1),
        })
    };
    let inst = |y: i64, val: i64| {
        serde_json::json!({
            "end": format!("{y}-12-31"),
            "val": val,
            "form": "10-K",
            "filed": format!("{}-02-10", y + 1),
        })
    };

    let mut us_gaap = serde_json::Map::new();
    us_gaap.insert(
        "Revenues".to_owned(),
        serde_json::json!({ "units": { "USD": selected.iter().enumerate().map(|(i, &y)| dur(y, rev_base + (i as i64) * 100)).collect::<Vec<_>>() } }),
    );
    us_gaap.insert(
        "GrossProfit".to_owned(),
        serde_json::json!({ "units": { "USD": selected.iter().enumerate().map(|(i, &y)| dur(y, 630 + (i as i64) * 70)).collect::<Vec<_>>() } }),
    );
    us_gaap.insert(
        "OperatingIncomeLoss".to_owned(),
        serde_json::json!({ "units": { "USD": selected.iter().enumerate().map(|(i, &y)| dur(y, 270 + (i as i64) * 30)).collect::<Vec<_>>() } }),
    );
    us_gaap.insert(
        "NetCashProvidedByUsedInOperatingActivities".to_owned(),
        serde_json::json!({ "units": { "USD": selected.iter().enumerate().map(|(i, &y)| dur(y, 290 + (i as i64) * 30)).collect::<Vec<_>>() } }),
    );
    us_gaap.insert(
        "PaymentsToAcquirePropertyPlantAndEquipment".to_owned(),
        serde_json::json!({ "units": { "USD": selected.iter().map(|&y| dur(y, 40)).collect::<Vec<_>>() } }),
    );
    us_gaap.insert(
        "CashCashEquivalentsAndShortTermInvestments".to_owned(),
        serde_json::json!({ "units": { "USD": selected.iter().enumerate().map(|(i, &y)| inst(y, 150 + (i as i64) * 50)).collect::<Vec<_>>() } }),
    );
    us_gaap.insert(
        "StockholdersEquity".to_owned(),
        serde_json::json!({ "units": { "USD": selected.iter().enumerate().map(|(i, &y)| inst(y, 950 + (i as i64) * 50)).collect::<Vec<_>>() } }),
    );
    us_gaap.insert(
        "WeightedAverageNumberOfDilutedSharesOutstanding".to_owned(),
        serde_json::json!({ "units": { "shares": selected.iter().enumerate().map(|(i, &y)| dur(y, 102 - (i as i64) * 2)).collect::<Vec<_>>() } }),
    );

    if include_optional_tags {
        us_gaap.insert(
            "IncomeTaxExpenseBenefit".to_owned(),
            serde_json::json!({ "units": { "USD": selected.iter().enumerate().map(|(i, &y)| dur(y, 54 + (i as i64) * 6)).collect::<Vec<_>>() } }),
        );
        us_gaap.insert(
            "ShareBasedCompensation".to_owned(),
            serde_json::json!({ "units": { "USD": selected.iter().map(|&y| dur(y, 20)).collect::<Vec<_>>() } }),
        );
        us_gaap.insert(
            "LongTermDebtNoncurrent".to_owned(),
            serde_json::json!({ "units": { "USD": selected.iter().map(|&y| inst(y, 100)).collect::<Vec<_>>() } }),
        );
    }

    let val = serde_json::json!({
        "cik": cik,
        "entityName": "Sample Compounder Inc.",
        "facts": {
            "us-gaap": serde_json::Value::Object(us_gaap),
        }
    });
    serde_json::to_vec(&val).unwrap()
}

pub(super) fn sample_companyfacts_json(cik: u64, rev_base: i64) -> Vec<u8> {
    sample_companyfacts_json_years(cik, rev_base, 5, true)
}

pub(super) fn make_test_zip_bytes(entry_name: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let cursor = std::io::Cursor::new(&mut out);
        let mut zw = ZipWriter::new(cursor);
        zw.start_file(entry_name, SimpleFileOptions::default())
            .unwrap();
        zw.write_all(payload).unwrap();
        zw.finish().unwrap();
    }
    out
}

pub(super) fn minimal_valid_tickers_exchange_bytes(cik: u64, ticker: &str, name: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": [[cik, name, ticker, "Nasdaq"]]
    }))
    .unwrap()
}

pub(super) fn seed_valid_sec_gen_dir(gen_dir: &Path, label: &str) {
    fs::create_dir_all(gen_dir).unwrap();
    fs::write(
        gen_dir.join(COMPANYFACTS_ZIP_FILE),
        make_test_zip_bytes("CIK0000320193.json", label.as_bytes()),
    )
    .unwrap();
    fs::write(
        gen_dir.join(TICKERS_EXCHANGE_FILE),
        minimal_valid_tickers_exchange_bytes(320193, "AAPL", "Apple Inc."),
    )
    .unwrap();
}

#[test]
fn streaming_companyfacts_zip_parse_matches_calculator_build_report_exactly() {
    let dir = std::env::temp_dir().join(format!(
        "m3-universe-zip-test-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let zip_path = dir.join("companyfacts.zip");

    let aapl_bytes = sample_companyfacts_json(320193, 900);
    let bad_bytes = br#"{"cik": 999999, "facts": {}}"#.to_vec();
    {
        let file = File::create(&zip_path).unwrap();
        let mut zw = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zw.start_file("CIK0000320193.json", opts).unwrap();
        zw.write_all(&aapl_bytes).unwrap();
        zw.start_file("CIK0000999999.json", opts).unwrap();
        zw.write_all(&bad_bytes).unwrap();
        zw.start_file("CIK0000777777.json", opts).unwrap();
        zw.write_all(&sample_companyfacts_json(777777, 500))
            .unwrap();
        zw.finish().unwrap();
    }

    let listed = vec![
        ListedCompany {
            cik: "0000320193".into(),
            ticker: "AAPL".into(),
            name: "Apple Inc.".into(),
            exchange: "Nasdaq".into(),
            is_non_common_listing: false,
        },
        ListedCompany {
            cik: "0000999999".into(),
            ticker: "BAD".into(),
            name: "Bad Co.".into(),
            exchange: "NYSE".into(),
            is_non_common_listing: false,
        },
        ListedCompany {
            cik: "0000888888".into(),
            ticker: "MISS".into(),
            name: "Missing Zip Co.".into(),
            exchange: "CBOE".into(),
            is_non_common_listing: false,
        },
    ];

    let mut sic_map = HashMap::new();
    sic_map.insert(
        "0000320193".to_owned(),
        SicInfo {
            sic: Some(3571),
            sic_description: Some("Electronic Computers".to_owned()),
        },
    );

    let mut cached_prices = HashMap::new();
    let price_snap = PriceSnapshot {
        schema_version: 1,
        symbol: "AAPL".into(),
        price: Decimal::from(50),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: Some(1_735_603_200_000),
        fetched_at_ms: 100,
        source_url: "https://price.test".into(),
    };
    cached_prices.insert("AAPL".to_owned(), price_snap.clone());

    let watchlist = WatchlistLookup::from_opt(None);
    let mut progress_msgs = Vec::new();
    let bundle = parse_companyfacts_zip_streaming(
        &zip_path,
        &listed,
        &sic_map,
        &watchlist,
        &cached_prices,
        1000,
        &mut |msg| progress_msgs.push(msg.to_owned()),
    )
    .unwrap();

    assert_eq!(bundle.matched_entries, 2); // CIK 777777 ignored cleanly!
    assert_eq!(bundle.parsed_companies, 1);
    assert_eq!(bundle.skipped_companies, 2); // BAD + MISS

    // Parity check against direct edgar::parse_companyfacts_bytes + calculator::build_report
    let direct_facts = edgar::parse_companyfacts_bytes(
        &aapl_bytes,
        "AAPL",
        "0000320193",
        "https://data.sec.gov/api/xbrl/companyfacts/CIK0000320193.json",
        1000,
    )
    .unwrap();
    let direct_entry = default_company_entry(&listed[0]);
    let direct_report =
        calculator::build_report(&direct_entry, Some(&direct_facts), Some(&price_snap), 1000);
    let direct_val = direct_report.fy_valuation.as_ref().unwrap();

    let aapl_row = bundle
        .snapshot
        .iter()
        .find(|r| r.ticker == "AAPL")
        .unwrap()
        .clone();
    assert_eq!(aapl_row.years_of_data, 5);
    assert_eq!(aapl_row.roic_5y_avg_pct, direct_report.roic_5y_avg_pct);
    assert_eq!(
        aapl_row.gross_margin_5y_avg_pct,
        direct_report.gross_margin_5y_avg_pct
    );
    assert_eq!(
        aapl_row.share_change_3y_pct,
        direct_report.share_change_3y_pct
    );
    assert_eq!(aapl_row.strike_price, direct_val.strike_price);
    assert_eq!(
        aapl_row.distance_to_strike_pct,
        direct_val.distance_to_strike_pct
    );
    assert_eq!(
        aapl_row.strict_fcf_yield_pct,
        direct_val.strict_fcf_yield_mcap_pct
    );

    // Verify shared calculator::compute_valuation parity with updated price
    let new_price_snap = PriceSnapshot {
        price: Decimal::from(65),
        ..price_snap
    };
    let direct_reprice = calculator::build_report(
        &direct_entry,
        Some(&direct_facts),
        Some(&new_price_snap),
        1000,
    );
    let direct_reprice_val = direct_reprice.fy_valuation.as_ref().unwrap();
    let latest_metric_row = direct_report.annual_rows.last().unwrap();
    let recomputed_val = calculator::compute_valuation(
        "FY",
        latest_metric_row,
        Some(&new_price_snap),
        &direct_entry.assumptions,
        calculator::ValuationGuards::default(),
    );
    assert_eq!(recomputed_val.strike_price, direct_reprice_val.strike_price);
    assert_eq!(
        recomputed_val.distance_to_strike_pct,
        direct_reprice_val.distance_to_strike_pct
    );
    assert_eq!(
        recomputed_val.strict_fcf_yield_mcap_pct,
        direct_reprice_val.strict_fcf_yield_mcap_pct
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn non_common_and_brk_b_suppress_per_share_valuation_and_emit_warnings() {
    let facts_bytes = sample_companyfacts_json(1067983, 1000);
    let sic_info = SicInfo {
        sic: Some(7372),
        sic_description: Some("Software".to_owned()),
    };
    let price_snap = PriceSnapshot {
        schema_version: 1,
        symbol: "BRK-B".into(),
        price: Decimal::from(450),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NYQ".into(),
        market_time_ms: Some(1_735_603_200_000),
        fetched_at_ms: 1000,
        source_url: "https://price.test".into(),
    };

    for (ticker, cik, non_common) in [
        ("BRK-B", "0001067983", false),
        ("TRTN-PA", "0000555555", true),
    ] {
        let co = ListedCompany {
            cik: cik.to_owned(),
            ticker: ticker.to_owned(),
            name: ticker.to_owned(),
            exchange: "NYSE".to_owned(),
            is_non_common_listing: non_common,
        };
        let outcome = parse_single_company_bytes(
            &co,
            &facts_bytes,
            Some(&sic_info),
            None,
            Some(&price_snap),
            1000,
        );
        let ChunkParseOutcome::Parsed { mut universe, .. } = outcome else {
            panic!("expected parsed outcome for {ticker}");
        };
        assert_eq!(universe.latest_price, Some(Decimal::from(450)));
        assert!(universe.strike_price.is_none());
        assert!(universe.distance_to_strike_pct.is_none());
        assert!(universe.strict_fcf_yield_pct.is_none());
        assert!(universe.warnings_json.contains("SHARE_BASIS_MISMATCH"));

        let pool_count = assign_scheme1_quality_pool(std::slice::from_mut(&mut universe), 10, 1000);
        assert_eq!(pool_count, 0);
        assert!(!universe.in_price_pool);
    }
}

#[test]
fn short_history_under_5y_and_unclassified_sic_excluded_from_5y_metrics_and_scheme1() {
    let four_y_bytes = sample_companyfacts_json_years(111111, 1000, 4, true);
    let five_y_bytes = sample_companyfacts_json_years(222222, 1000, 5, true);
    let classified_sic = SicInfo {
        sic: Some(7372),
        sic_description: Some("Software".to_owned()),
    };

    let short_co = ListedCompany {
        cik: "0000111111".into(),
        ticker: "FOUR".into(),
        name: "Four Year Co".into(),
        exchange: "Nasdaq".into(),
        is_non_common_listing: false,
    };
    let short_outcome = parse_single_company_bytes(
        &short_co,
        &four_y_bytes,
        Some(&classified_sic),
        None,
        None,
        1000,
    );
    let ChunkParseOutcome::Parsed {
        universe: short_row,
        ..
    } = short_outcome
    else {
        panic!("expected parsed 4y row");
    };
    assert_eq!(short_row.years_of_data, 4);
    assert!(short_row.roic_5y_avg_pct.is_none());
    assert!(short_row.gross_margin_5y_avg_pct.is_none());
    assert_eq!(short_row.quality_score, Decimal::ZERO);

    let uncls_co = ListedCompany {
        cik: "0000222222".into(),
        ticker: "UNCLS".into(),
        name: "Unclassified Co".into(),
        exchange: "NYSE".into(),
        is_non_common_listing: false,
    };
    let uncls_outcome =
        parse_single_company_bytes(&uncls_co, &five_y_bytes, None, None, None, 1000);
    let ChunkParseOutcome::Parsed {
        universe: uncls_row,
        ..
    } = uncls_outcome
    else {
        panic!("expected parsed unclassified row");
    };
    assert!(uncls_row.sic.is_none());
    assert!(uncls_row.warnings_json.contains("UNCLASSIFIED_SIC"));

    let valid_co = ListedCompany {
        cik: "0000333333".into(),
        ticker: "GOOD".into(),
        name: "Good 5Y Co".into(),
        exchange: "NYSE".into(),
        is_non_common_listing: false,
    };
    let valid_outcome = parse_single_company_bytes(
        &valid_co,
        &five_y_bytes,
        Some(&classified_sic),
        None,
        None,
        1000,
    );
    let ChunkParseOutcome::Parsed {
        universe: valid_row,
        ..
    } = valid_outcome
    else {
        panic!("expected parsed valid row");
    };

    let mut rows = vec![short_row, uncls_row, valid_row];
    let count = assign_scheme1_quality_pool(&mut rows, 10, 1000);
    assert_eq!(count, 1);
    assert!(!rows[0].in_price_pool);
    assert!(!rows[1].in_price_pool);
    assert!(rows[2].in_price_pool);
}

#[test]
fn missing_sbc_debt_and_tax_do_not_receive_zero_quality_bonuses() {
    let complete_bytes = sample_companyfacts_json_years(444444, 1000, 5, true);
    let absent_bytes = sample_companyfacts_json_years(555555, 1000, 5, false);
    let sic_info = SicInfo {
        sic: Some(7372),
        sic_description: Some("Software".to_owned()),
    };

    let co_ok = ListedCompany {
        cik: "0000444444".into(),
        ticker: "FULL".into(),
        name: "Full Tags Co".into(),
        exchange: "Nasdaq".into(),
        is_non_common_listing: false,
    };
    let co_abs = ListedCompany {
        cik: "0000555555".into(),
        ticker: "ABST".into(),
        name: "Absent Tags Co".into(),
        exchange: "Nasdaq".into(),
        is_non_common_listing: false,
    };

    let ChunkParseOutcome::Parsed {
        universe: ok_row, ..
    } = parse_single_company_bytes(&co_ok, &complete_bytes, Some(&sic_info), None, None, 1000)
    else {
        panic!("expected ok row");
    };
    let ChunkParseOutcome::Parsed {
        universe: abs_row, ..
    } = parse_single_company_bytes(&co_abs, &absent_bytes, Some(&sic_info), None, None, 1000)
    else {
        panic!("expected absent row");
    };

    assert!(abs_row.roic_5y_avg_pct.is_none());
    assert!(abs_row.strict_owner_earnings.is_none());
    assert!(abs_row.strike_price.is_none());
    assert!(abs_row.sbc_to_ocf_pct.is_none());
    assert!(abs_row.net_debt_to_oe.is_none());
    assert!(abs_row.warnings_json.contains("DATA_UNAVAILABLE"));
    // Max without OE (>0), ROIC, SBC, and NetDebt points is 15 (history) + 10 (GM stability) + 10 (shares) = 35.
    assert!(abs_row.quality_score <= Decimal::from(35));
    assert!(abs_row.quality_score < ok_row.quality_score);
}

#[test]
fn bounded_zip_reader_rejects_oversized_entries() {
    let small = vec![b'x'; 32];
    assert!(read_zip_entry_bounded(small.as_slice(), 100, 50, "test").is_err());
    assert!(read_zip_entry_bounded(small.as_slice(), 10, 20, "test").is_err());
    let ok = read_zip_entry_bounded(small.as_slice(), 32, 32, "test").unwrap();
    assert_eq!(ok.len(), 32);
}

#[test]
fn watchlist_non_sec_tickers_are_priced_and_all_failures_skip_watermark() {
    let dir = std::env::temp_dir().join(format!(
        "m3-universe-wl-price-test-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    let price_file = paths.price_path("DSY.PA");
    fs::create_dir_all(price_file.parent().unwrap()).unwrap();

    let snap_dsy = PriceSnapshot {
        schema_version: 1,
        symbol: "DSY.PA".into(),
        price: Decimal::new(3540, 2),
        previous_close: None,
        currency: "EUR".into(),
        exchange: "PAR".into(),
        market_time_ms: Some(1_795_100_000_000), // 2026-11-19 Paris
        fetched_at_ms: 1_795_200_000_000,
        source_url: "https://price.test/dsy".into(),
    };
    store::write_json_atomic(&price_file, &snap_dsy).unwrap();

    let snap_gspc = PriceSnapshot {
        schema_version: 1,
        symbol: "^GSPC".into(),
        price: Decimal::new(732_363, 2),
        previous_close: None,
        currency: "USD".into(),
        exchange: "SNP".into(),
        market_time_ms: Some(1_795_122_000_000), // 2026-11-19 ET
        fetched_at_ms: 1_795_200_000_000,
        source_url: "https://price.test/gspc".into(),
    };
    store::write_json_atomic(&paths.price_path("^GSPC"), &snap_gspc).unwrap();

    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".to_owned(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "DSY.PA".into(),
            name: "Dassault Systemes".into(),
            bucket: Bucket::Core,
            source: DataSource::Manual,
            cik: None,
            currency: "EUR".into(),
            circle: "Europe Software".into(),
            too_hard_reason: None,
            assumptions: default_assumptions(),
        }],
    };
    let wl_lookup = WatchlistLookup::from_opt(Some(&wl));
    let basis_map = HashMap::new();
    let assump_revs = HashMap::new();
    let mut report = UniverseSyncReport::default();

    let batch = fetch_pool_prices_lock_free(
        &paths,
        &[],
        Some(&wl),
        &wl_lookup,
        &basis_map,
        &assump_revs,
        false,
        1_795_201_000_000,
        &mut report,
    )
    .unwrap();
    let prices = batch.price_rows;
    let updates = batch.updated_snapshot_rows;
    let watermarks = batch.price_watermarks;

    assert_eq!(prices.len(), 2);
    let by_sym: HashMap<&str, &LakePriceDailyRow> =
        prices.iter().map(|p| (p.symbol.as_str(), p)).collect();
    assert_eq!(by_sym["DSY.PA"].trade_date, "2026-11-19");
    assert_eq!(by_sym["^GSPC"].trade_date, "2026-11-19");
    assert!(updates.is_empty());
    // Cached-only runs with zero live fetches do not advance WM_YAHOO_PRICES watermark.
    assert!(watermarks.is_empty());

    // Corrupt watchlist must error rather than silently empty.
    fs::create_dir_all(paths.watchlist_path().parent().unwrap()).unwrap();
    fs::write(paths.watchlist_path(), "{corrupt json").unwrap();
    assert!(load_watchlist_strict(&paths).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scheme1_quality_pool_ranks_non_financials_and_always_includes_watchlist() {
    let mk = |ticker: &str,
              cik: &str,
              sic: Option<u32>,
              is_financial: bool,
              years: usize,
              oe: i64,
              score: i64,
              in_watchlist: bool| UniverseRow {
        ticker: ticker.to_owned(),
        cik: cik.to_owned(),
        name: ticker.to_owned(),
        exchange: "Nasdaq".to_owned(),
        sic,
        sic_description: None,
        is_financial,
        latest_filing_end: Some("2025-12-31".to_owned()),
        years_of_data: years,
        quality_score: Decimal::from(score),
        in_price_pool: false,
        in_watchlist,
        bucket_opt: in_watchlist.then_some(Bucket::Watch),
        latest_price: None,
        strike_price: None,
        distance_to_strike_pct: None,
        strict_fcf_yield_pct: None,
        roic_5y_avg_pct: (years >= 5).then_some(Decimal::from(20)),
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: None,
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: None,
        sbc_to_ocf_pct: None,
        net_debt_to_oe: None,
        strict_owner_earnings: Some(Decimal::from(oe)),
        warnings_count: 0,
        warnings_json: "[]".to_owned(),
        raw_sha256: Some("abc".to_owned()),
    };

    let nov_2026_ms = 1_795_400_000_000u64;
    let mut stale_row = mk("VNT", "0001786842", Some(3824), false, 5, 500, 91, false);
    stale_row.latest_filing_end = Some("2023-09-29".to_owned());

    let mut gapped_row = mk("GTEC", "0001735041", Some(3560), false, 5, 500, 88, false);
    gapped_row.warnings_json = serde_json::to_string(&vec![crate::model::WarningFlag {
        code: "NON_CONSECUTIVE_5Y".to_owned(),
        severity: WarningSeverity::Info,
        title: "Gap".to_owned(),
        detail: "Gap".to_owned(),
    }])
    .unwrap();

    let mut rows = vec![
        mk("BANK", "0000000001", Some(6021), true, 6, 500, 99, false),
        mk("FOUR", "0000000002", Some(7372), false, 4, 500, 95, false),
        mk("UNCLS", "0000000007", None, false, 6, 500, 96, false),
        stale_row,
        gapped_row,
        mk("QUAL1", "0000000003", Some(7372), false, 6, 500, 90, false),
        mk("QUAL2", "0000000004", Some(7372), false, 5, 300, 80, false),
        mk("QUAL3", "0000000005", Some(7372), false, 5, 200, 70, false),
        mk("WATCH", "0000000006", Some(7372), false, 1, -10, 10, true),
    ];

    let count = assign_scheme1_quality_pool(&mut rows, 2, nov_2026_ms);
    // Top 2 eligible non-financials (>=5 consecutive fresh years, classified SIC, OE > 0) are QUAL1, QUAL2; plus WATCH
    assert_eq!(count, 3);
    let in_pool: HashSet<&str> = rows
        .iter()
        .filter(|r| r.in_price_pool)
        .map(|r| r.ticker.as_str())
        .collect();
    assert!(in_pool.contains("QUAL1"));
    assert!(in_pool.contains("QUAL2"));
    assert!(in_pool.contains("WATCH"));
    assert!(!in_pool.contains("BANK"));
    assert!(!in_pool.contains("FOUR"));
    assert!(!in_pool.contains("UNCLS"));
    assert!(!in_pool.contains("VNT"));
    assert!(!in_pool.contains("GTEC"));
    assert!(!in_pool.contains("QUAL3"));

    // Even with large prices_top, ineligible/stale/gapped rows are never backfilled into the quality pool
    let count_large = assign_scheme1_quality_pool(&mut rows, 100, nov_2026_ms);
    assert_eq!(count_large, 4);
}

#[test]
fn clear_out_of_pool_quote_fields_drops_quotes_only_for_excluded_rows() {
    let mut out_row = UniverseRow {
        ticker: "VNT".to_owned(),
        cik: "0001786842".to_owned(),
        name: "Vontier".to_owned(),
        exchange: "NYSE".to_owned(),
        sic: Some(3824),
        sic_description: None,
        is_financial: false,
        latest_filing_end: Some("2023-09-29".to_owned()),
        years_of_data: 5,
        quality_score: Decimal::from(50),
        in_price_pool: false,
        in_watchlist: false,
        bucket_opt: None,
        latest_price: Some(Decimal::from(35)),
        strike_price: Some(Decimal::from(40)),
        distance_to_strike_pct: Some(Decimal::new(-125, 1)),
        strict_fcf_yield_pct: Some(Decimal::from(6)),
        roic_5y_avg_pct: None,
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: None,
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: None,
        sbc_to_ocf_pct: None,
        net_debt_to_oe: None,
        strict_owner_earnings: Some(Decimal::from(500)),
        warnings_count: 1,
        warnings_json: "[]".to_owned(),
        raw_sha256: Some("abc".to_owned()),
    };
    let mut in_row = out_row.clone();
    in_row.ticker = "QUAL".to_owned();
    in_row.cik = "0000000001".to_owned();
    in_row.in_price_pool = true;

    let mut rows = vec![out_row.clone(), in_row.clone()];
    clear_out_of_pool_quote_fields(&mut rows);

    out_row = rows[0].clone();
    in_row = rows[1].clone();
    assert!(out_row.latest_price.is_none());
    assert!(out_row.distance_to_strike_pct.is_none());
    assert!(out_row.strict_fcf_yield_pct.is_none());
    assert_eq!(out_row.strike_price, Some(Decimal::from(40)));
    assert_eq!(in_row.latest_price, Some(Decimal::from(35)));
    assert_eq!(in_row.distance_to_strike_pct, Some(Decimal::new(-125, 1)));
    assert_eq!(in_row.strict_fcf_yield_pct, Some(Decimal::from(6)));
}

#[test]
fn validate_companyfacts_zip_tmp_rejects_corrupt_member_crc() {
    let dir = std::env::temp_dir().join(format!(
        "m3-zip-corrupt-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let zip_path = dir.join("companyfacts.zip");
    let payload = br#"{"entityName":"Apple","facts":{}}"#.repeat(8);
    {
        let f = File::create(&zip_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("CIK0000320193.json", opts).unwrap();
        io::Write::write_all(&mut zw, &payload).unwrap();
        zw.finish().unwrap();
    }
    // Flip a byte inside the compressed deflate stream without touching EOCD or CD headers
    // so ZipArchive::new succeeds while entry decompression fails CRC verification.
    let mut raw = fs::read(&zip_path).unwrap();
    let cd_offset = raw
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("central directory header present");
    let mid = (48 + cd_offset) / 2;
    assert!(mid > 48 && mid < cd_offset);
    raw[mid] ^= 0xFF;
    fs::write(&zip_path, &raw).unwrap();

    assert!(validate_zip_file(&zip_path).is_ok());
    let mut listed = HashSet::new();
    listed.insert("0000320193".to_owned());
    assert!(validate_companyfacts_zip_tmp(&zip_path, &listed, &HashSet::new()).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn validate_archive_and_bundle_coverage_guards_reject_truncation_and_bad_json() {
    let dir = std::env::temp_dir().join(format!(
        "m3-coverage-guard-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();

    // 1. Valid companyfacts.zip covering only 1 of 2 expected active parsed CIKs (<95%) must fail.
    let facts_zip = dir.join("companyfacts.zip");
    {
        let f = File::create(&facts_zip).unwrap();
        let mut zw = ZipWriter::new(f);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("CIK0000320193.json", opts).unwrap();
        zw.write_all(br#"{"entityName":"Apple","facts":{}}"#)
            .unwrap();
        zw.finish().unwrap();
    }
    let mut listed = HashSet::new();
    listed.insert("0000320193".to_owned());
    listed.insert("0000001001".to_owned());
    assert!(validate_companyfacts_zip_tmp(&facts_zip, &listed, &listed).is_err());
    let mut subset = HashSet::new();
    subset.insert("0000320193".to_owned());
    assert!(validate_companyfacts_zip_tmp(&facts_zip, &listed, &subset).is_ok());

    // 2. Corrupt submission JSON inside submissions.zip must fail validation instead of silently dropping.
    let sub_zip = dir.join("submissions.zip");
    {
        let f = File::create(&sub_zip).unwrap();
        let mut zw = ZipWriter::new(f);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("CIK0000320193.json", opts).unwrap();
        zw.write_all(b"{not valid json").unwrap();
        zw.finish().unwrap();
    }
    assert!(extract_sic_from_submissions_zip(&sub_zip, &subset).is_err());

    // 3. validate_parsed_bundle_coverage rejects <90% retention when >=10 active parsed issuers exist.
    let expected_ten: HashSet<String> = (1..=10).map(|i| format!("{i:010}")).collect();
    let make_row = |cik: String, years: usize| UniverseRow {
        ticker: format!("T{cik}"),
        cik,
        name: "Co".into(),
        exchange: "NYSE".into(),
        sic: Some(3571),
        sic_description: None,
        is_financial: false,
        latest_filing_end: (years > 0).then(|| "2025-12-31".into()),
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
        raw_sha256: (years > 0).then(|| "sha".into()),
    };
    let empty_pre = PreSyncLakeState::default();
    let eight_of_ten: Vec<UniverseRow> = (1..=10)
        .map(|i| make_row(format!("{i:010}"), if i <= 8 { 5 } else { 0 }))
        .collect();
    assert!(
        validate_parsed_bundle_coverage(&eight_of_ten, &[], &[], &empty_pre, &expected_ten)
            .is_err()
    );
    let nine_of_ten: Vec<UniverseRow> = (1..=10)
        .map(|i| make_row(format!("{i:010}"), if i <= 9 { 5 } else { 0 }))
        .collect();
    assert!(
        validate_parsed_bundle_coverage(&nine_of_ten, &[], &[], &empty_pre, &expected_ten).is_ok()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn extract_lake_facts_rows_preserves_ytd_sbc_when_ttm_sbc_and_buybacks_absent() {
    let dur = |start: &str, end: &str, val: i64, fy: i32, fp: &str, form: &str, filed: &str| {
        serde_json::json!({
            "start": start, "end": end, "val": val, "fy": fy, "fp": fp, "form": form, "filed": filed
        })
    };
    let inst = |end: &str, val: i64, fy: i32, fp: &str, form: &str, filed: &str| {
        serde_json::json!({
            "end": end, "val": val, "fy": fy, "fp": fp, "form": form, "filed": filed
        })
    };
    let raw = serde_json::json!({
        "cik": 832428,
        "entityName": "SSP TEST CORP",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": [
                    dur("2025-01-01", "2025-12-31", 2_000_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    dur("2025-01-01", "2025-09-30", 1_450_000_000, 2025, "Q3", "10-Q", "2025-11-05"),
                    dur("2026-01-01", "2026-09-30", 1_550_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "GrossProfit": { "units": { "USD": [
                    dur("2025-01-01", "2025-12-31", 800_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    dur("2025-01-01", "2025-09-30", 580_000_000, 2025, "Q3", "10-Q", "2025-11-05"),
                    dur("2026-01-01", "2026-09-30", 620_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "OperatingIncomeLoss": { "units": { "USD": [
                    dur("2025-01-01", "2025-12-31", 300_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    dur("2025-01-01", "2025-09-30", 210_000_000, 2025, "Q3", "10-Q", "2025-11-05"),
                    dur("2026-01-01", "2026-09-30", 230_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "IncomeTaxExpenseBenefit": { "units": { "USD": [
                    dur("2025-01-01", "2025-12-31", 60_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    dur("2025-01-01", "2025-09-30", 42_000_000, 2025, "Q3", "10-Q", "2025-11-05"),
                    dur("2026-01-01", "2026-09-30", 46_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": { "units": { "USD": [
                    dur("2025-01-01", "2025-12-31", 280_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    dur("2025-01-01", "2025-09-30", 195_000_000, 2025, "Q3", "10-Q", "2025-11-05"),
                    dur("2026-01-01", "2026-09-30", 215_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    dur("2025-01-01", "2025-12-31", 260_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    dur("2025-01-01", "2025-09-30", 180_000_000, 2025, "Q3", "10-Q", "2025-11-05"),
                    dur("2026-01-01", "2026-09-30", 200_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    dur("2025-01-01", "2025-12-31", 50_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    dur("2025-01-01", "2025-09-30", 35_000_000, 2025, "Q3", "10-Q", "2025-11-05"),
                    dur("2026-01-01", "2026-09-30", 40_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                // FY25 SBC + Q3 2026 YTD SBC ($15.7M) present, prior Q3 2025 YTD SBC missing!
                "ShareBasedCompensation": { "units": { "USD": [
                    dur("2025-01-01", "2025-12-31", 20_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    dur("2026-01-01", "2026-09-30", 15_700_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                    inst("2025-12-31", 120_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    inst("2026-09-30", 140_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "LongTermDebt": { "units": { "USD": [
                    inst("2025-12-31", 400_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    inst("2026-09-30", 380_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "StockholdersEquity": { "units": { "USD": [
                    inst("2025-12-31", 900_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    inst("2026-09-30", 950_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } },
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    dur("2025-01-01", "2025-12-31", 85_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    dur("2026-01-01", "2026-09-30", 85_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } }
            },
            "dei": {
                "EntityCommonStockSharesOutstanding": { "units": { "shares": [
                    inst("2025-12-31", 85_000_000, 2025, "FY", "10-K", "2026-02-20"),
                    inst("2026-09-30", 85_000_000, 2026, "Q3", "10-Q", "2026-11-05")
                ] } }
            }
        }
    });
    let raw_bytes = serde_json::to_vec(&raw).unwrap();
    let facts = edgar::parse_companyfacts_bytes(
        &raw_bytes,
        "SSP",
        "0000832428",
        "https://sec.test",
        1_795_400_000_000,
    )
    .unwrap();
    let co = ListedCompany {
        cik: "0000832428".into(),
        ticker: "SSP".into(),
        name: "SSP TEST CORP".into(),
        exchange: "Nasdaq".into(),
        is_non_common_listing: false,
    };
    let entry = default_company_entry(&co);
    let report = calculator::build_report(&entry, Some(&facts), None, 1_795_400_000_000);
    assert!(
        !report.warnings.iter().any(|w| w.code == "BUYBACKS_HALTED"),
        "absent buybacks must not trigger BUYBACKS_HALTED: {:?}",
        report.warnings
    );

    let (_annuals, ttm_opt) = extract_lake_facts_rows(&co, &facts, &report);
    let ttm = ttm_opt.expect("TTM row generated");
    assert!(ttm.sbc.is_none());
    assert!(ttm.strict_owner_earnings.is_none());
    assert_eq!(ttm.ytd_sbc, Some(Decimal::from(15_700_000i64)));
    assert!(ttm.buybacks.is_none());
    assert!(ttm.ytd_buybacks.is_none());
}

#[test]
fn resolve_price_snapshot_with_cache_marks_cache_hit_non_live() {
    let dir = std::env::temp_dir().join(format!(
        "m3-cache-live-flag-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    let snap = PriceSnapshot {
        schema_version: 1,
        symbol: "DSY.PA".into(),
        price: Decimal::new(3540, 2),
        previous_close: None,
        currency: "EUR".into(),
        exchange: "PAR".into(),
        market_time_ms: Some(1_795_100_000_000),
        fetched_at_ms: 1_795_200_000_000,
        source_url: "https://price.test/dsy".into(),
    };
    let price_file = paths.price_path("DSY.PA");
    fs::create_dir_all(price_file.parent().unwrap()).unwrap();
    store::write_json_atomic(&price_file, &snap).unwrap();

    let client = market::market_http_client().unwrap();
    let mut rate_limits = 0usize;
    let mut report = UniverseSyncReport::default();
    let resolved = resolve_price_snapshot_with_cache(
        &client,
        &paths,
        "DSY.PA",
        false,
        1_795_201_000_000,
        &mut rate_limits,
        &mut report,
    );
    let (resolved_snap, is_live) = resolved.expect("cached quote returned");
    assert!(!is_live);
    assert_eq!(resolved_snap.symbol, "DSY.PA");
    assert_eq!(report.prices_succeeded, 0);
    assert_eq!(report.prices_cached_fallback, 1);

    // Stale >10d market session cache must NOT be treated as a valid cache fallback even when fetched_at_ms is fresh.
    let stale_cached = PriceSnapshot {
        market_time_ms: Some(1_795_201_000_000 - 15 * 86_400_000),
        fetched_at_ms: 1_795_200_500_000,
        ..snap.clone()
    };
    store::write_json_atomic(&price_file, &stale_cached).unwrap();
    // Force short-circuit rate-limit gate so no live Yahoo HTTP request runs in unit test.
    let mut rate_limited = 3usize;
    let mut stale_report = UniverseSyncReport::default();
    let stale_resolved = resolve_price_snapshot_with_cache(
        &client,
        &paths,
        "DSY.PA",
        false,
        1_795_201_000_000,
        &mut rate_limited,
        &mut stale_report,
    );
    assert!(stale_resolved.is_none());
    assert_eq!(stale_report.prices_cached_fallback, 0);
    assert_eq!(stale_report.prices_failed, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn validate_tickers_index_sic_fallback_and_preserved_raw_bytes_invariants_hold() {
    let dir = std::env::temp_dir().join(format!(
        "m3-sync-invariants-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.lake_raw_sec_dir()).unwrap();

    // 1. Staged company_tickers_exchange.json <= 90% of previous active CIKs is rejected.
    let tickers_file = paths
        .lake_raw_sec_dir()
        .join("company_tickers_exchange.json");
    let small_json = serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": (1..=9).map(|i| serde_json::json!([i, format!("Co{i}"), format!("T{i}"), "Nasdaq"])).collect::<Vec<_>>()
    });
    fs::write(&tickers_file, serde_json::to_vec(&small_json).unwrap()).unwrap();
    let prev_ten: HashSet<String> = (1..=10).map(|i| format!("{i:010}")).collect();
    assert!(validate_tickers_exchange_file(&tickers_file, &prev_ten).is_err());
    let ok_json = serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": (1..=10).map(|i| serde_json::json!([i, format!("Co{i}"), format!("T{i}"), "Nasdaq"])).collect::<Vec<_>>()
    });
    fs::write(&tickers_file, serde_json::to_vec(&ok_json).unwrap()).unwrap();
    assert!(validate_tickers_exchange_file(&tickers_file, &prev_ten).is_ok());

    // 2. merge_fallback_sic preserves verified DuckDB SIC classifications when submissions fails or omits entries.
    let mut partial_sic: HashMap<String, SicInfo> = HashMap::new();
    partial_sic.insert(
        "0000000001".to_owned(),
        SicInfo {
            sic: None,
            sic_description: Some("Software".to_owned()),
        },
    );
    let mut prev_sic: HashMap<String, SicInfo> = HashMap::new();
    prev_sic.insert(
        "0000000001".to_owned(),
        SicInfo {
            sic: Some(7372),
            sic_description: Some("Software".to_owned()),
        },
    );
    prev_sic.insert(
        "0000000002".to_owned(),
        SicInfo {
            sic: Some(3571),
            sic_description: Some("Computers".to_owned()),
        },
    );
    let merged_cnt = merge_fallback_sic(&mut partial_sic, &prev_sic);
    assert_eq!(merged_cnt, 2);
    assert_eq!(partial_sic["0000000001"].sic, Some(7372));
    assert_eq!(partial_sic["0000000002"].sic, Some(3571));

    // 3. stage_preserved_raw_issuer_bytes persists old raw bytes by (cik, sha256) before zip
    // replacement and leaves them untouched until prune_preserved_raw_issuer_bytes runs after commit.
    let old_zip = paths.lake_raw_sec_dir().join("companyfacts.zip");
    let keep_bytes = br#"{"cik":111111,"entityName":"Keep Co","facts":{}}"#;
    let keep_sha = edgar::hex_digest(keep_bytes);
    {
        let f = File::create(&old_zip).unwrap();
        let mut zw = ZipWriter::new(f);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("CIK0000111111.json", opts).unwrap();
        zw.write_all(keep_bytes).unwrap();
        zw.finish().unwrap();
    }
    let mut fail_ciks = HashMap::new();
    fail_ciks.insert("0000111111".to_owned(), vec![Some(keep_sha.clone())]);
    stage_preserved_raw_issuer_bytes(&paths, &old_zip, &fail_ciks).unwrap();
    let preserved_file = preserved_raw_issuer_path(&paths, "0000111111", &keep_sha);
    assert_eq!(fs::read(&preserved_file).unwrap(), keep_bytes);

    // Staging wrong SHA fails loudly without swallowing error.
    let mut bad_sha_ciks = HashMap::new();
    bad_sha_ciks.insert("0000111111".to_owned(), vec![Some("deadbeef".to_owned())]);
    assert!(stage_preserved_raw_issuer_bytes(&paths, &old_zip, &bad_sha_ciks).is_err());

    // Still on disk while kept; pruned only after commit when unreferenced.
    prune_preserved_raw_issuer_bytes(&paths, &fail_ciks).unwrap();
    assert!(preserved_file.exists());
    prune_preserved_raw_issuer_bytes(&paths, &HashMap::new()).unwrap();
    assert!(!preserved_file.exists());

    // 4. StagedTempFile cleans up staged temp file automatically on early error/drop before commit().
    let staged_tmp_path = paths.lake_raw_sec_dir().join(".staged.companyfacts.tmp");
    fs::write(&staged_tmp_path, b"partial-zip").unwrap();
    {
        let _staged = StagedSecFetch::Downloaded {
            tmp_file: StagedTempFile::new(staged_tmp_path.clone()),
            watermark: SyncWatermark {
                source_key: WM_COMPANYFACTS_ZIP.into(),
                cursor: None,
                etag: None,
                last_modified: None,
                synced_at_ms: 1,
            },
        };
        assert!(staged_tmp_path.exists());
    }
    assert!(!staged_tmp_path.exists());

    // 5. read_pre_sync_state propagates DuckDB errors instead of wiping baseline state.
    let bad_dir = dir.join("corrupt-lake");
    let bad_paths = WorkspacePaths::from_root(bad_dir.clone());
    fs::create_dir_all(bad_paths.lake_dir()).unwrap();
    fs::write(bad_paths.lake_db_path(), b"not a duckdb database").unwrap();
    assert!(read_pre_sync_state(&bad_paths).is_err());

    // 6. merge_and_persist_sic_map propagates SIC cache write errors instead of ignoring them.
    let sic_err_dir = dir.join("sic-write-err");
    let sic_err_paths = WorkspacePaths::from_root(sic_err_dir.clone());
    let bad_cache_dir = sic_err_paths.lake_raw_sec_dir().join("sic_map.json");
    fs::create_dir_all(&bad_cache_dir).unwrap();
    let mut fresh_sic = HashMap::new();
    fresh_sic.insert(
        "0000320193".to_owned(),
        SicInfo {
            sic: Some(3571),
            sic_description: Some("Electronic Computers".to_owned()),
        },
    );
    assert!(merge_and_persist_sic_map(&bad_cache_dir, fresh_sic, &HashMap::new(), true).is_err());

    let _ = fs::remove_dir_all(&dir);
}

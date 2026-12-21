mod workflows;

use super::*;
use m3_core::{
    lake::{LakePriceDailyRow, QuoteSnapshotUpdate, SyncWatermark, UniverseRow},
    lake_l1::{SignalKind, SignalStatus},
    model::{
        CompanyEntry, DataSource, DecisionJournal, ValuationAssumptions, WarningFlag,
        WarningSeverity, WatchlistFile,
    },
};
use std::fs;

struct SyntheticRowSpec<'a> {
    ticker: &'a str,
    cik: &'a str,
    sic: Option<u32>,
    sic_desc: Option<&'a str>,
    is_financial: bool,
    roic_5y: Option<i64>,
    gm_5y: Option<i64>,
    sbc_ocf: Option<i64>,
    share_3y: Option<i64>,
    dist: Option<i64>,
    fcf_yield: Option<i64>,
    quality: i64,
}

fn synthetic_universe_row(spec: SyntheticRowSpec<'_>) -> UniverseRow {
    UniverseRow {
        ticker: spec.ticker.to_owned(),
        cik: spec.cik.to_owned(),
        name: format!("{} Corp.", spec.ticker),
        exchange: "Nasdaq".to_owned(),
        sic: spec.sic,
        sic_description: spec.sic_desc.map(str::to_owned),
        is_financial: spec.is_financial,
        latest_filing_end: Some("2025-12-31".to_owned()),
        years_of_data: 6,
        quality_score: Decimal::from(spec.quality),
        in_price_pool: true,
        in_watchlist: false,
        bucket_opt: None,
        latest_price: Some(Decimal::from(100)),
        strike_price: Some(Decimal::from(110)),
        distance_to_strike_pct: spec.dist.map(Decimal::from),
        strict_fcf_yield_pct: spec.fcf_yield.map(Decimal::from),
        roic_5y_avg_pct: spec.roic_5y.map(Decimal::from),
        roic_5y_stddev_pct: Some(Decimal::new(15, 1)),
        gross_margin_5y_avg_pct: spec.gm_5y.map(Decimal::from),
        gross_margin_5y_stddev_pct: Some(Decimal::new(9, 1)),
        share_change_3y_pct: spec.share_3y.map(Decimal::from),
        sbc_to_ocf_pct: spec.sbc_ocf.map(Decimal::from),
        net_debt_to_oe: Some(Decimal::new(-4, 1)),
        strict_owner_earnings: Some(Decimal::from(1_000_000_000)),
        warnings_count: 1,
        warnings_json: serde_json::to_string(&vec![WarningFlag {
            code: "TEST_WARN".to_owned(),
            severity: WarningSeverity::Info,
            title: "Info".to_owned(),
            detail: "Test".to_owned(),
        }])
        .unwrap(),
        raw_sha256: Some("abc123".to_owned()),
    }
}

#[test]
fn cli_status_and_journal_list_emit_valid_schema() {
    let dir = std::env::temp_dir().join(format!("m3-cli-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "AAPL".into(),
                name: "Apple Inc.".into(),
                bucket: Bucket::Core,
                source: DataSource::Manual,
                cik: None,
                currency: "USD".into(),
                circle: "生态".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(18),
                    multiple_high: Decimal::from(22),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(7),
                    strike_price_override: None,
                },
            }],
        },
    )
    .unwrap();
    store::save_journal(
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

    let status = run(&paths, &["status".into()]).unwrap();
    assert_eq!(status["schema_version"], 1);
    assert_eq!(status["ok"], true);
    assert_eq!(status["data"]["companies"][0]["ticker"], "AAPL");

    let report = run(&paths, &["report".into(), "AAPL".into()]).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["ok"], true);
    assert_eq!(report["data"]["schema_version"], 1);
    assert_eq!(report["data"]["ticker"], "AAPL");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_universe_unsynced_and_flag_validation() {
    let dir = std::env::temp_dir().join(format!("m3-cli-universe-unsynced-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    let u_status = run(&paths, &["universe".into(), "status".into()]).unwrap();
    assert_eq!(u_status["schema_version"], 1);
    assert_eq!(u_status["ok"], true);
    assert_eq!(u_status["data"]["total_companies"], 0);

    let u_default = run(&paths, &["universe".into()]).unwrap();
    assert_eq!(u_default["ok"], true);
    assert_eq!(u_default["data"]["total_companies"], 0);

    let screen_err = run(&paths, &["universe".into(), "screen".into()]).unwrap_err();
    assert!(screen_err.to_string().contains("m3 universe sync"));

    let peers_err = run(&paths, &["universe".into(), "peers".into(), "ADSK".into()]).unwrap_err();
    assert!(peers_err.to_string().contains("m3 universe sync"));

    let limit_zero = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--limit".into(),
            "0".into(),
        ],
    )
    .unwrap_err();
    assert!(limit_zero.to_string().contains("between 1 and"));

    let limit_huge = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--limit".into(),
            "5001".into(),
        ],
    )
    .unwrap_err();
    assert!(limit_huge.to_string().contains("between 1 and 5000"));

    let peers_limit_huge = run(
        &paths,
        &[
            "universe".into(),
            "peers".into(),
            "ADSK".into(),
            "--limit".into(),
            "201".into(),
        ],
    )
    .unwrap_err();
    assert!(peers_limit_huge.to_string().contains("between 1 and 200"));

    let prices_top_zero = run(
        &paths,
        &[
            "universe".into(),
            "sync".into(),
            "--prices-top".into(),
            "0".into(),
        ],
    )
    .unwrap_err();
    assert!(prices_top_zero.to_string().contains("between 1 and 1000"));

    let prices_top_huge = run(
        &paths,
        &[
            "universe".into(),
            "sync".into(),
            "--prices-top".into(),
            "1001".into(),
        ],
    )
    .unwrap_err();
    assert!(prices_top_huge.to_string().contains("between 1 and 1000"));

    let roic_oob = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--min-roic".into(),
            "99999999".into(),
        ],
    )
    .unwrap_err();
    assert!(roic_oob.to_string().contains("must be between"));

    let min_years_oob = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--min-years".into(),
            "21".into(),
        ],
    )
    .unwrap_err();
    assert!(min_years_oob.to_string().contains("between 1 and 20"));

    let bad_sort = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--sort".into(),
            "bogus".into(),
        ],
    )
    .unwrap_err();
    assert!(bad_sort.to_string().contains("unknown sort column"));

    let roic_underflow = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--min-roic".into(),
            "0.00000000000000000000000000001e0".into(),
        ],
    )
    .unwrap_err();
    assert!(
        roic_underflow
            .to_string()
            .contains("exceeds maximum 28-decimal-place exact precision")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_scientific_decimal_flags_reject_silent_zero_and_preserve_exact_scale() {
    let dir = std::env::temp_dir().join(format!(
        "m3-cli-sci-decimal-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: Vec::new(),
        },
    )
    .unwrap();

    let snapshot = vec![
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "ZERO",
            cik: "0000000001",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(0),
            gm_5y: Some(50),
            sbc_ocf: Some(10),
            share_3y: Some(0),
            dist: Some(-5),
            fcf_yield: Some(5),
            quality: 50,
        }),
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "HIGH",
            cik: "0000000002",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(15),
            gm_5y: Some(80),
            sbc_ocf: Some(10),
            share_3y: Some(0),
            dist: Some(-5),
            fcf_yield: Some(5),
            quality: 80,
        }),
    ];

    {
        let mut db = LakeDb::open(&paths).unwrap();
        db.replace_sec_lake_data(&[], &[], &[], &snapshot).unwrap();
    }

    // Exact 1e-28 (represented as 29dp * e1) must parse as 1e-28, NOT round to 0,
    // and therefore must exclude the ROIC=0 row.
    let tiny_positive = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--min-roic".into(),
            "0.00000000000000000000000000001e1".into(),
        ],
    )
    .unwrap();
    assert_eq!(
        tiny_positive["data"]["filter"]["min_roic_5y"],
        "0.0000000000000000000000000001"
    );
    assert_eq!(tiny_positive["data"]["count"], 1);
    assert_eq!(tiny_positive["data"]["rows"][0]["ticker"], "HIGH");

    // Standard scientific notation (1.5e1 == 15) works identically to fixed decimal.
    let sci_fifteen = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--min-roic".into(),
            "1.5e1".into(),
        ],
    )
    .unwrap();
    assert_eq!(sci_fifteen["data"]["filter"]["min_roic_5y"], "15");
    assert_eq!(sci_fifteen["data"]["count"], 1);
    assert_eq!(sci_fifteen["data"]["rows"][0]["ticker"], "HIGH");

    let shares_underflow = run(
        &paths,
        &[
            "journal".into(),
            "record".into(),
            "--ticker".into(),
            "HIGH".into(),
            "--action".into(),
            "wait".into(),
            "--note".into(),
            "precision check".into(),
            "--shares".into(),
            "0.00000000000000000000000000001e0".into(),
        ],
    )
    .unwrap_err();
    assert!(
        shares_underflow
            .to_string()
            .contains("exceeds maximum 28-decimal-place exact precision")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_universe_status_screen_and_peers_on_synthetic_lake() {
    let dir = std::env::temp_dir().join(format!(
        "m3-cli-universe-lake-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: Vec::new(),
        },
    )
    .unwrap();

    let snapshot = vec![
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "ADSK",
            cik: "0000769397",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(28),
            gm_5y: Some(91),
            sbc_ocf: Some(42),
            share_3y: Some(-2),
            dist: Some(12),
            fcf_yield: Some(4),
            quality: 82,
        }),
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "PTC",
            cik: "0000857005",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(22),
            gm_5y: Some(80),
            sbc_ocf: Some(18),
            share_3y: Some(1),
            dist: Some(-5),
            fcf_yield: Some(5),
            quality: 86,
        }),
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "SNPS",
            cik: "0000883241",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(25),
            gm_5y: Some(79),
            sbc_ocf: Some(24),
            share_3y: Some(0),
            dist: Some(20),
            fcf_yield: Some(3),
            quality: 84,
        }),
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "ADBE",
            cik: "0000796343",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(35),
            gm_5y: Some(88),
            sbc_ocf: Some(19),
            share_3y: Some(-5),
            dist: Some(-8),
            fcf_yield: Some(5),
            quality: 93,
        }),
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "BAC",
            cik: "0000070858",
            sic: Some(6021),
            sic_desc: Some("National Commercial Banks"),
            is_financial: true,
            roic_5y: Some(40),
            gm_5y: Some(95),
            sbc_ocf: Some(5),
            share_3y: Some(-3),
            dist: Some(-10),
            fcf_yield: Some(8),
            quality: 0,
        }),
    ];

    {
        let now_ms = store::now_ms();
        let trade_date = m3_core::market::civil_iso_from_unix_secs((now_ms / 1000) as i64);
        let mut db = LakeDb::open(&paths).unwrap();
        db.replace_sec_lake_data(&[], &[], &[], &snapshot).unwrap();
        let prices: Vec<LakePriceDailyRow> = snapshot
            .iter()
            .map(|row| LakePriceDailyRow {
                symbol: row.ticker.clone(),
                trade_date: trade_date.clone(),
                price: Decimal::from(100),
                previous_close: Some(Decimal::from(99)),
                currency: "USD".into(),
                exchange: row.exchange.clone(),
                market_time_ms: Some(now_ms),
                fetched_at_ms: now_ms,
                source_url: "https://example.test/quote".into(),
            })
            .collect();
        let quote_updates: Vec<QuoteSnapshotUpdate> = snapshot
            .iter()
            .map(|row| QuoteSnapshotUpdate {
                cik: row.cik.clone(),
                expected_ticker: row.ticker.clone(),
                expected_raw_sha256: row.raw_sha256.clone(),
                expected_latest_filing_end: row.latest_filing_end.clone(),
                expected_basis_period_end: None,
                quote_market_time_ms: Some(now_ms),
                quote_fetched_at_ms: now_ms,
                latest_price: row.latest_price,
                strike_price: row.strike_price,
                distance_to_strike_pct: row.distance_to_strike_pct,
                strict_fcf_yield_pct: row.strict_fcf_yield_pct,
            })
            .collect();
        db.upsert_prices_and_update_snapshot(&prices, &quote_updates, &[])
            .unwrap();
        db.write_watermark(&SyncWatermark {
            source_key: "sec_companyfacts_zip".into(),
            cursor: Some(trade_date),
            etag: None,
            last_modified: None,
            synced_at_ms: 1_795_400_000_000,
        })
        .unwrap();
        db.write_watermark(&SyncWatermark {
            source_key: "yahoo_prices".into(),
            cursor: None,
            etag: None,
            last_modified: None,
            synced_at_ms: 1_795_400_001_000,
        })
        .unwrap();
    }

    let u_status = run(&paths, &["universe".into(), "status".into()]).unwrap();
    assert_eq!(u_status["schema_version"], 1);
    assert_eq!(u_status["ok"], true);
    assert_eq!(u_status["data"]["total_companies"], 5);
    assert_eq!(u_status["data"]["parsed_financial_companies"], 5);
    assert_eq!(u_status["data"]["non_financial_companies"], 4);
    assert_eq!(u_status["data"]["quality_pool_count"], 5);
    assert_eq!(u_status["data"]["priced_count"], 5);
    assert_eq!(u_status["data"]["strike_zone_count"], 3);
    assert_eq!(u_status["data"]["last_sec_sync_ms"], 1_795_400_000_000u64);
    assert_eq!(u_status["data"]["last_price_sync_ms"], 1_795_400_001_000u64);

    let screened = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--min-roic".into(),
            "20".into(),
            "--max-sbc-ocf".into(),
            "25".into(),
            "--max-share-change-3y".into(),
            "2".into(),
            "--min-years".into(),
            "5".into(),
            "--exclude-financials".into(),
            "--strike-only".into(),
            "--query".into(),
            "Prepackaged".into(),
            "--sort".into(),
            "roic".into(),
            "--limit".into(),
            "1".into(),
        ],
    )
    .unwrap();
    assert_eq!(screened["schema_version"], 1);
    assert_eq!(screened["ok"], true);
    assert_eq!(screened["data"]["count"], 1);
    assert_eq!(screened["data"]["rows"][0]["ticker"], "ADBE");

    let with_fin = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--include-financials".into(),
            "--sort".into(),
            "distance".into(),
            "--asc".into(),
            "--limit".into(),
            "10".into(),
        ],
    )
    .unwrap();
    assert_eq!(with_fin["data"]["count"], 5);
    assert_eq!(with_fin["data"]["rows"][0]["ticker"], "BAC");

    let peers = run(
        &paths,
        &[
            "universe".into(),
            "peers".into(),
            "adsk".into(),
            "--limit".into(),
            "2".into(),
        ],
    )
    .unwrap();
    assert_eq!(peers["schema_version"], 1);
    assert_eq!(peers["ok"], true);
    assert_eq!(peers["data"]["target"]["ticker"], "ADSK");
    assert_eq!(peers["data"]["peer_count"], 3);
    assert!(
        peers["data"]["sic_group"]
            .as_str()
            .unwrap()
            .contains("7372")
    );
    assert_eq!(peers["data"]["roic_percentile"], "66.67");
    assert_eq!(peers["data"]["top_peers"].as_array().unwrap().len(), 2);

    // Both watchlist additions resolve a CIK before refreshing the synthetic lake.
    store::write_json_atomic(
        &paths.sec_tickers_cache(),
        &json!({
            "0": {"ticker": "PTC", "cik_str": "0000857005"},
            "1": {"ticker": "NVDA", "cik_str": "0001045810"}
        }),
    )
    .unwrap();
    let added = run(
        &paths,
        &[
            "add".into(),
            "PTC".into(),
            "--bucket".into(),
            "core".into(),
            "--name".into(),
            "PTC Inc.".into(),
            "--circle".into(),
            "CAD/PLM".into(),
            "--allow-unverified-feynman".into(),
        ],
    )
    .unwrap();
    assert_eq!(added["ok"], true);
    let ptc_screen = run(
        &paths,
        &[
            "universe".into(),
            "screen".into(),
            "--query".into(),
            "PTC".into(),
        ],
    )
    .unwrap();
    assert_eq!(ptc_screen["data"]["rows"][0]["in_watchlist"], true);
    assert_eq!(ptc_screen["data"]["rows"][0]["bucket_opt"], "core");

    fs::write(paths.lake_db_path(), b"corrupt-duckdb").unwrap();
    let add_db_err = run(
        &paths,
        &[
            "add".into(),
            "NVDA".into(),
            "--bucket".into(),
            "watch".into(),
        ],
    )
    .unwrap_err();
    assert!(
        add_db_err.to_string().contains("m3.duckdb"),
        "unexpected add error: {add_db_err:#}"
    );
    // Opening DuckDB before mutating watchlist.json guarantees no partial write on lock/open failure.
    let wl_after_db_err = store::load_watchlist(&paths).unwrap();
    assert!(
        !wl_after_db_err.companies.iter().any(|c| c.ticker == "NVDA"),
        "NVDA must not be partially written to watchlist.json when m3.duckdb fails to open"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_status_and_report_suppress_expired_quote_and_warrant_strike_status() {
    let dir = std::env::temp_dir().join(format!(
        "m3-cli-status-consistency-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    let now_ms = store::now_ms();
    let stale_ms = now_ms.saturating_sub(10 * 24 * 60 * 60 * 1000);

    let acme_raw = br#"{
        "entityName": "ACME CORP",
        "facts": { "us-gaap": {
            "Revenues": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":1000000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "GrossProfit": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":600000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "OperatingIncomeLoss": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "IncomeTaxExpenseBenefit": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":60000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":260000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":20000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "ShareBasedCompensation": { "units": { "USD": [
                {"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                {"end":"2025-12-31","val":200000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "LongTermDebtNoncurrent": { "units": { "USD": [
                {"end":"2025-12-31","val":50000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "StockholdersEquity": { "units": { "USD": [
                {"end":"2025-12-31","val":800000000,"form":"10-K","filed":"2026-02-10"}
            ]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                {"start":"2025-01-01","end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-10"}
            ]}}
        }}
    }"#;

    let assumptions = ValuationAssumptions {
        multiple_low: Decimal::from(18),
        multiple_high: Decimal::from(22),
        target_return_pct: Decimal::from(10),
        expected_growth_pct: Decimal::from(7),
        strike_price_override: None,
    };
    let acme_entry = CompanyEntry {
        ticker: "ACME".into(),
        name: "Acme Corp.".into(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0000000100".into()),
        currency: "USD".into(),
        circle: "Software".into(),
        too_hard_reason: None,
        assumptions: assumptions.clone(),
    };
    let warrant_entry = CompanyEntry {
        ticker: "SBCWW".into(),
        name: "SBC Warrant".into(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0001930313".into()),
        currency: "USD".into(),
        circle: "Healthcare".into(),
        too_hard_reason: None,
        assumptions,
    };
    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![acme_entry.clone(), warrant_entry],
        },
    )
    .unwrap();
    store::save_journal(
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

    let acme_facts = m3_core::edgar::parse_companyfacts_bytes(
        acme_raw,
        "ACME",
        "0000000100",
        "https://sec.test",
        now_ms,
    )
    .unwrap();
    let sbcww_facts = m3_core::edgar::parse_companyfacts_bytes(
        acme_raw,
        "SBCWW",
        "0001930313",
        "https://sec.test",
        now_ms,
    )
    .unwrap();
    store::write_json_atomic(&paths.sec_facts_summary_path("ACME"), &acme_facts).unwrap();
    store::write_json_atomic(&paths.sec_facts_summary_path("SBCWW"), &sbcww_facts).unwrap();

    let stale_price = m3_core::model::PriceSnapshot {
        schema_version: 1,
        symbol: "ACME".into(),
        price: Decimal::from(10),
        previous_close: Some(Decimal::from(10)),
        currency: "USD".into(),
        exchange: "Nasdaq".into(),
        market_time_ms: Some(stale_ms),
        fetched_at_ms: stale_ms,
        source_url: "https://example.test/acme".into(),
    };
    let fresh_warrant_price = m3_core::model::PriceSnapshot {
        schema_version: 1,
        symbol: "SBCWW".into(),
        price: Decimal::from(5),
        previous_close: Some(Decimal::from(5)),
        currency: "USD".into(),
        exchange: "Nasdaq".into(),
        market_time_ms: Some(now_ms),
        fetched_at_ms: now_ms,
        source_url: "https://example.test/sbcww".into(),
    };
    let expired_benchmark = m3_core::model::PriceSnapshot {
        schema_version: 1,
        symbol: "^GSPC".into(),
        price: Decimal::from(5000),
        previous_close: Some(Decimal::from(5000)),
        currency: "USD".into(),
        exchange: "SNP".into(),
        market_time_ms: Some(stale_ms),
        fetched_at_ms: stale_ms,
        source_url: "https://example.test/gspc".into(),
    };
    store::write_json_atomic(&paths.price_path("ACME"), &stale_price).unwrap();
    store::write_json_atomic(&paths.price_path("SBCWW"), &fresh_warrant_price).unwrap();
    store::write_json_atomic(&paths.price_path("^GSPC"), &expired_benchmark).unwrap();

    // Seed a stale cached report claiming InStrikeZone from an old quote.
    let mut stale_cached_report = m3_core::calculator::build_report(
        &acme_entry,
        Some(&acme_facts),
        Some(&stale_price),
        stale_ms,
    );
    stale_cached_report.status = m3_core::model::StrikeZoneStatus::InStrikeZone;
    store::write_json_atomic(&paths.computed_report_path("ACME"), &stale_cached_report).unwrap();

    let status = run(&paths, &["status".into()]).unwrap();
    assert_eq!(status["data"]["benchmark"], serde_json::Value::Null);
    let acme_row = &status["data"]["companies"][0];
    assert_eq!(acme_row["ticker"], "ACME");
    assert_eq!(acme_row["status"], "wait");
    assert_eq!(acme_row["price"], serde_json::Value::Null);
    assert_eq!(acme_row["distance_to_strike_pct"], serde_json::Value::Null);
    assert_eq!(acme_row["strict_fcf_yield_pct"], serde_json::Value::Null);

    let sbcww_row = &status["data"]["companies"][1];
    assert_eq!(sbcww_row["ticker"], "SBCWW");
    assert_ne!(sbcww_row["status"], "in_strike_zone");
    assert_eq!(sbcww_row["strike_price"], serde_json::Value::Null);
    assert_eq!(sbcww_row["distance_to_strike_pct"], serde_json::Value::Null);
    assert_eq!(sbcww_row["strict_fcf_yield_pct"], serde_json::Value::Null);

    let acme_rep = run(&paths, &["report".into(), "ACME".into()]).unwrap();
    assert_eq!(acme_rep["data"]["status"], "wait");
    assert_eq!(acme_rep["data"]["price"], serde_json::Value::Null);

    let sbcww_rep = run(&paths, &["report".into(), "SBCWW".into()]).unwrap();
    assert_ne!(sbcww_rep["data"]["status"], "in_strike_zone");
    assert_eq!(
        sbcww_rep["data"]["fy_valuation"]["strike_price"],
        serde_json::Value::Null
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_l1_events_inbox_and_universe_similar_validation_and_queries() {
    use m3_core::{
        lake_l1::{DocChunkRow, LakeEventRow, SignalEvidence, SignalInboxRow},
        latent::{
            LOCAL_EMBEDDING_DIM, LOCAL_EMBEDDING_MODEL, encode_embedding_json, local_embed,
            sha256_hex,
        },
    };

    let dir = std::env::temp_dir().join(format!(
        "m3-cli-l1-suite-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: Vec::new(),
        },
    )
    .unwrap();

    // Empty-lake defaults for events list & inbox list; unsynced error for similar & triage.
    let empty_ev = run(&paths, &["events".into(), "list".into()]).unwrap();
    assert_eq!(empty_ev["ok"], true);
    assert_eq!(empty_ev["data"]["count"], 0);

    let empty_inbox = run(&paths, &["inbox".into(), "list".into()]).unwrap();
    assert_eq!(empty_inbox["ok"], true);
    assert_eq!(empty_inbox["data"]["count"], 0);

    let sim_unsynced = run(
        &paths,
        &["universe".into(), "similar".into(), "ADSK".into()],
    )
    .unwrap_err();
    assert!(sim_unsynced.to_string().contains("m3 universe sync"));

    let triage_unsynced = run(
        &paths,
        &[
            "inbox".into(),
            "triage".into(),
            "sig-1".into(),
            "--status".into(),
            "watch".into(),
        ],
    )
    .unwrap_err();
    assert!(triage_unsynced.to_string().contains("m3 universe sync"));

    // Flag validation checks.
    assert!(
        run(
            &paths,
            &[
                "events".into(),
                "catchup".into(),
                "--max-ciks".into(),
                "0".into()
            ]
        )
        .is_err()
    );
    assert!(
        run(
            &paths,
            &[
                "inbox".into(),
                "list".into(),
                "--status".into(),
                "bogus".into()
            ]
        )
        .is_err()
    );
    assert!(
        run(
            &paths,
            &[
                "inbox".into(),
                "list".into(),
                "--kind".into(),
                "bogus".into()
            ]
        )
        .is_err()
    );
    assert!(run(&paths, &["inbox".into(), "triage".into(), "sig-1".into()]).is_err());
    assert!(
        run(
            &paths,
            &[
                "universe".into(),
                "similar".into(),
                "--limit".into(),
                "201".into(),
                "ADSK".into()
            ]
        )
        .is_err()
    );

    let snapshot = vec![
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "ADSK",
            cik: "0000769397",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(28),
            gm_5y: Some(91),
            sbc_ocf: Some(42),
            share_3y: Some(-2),
            dist: Some(12),
            fcf_yield: Some(4),
            quality: 82,
        }),
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "PTC",
            cik: "0000857005",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(22),
            gm_5y: Some(80),
            sbc_ocf: Some(18),
            share_3y: Some(1),
            dist: Some(-5),
            fcf_yield: Some(5),
            quality: 86,
        }),
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "BAC",
            cik: "0000070858",
            sic: Some(6021),
            sic_desc: Some("National Commercial Banks"),
            is_financial: true,
            roic_5y: Some(40),
            gm_5y: Some(95),
            sbc_ocf: Some(5),
            share_3y: Some(-3),
            dist: Some(-10),
            fcf_yield: Some(8),
            quality: 0,
        }),
    ];

    {
        let db = LakeDb::open(&paths).unwrap();
        let mut db_mut = db;
        db_mut
            .replace_sec_lake_data(&[], &[], &[], &snapshot)
            .unwrap();
        db_mut.ensure_l1_schema(&paths).unwrap();

        let adsk_text = "Autodesk builds enterprise engineering CAD design and subscription construction software.";
        let ptc_text = "PTC provides industrial engineering CAD and PLM subscription software for manufacturing.";
        let bac_text =
            "Bank of America provides commercial banking deposits and consumer credit loans.";
        let chunks = vec![
            DocChunkRow {
                chunk_id: "chunk-adsk-1".into(),
                cik: "0000769397".into(),
                ticker: "ADSK".into(),
                doc_type: "10-K".into(),
                source_id: "acc-adsk-1".into(),
                period_end: Some("2026-01-31".into()),
                filing_date: Some("2026-03-10".into()),
                section: "item_1".into(),
                title: "Business".into(),
                content: adsk_text.into(),
                content_sha256: sha256_hex(adsk_text.as_bytes()),
                source_url: "https://www.sec.gov/Archives/edgar/data/769397/adsk.htm".into(),
                embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                embedding_dim: LOCAL_EMBEDDING_DIM,
                embedding_json: encode_embedding_json(&local_embed(adsk_text)),
            },
            DocChunkRow {
                chunk_id: "chunk-ptc-1".into(),
                cik: "0000857005".into(),
                ticker: "PTC".into(),
                doc_type: "10-K".into(),
                source_id: "acc-ptc-1".into(),
                period_end: Some("2025-09-30".into()),
                filing_date: Some("2025-11-15".into()),
                section: "item_1".into(),
                title: "Business".into(),
                content: ptc_text.into(),
                content_sha256: sha256_hex(ptc_text.as_bytes()),
                source_url: "https://www.sec.gov/Archives/edgar/data/857005/ptc.htm".into(),
                embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                embedding_dim: LOCAL_EMBEDDING_DIM,
                embedding_json: encode_embedding_json(&local_embed(ptc_text)),
            },
            DocChunkRow {
                chunk_id: "chunk-bac-1".into(),
                cik: "0000070858".into(),
                ticker: "BAC".into(),
                doc_type: "10-K".into(),
                source_id: "acc-bac-1".into(),
                period_end: Some("2025-12-31".into()),
                filing_date: Some("2026-02-20".into()),
                section: "item_1".into(),
                title: "Business".into(),
                content: bac_text.into(),
                content_sha256: sha256_hex(bac_text.as_bytes()),
                source_url: "https://www.sec.gov/Archives/edgar/data/70858/bac.htm".into(),
                embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                embedding_dim: LOCAL_EMBEDDING_DIM,
                embedding_json: encode_embedding_json(&local_embed(bac_text)),
            },
        ];
        db_mut.upsert_doc_chunks(&chunks).unwrap();

        db_mut
            .upsert_events(&[LakeEventRow {
                event_id: "ev-ptc-8k".into(),
                source: "sec_edgar".into(),
                cik: Some("0000857005".into()),
                ticker: Some("PTC".into()),
                event_type: "sec_8k".into(),
                occurred_at_ms: 1_795_450_000_000,
                filing_date: Some("2026-11-20".into()),
                title: "PTC Form 8-K Item 2.02".into(),
                summary: "Strong recurring ARR growth".into(),
                url: "https://www.sec.gov/Archives/edgar/data/857005/8k.htm".into(),
                metadata_json: "{}".into(),
                processed_mask: 0,
            }])
            .unwrap();

        db_mut
            .upsert_signals(&[
                SignalInboxRow {
                    signal_id: "sig-ptc-disc".into(),
                    kind: SignalKind::Discovery,
                    score: 0.91,
                    primary_ticker: "PTC".into(),
                    tickers: vec!["PTC".into()],
                    title: "PTC 新浮现高质量击球候选".into(),
                    summary: "5Y ROIC 22%, 位于击球区".into(),
                    evidence: vec![SignalEvidence {
                        chunk_id: Some("chunk-ptc-1".into()),
                        ticker: "PTC".into(),
                        doc_type: "10-K".into(),
                        section: "item_1".into(),
                        filing_date: Some("2025-11-15".into()),
                        title: "Business".into(),
                        quote: ptc_text.into(),
                        source_url: "https://www.sec.gov/Archives/edgar/data/857005/ptc.htm".into(),
                        similarity: 0.91,
                    }],
                    status: SignalStatus::Unread,
                    event_id: Some("ev-ptc-8k".into()),
                    created_at_ms: 1_795_450_000_000,
                    updated_at_ms: 1_795_450_000_000,
                },
                SignalInboxRow {
                    signal_id: "sig-adsk-ripple".into(),
                    kind: SignalKind::Ripple,
                    score: 0.77,
                    primary_ticker: "ADSK".into(),
                    tickers: vec!["ADSK".into(), "PTC".into()],
                    title: "PTC 8-K 隐空间传导至 ADSK".into(),
                    summary: "工业 CAD 订阅景气度共振".into(),
                    evidence: Vec::new(),
                    status: SignalStatus::Unread,
                    event_id: Some("ev-ptc-8k".into()),
                    created_at_ms: 1_795_450_000_000,
                    updated_at_ms: 1_795_450_000_000,
                },
            ])
            .unwrap();
    }

    // `m3 events catchup --skip-sec --skip-news --skip-docs` offline check.
    let catchup = run(
        &paths,
        &[
            "events".into(),
            "catchup".into(),
            "--skip-sec".into(),
            "--skip-news".into(),
            "--skip-docs".into(),
            "--max-ciks".into(),
            "5".into(),
            "--max-docs".into(),
            "2".into(),
            "--max-news-tickers".into(),
            "2".into(),
        ],
    )
    .unwrap();
    assert_eq!(catchup["ok"], true);
    assert_eq!(catchup["data"]["flagship_tokens_used"], 0);

    // `m3 events list`
    let ev_list = run(
        &paths,
        &[
            "events".into(),
            "list".into(),
            "--ticker".into(),
            "ptc".into(),
            "--type".into(),
            "sec_8k".into(),
            "--limit".into(),
            "10".into(),
        ],
    )
    .unwrap();
    assert_eq!(ev_list["ok"], true);
    assert_eq!(ev_list["data"]["count"], 1);
    assert_eq!(ev_list["data"]["events"][0]["event_id"], "ev-ptc-8k");

    // `m3 inbox list`
    let inbox_disc = run(
        &paths,
        &[
            "inbox".into(),
            "list".into(),
            "--status".into(),
            "unread".into(),
            "--kind".into(),
            "discovery".into(),
            "--limit".into(),
            "10".into(),
        ],
    )
    .unwrap();
    assert_eq!(inbox_disc["ok"], true);
    let disc_signals = inbox_disc["data"]["signals"].as_array().unwrap();
    let ptc_disc = disc_signals
        .iter()
        .find(|s| s["signal_id"] == "sig-ptc-disc")
        .expect("sig-ptc-disc should appear in unread discovery signals");
    assert_eq!(ptc_disc["evidence"][0]["doc_type"], "10-K");

    // `m3 inbox triage ... --promote-watch`
    let triaged = run(
        &paths,
        &[
            "inbox".into(),
            "triage".into(),
            "sig-ptc-disc".into(),
            "--status".into(),
            "watch".into(),
            "--promote-watch".into(),
        ],
    )
    .unwrap();
    assert_eq!(triaged["ok"], true);
    assert_eq!(triaged["data"]["signal"]["status"], "watch");
    assert_eq!(triaged["data"]["promoted_to_watch"]["ticker"], "PTC");
    assert_eq!(triaged["data"]["promoted_to_watch"]["bucket"], "watch");

    let unread_after = run(
        &paths,
        &[
            "inbox".into(),
            "list".into(),
            "--status".into(),
            "unread".into(),
        ],
    )
    .unwrap();
    let unread_signals = unread_after["data"]["signals"].as_array().unwrap();
    assert!(
        unread_signals
            .iter()
            .all(|s| s["signal_id"] != "sig-ptc-disc")
    );
    assert!(
        unread_signals
            .iter()
            .any(|s| s["signal_id"] == "sig-adsk-ripple")
    );

    // `m3 universe similar` (by ticker and by text + financial hard filter)
    let sim_ticker = run(
        &paths,
        &[
            "universe".into(),
            "similar".into(),
            "ADSK".into(),
            "--ticker".into(),
            "--limit".into(),
            "5".into(),
        ],
    )
    .unwrap();
    assert_eq!(sim_ticker["ok"], true);
    assert_eq!(sim_ticker["data"]["as_ticker"], true);
    assert_eq!(sim_ticker["data"]["count"], 1);
    assert_eq!(sim_ticker["data"]["hits"][0]["company"]["ticker"], "PTC");
    assert_eq!(
        sim_ticker["data"]["hits"][0]["company"]["in_watchlist"],
        true
    );

    let sim_query = run(
        &paths,
        &[
            "universe".into(),
            "similar".into(),
            "enterprise engineering CAD subscription software".into(),
            "--min-roic".into(),
            "20".into(),
            "--max-sbc-ocf".into(),
            "25".into(),
            "--exclude-financials".into(),
            "--limit".into(),
            "5".into(),
        ],
    )
    .unwrap();
    assert_eq!(sim_query["ok"], true);
    assert_eq!(sim_query["data"]["count"], 1);
    assert_eq!(sim_query["data"]["hits"][0]["company"]["ticker"], "PTC");

    let sim_with_fin = run(
        &paths,
        &[
            "universe".into(),
            "similar".into(),
            "banking deposits credit".into(),
            "--include-financials".into(),
            "--limit".into(),
            "5".into(),
        ],
    )
    .unwrap();
    assert_eq!(sim_with_fin["ok"], true);
    assert_eq!(sim_with_fin["data"]["hits"][0]["company"]["ticker"], "BAC");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_add_core_and_journal_paper_buy_enforce_feynman_gate_with_explicit_override() {
    let dir = std::env::temp_dir().join(format!("m3-cli-feynman-gate-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: Vec::new(),
        },
    )
    .unwrap();
    store::save_journal(
        &paths,
        &DecisionJournal {
            schema_version: 1,
            account_note: "test".into(),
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

    // 1. `m3 add --bucket core` fails closed with structured FEYNMAN_GATE_REQUIRED payload.
    let add_err = run(
        &paths,
        &[
            "add".into(),
            "CSU.TO".into(),
            "--bucket".into(),
            "core".into(),
            "--name".into(),
            "Constellation Software".into(),
        ],
    )
    .expect_err("unverified m3 add --bucket core must fail");
    let add_payload = error_payload(&add_err);
    assert_eq!(add_payload["ok"], false);
    assert_eq!(add_payload["error_code"], store::FEYNMAN_GATE_ERROR_CODE);
    assert!(
        add_payload["remediation"]
            .as_str()
            .is_some_and(|s| s.contains("--allow-unverified-feynman"))
    );

    // 2. `m3 journal record --action paper_buy` fails closed with FEYNMAN_GATE_REQUIRED.
    let buy_err = run(
        &paths,
        &[
            "journal".into(),
            "record".into(),
            "--ticker".into(),
            "CSU.TO".into(),
            "--action".into(),
            "paper_buy".into(),
            "--shares".into(),
            "3".into(),
            "--note".into(),
            "Attempt bypass".into(),
        ],
    )
    .expect_err("unverified m3 journal record paper_buy must fail");
    let buy_payload = error_payload(&buy_err);
    assert_eq!(buy_payload["ok"], false);
    assert_eq!(buy_payload["error_code"], store::FEYNMAN_GATE_ERROR_CODE);
    assert!(buy_payload["remediation"].as_str().is_some());

    // 3. Explicit human CLI override succeeds for both commands.
    let add_ok = run(
        &paths,
        &[
            "add".into(),
            "CSU.TO".into(),
            "--bucket".into(),
            "core".into(),
            "--name".into(),
            "Constellation Software".into(),
            "--allow-unverified-feynman".into(),
        ],
    )
    .unwrap();
    assert_eq!(add_ok["ok"], true);
    assert_eq!(add_ok["data"]["bucket"], "core");

    let buy_ok = run(
        &paths,
        &[
            "journal".into(),
            "record".into(),
            "--ticker".into(),
            "CSU.TO".into(),
            "--action".into(),
            "paper_buy".into(),
            "--shares".into(),
            "3".into(),
            "--note".into(),
            "Human CLI override".into(),
            "--allow-unverified-feynman".into(),
        ],
    )
    .unwrap();
    assert_eq!(buy_ok["ok"], true);
    assert_eq!(buy_ok["data"]["action"], "PAPER_BUY");

    let _ = fs::remove_dir_all(&dir);
}

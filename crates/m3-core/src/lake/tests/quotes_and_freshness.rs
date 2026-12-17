#![allow(unused_imports)]
use super::*;
use crate::lake::{parquet::*, quotes_watchlist::*, row_codec::*};
use crate::proactive::{BriefingPeriod, CircleBriefing, SignalTriageRecord, TriageVerdict};
use duckdb::{OptionalExt, params};
use rust_decimal::Decimal;
use std::{
    collections::{HashMap, HashSet},
    fs,
    time::Instant,
};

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

#[test]
fn reconcile_prices_daily_resolves_chained_colliding_trade_dates() {
    let paths = temp_paths("reconcile-collisions");
    let db = LakeDb::open(&paths).unwrap();
    db.conn
        .execute_batch(
            "INSERT INTO prices_daily VALUES
                ('AAPL', '2026-11-23', 200.0, NULL, 'USD', 'NMS', 1795208402000, 100, 'https://p1'),
                ('AAPL', '2026-11-20', 190.0, NULL, 'USD', 'NMS', 1795122002000, 90, 'https://p2');",
        )
        .unwrap();
    drop(db);

    let reopened = LakeDb::open(&paths).unwrap();
    let count_23: i64 = reopened
        .conn
        .query_row(
            "SELECT COUNT(*) FROM prices_daily WHERE symbol = 'AAPL' AND trade_date = '2026-11-23'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count_23, 0);
    let (p20, mkt20): (Decimal, u64) = reopened
        .conn
        .query_row(
            "SELECT price, market_time_ms FROM prices_daily WHERE symbol = 'AAPL' AND trade_date = '2026-11-20'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let (p19, mkt19): (Decimal, u64) = reopened
        .conn
        .query_row(
            "SELECT price, market_time_ms FROM prices_daily WHERE symbol = 'AAPL' AND trade_date = '2026-11-19'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(p20, Decimal::from(200));
    assert_eq!(mkt20, 1_795_208_402_000);
    assert_eq!(p19, Decimal::from(190));
    assert_eq!(mkt19, 1_795_122_002_000);

    drop(reopened);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn quote_commit_enforces_ticker_pool_basis_and_monotonic_watermark() {
    let paths = temp_paths("quote-invariants");
    let mut db = LakeDb::open(&paths).unwrap();
    let comp = vec![LakeCompanyRow {
        cik: "0000001001".into(),
        ticker: "AAA".into(),
        name: "AAA Corp".into(),
        exchange: "NYSE".into(),
        sic: Some(3571),
        sic_description: None,
        is_financial: false,
        is_active: true,
    }];
    let ann = vec![LakeAnnualRow {
        cik: "0000001001".into(),
        ticker: "AAA".into(),
        fiscal_year: 2025,
        label: "FY2025".into(),
        period_end: "2025-12-31".into(),
        filed: Some("2026-02-15".into()),
        revenue: Decimal::from(1_000_000),
        gross_profit: Decimal::from(500_000),
        gross_margin_pct: Some(Decimal::from(50)),
        ebit: Decimal::from(200_000),
        nopat: Some(Decimal::from(150_000)),
        invested_capital: Some(Decimal::from(500_000)),
        roic_pct: Some(Decimal::from(30)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(28)),
        ocf: Decimal::from(220_000),
        capex: Decimal::from(20_000),
        fcf: Decimal::from(200_000),
        sbc: Some(Decimal::from(10_000)),
        strict_owner_earnings: Some(Decimal::from(190_000)),
        sbc_to_ocf_pct: Some(Decimal::new(455, 2)),
        buybacks: Some(Decimal::from(50_000)),
        cash_and_st: Some(Decimal::from(100_000)),
        total_debt: Some(Decimal::ZERO),
        net_debt: Some(Decimal::from(-100_000)),
        equity: Decimal::from(600_000),
        diluted_shares: Decimal::from(100_000),
        ending_shares: Decimal::from(100_000),
        raw_sha256: "sha1".into(),
        provenance_json: "[]".into(),
    }];
    let mut snap = make_universe_row(TestRowSpec {
        ticker: "AAA",
        cik: "0000001001",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(30)),
        gm: Some(Decimal::from(50)),
        fcf_yield: Some(Decimal::from(4)),
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-5)),
        quality: Decimal::from(85),
    });
    snap.raw_sha256 = Some("sha1".into());
    db.replace_sec_lake_data_with_watermarks(&comp, &ann, &[], &[snap], &[])
        .unwrap();

    let bad_updates = vec![
        QuoteSnapshotUpdate {
            cik: "0000001001".into(),
            expected_ticker: "BBB".into(),
            expected_raw_sha256: Some("sha1".into()),
            expected_latest_filing_end: Some("2025-12-31".into()),
            expected_basis_period_end: Some("2025-12-31".into()),
            quote_market_time_ms: Some(1_795_208_402_000),
            quote_fetched_at_ms: 2_000,
            latest_price: Some(Decimal::from(111)),
            strike_price: Some(Decimal::from(110)),
            distance_to_strike_pct: Some(Decimal::from(1)),
            strict_fcf_yield_pct: Some(Decimal::from(3)),
        },
        QuoteSnapshotUpdate {
            cik: "0000001001".into(),
            expected_ticker: "AAA".into(),
            expected_raw_sha256: Some("sha1".into()),
            expected_latest_filing_end: Some("2024-12-31".into()),
            expected_basis_period_end: Some("2025-12-31".into()),
            quote_market_time_ms: Some(1_795_208_402_000),
            quote_fetched_at_ms: 2_000,
            latest_price: Some(Decimal::from(112)),
            strike_price: Some(Decimal::from(110)),
            distance_to_strike_pct: Some(Decimal::from(2)),
            strict_fcf_yield_pct: Some(Decimal::from(3)),
        },
        QuoteSnapshotUpdate {
            cik: "0000001001".into(),
            expected_ticker: "AAA".into(),
            expected_raw_sha256: Some("sha1".into()),
            expected_latest_filing_end: Some("2025-12-31".into()),
            expected_basis_period_end: Some("2026-09-30".into()),
            quote_market_time_ms: Some(1_795_208_402_000),
            quote_fetched_at_ms: 2_000,
            latest_price: Some(Decimal::from(113)),
            strike_price: Some(Decimal::from(110)),
            distance_to_strike_pct: Some(Decimal::from(3)),
            strict_fcf_yield_pct: Some(Decimal::from(3)),
        },
    ];
    db.upsert_prices_and_update_snapshot(&[], &bad_updates, &[])
        .unwrap();
    assert_eq!(
        db.query_peers("AAA", 1).unwrap().target.latest_price,
        Some(Decimal::from(100))
    );

    let good_wm = SyncWatermark {
        source_key: "yahoo_prices".into(),
        cursor: Some("2026-11-20".into()),
        etag: None,
        last_modified: None,
        synced_at_ms: 2_000,
    };
    let older_wm = SyncWatermark {
        source_key: "yahoo_prices".into(),
        cursor: Some("2026-11-19".into()),
        etag: None,
        last_modified: None,
        synced_at_ms: 9_999,
    };
    db.upsert_prices_and_update_snapshot(
        &[LakePriceDailyRow {
            symbol: "AAA".into(),
            trade_date: "2026-11-20".into(),
            price: Decimal::from(120),
            previous_close: None,
            currency: "USD".into(),
            exchange: "NYSE".into(),
            market_time_ms: Some(1_795_208_402_000),
            fetched_at_ms: 2_000,
            source_url: "https://p".into(),
        }],
        &[QuoteSnapshotUpdate {
            cik: "0000001001".into(),
            expected_ticker: "AAA".into(),
            expected_raw_sha256: Some("sha1".into()),
            expected_latest_filing_end: Some("2025-12-31".into()),
            expected_basis_period_end: Some("2025-12-31".into()),
            quote_market_time_ms: Some(1_795_208_402_000),
            quote_fetched_at_ms: 2_000,
            latest_price: Some(Decimal::from(120)),
            strike_price: Some(Decimal::from(110)),
            distance_to_strike_pct: Some(Decimal::from(9)),
            strict_fcf_yield_pct: Some(Decimal::from(3)),
        }],
        &[good_wm],
    )
    .unwrap();
    assert_eq!(
        db.query_peers("AAA", 1).unwrap().target.latest_price,
        Some(Decimal::from(120))
    );

    // Regressing watermark cursor must be ignored even if synced_at_ms is higher.
    db.upsert_prices_and_update_snapshot(&[], &[], &[older_wm])
        .unwrap();
    assert_eq!(
        db.read_watermark("yahoo_prices")
            .unwrap()
            .unwrap()
            .cursor
            .as_deref(),
        Some("2026-11-20")
    );

    // Dropping from price pool prevents quote commit from writing latest_price back.
    db.sync_price_pool_flags(&HashSet::new()).unwrap();
    db.upsert_prices_and_update_snapshot(
        &[],
        &[QuoteSnapshotUpdate {
            cik: "0000001001".into(),
            expected_ticker: "AAA".into(),
            expected_raw_sha256: Some("sha1".into()),
            expected_latest_filing_end: Some("2025-12-31".into()),
            expected_basis_period_end: Some("2025-12-31".into()),
            quote_market_time_ms: Some(1_795_208_402_000),
            quote_fetched_at_ms: 2_500,
            latest_price: Some(Decimal::from(130)),
            strike_price: Some(Decimal::from(110)),
            distance_to_strike_pct: Some(Decimal::from(18)),
            strict_fcf_yield_pct: Some(Decimal::from(3)),
        }],
        &[],
    )
    .unwrap();
    assert!(
        db.query_peers("AAA", 1)
            .unwrap()
            .target
            .latest_price
            .is_none()
    );

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn screen_universe_handles_rounded_zero_oe_and_stale_quote_trade_date() {
    let paths = temp_paths("oe-boundary-stale-date");
    let mut db = LakeDb::open(&paths).unwrap();
    let comp = vec![
        LakeCompanyRow {
            cik: "0000000001".into(),
            ticker: "TINYPOS".into(),
            name: "Tiny Pos".into(),
            exchange: "NYSE".into(),
            sic: Some(3571),
            sic_description: None,
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0000000002".into(),
            ticker: "TINYNEG".into(),
            name: "Tiny Neg".into(),
            exchange: "NYSE".into(),
            sic: Some(3571),
            sic_description: None,
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0000000003".into(),
            ticker: "STALEQ".into(),
            name: "Stale Quote".into(),
            exchange: "NYSE".into(),
            sic: Some(3571),
            sic_description: None,
            is_financial: false,
            is_active: true,
        },
    ];
    let mut tiny_pos = make_universe_row(TestRowSpec {
        ticker: "TINYPOS",
        cik: "0000000001",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(25)),
        gm: Some(Decimal::from(40)),
        fcf_yield: Some(Decimal::from(5)),
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-10)),
        quality: Decimal::from(90),
    });
    tiny_pos.strict_owner_earnings = Some(Decimal::from_str("0.0000004").unwrap());

    let mut tiny_neg = make_universe_row(TestRowSpec {
        ticker: "TINYNEG",
        cik: "0000000002",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(25)),
        gm: Some(Decimal::from(40)),
        fcf_yield: Some(Decimal::from(5)),
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-10)),
        quality: Decimal::from(89),
    });
    tiny_neg.strict_owner_earnings = Some(Decimal::from_str("-0.0000004").unwrap());

    let stale_q = make_universe_row(TestRowSpec {
        ticker: "STALEQ",
        cik: "0000000003",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(25)),
        gm: Some(Decimal::from(40)),
        fcf_yield: Some(Decimal::from(5)),
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-15)),
        quality: Decimal::from(95),
    });
    let now_ms = store::now_ms();
    let fresh_mkt_ms = now_ms.saturating_sub(86_400_000);
    let fresh_date = crate::market::civil_iso_from_unix_secs((fresh_mkt_ms / 1000) as i64);
    let stale_mkt_ms = now_ms.saturating_sub(45 * 86_400_000);
    let stale_date = crate::market::civil_iso_from_unix_secs((stale_mkt_ms / 1000) as i64);
    let quote_times = HashMap::from([
        ("0000000001".to_owned(), fresh_mkt_ms),
        ("0000000002".to_owned(), fresh_mkt_ms),
        ("0000000003".to_owned(), stale_mkt_ms),
    ]);
    db.replace_sec_lake_data_with_quotes_and_watermarks(
        &comp,
        &[],
        &[],
        &[tiny_pos, tiny_neg, stale_q],
        &quote_times,
        &[],
    )
    .unwrap();
    db.upsert_prices_and_update_snapshot(
        &[
            LakePriceDailyRow {
                symbol: "TINYPOS".into(),
                trade_date: fresh_date,
                price: Decimal::from(100),
                previous_close: None,
                currency: "USD".into(),
                exchange: "NYSE".into(),
                market_time_ms: Some(fresh_mkt_ms),
                fetched_at_ms: now_ms,
                source_url: "https://p".into(),
            },
            LakePriceDailyRow {
                symbol: "STALEQ".into(),
                trade_date: stale_date,
                price: Decimal::from(95),
                previous_close: None,
                currency: "USD".into(),
                exchange: "NYSE".into(),
                market_time_ms: Some(stale_mkt_ms),
                fetched_at_ms: now_ms, // refreshed today, but quote is 45 days old
                source_url: "https://p".into(),
            },
        ],
        &[],
        &[],
    )
    .unwrap();

    let pos_oe_hits = db
        .screen_universe(&UniverseFilter {
            positive_strict_oe_only: true,
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert!(pos_oe_hits.iter().any(|r| r.ticker == "TINYPOS"));
    assert!(!pos_oe_hits.iter().any(|r| r.ticker == "TINYNEG"));

    let strike_hits = db
        .screen_universe(&UniverseFilter {
            strike_zone_only: true,
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert!(strike_hits.iter().any(|r| r.ticker == "TINYPOS"));
    assert!(!strike_hits.iter().any(|r| r.ticker == "STALEQ"));
    assert_eq!(db.universe_summary().unwrap().strike_zone_count, 1);

    // Removing the only fresh row leaves DB MAX(trade_date) at 45d ago; BOTH summary and screen must yield 0.
    db.conn
        .execute("DELETE FROM prices_daily WHERE symbol = 'TINYPOS'", [])
        .unwrap();
    assert_eq!(db.universe_summary().unwrap().strike_zone_count, 0);
    assert!(
        db.screen_universe(&UniverseFilter {
            strike_zone_only: true,
            limit: 10,
            ..Default::default()
        })
        .unwrap()
        .is_empty()
    );

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn drawer_and_universe_snapshot_read_consistent_duckdb_state_even_before_parquet_refresh() {
    let paths = temp_paths("drawer-snapshot-consistency");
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
    let ann_v1 = LakeAnnualRow {
        cik: "0000320193".into(),
        ticker: "AAPL".into(),
        fiscal_year: 2025,
        label: "FY2025".into(),
        period_end: "2025-09-27".into(),
        filed: Some("2025-11-01".into()),
        revenue: Decimal::from(100),
        gross_profit: Decimal::from(50),
        gross_margin_pct: Some(Decimal::from(50)),
        ebit: Decimal::from(30),
        nopat: Some(Decimal::from(24)),
        invested_capital: Some(Decimal::from(80)),
        roic_pct: Some(Decimal::from(30)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(25)),
        ocf: Decimal::from(35),
        capex: Decimal::from(5),
        fcf: Decimal::from(30),
        sbc: Some(Decimal::from(3)),
        strict_owner_earnings: Some(Decimal::from(27)),
        sbc_to_ocf_pct: Some(Decimal::from(8)),
        buybacks: Some(Decimal::from(20)),
        cash_and_st: Some(Decimal::from(20)),
        total_debt: Some(Decimal::from(40)),
        net_debt: Some(Decimal::from(20)),
        equity: Decimal::from(60),
        diluted_shares: Decimal::from(10),
        ending_shares: Decimal::from(10),
        raw_sha256: "sha_v1".into(),
        provenance_json: "[]".into(),
    };
    let snap_v1 = make_universe_row(TestRowSpec {
        ticker: "AAPL",
        cik: "0000320193",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(30)),
        gm: Some(Decimal::from(50)),
        fcf_yield: Some(Decimal::from(4)),
        sbc_ocf: Some(Decimal::from(8)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-5)),
        quality: Decimal::from(90),
    });
    db.replace_sec_lake_data_with_watermarks(
        &comp,
        std::slice::from_ref(&ann_v1),
        &[],
        &[snap_v1],
        &[],
    )
    .unwrap();
    db.export_all_parquets(&paths).unwrap();

    // Update DuckDB tables to FY2025 + FY2026 WITHOUT regenerating Parquet views yet (simulating mid-sync window).
    let mut ann_v2 = ann_v1.clone();
    ann_v2.fiscal_year = 2026;
    ann_v2.label = "FY2026".into();
    ann_v2.period_end = "2026-09-26".into();
    let snap_v2 = make_universe_row(TestRowSpec {
        ticker: "AAPL",
        cik: "0000320193",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(32)),
        gm: Some(Decimal::from(52)),
        fcf_yield: Some(Decimal::from(4)),
        sbc_ocf: Some(Decimal::from(8)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-5)),
        quality: Decimal::from(92),
    });
    db.replace_sec_lake_data_with_watermarks(&comp, &[ann_v1, ann_v2], &[], &[snap_v2], &[])
        .unwrap();
    drop(db);

    let ro_db = LakeDb::open_read_only_if_exists(&paths).unwrap().unwrap();
    let view_snap = ro_db
        .load_universe_snapshot(&UniverseFilter::default(), Some("0000320193"), 5)
        .unwrap();
    assert_eq!(view_snap.rows[0].quality_score, Decimal::from(92));
    let details = view_snap.selected_details.expect("drawer details");
    assert_eq!(details.row.quality_score, Decimal::from(92));
    assert_eq!(details.annuals.len(), 2);
    assert_eq!(details.annuals[1].label, "FY2026");

    let direct_details = ro_db
        .load_drawer_details_by_cik("0000320193", 5)
        .unwrap()
        .unwrap();
    assert_eq!(direct_details.annuals.len(), 2);
    assert_eq!(ro_db.get_annual_rows("AAPL").unwrap().len(), 2);

    drop(ro_db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn quote_ordering_strike_freshness_parity_and_share_class_invalidation_work() {
    let paths = temp_paths("quote-strike-sync");
    let mut db = LakeDb::open(&paths).unwrap();
    let now_ms = store::now_ms();
    let day_ms = 86_400_000u64;
    let stale_20d = now_ms.saturating_sub(20 * day_ms);
    let fresh_2d = now_ms.saturating_sub(2 * day_ms);
    let fresh_1d = now_ms.saturating_sub(day_ms);

    let comp = vec![
        LakeCompanyRow {
            cik: "0000001111".into(),
            ticker: "FOXA".into(),
            name: "Fox Class A".into(),
            exchange: "Nasdaq".into(),
            sic: Some(4833),
            sic_description: Some("TV".into()),
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0000002222".into(),
            ticker: "TINYPLUS".into(),
            name: "Tiny Boundary".into(),
            exchange: "NYSE".into(),
            sic: Some(3571),
            sic_description: Some("Tech".into()),
            is_financial: false,
            is_active: true,
        },
    ];
    let ann = vec![LakeAnnualRow {
        cik: "0000001111".into(),
        ticker: "FOXA".into(),
        fiscal_year: 2025,
        label: "FY2025".into(),
        period_end: "2025-06-30".into(),
        filed: Some("2025-08-15".into()),
        revenue: Decimal::from(1_000),
        gross_profit: Decimal::from(500),
        gross_margin_pct: Some(Decimal::from(50)),
        ebit: Decimal::from(200),
        nopat: Some(Decimal::from(150)),
        invested_capital: Some(Decimal::from(500)),
        roic_pct: Some(Decimal::from(30)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(30)),
        ocf: Decimal::from(200),
        capex: Decimal::from(20),
        fcf: Decimal::from(180),
        sbc: Some(Decimal::from(10)),
        strict_owner_earnings: Some(Decimal::from(170)),
        sbc_to_ocf_pct: Some(Decimal::from(5)),
        buybacks: Some(Decimal::ZERO),
        cash_and_st: Some(Decimal::from(100)),
        total_debt: Some(Decimal::ZERO),
        net_debt: Some(Decimal::from(-100)),
        equity: Decimal::from(500),
        diluted_shares: Decimal::from(100),
        ending_shares: Decimal::from(100),
        raw_sha256: "sha_fox".into(),
        provenance_json: "[]".into(),
    }];
    let mut foxa = make_universe_row(TestRowSpec {
        ticker: "FOXA",
        cik: "0000001111",
        sic: Some(4833),
        is_financial: false,
        roic: Some(Decimal::from(30)),
        gm: Some(Decimal::from(50)),
        fcf_yield: Some(Decimal::from(5)),
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-10)),
        quality: Decimal::from(90),
    });
    foxa.raw_sha256 = Some("sha_fox".into());

    // TINYPLUS has exact distance +1e-18 (above zero; must NOT enter strike zone in either summary or screen).
    let mut tiny_plus = make_universe_row(TestRowSpec {
        ticker: "TINYPLUS",
        cik: "0000002222",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(25)),
        gm: Some(Decimal::from(50)),
        fcf_yield: Some(Decimal::from(5)),
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from_str("0.000000000000000001").unwrap()),
        quality: Decimal::from(88),
    });
    tiny_plus.raw_sha256 = Some("sha_tiny".into());

    // 1. FOXA starts with 20d-stale strike timestamp; TINYPLUS has 1d-fresh timestamp.
    let quote_times = HashMap::from([
        ("0000001111".to_owned(), stale_20d),
        ("0000002222".to_owned(), fresh_1d),
    ]);
    db.replace_sec_lake_data_with_quotes_and_watermarks(
        &comp,
        &ann,
        &[],
        &[foxa.clone(), tiny_plus],
        &quote_times,
        &[],
    )
    .unwrap();

    let date_20d = crate::market::civil_iso_from_unix_secs((stale_20d / 1000) as i64);
    let date_2d = crate::market::civil_iso_from_unix_secs((fresh_2d / 1000) as i64);
    let date_1d = crate::market::civil_iso_from_unix_secs((fresh_1d / 1000) as i64);

    // Seed mixed-column timestamps on FOXA in prices_daily (older market_time with higher fetched_at_ms=9999,
    // and fresh_2d with fetched_at_ms=2000), while FOXA snapshot stays at stale_20d (not updated due to wrong sha).
    db.upsert_prices_and_update_snapshot(
        &[
            LakePriceDailyRow {
                symbol: "FOXA".into(),
                trade_date: date_20d,
                price: Decimal::from(90),
                previous_close: None,
                currency: "USD".into(),
                exchange: "Nasdaq".into(),
                market_time_ms: Some(stale_20d),
                fetched_at_ms: 9_999,
                source_url: "https://p".into(),
            },
            LakePriceDailyRow {
                symbol: "FOXA".into(),
                trade_date: date_2d.clone(),
                price: Decimal::from(95),
                previous_close: None,
                currency: "USD".into(),
                exchange: "Nasdaq".into(),
                market_time_ms: Some(fresh_2d),
                fetched_at_ms: 2_000,
                source_url: "https://p".into(),
            },
            LakePriceDailyRow {
                symbol: "TINYPLUS".into(),
                trade_date: date_1d,
                price: Decimal::from(100),
                previous_close: None,
                currency: "USD".into(),
                exchange: "NYSE".into(),
                market_time_ms: Some(fresh_1d),
                fetched_at_ms: 2_000,
                source_url: "https://p".into(),
            },
        ],
        &[QuoteSnapshotUpdate {
            cik: "0000001111".into(),
            expected_ticker: "FOXA".into(),
            expected_raw_sha256: Some("wrong_sha".into()),
            expected_latest_filing_end: None,
            expected_basis_period_end: None,
            quote_market_time_ms: Some(fresh_2d),
            quote_fetched_at_ms: 2_000,
            latest_price: Some(Decimal::from(95)),
            strike_price: Some(Decimal::from(100)),
            distance_to_strike_pct: Some(Decimal::from(-5)),
            strict_fcf_yield_pct: Some(Decimal::from(5)),
        }],
        &[],
    )
    .unwrap();

    // FOXA has a fresh prices_daily row, YET its strike itself was calculated from 20d-stale quote -> excluded!
    // TINYPLUS has +1e-18 distance -> excluded identically from BOTH summary and screen!
    assert_eq!(db.universe_summary().unwrap().strike_zone_count, 0);
    assert!(
        db.screen_universe(&UniverseFilter {
            strike_zone_only: true,
            limit: 20,
            ..Default::default()
        })
        .unwrap()
        .is_empty()
    );

    // 2. Column-mixing order check: update FOXA with (fresh_2d, fetched=3000); must NOT be blocked
    // by stale_20d's fetched=9999!
    db.upsert_prices_and_update_snapshot(
        &[LakePriceDailyRow {
            symbol: "FOXA".into(),
            trade_date: date_2d,
            price: Decimal::from(92),
            previous_close: None,
            currency: "USD".into(),
            exchange: "Nasdaq".into(),
            market_time_ms: Some(fresh_2d),
            fetched_at_ms: 3_000,
            source_url: "https://p".into(),
        }],
        &[QuoteSnapshotUpdate {
            cik: "0000001111".into(),
            expected_ticker: "FOXA".into(),
            expected_raw_sha256: Some("sha_fox".into()),
            expected_latest_filing_end: None,
            expected_basis_period_end: None,
            quote_market_time_ms: Some(fresh_2d),
            quote_fetched_at_ms: 3_000,
            latest_price: Some(Decimal::from(92)),
            strike_price: Some(Decimal::from(100)),
            distance_to_strike_pct: Some(Decimal::from(-8)),
            strict_fcf_yield_pct: Some(Decimal::from(5)),
        }],
        &[],
    )
    .unwrap();
    assert_eq!(db.universe_summary().unwrap().strike_zone_count, 1);
    assert_eq!(
        db.screen_universe(&UniverseFilter {
            strike_zone_only: true,
            limit: 20,
            ..Default::default()
        })
        .unwrap()
        .len(),
        1
    );

    // 3. Share-class / ticker switch on a preserved failed issuer invalidates stale quote & strike!
    let mut fox_comp = comp[0].clone();
    fox_comp.ticker = "FOX".into();
    let failed_fox = UniverseRow {
        ticker: "FOX".into(),
        cik: "0000001111".into(),
        name: "Fox Class B".into(),
        exchange: "Nasdaq".into(),
        sic: Some(4833),
        sic_description: Some("TV".into()),
        is_financial: false,
        latest_filing_end: None,
        years_of_data: 0,
        quality_score: Decimal::ZERO,
        in_price_pool: true,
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
        raw_sha256: None,
    };
    db.replace_sec_lake_data_with_watermarks(&[fox_comp], &[], &[], &[failed_fox], &[])
        .unwrap();
    let fox_details = db
        .load_drawer_details_by_cik("0000001111", 5)
        .unwrap()
        .unwrap();
    assert_eq!(fox_details.row.ticker, "FOX");
    assert!(fox_details.row.latest_price.is_none());
    assert!(fox_details.row.strike_price.is_none());
    assert!(fox_details.row.distance_to_strike_pct.is_none());
    assert_eq!(fox_details.annuals[0].ticker, "FOX");

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn sec_generation_guard_coverage_regression_share_switch_and_assumptions_guard_work() {
    let paths = temp_paths("sec-cov-share-assump");
    let mut db = LakeDb::open(&paths).unwrap();
    let now_ms = store::now_ms();
    let day_ms = 86_400_000u64;
    let fresh_ts = now_ms.saturating_sub(day_ms);

    let comp = vec![LakeCompanyRow {
        cik: "0000005555".into(),
        ticker: "FOXA".into(),
        name: "Fox Corp".into(),
        exchange: "Nasdaq".into(),
        sic: Some(4833),
        sic_description: Some("TV".into()),
        is_financial: false,
        is_active: true,
    }];
    let make_ann = |fy: i32, end: &str| LakeAnnualRow {
        cik: "0000005555".into(),
        ticker: "FOXA".into(),
        fiscal_year: fy,
        label: format!("FY{fy}"),
        period_end: end.into(),
        filed: Some("2026-08-01".into()),
        revenue: Decimal::from(1000),
        gross_profit: Decimal::from(500),
        gross_margin_pct: Some(Decimal::from(50)),
        ebit: Decimal::from(200),
        nopat: Some(Decimal::from(150)),
        invested_capital: Some(Decimal::from(600)),
        roic_pct: Some(Decimal::from(25)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(25)),
        ocf: Decimal::from(220),
        capex: Decimal::from(20),
        fcf: Decimal::from(200),
        sbc: Some(Decimal::from(10)),
        strict_owner_earnings: Some(Decimal::from(190)),
        sbc_to_ocf_pct: Some(Decimal::new(45, 1)),
        buybacks: Some(Decimal::ZERO),
        cash_and_st: Some(Decimal::from(100)),
        total_debt: Some(Decimal::from(50)),
        net_debt: Some(Decimal::from(-50)),
        equity: Decimal::from(600),
        diluted_shares: Decimal::from(10),
        ending_shares: Decimal::from(10),
        raw_sha256: "sha_5555".into(),
        provenance_json: "[]".into(),
    };
    let anns_5y = vec![
        make_ann(2022, "2022-06-30"),
        make_ann(2023, "2023-06-30"),
        make_ann(2024, "2024-06-30"),
        make_ann(2025, "2025-06-30"),
        make_ann(2026, "2026-06-30"),
    ];
    let ttm = vec![LakeTtmRow {
        cik: "0000005555".into(),
        ticker: "FOXA".into(),
        label: "TTM Q1".into(),
        period_end: "2026-09-30".into(),
        revenue: Decimal::from(1100),
        gross_profit: Decimal::from(550),
        gross_margin_pct: Some(Decimal::from(50)),
        ebit: Decimal::from(210),
        nopat: Some(Decimal::from(160)),
        invested_capital: Some(Decimal::from(600)),
        roic_pct: Some(Decimal::from(26)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(26)),
        ocf: Decimal::from(230),
        capex: Decimal::from(20),
        fcf: Decimal::from(210),
        sbc: Some(Decimal::from(10)),
        strict_owner_earnings: Some(Decimal::from(200)),
        sbc_to_ocf_pct: Some(Decimal::new(43, 1)),
        buybacks: Some(Decimal::ZERO),
        cash_and_st: Some(Decimal::from(110)),
        total_debt: Some(Decimal::from(50)),
        net_debt: Some(Decimal::from(-60)),
        equity: Decimal::from(620),
        diluted_shares: Decimal::from(10),
        ytd_period_label: "Q1".into(),
        ytd_start: "2026-07-01".into(),
        ytd_end: "2026-09-30".into(),
        ytd_revenue: Some(Decimal::from(260)),
        ytd_ocf: Some(Decimal::from(55)),
        ytd_capex: Some(Decimal::from(5)),
        ytd_sbc: Some(Decimal::from(2)),
        ytd_buybacks: Some(Decimal::ZERO),
        latest_quarter_label: None,
        latest_quarter_ocf: None,
        latest_quarter_capex: None,
        raw_sha256: "sha_5555".into(),
        provenance_json: "[]".into(),
    }];
    let mut foxa = make_universe_row(TestRowSpec {
        ticker: "FOXA",
        cik: "0000005555",
        sic: Some(4833),
        is_financial: false,
        roic: Some(Decimal::from(25)),
        gm: Some(Decimal::from(50)),
        fcf_yield: Some(Decimal::from(5)),
        sbc_ocf: Some(Decimal::from(4)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-5)),
        quality: Decimal::from(88),
    });
    foxa.years_of_data = 5;
    foxa.latest_filing_end = Some("2026-09-30".into());
    foxa.raw_sha256 = Some("sha_5555".into());

    let old_assump_dig = valuation_assumptions_digest(&ValuationAssumptions {
        multiple_low: Decimal::from(18),
        multiple_high: Decimal::from(22),
        target_return_pct: Decimal::from(10),
        expected_growth_pct: Decimal::from(8),
        strike_price_override: None,
    });
    let meta_init = HashMap::from([(
        "0000005555".to_owned(),
        SecSnapshotMeta {
            quote_market_time_ms: Some(fresh_ts),
            quote_fetched_at_ms: Some(now_ms),
            assumptions_digest: Some(old_assump_dig.clone()),
            assumptions: None,
            extractor_version: 2,
            quality_score_override: None,
        },
    )]);
    let wm_v3 = vec![SyncWatermark {
        source_key: WM_SEC_EXTRACTOR_VERSION.into(),
        cursor: Some(SEC_LAKE_EXTRACTOR_VERSION.into()),
        etag: None,
        last_modified: None,
        synced_at_ms: now_ms,
    }];
    db.replace_sec_lake_data_with_meta_and_commit_hook(
        &comp,
        &anns_5y,
        &ttm,
        &[foxa],
        &meta_init,
        &wm_v3,
        || Ok(()),
    )
    .unwrap();
    // Per-issuer extractor_version=2 (<3) must STILL trigger backfill despite global watermark=3!
    assert!(db.has_missing_exact_decimals().unwrap());
    assert_eq!(
        db.load_previous_sec_snapshot()
            .unwrap()
            .extractor_versions
            .get("0000005555")
            .copied(),
        Some(2)
    );

    // 1. Pre-commit hook failure rolls back transaction atomically leaving 5y+TTM intact.
    let mut partial_2y_row = make_universe_row(TestRowSpec {
        ticker: "BAD",
        cik: "0000005555",
        sic: Some(4833),
        is_financial: false,
        roic: Some(Decimal::from(10)),
        gm: Some(Decimal::from(40)),
        fcf_yield: None,
        sbc_ocf: None,
        share_3y: None,
        dist: None,
        quality: Decimal::from(30),
    });
    partial_2y_row.years_of_data = 2;
    assert!(
        db.replace_sec_lake_data_with_meta_and_commit_hook(
            &comp,
            &anns_5y[3..],
            &[],
            &[partial_2y_row.clone()],
            &HashMap::new(),
            &[],
            || Err(anyhow::anyhow!("simulated zip promotion failure")),
        )
        .is_err()
    );
    assert_eq!(db.get_annual_rows("FOXA").unwrap().len(), 5);

    // 2. Partial parse regression (5y+TTM -> 2y no TTM) + warrant ticker switch (FOXA -> FOXA-WT):
    // preserves 5y+TTM, keeps extractor_version=2, persists SHARE_BASIS_MISMATCH, suppresses strike!
    let mut warrant_comp = comp[0].clone();
    warrant_comp.ticker = "FOXA-WT".into();
    partial_2y_row.ticker = "FOXA-WT".into();
    db.replace_sec_lake_data_with_meta_and_commit_hook(
        &[warrant_comp],
        &anns_5y[3..],
        &[],
        &[partial_2y_row],
        &HashMap::new(),
        &[],
        || Ok(()),
    )
    .unwrap();
    let after_partial = db
        .load_drawer_details_by_cik("0000005555", 5)
        .unwrap()
        .unwrap();
    assert_eq!(after_partial.annuals.len(), 5);
    assert_eq!(after_partial.row.years_of_data, 5);
    assert_eq!(after_partial.row.ticker, "FOXA-WT");
    assert!(
        after_partial
            .row
            .warnings_json
            .contains("\"SHARE_BASIS_MISMATCH\"")
    );
    assert!(after_partial.row.warnings_count >= 1);
    assert!(after_partial.row.strike_price.is_none());
    assert!(after_partial.row.distance_to_strike_pct.is_none());
    assert!(after_partial.row.strict_fcf_yield_pct.is_none());
    assert_eq!(
        db.load_previous_sec_snapshot()
            .unwrap()
            .extractor_versions
            .get("0000005555")
            .copied(),
        Some(2)
    );
    assert!(
        db.load_previous_sec_snapshot()
            .unwrap()
            .ttm_ciks
            .contains("0000005555")
    );

    // 3. Stale expected_assumptions_digest & older fetch timestamp tie-break reject snapshot update.
    let mut comp2 = comp[0].clone();
    comp2.cik = "0000006666".into();
    comp2.ticker = "OKCO".into();
    let mut ok_row = make_universe_row(TestRowSpec {
        ticker: "OKCO",
        cik: "0000006666",
        sic: Some(4833),
        is_financial: false,
        roic: Some(Decimal::from(25)),
        gm: Some(Decimal::from(50)),
        fcf_yield: Some(Decimal::from(5)),
        sbc_ocf: Some(Decimal::from(4)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-5)),
        quality: Decimal::from(88),
    });
    ok_row.latest_filing_end = Some("2026-09-30".into());
    ok_row.raw_sha256 = Some("sha_6666".into());
    let new_assump_dig = valuation_assumptions_digest(&ValuationAssumptions {
        multiple_low: Decimal::from(25),
        multiple_high: Decimal::from(28),
        target_return_pct: Decimal::from(10),
        expected_growth_pct: Decimal::from(8),
        strike_price_override: None,
    });
    let meta_ok = HashMap::from([(
        "0000006666".to_owned(),
        SecSnapshotMeta {
            quote_market_time_ms: Some(fresh_ts),
            quote_fetched_at_ms: Some(now_ms + 5_000),
            assumptions_digest: Some(new_assump_dig.clone()),
            assumptions: None,
            extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
            quality_score_override: None,
        },
    )]);
    db.replace_sec_lake_data_with_meta_and_commit_hook(
        &[comp2],
        &[],
        &[],
        &[ok_row],
        &meta_ok,
        &[],
        || Ok(()),
    )
    .unwrap();

    let trade_date = crate::market::civil_iso_from_unix_secs((fresh_ts / 1000) as i64);
    let p_row = LakePriceDailyRow {
        symbol: "OKCO".into(),
        trade_date,
        price: Decimal::from(99),
        previous_close: None,
        currency: "USD".into(),
        exchange: "Nasdaq".into(),
        market_time_ms: Some(fresh_ts),
        fetched_at_ms: now_ms + 6_000,
        source_url: "https://p".into(),
    };
    let stale_assump_upd = QuoteSnapshotUpdate {
        cik: "0000006666".into(),
        expected_ticker: "OKCO".into(),
        expected_raw_sha256: Some("sha_6666".into()),
        expected_latest_filing_end: Some("2026-09-30".into()),
        expected_basis_period_end: None,
        quote_market_time_ms: Some(fresh_ts),
        quote_fetched_at_ms: now_ms + 6_000,
        latest_price: Some(Decimal::from(99)),
        strike_price: Some(Decimal::from(777)),
        distance_to_strike_pct: Some(Decimal::from(-10)),
        strict_fcf_yield_pct: Some(Decimal::from(6)),
    };
    db.upsert_prices_and_update_snapshot_with_assumptions(
        std::slice::from_ref(&p_row),
        &[stale_assump_upd],
        &HashMap::from([("0000006666".to_owned(), old_assump_dig)]),
        &[],
    )
    .unwrap();
    // Mismatched assumption revision must NOT overwrite strike=110 -> 777.
    assert_eq!(
        db.query_peers("OKCO", 1).unwrap().target.strike_price,
        Some(Decimal::from(110))
    );

    // Older fetched_at_ms on same market_time_ms must also be ignored even with matching digest.
    let older_fetch_upd = QuoteSnapshotUpdate {
        cik: "0000006666".into(),
        expected_ticker: "OKCO".into(),
        expected_raw_sha256: Some("sha_6666".into()),
        expected_latest_filing_end: Some("2026-09-30".into()),
        expected_basis_period_end: None,
        quote_market_time_ms: Some(fresh_ts),
        quote_fetched_at_ms: now_ms + 1_000,
        latest_price: Some(Decimal::from(88)),
        strike_price: Some(Decimal::from(888)),
        distance_to_strike_pct: Some(Decimal::from(-12)),
        strict_fcf_yield_pct: Some(Decimal::from(7)),
    };
    db.upsert_prices_and_update_snapshot_with_assumptions(
        &[p_row],
        &[older_fetch_upd],
        &HashMap::from([("0000006666".to_owned(), new_assump_dig)]),
        &[],
    )
    .unwrap();
    assert_eq!(
        db.query_peers("OKCO", 1).unwrap().target.strike_price,
        Some(Decimal::from(110))
    );

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

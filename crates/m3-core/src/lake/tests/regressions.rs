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
fn round11_assumptions_edit_during_parse_and_watchlist_edit_during_quotes_sync_atomically() {
    let paths = temp_paths("round11-races");
    let mut db = LakeDb::open(&paths).unwrap();
    let now_ms = store::now_ms();
    let empty_q = HashMap::new();

    let make_comp = |cik: &str, ticker: &str| LakeCompanyRow {
        cik: cik.into(),
        ticker: ticker.into(),
        name: format!("{ticker} Corp"),
        exchange: "NASDAQ".into(),
        sic: Some(7372),
        sic_description: Some("Software".into()),
        is_financial: false,
        is_active: true,
    };
    let make_ann = |cik: &str, ticker: &str, fy: i32| LakeAnnualRow {
        cik: cik.into(),
        ticker: ticker.into(),
        fiscal_year: fy,
        label: format!("FY{fy}"),
        period_end: format!("{fy}-12-31"),
        filed: Some(format!("{}-02-15", fy + 1)),
        revenue: Decimal::from(500),
        gross_profit: Decimal::from(350),
        gross_margin_pct: Some(Decimal::from(70)),
        ebit: Decimal::from(150),
        nopat: Some(Decimal::from(120)),
        invested_capital: Some(Decimal::from(400)),
        roic_pct: Some(Decimal::from(30)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(28)),
        ocf: Decimal::from(140),
        capex: Decimal::from(20),
        fcf: Decimal::from(120),
        sbc: Some(Decimal::from(10)),
        strict_owner_earnings: Some(Decimal::from(110)), // OE/sh = 11
        sbc_to_ocf_pct: Some(Decimal::new(714, 2)),
        buybacks: Some(Decimal::ZERO),
        cash_and_st: Some(Decimal::from(100)),
        total_debt: Some(Decimal::from(50)),
        net_debt: Some(Decimal::from(-50)),
        equity: Decimal::from(450),
        diluted_shares: Decimal::from(10),
        ending_shares: Decimal::from(10),
        raw_sha256: format!("sha-{ticker}-{fy}"),
        provenance_json: "[]".into(),
    };
    let make_snap = |cik: &str,
                     ticker: &str,
                     q: i64,
                     in_wl: bool,
                     in_pool: bool,
                     strike: i64,
                     px: Option<i64>| UniverseRow {
        ticker: ticker.into(),
        cik: cik.into(),
        name: format!("{ticker} Corp"),
        exchange: "NASDAQ".into(),
        sic: Some(7372),
        sic_description: Some("Software".into()),
        is_financial: false,
        latest_filing_end: Some("2025-12-31".into()),
        years_of_data: 5,
        quality_score: Decimal::from(q),
        in_price_pool: in_pool,
        in_watchlist: in_wl,
        bucket_opt: in_wl.then_some(crate::model::Bucket::Core),
        latest_price: px.map(Decimal::from),
        strike_price: Some(Decimal::from(strike)),
        distance_to_strike_pct: px.map(|p| Decimal::from(p - strike)),
        strict_fcf_yield_pct: px.map(|_| Decimal::from(11)),
        roic_5y_avg_pct: Some(Decimal::from(30)),
        roic_5y_stddev_pct: Some(Decimal::ZERO),
        gross_margin_5y_avg_pct: Some(Decimal::from(70)),
        gross_margin_5y_stddev_pct: Some(Decimal::ZERO),
        share_change_3y_pct: Some(Decimal::ZERO),
        sbc_to_ocf_pct: Some(Decimal::new(714, 2)),
        net_debt_to_oe: None,
        strict_owner_earnings: Some(Decimal::from(110)),
        warnings_count: 0,
        warnings_json: "[]".into(),
        raw_sha256: Some(format!("sha-{ticker}")),
    };
    let make_wl_co = |cik: &str, ticker: &str, mult_low: i64| crate::model::CompanyEntry {
        ticker: ticker.into(),
        name: format!("{ticker} Corp"),
        bucket: crate::model::Bucket::Core,
        source: crate::model::DataSource::SecEdgar,
        cik: Some(cik.into()),
        currency: "USD".into(),
        circle: "Tech".into(),
        too_hard_reason: None,
        assumptions: crate::model::ValuationAssumptions {
            multiple_low: Decimal::from(mult_low),
            multiple_high: Decimal::from(mult_low + 4),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    };

    let comps = vec![
        make_comp("0000009201", "TOP1"),
        make_comp("0000009202", "OLDW"),
        make_comp("0000009203", "NEWW"),
    ];
    let mut anns = Vec::new();
    for c in &comps {
        for fy in 2021..=2025 {
            anns.push(make_ann(&c.cik, &c.ticker, fy));
        }
    }

    // 1. Assumptions edit during SEC parsing: snapshot & meta carry parsed t0 assumptions (18x -> strike=198),
    //    while post_parse_watchlist carries edited t1 assumptions (12x -> strike=132 for TOP1, and retains OLDW).
    let wl_t0 = crate::model::WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![
            make_wl_co("0000009201", "TOP1", 18),
            make_wl_co("0000009202", "OLDW", 18),
        ],
    };
    let wl_t1 = crate::model::WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![
            make_wl_co("0000009201", "TOP1", 12),
            make_wl_co("0000009202", "OLDW", 18),
        ],
    };
    let dig_18 = valuation_assumptions_digest(&wl_t0.companies[0].assumptions);
    let dig_12 = valuation_assumptions_digest(&wl_t1.companies[0].assumptions);
    let meta_t0 = HashMap::from([
        (
            "0000009201".to_owned(),
            SecSnapshotMeta {
                quote_market_time_ms: None,
                quote_fetched_at_ms: None,
                assumptions_digest: Some(dig_18.clone()),
                assumptions: Some(wl_t0.companies[0].assumptions.clone()),
                extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
                quality_score_override: None,
            },
        ),
        (
            "0000009202".to_owned(),
            SecSnapshotMeta {
                quote_market_time_ms: Some(now_ms - 5_000),
                quote_fetched_at_ms: Some(now_ms - 5_000),
                assumptions_digest: Some(dig_18.clone()),
                assumptions: Some(wl_t0.companies[1].assumptions.clone()),
                extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
                quality_score_override: None,
            },
        ),
        (
            "0000009203".to_owned(),
            SecSnapshotMeta {
                quote_market_time_ms: None,
                quote_fetched_at_ms: None,
                assumptions_digest: Some(valuation_assumptions_digest(
                    &default_valuation_assumptions(),
                )),
                assumptions: Some(default_valuation_assumptions()),
                extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
                quality_score_override: None,
            },
        ),
    ]);
    let snap_t0 = vec![
        make_snap("0000009201", "TOP1", 95, true, true, 198, None),
        make_snap("0000009202", "OLDW", 10, true, true, 198, Some(42)),
        make_snap("0000009203", "NEWW", 5, false, false, 198, None),
    ];
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps,
        &anns,
        &[],
        &snap_t0,
        &meta_t0,
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: Some(None),
            expected_prev_assumptions_rev: None,
            batch_synced_at_ms: now_ms,
            post_parse_watchlist: Some(Some(&wl_t1)),
            recompute_prices_top: Some(1),
            refreshed_disk_quotes: &empty_q,
        },
        |_| Ok(()),
    )
    .unwrap();

    let top1 = db.query_peers("TOP1", 1).unwrap().target;
    assert_eq!(top1.strike_price, Some(Decimal::from(132)));
    let stored_top1_dig: Option<String> = db
        .conn
        .query_row(
            "SELECT assumptions_digest FROM universe_snapshot WHERE cik = '0000009201'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_top1_dig.as_deref(), Some(dig_12.as_str()));

    // 2. Watchlist edited during Yahoo quote fetching: OLDW removed, NEWW added (both fetched_watchlist
    //    and disk_watchlist match wl_t2!). sync_watchlist_and_upsert_prices MUST still rerank pool,
    //    evict OLDW's quote, admit NEWW, and attach NEWW's newly fetched quote ($77)!
    let wl_t2 = crate::model::WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![
            make_wl_co("0000009201", "TOP1", 12),
            make_wl_co("0000009203", "NEWW", 15),
        ],
    };
    store::save_watchlist(&paths, &wl_t2).unwrap();
    let dig_neww_15 = valuation_assumptions_digest(&wl_t2.companies[1].assumptions);
    let mut expected_digests = HashMap::new();
    expected_digests.insert("0000009201".to_owned(), dig_12.clone());
    expected_digests.insert("0000009203".to_owned(), dig_neww_15);
    let (_, assump_state) = db.load_assumptions_state().unwrap();
    let expected_revs: HashMap<String, u64> = assump_state
        .into_iter()
        .map(|(cik, (_, rev))| (cik, rev))
        .collect();
    let p_neww = LakePriceDailyRow {
        symbol: "NEWW".into(),
        trade_date: "2026-11-23".into(),
        price: Decimal::from(77),
        previous_close: Some(Decimal::from(76)),
        currency: "USD".into(),
        exchange: "NASDAQ".into(),
        market_time_ms: Some(now_ms),
        fetched_at_ms: now_ms,
        source_url: "https://yahoo.test/NEWW".into(),
    };
    let updates = vec![
        QuoteSnapshotUpdate {
            cik: "0000009202".into(),
            expected_ticker: "OLDW".into(),
            expected_raw_sha256: Some("sha-OLDW".into()),
            expected_latest_filing_end: Some("2025-12-31".into()),
            expected_basis_period_end: Some("2025-12-31".into()),
            quote_market_time_ms: Some(now_ms),
            quote_fetched_at_ms: now_ms,
            latest_price: Some(Decimal::from(43)),
            strike_price: Some(Decimal::from(198)),
            distance_to_strike_pct: Some(Decimal::from(-78)),
            strict_fcf_yield_pct: Some(Decimal::from(25)),
        },
        QuoteSnapshotUpdate {
            cik: "0000009203".into(),
            expected_ticker: "NEWW".into(),
            expected_raw_sha256: Some("sha-NEWW".into()),
            expected_latest_filing_end: Some("2025-12-31".into()),
            expected_basis_period_end: Some("2025-12-31".into()),
            quote_market_time_ms: Some(now_ms),
            quote_fetched_at_ms: now_ms,
            latest_price: Some(Decimal::from(77)),
            strike_price: Some(Decimal::from(165)),
            distance_to_strike_pct: Some(Decimal::from(-53)),
            strict_fcf_yield_pct: Some(Decimal::from(14)),
        },
    ];
    let commit = PriceSyncCommit {
        prices: &[p_neww],
        updated_rows: &updates,
        expected_assumptions_digests: &expected_digests,
        expected_assumptions_revs: &expected_revs,
        watermarks: &[],
    };
    db.sync_watchlist_and_upsert_prices(&paths, Some(&wl_t2), 1, &commit)
        .unwrap();

    let oldw = db.query_peers("OLDW", 1).unwrap().target;
    assert!(!oldw.in_watchlist);
    assert!(!oldw.in_price_pool);
    assert_eq!(oldw.latest_price, None);

    let neww = db.query_peers("NEWW", 1).unwrap().target;
    assert!(neww.in_watchlist);
    assert!(neww.in_price_pool);
    assert_eq!(neww.latest_price, Some(Decimal::from(77)));
    assert_eq!(neww.strike_price, Some(Decimal::from(165)));

    // 3. Round 12 preferred vs common ticker guard: watchlist entry "TOP1-PA" sharing TOP1's CIK
    //    must NOT hijack TOP1's watchlist/assumptions or attach TOP1-PA quotes onto TOP1 common stock.
    let mut wl_pref = wl_t2.clone();
    wl_pref
        .companies
        .push(make_wl_co("0000009201", "TOP1-PA", 50));
    store::save_watchlist(&paths, &wl_pref).unwrap();
    let pref_bad_upd = QuoteSnapshotUpdate {
        cik: "0000009201".into(),
        expected_ticker: "TOP1-PA".into(),
        expected_raw_sha256: Some("sha-TOP1".into()),
        expected_latest_filing_end: Some("2025-12-31".into()),
        expected_basis_period_end: Some("2025-12-31".into()),
        quote_market_time_ms: Some(now_ms + 1_000),
        quote_fetched_at_ms: now_ms + 1_000,
        latest_price: Some(Decimal::from(48)),
        strike_price: Some(Decimal::from(550)),
        distance_to_strike_pct: Some(Decimal::from(-91)),
        strict_fcf_yield_pct: Some(Decimal::from(23)),
    };
    let empty_upd_commit = PriceSyncCommit {
        prices: &[],
        updated_rows: &[pref_bad_upd],
        expected_assumptions_digests: &expected_digests,
        expected_assumptions_revs: &HashMap::new(),
        watermarks: &[],
    };
    db.sync_watchlist_and_upsert_prices(&paths, Some(&wl_pref), 1, &empty_upd_commit)
        .unwrap();
    let top1_after_pref = db.query_peers("TOP1", 1).unwrap().target;
    assert_eq!(top1_after_pref.strike_price, Some(Decimal::from(132)));
    assert_ne!(top1_after_pref.latest_price, Some(Decimal::from(48)));

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn round12_replace_sec_rejects_mass_company_deactivation() {
    let dir = std::env::temp_dir().join(format!("m3-lake-r12-shrink-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    let mut db = LakeDb::open(&paths).unwrap();
    let comps: Vec<LakeCompanyRow> = (1..=12)
        .map(|i| LakeCompanyRow {
            cik: format!("{i:010}"),
            ticker: format!("CO{i:02}"),
            name: format!("Company {i}"),
            exchange: "NYSE".into(),
            sic: Some(3571),
            sic_description: Some("Tech".into()),
            is_financial: false,
            is_active: true,
        })
        .collect();
    let snaps: Vec<UniverseRow> = comps
        .iter()
        .map(|c| UniverseRow {
            ticker: c.ticker.clone(),
            cik: c.cik.clone(),
            name: c.name.clone(),
            exchange: c.exchange.clone(),
            sic: c.sic,
            sic_description: c.sic_description.clone(),
            is_financial: false,
            latest_filing_end: Some("2025-12-31".into()),
            years_of_data: 5,
            quality_score: Decimal::from(50),
            in_price_pool: false,
            in_watchlist: false,
            bucket_opt: None,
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
            raw_sha256: Some(format!("sha-{}", c.cik)),
        })
        .collect();
    db.replace_sec_lake_data(&comps, &[], &[], &snaps).unwrap();

    let err = db
        .replace_sec_lake_data(&comps[..2], &[], &[], &snaps[..2])
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("refusing mass deactivation"),
        "unexpected error: {msg}"
    );

    drop(db);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round13_retained_delistings_exact_ytd_and_strike_zone_ciks() {
    let dir = std::env::temp_dir().join(format!("m3-lake-r13-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    let mut db = LakeDb::open(&paths).unwrap();
    let fresh_ms = store::now_ms();
    let comps: Vec<LakeCompanyRow> = (1..=10)
        .map(|i| LakeCompanyRow {
            cik: format!("{i:010}"),
            ticker: format!("CO{i:02}"),
            name: format!("Company {i}"),
            exchange: "NASDAQ".into(),
            sic: Some(7372),
            sic_description: Some("Software".into()),
            is_financial: false,
            is_active: true,
        })
        .collect();
    let mut anns = Vec::new();
    for c in &comps {
        anns.push(LakeAnnualRow {
            cik: c.cik.clone(),
            ticker: c.ticker.clone(),
            fiscal_year: 2025,
            label: "FY2025".into(),
            period_end: "2025-12-31".into(),
            filed: Some("2026-02-15".into()),
            revenue: Decimal::from(500),
            gross_profit: Decimal::from(350),
            gross_margin_pct: Some(Decimal::from(70)),
            ebit: Decimal::from(150),
            nopat: Some(Decimal::from(120)),
            invested_capital: Some(Decimal::from(400)),
            roic_pct: Some(Decimal::from(30)),
            roic_note: None,
            roic_total_capital_pct: Some(Decimal::from(28)),
            ocf: Decimal::from(140),
            capex: Decimal::from(20),
            fcf: Decimal::from(120),
            sbc: Some(Decimal::from(10)),
            strict_owner_earnings: Some(Decimal::from(110)),
            sbc_to_ocf_pct: Some(Decimal::new(714, 2)),
            buybacks: Some(Decimal::ZERO),
            cash_and_st: Some(Decimal::from(100)),
            total_debt: Some(Decimal::from(50)),
            net_debt: Some(Decimal::from(-50)),
            equity: Decimal::from(450),
            diluted_shares: Decimal::from(10),
            ending_shares: Decimal::from(10),
            raw_sha256: format!("sha-{}", c.cik),
            provenance_json: "[]".into(),
        });
    }
    let ttm_c10 = LakeTtmRow {
        cik: "0000000010".into(),
        ticker: "CO10".into(),
        label: "TTM (2026-09-30)".into(),
        period_end: "2026-09-30".into(),
        revenue: Decimal::from(520),
        gross_profit: Decimal::from(364),
        gross_margin_pct: Some(Decimal::from(70)),
        ebit: Decimal::from(160),
        nopat: Some(Decimal::from(128)),
        invested_capital: Some(Decimal::from(400)),
        roic_pct: Some(Decimal::from(32)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(30)),
        ocf: Decimal::from(145),
        capex: Decimal::from(20),
        fcf: Decimal::from(125),
        sbc: Some(Decimal::from(10)),
        strict_owner_earnings: Some(Decimal::from(115)),
        sbc_to_ocf_pct: Some(Decimal::new(690, 2)),
        buybacks: Some(Decimal::ZERO),
        cash_and_st: Some(Decimal::from(100)),
        total_debt: Some(Decimal::from(50)),
        net_debt: Some(Decimal::from(-50)),
        equity: Decimal::from(450),
        diluted_shares: Decimal::from(10),
        ytd_period_label: "2026 Q3 YTD".into(),
        ytd_start: "2026-01-01".into(),
        ytd_end: "2026-09-30".into(),
        ytd_revenue: Some(Decimal::new(400_005, 3)),
        ytd_ocf: Some(Decimal::new(100_005, 3)),
        ytd_capex: Some(Decimal::new(100_001, 3)),
        ytd_sbc: Some(Decimal::from(5)),
        ytd_buybacks: Some(Decimal::ZERO),
        latest_quarter_label: None,
        latest_quarter_ocf: None,
        latest_quarter_capex: None,
        raw_sha256: "sha-ttm-10".into(),
        provenance_json: "[]".into(),
    };
    let mut snaps: Vec<UniverseRow> = comps
        .iter()
        .enumerate()
        .map(|(idx, c)| UniverseRow {
            ticker: c.ticker.clone(),
            cik: c.cik.clone(),
            name: c.name.clone(),
            exchange: c.exchange.clone(),
            sic: c.sic,
            sic_description: c.sic_description.clone(),
            is_financial: false,
            latest_filing_end: Some("2025-12-31".into()),
            years_of_data: if idx == 0 { 5 } else { 1 },
            quality_score: Decimal::from(if idx == 0 { 90 } else { 50 }),
            in_price_pool: idx == 0,
            in_watchlist: false,
            bucket_opt: None,
            latest_price: (idx == 0).then_some(Decimal::from(80)),
            strike_price: (idx == 0).then_some(Decimal::from(100)),
            distance_to_strike_pct: (idx == 0).then_some(Decimal::from(-20)),
            strict_fcf_yield_pct: (idx == 0).then_some(Decimal::from(14)),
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
            raw_sha256: Some(format!("sha-{}", c.cik)),
        })
        .collect();
    let mut meta = HashMap::from([(
        "0000000001".to_owned(),
        SecSnapshotMeta {
            quote_market_time_ms: Some(fresh_ms),
            quote_fetched_at_ms: Some(fresh_ms),
            assumptions_digest: None,
            assumptions: None,
            extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
            quality_score_override: None,
        },
    )]);
    let empty_q = HashMap::new();
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps,
        &anns,
        &[ttm_c10],
        &snaps,
        &meta,
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: None,
            expected_prev_assumptions_rev: None,
            batch_synced_at_ms: 0,
            post_parse_watchlist: None,
            recompute_prices_top: Some(1),
            refreshed_disk_quotes: &empty_q,
        },
        |_| Ok(()),
    )
    .unwrap();
    let fresh_trade_date = crate::market::civil_iso_from_unix_secs((fresh_ms / 1000) as i64);
    let p_co1 = LakePriceDailyRow {
        symbol: "CO01".into(),
        trade_date: fresh_trade_date,
        price: Decimal::from(80),
        previous_close: Some(Decimal::from(80)),
        currency: "USD".into(),
        exchange: "NASDAQ".into(),
        market_time_ms: Some(fresh_ms),
        fetched_at_ms: fresh_ms,
        source_url: "https://yahoo.test/CO01".into(),
    };
    let u_co1 = QuoteSnapshotUpdate {
        cik: "0000000001".into(),
        expected_ticker: "CO01".into(),
        expected_raw_sha256: Some("sha-0000000001".into()),
        expected_latest_filing_end: Some("2025-12-31".into()),
        expected_basis_period_end: Some("2025-12-31".into()),
        quote_market_time_ms: Some(fresh_ms),
        quote_fetched_at_ms: fresh_ms,
        latest_price: Some(Decimal::from(80)),
        strike_price: Some(Decimal::from(100)),
        distance_to_strike_pct: Some(Decimal::from(-20)),
        strict_fcf_yield_pct: Some(Decimal::from(14)),
    };
    let (_, assump_state) = db.load_assumptions_state().unwrap();
    let expected_revs: HashMap<String, u64> = assump_state
        .into_iter()
        .map(|(cik, (_, rev))| (cik, rev))
        .collect();
    let commit = PriceSyncCommit {
        prices: &[p_co1],
        updated_rows: &[u_co1],
        expected_assumptions_digests: &HashMap::new(),
        expected_assumptions_revs: &expected_revs,
        watermarks: &[],
    };
    db.sync_watchlist_and_upsert_prices(&paths, None, 1, &commit)
        .unwrap();

    let view = db
        .load_universe_snapshot(&UniverseFilter::default(), Some("0000000001"), 3)
        .unwrap();
    assert_eq!(view.summary.strike_zone_count, 1);
    assert_eq!(
        view.strike_zone_ciks,
        HashSet::from(["0000000001".to_owned()])
    );

    // Clobber SQL ytd_ocf / ytd_capex for CO10 while exact_decimals_json preserves 100.005 > 100.001,
    // and deactivate CO10 (>= 90% active passes guard).
    db.conn
        .execute(
            "UPDATE facts_ttm SET ytd_ocf = 100.00, ytd_capex = 101.00 WHERE cik = '0000000010'",
            [],
        )
        .unwrap();
    snaps.pop();
    meta.remove("0000000010");
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps[..9],
        &anns[..9],
        &[],
        &snaps,
        &meta,
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: None,
            expected_prev_assumptions_rev: None,
            batch_synced_at_ms: fresh_ms,
            post_parse_watchlist: None,
            recompute_prices_top: Some(1),
            refreshed_disk_quotes: &empty_q,
        },
        |_| Ok(()),
    )
    .unwrap();

    let prev = db.load_previous_sec_snapshot().unwrap();
    assert_eq!(prev.parsed_ciks.len(), 9);
    assert!(!prev.parsed_ciks.contains("0000000010"));
    let retained_c10 = prev.parsed_rows.get("0000000010").unwrap();
    assert!(
        !retained_c10.warnings_json.contains("YTD_CAPEX_EXCEEDS_OCF"),
        "expected exact_decimals_json YTD operands to prevent false YTD warning: {}",
        retained_c10.warnings_json
    );

    // Present WM_SEC_INPUT_GEN row with NULL or blank cursor must fail loudly instead of Ok(None).
    db.conn
        .execute(
            "INSERT OR REPLACE INTO sync_watermarks (source_key, cursor, etag, last_modified, synced_at_ms) VALUES (?, NULL, NULL, NULL, 1)",
            [WM_SEC_INPUT_GEN],
        )
        .unwrap();
    assert!(db.read_sec_input_generation().is_err());
    db.conn
        .execute(
            "INSERT OR REPLACE INTO sync_watermarks (source_key, cursor, etag, last_modified, synced_at_ms) VALUES (?, '   ', NULL, NULL, 1)",
            [WM_SEC_INPUT_GEN],
        )
        .unwrap();
    assert!(db.read_sec_input_generation().is_err());

    drop(db);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn proactive_lake_wrappers_migration_and_combined_monthly_usage_work() {
    let paths = temp_paths("proactive_wrappers");
    let dir = paths.repo_root.clone();
    let db = LakeDb::open(&paths).unwrap();
    assert!(!db.needs_schema_migration().unwrap());

    db.conn
        .execute_batch("DROP TABLE signal_triage; DROP TABLE circle_briefings;")
        .unwrap();
    assert!(db.needs_schema_migration().unwrap());
    db.ensure_schema(&paths).unwrap();
    assert!(!db.needs_schema_migration().unwrap());

    // 2026-11-15T12:00:00Z
    let nov_mid = 1_794_744_000_000u64;
    let month_start = crate::proactive::utc_month_start_ms(nov_mid);

    db.insert_research_run(&crate::lake_l2::ResearchRunRow {
        run_id: "run-nov-1".into(),
        ticker: "MCO".into(),
        trigger: "manual".into(),
        focus: None,
        model: "test".into(),
        input_tokens: 1_000,
        output_tokens: 500,
        cost_usd: Decimal::new(15, 2),
        started_at_ms: nov_mid,
        finished_at_ms: Some(nov_mid + 1_000),
        status: crate::lake_l2::ResearchRunStatus::Completed,
        error: None,
        memo_path: None,
        perspectives_json: "[]".into(),
        citations_json: "[]".into(),
    })
    .unwrap();
    let rec = SignalTriageRecord {
        signal_id: "sig-nov-1".into(),
        ticker: "mco".into(),
        verdict: TriageVerdict::Material,
        inference: Default::default(),
        headline: "Material filing".into(),
        rationale: "Issuance rose.".into(),
        matched_metrics: vec!["margin".into()],
        suggested_metrics: vec![],
        quotes: vec![],
        fallback_no_metrics_warning: false,
        model_used: "test-model".into(),
        tokens_used: 400,
        cost_usd: Decimal::new(4, 2),
        created_at_ms: nov_mid,
    };
    db.upsert_signal_triage(&rec).unwrap();
    assert!(db.get_signal_triage("sig-nov-1").unwrap().is_some());
    assert_eq!(
        db.list_signal_triages(Some("MCO"), Some(TriageVerdict::Material), 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(db.count_triages_today(nov_mid + 60_000).unwrap(), 1);

    let briefing = CircleBriefing {
        briefing_id: "brief-nov-1".into(),
        period: BriefingPeriod::Daily,
        period_key: "2026-11-15".into(),
        generated_at_ms: nov_mid,
        lang: crate::UiLang::En,
        is_quiet: false,
        pending_verification_count: 0,
        headline: "1 Watchdog Hit".into(),
        executive_summary: Some("Calm summary".into()),
        summary_tokens_used: 200,
        summary_cost_usd: Decimal::new(2, 2),
        strike_radar: vec![],
        filing_deltas: vec![],
        watchdog_hits: vec![],
    };
    db.upsert_circle_briefing(&briefing).unwrap();
    assert_eq!(
        db.latest_circle_briefing(Some(BriefingPeriod::Daily))
            .unwrap()
            .map(|b| b.briefing_id),
        Some("brief-nov-1".into())
    );
    assert_eq!(
        db.list_circle_briefings(Some(BriefingPeriod::Daily), 5)
            .unwrap()
            .len(),
        1
    );
    let summaries = db.count_briefing_summaries_today(nov_mid + 60_000).unwrap();
    assert_eq!(summaries, 1);

    let (pro_tok, pro_usd) = db.monthly_proactive_usage(month_start).unwrap();
    assert_eq!(pro_tok, 600);
    assert_eq!(pro_usd, Decimal::new(6, 2));

    let (tot_tok, tot_usd) = db.monthly_total_ai_usage(month_start).unwrap();
    assert_eq!(tot_tok, 2_100);
    assert_eq!(tot_usd, Decimal::new(21, 2));

    drop(db);
    let _ = fs::remove_dir_all(&dir);
}

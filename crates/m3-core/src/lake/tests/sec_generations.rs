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
fn sec_generation_inactive_facts_retention_watchlist_recompute_and_raw_decimal_work() {
    // 1. Legacy bare high-precision JSON numeric tokens must preserve >f64 precision.
    let raw_exact_json = r#"{
        "quality_score": 88.123456789012345678901234,
        "latest_price": null,
        "roic_5y_avg_pct": 28.987654321098765432109876
    }"#;
    let decoded: UniverseExactDecimals = serde_json::from_str(raw_exact_json).unwrap();
    assert_eq!(
        decoded.quality_score,
        Decimal::from_str("88.123456789012345678901234").unwrap()
    );
    assert_eq!(
        decoded.roic_5y_avg_pct,
        Some(Decimal::from_str("28.987654321098765432109876").unwrap())
    );

    let paths = temp_paths("r7-invariants");
    let mut db = LakeDb::open(&paths).unwrap();
    let now_ms = store::now_ms();
    let make_ann = |cik: &str, ticker: &str, yr: i32| LakeAnnualRow {
        cik: cik.into(),
        ticker: ticker.into(),
        fiscal_year: yr,
        label: format!("FY{yr}"),
        period_end: format!("{yr}-12-31"),
        filed: Some(format!("{}-02-15", yr + 1)),
        revenue: Decimal::from(1_000_000_000i64),
        gross_profit: Decimal::from(600_000_000i64),
        gross_margin_pct: Some(Decimal::from(60)),
        ebit: Decimal::from(250_000_000i64),
        nopat: Some(Decimal::from(200_000_000i64)),
        invested_capital: Some(Decimal::from(800_000_000i64)),
        roic_pct: Some(Decimal::from(25)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(25)),
        ocf: Decimal::from(220_000_000i64),
        capex: Decimal::from(20_000_000i64),
        fcf: Decimal::from(200_000_000i64),
        sbc: Some(Decimal::from(10_000_000i64)),
        strict_owner_earnings: Some(Decimal::from(190_000_000i64)),
        sbc_to_ocf_pct: Some(Decimal::new(455, 2)),
        buybacks: Some(Decimal::ZERO),
        cash_and_st: Some(Decimal::from(100_000_000i64)),
        total_debt: Some(Decimal::from(50_000_000i64)),
        net_debt: Some(Decimal::from(-50_000_000i64)),
        equity: Decimal::from(750_000_000i64),
        diluted_shares: Decimal::from(10_000_000i64),
        ending_shares: Decimal::from(10_000_000i64),
        raw_sha256: "sha_r7".into(),
        provenance_json: "[]".into(),
    };

    let comps_v1 = vec![
        LakeCompanyRow {
            cik: "0000007771".into(),
            ticker: "ACTV".into(),
            name: "Active Corp".into(),
            exchange: "Nasdaq".into(),
            sic: Some(7372),
            sic_description: None,
            is_financial: false,
            is_active: true,
        },
        LakeCompanyRow {
            cik: "0000007772".into(),
            ticker: "GONE".into(),
            name: "Delisted Corp".into(),
            exchange: "NYSE".into(),
            sic: Some(3571),
            sic_description: None,
            is_financial: false,
            is_active: true,
        },
    ];
    let anns_v1 = vec![
        make_ann("0000007771", "ACTV", 2021),
        make_ann("0000007771", "ACTV", 2022),
        make_ann("0000007771", "ACTV", 2023),
        make_ann("0000007771", "ACTV", 2024),
        make_ann("0000007772", "GONE", 2024),
    ];
    let mut actv = make_universe_row(TestRowSpec {
        ticker: "ACTV",
        cik: "0000007771",
        sic: Some(7372),
        is_financial: false,
        roic: Some(Decimal::from(25)),
        gm: Some(Decimal::from(60)),
        fcf_yield: Some(Decimal::from(5)),
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(-10)),
        quality: Decimal::from(90),
    });
    actv.latest_filing_end = Some("2024-12-31".into());
    actv.years_of_data = 4;
    actv.raw_sha256 = Some("sha_r7".into());
    let mut gone = make_universe_row(TestRowSpec {
        ticker: "GONE",
        cik: "0000007772",
        sic: Some(3571),
        is_financial: false,
        roic: Some(Decimal::from(20)),
        gm: Some(Decimal::from(55)),
        fcf_yield: Some(Decimal::from(4)),
        sbc_ocf: Some(Decimal::from(5)),
        share_3y: Some(Decimal::ZERO),
        dist: Some(Decimal::from(5)),
        quality: Decimal::from(80),
    });
    gone.latest_filing_end = Some("2024-12-31".into());
    gone.years_of_data = 1;
    gone.raw_sha256 = Some("sha_gone".into());

    let def_dig = valuation_assumptions_digest(&default_valuation_assumptions());
    let mut meta_v1 = HashMap::new();
    meta_v1.insert(
        "0000007771".to_owned(),
        SecSnapshotMeta {
            quote_market_time_ms: Some(now_ms - 60_000),
            quote_fetched_at_ms: Some(now_ms),
            assumptions_digest: Some(def_dig.clone()),
            assumptions: None,
            extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
            quality_score_override: None,
        },
    );
    let empty_quotes = HashMap::new();
    let gen0_exp = SecGenerationExpectations {
        expected_prev_sec_gen: Some(None),
        expected_prev_assumptions_rev: None,
        batch_synced_at_ms: now_ms,
        post_parse_watchlist: None,
        recompute_prices_top: None,
        refreshed_disk_quotes: &empty_quotes,
    };
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps_v1,
        &anns_v1,
        &[],
        &[actv.clone(), gone],
        &meta_v1,
        &[],
        &gen0_exp,
        |_| Ok(()),
    )
    .unwrap();
    let gen1 = db.read_sec_generation().unwrap().unwrap();
    let (assump_rev1, _) = db.load_assumptions_state().unwrap();

    // Concurrent/stale generation mismatch must fail cleanly without touching DB.
    let stale_gen_exp = SecGenerationExpectations {
        expected_prev_sec_gen: Some(None), // stale caller thought DB was empty
        expected_prev_assumptions_rev: None,
        batch_synced_at_ms: now_ms + 1_000,
        post_parse_watchlist: None,
        recompute_prices_top: None,
        refreshed_disk_quotes: &empty_quotes,
    };
    assert!(
        db.replace_sec_lake_generation_with_meta_and_commit_hook(
            &comps_v1[..1],
            &anns_v1[..4],
            &[],
            std::slice::from_ref(&actv),
            &meta_v1,
            &[],
            &stale_gen_exp,
            |_| Ok(()),
        )
        .is_err()
    );
    // Older timestamp than gen1 must also fail.
    let older_ts_exp = SecGenerationExpectations {
        expected_prev_sec_gen: Some(Some(gen1)),
        expected_prev_assumptions_rev: None,
        batch_synced_at_ms: now_ms - 1,
        post_parse_watchlist: None,
        recompute_prices_top: None,
        refreshed_disk_quotes: &empty_quotes,
    };
    assert!(
        db.replace_sec_lake_generation_with_meta_and_commit_hook(
            &comps_v1[..1],
            &anns_v1[..4],
            &[],
            std::slice::from_ref(&actv),
            &meta_v1,
            &[],
            &older_ts_exp,
            |_| Ok(()),
        )
        .is_err()
    );

    // Replacement dropping intermediate year 2022 while adding 2025 (count=4 preserved!) AND
    // dropping GONE from active listing: ACTV must preserve 2021..2024; GONE must remain
    // inactive in `companies` with retained `facts_annual`, and BOTH surviving non-new-zip
    // issuers must appear in the raw preservation map.
    let mut actv_dropped_mid = actv.clone();
    actv_dropped_mid.latest_filing_end = Some("2025-12-31".into());
    let anns_dropped_mid = vec![
        make_ann("0000007771", "ACTV", 2021),
        make_ann("0000007771", "ACTV", 2023),
        make_ann("0000007771", "ACTV", 2024),
        make_ann("0000007771", "ACTV", 2025),
    ];
    let mut preserved_seen: Vec<String> = Vec::new();
    let gen1_exp = SecGenerationExpectations {
        expected_prev_sec_gen: Some(Some(gen1)),
        expected_prev_assumptions_rev: Some(assump_rev1),
        batch_synced_at_ms: now_ms + 2_000,
        post_parse_watchlist: None,
        recompute_prices_top: None,
        refreshed_disk_quotes: &empty_quotes,
    };
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps_v1[..1],
        &anns_dropped_mid,
        &[],
        &[actv_dropped_mid],
        &meta_v1,
        &[],
        &gen1_exp,
        |pres| {
            let mut keys: Vec<String> = pres.keys().cloned().collect();
            keys.sort();
            preserved_seen.extend(keys);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        preserved_seen,
        vec!["0000007771".to_owned(), "0000007772".to_owned()]
    );
    assert_eq!(db.get_annual_rows("ACTV").unwrap().len(), 4);
    assert_eq!(db.get_annual_rows("GONE").unwrap().len(), 1);
    let gone_active: bool = db
        .conn
        .query_row(
            "SELECT is_active FROM companies WHERE cik = '0000007772'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!gone_active);

    // Watchlist assumption edit triggers in-tx strike recompute + revision bump.
    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "ACTV".into(),
                name: "Active Corp".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000007771".into()),
                currency: "USD".into(),
                circle: "Software".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(18),
                    multiple_high: Decimal::from(22),
                    target_return_pct: Decimal::from(15),
                    expected_growth_pct: Decimal::from(10),
                    strike_price_override: Some(Decimal::from(333)),
                },
            }],
        },
    )
    .unwrap();
    db.refresh_watchlist_flags(&paths).unwrap();
    let refreshed = db.query_peers("ACTV", 1).unwrap().target;
    assert_eq!(refreshed.strike_price, Some(Decimal::from(333)));
    let (global_rev, assump_state) = db.load_assumptions_state().unwrap();
    assert!(global_rev >= 2);
    let (actv_dig, actv_rev) = assump_state["0000007771"].clone();
    assert!(actv_rev >= 2);
    assert_ne!(actv_dig, def_dig);

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn relist_rebuild_stale_quote_assumptions_guard_and_unpadded_watchlist_cik_work() {
    let dir = std::env::temp_dir().join(format!("m3-lake-round8-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    let mut db = LakeDb::open(&paths).unwrap();
    let now_ms = store::now_ms();
    let def_dig = valuation_assumptions_digest(&default_valuation_assumptions());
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
    let make_ann_y = |cik: &str, ticker: &str, fy: i32, sha: &str| LakeAnnualRow {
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
        roic_total_capital_pct: Some(Decimal::from(24)),
        ocf: Decimal::from(160),
        capex: Decimal::from(40),
        fcf: Decimal::from(120),
        sbc: Some(Decimal::from(10)),
        strict_owner_earnings: Some(Decimal::from(110)),
        sbc_to_ocf_pct: Some(Decimal::new(625, 2)),
        buybacks: Some(Decimal::from(20)),
        cash_and_st: Some(Decimal::from(100)),
        total_debt: Some(Decimal::from(50)),
        net_debt: Some(Decimal::from(-50)),
        equity: Decimal::from(450),
        diluted_shares: Decimal::from(10),
        ending_shares: Decimal::from(10),
        raw_sha256: sha.into(),
        provenance_json: "[]".into(),
    };
    let make_snap =
        |cik: &str, ticker: &str, yrs: usize, sha: Option<&str>, px: Option<i64>| UniverseRow {
            ticker: ticker.into(),
            cik: cik.into(),
            name: format!("{ticker} Corp"),
            exchange: "NASDAQ".into(),
            sic: Some(7372),
            sic_description: Some("Software".into()),
            is_financial: false,
            latest_filing_end: (yrs > 0).then(|| "2025-12-31".into()),
            years_of_data: yrs,
            quality_score: if yrs >= 5 {
                Decimal::from(88)
            } else {
                Decimal::ZERO
            },
            in_price_pool: true,
            in_watchlist: false,
            bucket_opt: None,
            latest_price: px.map(Decimal::from),
            strike_price: px.map(|_| Decimal::from(198)),
            distance_to_strike_pct: px.map(|v| Decimal::from(v - 198)),
            strict_fcf_yield_pct: px.map(|v| {
                if v > 0 {
                    Decimal::from(11)
                } else {
                    Decimal::ZERO
                }
            }),
            roic_5y_avg_pct: (yrs >= 5).then(|| Decimal::from(30)),
            roic_5y_stddev_pct: (yrs >= 5).then_some(Decimal::ZERO),
            gross_margin_5y_avg_pct: (yrs >= 5).then(|| Decimal::from(70)),
            gross_margin_5y_stddev_pct: (yrs >= 5).then_some(Decimal::ZERO),
            share_change_3y_pct: (yrs >= 4).then_some(Decimal::ZERO),
            sbc_to_ocf_pct: (yrs > 0).then(|| Decimal::new(625, 2)),
            net_debt_to_oe: None,
            strict_owner_earnings: (yrs > 0).then(|| Decimal::from(110)),
            warnings_count: 0,
            warnings_json: "[]".into(),
            raw_sha256: sha.map(str::to_owned),
        };

    // Gen 1: ACTV (0000008881) & RLST (0000008882) both parsed with 5Y.
    let mut anns_g1 = Vec::new();
    for fy in 2021..=2025 {
        anns_g1.push(make_ann_y("0000008881", "ACTV", fy, "sha-actv-1"));
        anns_g1.push(make_ann_y("0000008882", "RLST", fy, "sha-rlst-1"));
    }
    let comps_g1 = vec![
        make_comp("0000008881", "ACTV"),
        make_comp("0000008882", "RLST"),
    ];
    let mut meta_g1 = HashMap::new();
    meta_g1.insert(
        "0000008881".into(),
        SecSnapshotMeta {
            quote_market_time_ms: Some(now_ms - 120_000),
            quote_fetched_at_ms: Some(now_ms - 100_000),
            assumptions_digest: Some(def_dig.clone()),
            assumptions: None,
            extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
            quality_score_override: None,
        },
    );
    let empty_q = HashMap::new();
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps_g1,
        &anns_g1,
        &[],
        &[
            make_snap("0000008881", "ACTV", 5, Some("sha-actv-1"), Some(150)),
            make_snap("0000008882", "RLST", 5, Some("sha-rlst-1"), Some(120)),
        ],
        &meta_g1,
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: Some(None),
            expected_prev_assumptions_rev: Some(0),
            batch_synced_at_ms: now_ms,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_q,
        },
        |_| Ok(()),
    )
    .unwrap();

    // Concurrent quote write moves ACTV forward to $175 at newer market_time_ms, and unpadded CIK
    // "8881" in watchlist normalizes cleanly to "0000008881" and bumps assumptions_rev.
    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "ACTV-NEW".into(), // mismatch on ticker -> must still match via normalized "8881"!
                name: "Active Corp".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("8881".into()),
                currency: "USD".into(),
                circle: "Software".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(18),
                    multiple_high: Decimal::from(22),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(8),
                    strike_price_override: Some(Decimal::from(250)),
                },
            }],
        },
    )
    .unwrap();
    let wl_live = store::load_watchlist(&paths).unwrap();
    let wl_dig = valuation_assumptions_digest(&wl_live.companies[0].assumptions);
    let (_, pre_revs) = db.load_assumptions_state().unwrap();
    let actv_rev_before = pre_revs["0000008881"].1;
    let commit = PriceSyncCommit {
        prices: &[],
        updated_rows: &[QuoteSnapshotUpdate {
            cik: "0000008881".into(),
            expected_ticker: "ACTV".into(),
            expected_raw_sha256: Some("sha-actv-1".into()),
            expected_latest_filing_end: Some("2025-12-31".into()),
            expected_basis_period_end: Some("2025-12-31".into()),
            quote_market_time_ms: Some(now_ms - 10_000),
            quote_fetched_at_ms: now_ms - 5_000,
            latest_price: Some(Decimal::from(175)),
            strike_price: Some(Decimal::from(250)),
            distance_to_strike_pct: Some(Decimal::from(-30)),
            strict_fcf_yield_pct: Some(Decimal::from(6)),
        }],
        expected_assumptions_digests: &HashMap::from([("0000008881".to_owned(), wl_dig)]),
        expected_assumptions_revs: &HashMap::from([("0000008881".to_owned(), actv_rev_before)]),
        watermarks: &[],
    };
    db.sync_watchlist_and_upsert_prices(&paths, Some(&wl_live), 50, &commit)
        .unwrap();
    let actv_after_wl = db.query_peers("ACTV", 1).unwrap().target;
    assert!(actv_after_wl.in_watchlist);
    assert_eq!(actv_after_wl.strike_price, Some(Decimal::from(250)));

    let actv_anns: Vec<_> = anns_g1
        .iter()
        .filter(|a| a.cik == "0000008881")
        .cloned()
        .collect();
    // Gen 2 with stale assumptions_rev MUST fail cleanly.
    let gen1 = db.read_sec_generation().unwrap().unwrap();
    let (live_rev, _) = db.load_assumptions_state().unwrap();
    assert!(
        db.replace_sec_lake_generation_with_meta_and_commit_hook(
            &comps_g1[..1],
            &actv_anns,
            &[],
            &[make_snap(
                "0000008881",
                "ACTV",
                5,
                Some("sha-actv-1"),
                Some(150)
            )],
            &meta_g1,
            &[],
            &SecGenerationExpectations {
                expected_prev_sec_gen: Some(Some(gen1)),
                expected_prev_assumptions_rev: Some(1), // stale!
                batch_synced_at_ms: now_ms + 1_000,
                post_parse_watchlist: None,
                recompute_prices_top: None,
                refreshed_disk_quotes: &empty_q,
            },
            |_| Ok(()),
        )
        .is_err()
    );

    // Gen 2 with matching live_rev BUT older staged quote ($150) & delisting RLST:
    // must preserve newer $175 quote on ACTV AND retain RLST in companies/facts_annual AND
    // keep RLST's raw sha in preserved callback.
    let mut pres_g2 = Vec::new();
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps_g1[..1],
        &actv_anns,
        &[],
        &[make_snap(
            "0000008881",
            "ACTV",
            5,
            Some("sha-actv-1"),
            Some(150),
        )],
        &meta_g1,
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: Some(Some(gen1)),
            expected_prev_assumptions_rev: Some(live_rev),
            batch_synced_at_ms: now_ms + 2_000,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_q,
        },
        |pres| {
            pres_g2 = pres.get("0000008882").cloned().unwrap_or_default();
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(pres_g2, vec![Some("sha-rlst-1".to_owned())]);
    let actv_preserved_q = db.query_peers("ACTV", 1).unwrap().target;
    assert_eq!(actv_preserved_q.latest_price, Some(Decimal::from(175)));

    // Pre-sync load_previous_sec_snapshot MUST also rebuild RLST's 5Y metrics from retained facts!
    let prev_snap = db.load_previous_sec_snapshot().unwrap();
    assert!(prev_snap.parsed_rows["0000008882"].years_of_data == 5);
    assert!(prev_snap.parsed_rows["0000008882"].quality_score > Decimal::ZERO);

    // Gen 3: RLST relists with partial unparsed (years=0, sha=None) incoming snapshot;
    // universe_snapshot MUST rebuild RLST's full 5Y snapshot row instead of updating 0 rows!
    let gen2 = db.read_sec_generation().unwrap().unwrap();
    let (rev2, _) = db.load_assumptions_state().unwrap();
    let mut rlst_partial = make_snap("0000008882", "RLST", 0, None, None);
    rlst_partial.latest_filing_end = None;
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps_g1,
        &actv_anns,
        &[],
        &[
            make_snap("0000008881", "ACTV", 5, Some("sha-actv-1"), Some(175)),
            rlst_partial,
        ],
        &meta_g1,
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: Some(Some(gen2)),
            expected_prev_assumptions_rev: Some(rev2),
            batch_synced_at_ms: now_ms + 4_000,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_q,
        },
        |_| Ok(()),
    )
    .unwrap();
    let rlst_relisted = db.query_peers("RLST", 1).unwrap().target;
    assert_eq!(rlst_relisted.years_of_data, 5);
    assert_eq!(rlst_relisted.roic_5y_avg_pct, Some(Decimal::from(30)));
    assert_eq!(rlst_relisted.raw_sha256.as_deref(), Some("sha-rlst-1"));
    assert!(rlst_relisted.quality_score > Decimal::ZERO);

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn round10_relisted_latest_quarter_capex_warning_and_score_preserved() {
    let paths = temp_paths("relist-quarter");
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
    let make_ann_y = |cik: &str, ticker: &str, fy: i32| LakeAnnualRow {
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
        strict_owner_earnings: Some(Decimal::from(110)),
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
    let make_ttm = |cik: &str, ticker: &str, q_ocf: i64, q_capex: i64| LakeTtmRow {
        cik: cik.into(),
        ticker: ticker.into(),
        label: "TTM (2026-09-30)".into(),
        period_end: "2026-09-30".into(),
        revenue: Decimal::from(520),
        gross_profit: Decimal::from(360),
        gross_margin_pct: Some(Decimal::from(69)),
        ebit: Decimal::from(155),
        nopat: Some(Decimal::from(124)),
        invested_capital: Some(Decimal::from(400)),
        roic_pct: Some(Decimal::from(31)),
        roic_note: None,
        roic_total_capital_pct: Some(Decimal::from(29)),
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
        equity: Decimal::from(460),
        diluted_shares: Decimal::from(10),
        ytd_period_label: "2026 Q3 YTD".into(),
        ytd_start: "2026-01-01".into(),
        ytd_end: "2026-09-30".into(),
        ytd_revenue: Some(Decimal::from(390)),
        ytd_ocf: Some(Decimal::from(100)),
        ytd_capex: Some(Decimal::from(15)),
        ytd_sbc: Some(Decimal::from(7)),
        ytd_buybacks: Some(Decimal::ZERO),
        latest_quarter_label: Some("2026 Q3".into()),
        latest_quarter_ocf: Some(Decimal::from(q_ocf)),
        latest_quarter_capex: Some(Decimal::from(q_capex)),
        raw_sha256: format!("sha-{ticker}-ttm"),
        provenance_json: "[]".into(),
    };
    let make_snap = |cik: &str, ticker: &str, yrs: usize, sha: Option<&str>, q: i64| UniverseRow {
        ticker: ticker.into(),
        cik: cik.into(),
        name: format!("{ticker} Corp"),
        exchange: "NASDAQ".into(),
        sic: Some(7372),
        sic_description: Some("Software".into()),
        is_financial: false,
        latest_filing_end: (yrs > 0).then(|| "2026-09-30".into()),
        years_of_data: yrs,
        quality_score: Decimal::from(q),
        in_price_pool: false,
        in_watchlist: false,
        bucket_opt: None,
        latest_price: None,
        strike_price: None,
        distance_to_strike_pct: None,
        strict_fcf_yield_pct: None,
        roic_5y_avg_pct: (yrs >= 5).then(|| Decimal::from(30)),
        roic_5y_stddev_pct: (yrs >= 5).then_some(Decimal::ZERO),
        gross_margin_5y_avg_pct: (yrs >= 5).then(|| Decimal::from(70)),
        gross_margin_5y_stddev_pct: (yrs >= 5).then_some(Decimal::ZERO),
        share_change_3y_pct: (yrs >= 4).then_some(Decimal::ZERO),
        sbc_to_ocf_pct: (yrs > 0).then(|| Decimal::new(714, 2)),
        net_debt_to_oe: None,
        strict_owner_earnings: (yrs > 0).then(|| Decimal::from(115)),
        warnings_count: 0,
        warnings_json: "[]".into(),
        raw_sha256: sha.map(str::to_owned),
    };

    let comps_g1 = vec![
        make_comp("0000008900", "ACTV"),
        make_comp("0000008901", "CLEAN"),
        make_comp("0000008902", "RELQ"),
    ];
    let mut anns_g1 = Vec::new();
    for fy in 2021..=2025 {
        anns_g1.push(make_ann_y("0000008900", "ACTV", fy));
        anns_g1.push(make_ann_y("0000008901", "CLEAN", fy));
        anns_g1.push(make_ann_y("0000008902", "RELQ", fy));
    }
    let ttms_g1 = vec![
        make_ttm("0000008900", "ACTV", 50, 10),
        make_ttm("0000008901", "CLEAN", 50, 10),
        make_ttm("0000008902", "RELQ", 10, 25),
    ];
    let snap_g1 = vec![
        make_snap("0000008900", "ACTV", 5, Some("sha-actv"), 88),
        make_snap("0000008901", "CLEAN", 5, Some("sha-clean"), 88),
        make_snap("0000008902", "RELQ", 5, Some("sha-relq"), 73),
    ];
    let meta_g1: HashMap<String, SecSnapshotMeta> = comps_g1
        .iter()
        .map(|c| {
            (
                c.cik.clone(),
                SecSnapshotMeta {
                    quote_market_time_ms: None,
                    quote_fetched_at_ms: None,
                    assumptions_digest: None,
                    assumptions: None,
                    extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
                    quality_score_override: None,
                },
            )
        })
        .collect();
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps_g1,
        &anns_g1,
        &ttms_g1,
        &snap_g1,
        &meta_g1,
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: Some(None),
            expected_prev_assumptions_rev: None,
            batch_synced_at_ms: now_ms,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_q,
        },
        |_| Ok(()),
    )
    .unwrap();
    db.export_all_parquets(&paths).unwrap();
    let manifest = LakeDb::read_parquet_manifest(&paths).unwrap().unwrap();
    let ttm_rel = manifest
        .files
        .iter()
        .find(|f| f.file == "facts_ttm.parquet")
        .unwrap()
        .rel_path
        .clone();
    let ttm_pq = paths.lake_parquet_dir().join(ttm_rel);
    let (qlab, qocf, qcapex): (Option<String>, Option<Decimal>, Option<Decimal>) = db
        .conn
        .query_row(
            &format!(
                "SELECT latest_quarter_label, latest_quarter_ocf, latest_quarter_capex
                 FROM read_parquet('{}') WHERE ticker = 'RELQ'",
                escape_sql_literal(&ttm_pq.to_string_lossy())
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(qlab.as_deref(), Some("2026 Q3"));
    assert_eq!(qocf, Some(Decimal::from(10)));
    assert_eq!(qcapex, Some(Decimal::from(25)));

    // Gen 2: CLEAN and RELQ temporarily delist.
    let gen1 = db.read_sec_generation().unwrap().unwrap();
    let (rev1, _) = db.load_assumptions_state().unwrap();
    let actv_anns: Vec<_> = anns_g1
        .iter()
        .filter(|r| r.ticker == "ACTV")
        .cloned()
        .collect();
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps_g1[..1],
        &actv_anns,
        &ttms_g1[..1],
        &snap_g1[..1],
        &HashMap::from([(comps_g1[0].cik.clone(), meta_g1[&comps_g1[0].cik].clone())]),
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: Some(Some(gen1)),
            expected_prev_assumptions_rev: Some(rev1),
            batch_synced_at_ms: now_ms + 1_000,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_q,
        },
        |_| Ok(()),
    )
    .unwrap();

    // Gen 3: CLEAN and RELQ relist unparsed -> rebuilt rows must retain quarter operands & -15 penalty!
    let gen2 = db.read_sec_generation().unwrap().unwrap();
    let (rev2, _) = db.load_assumptions_state().unwrap();
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps_g1,
        &actv_anns,
        &ttms_g1[..1],
        &[
            snap_g1[0].clone(),
            make_snap("0000008901", "CLEAN", 0, None, 0),
            make_snap("0000008902", "RELQ", 0, None, 0),
        ],
        &meta_g1,
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: Some(Some(gen2)),
            expected_prev_assumptions_rev: Some(rev2),
            batch_synced_at_ms: now_ms + 2_000,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_q,
        },
        |_| Ok(()),
    )
    .unwrap();
    let clean_relisted = db.query_peers("CLEAN", 1).unwrap().target;
    let relq_relisted = db.query_peers("RELQ", 1).unwrap().target;
    assert!(
        !clean_relisted
            .warnings_json
            .contains("LATEST_Q_CAPEX_EXCEEDS_OCF")
    );
    assert!(
        relq_relisted
            .warnings_json
            .contains("LATEST_Q_CAPEX_EXCEEDS_OCF")
    );
    assert_eq!(
        relq_relisted.quality_score,
        clean_relisted.quality_score - Decimal::from(15)
    );

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn round10_post_parse_watchlist_eviction_stale_db_quote_rejection_and_disk_prices_sync() {
    let paths = temp_paths("wl-evict-stale-disk");
    let mut db = LakeDb::open(&paths).unwrap();
    let now_ms = store::now_ms();
    let stale_ms = now_ms.saturating_sub(15 * 86_400_000);
    let fresh_ms = now_ms.saturating_sub(60_000);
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
        strict_owner_earnings: Some(Decimal::from(110)),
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
    let make_snap =
        |cik: &str, ticker: &str, q: i64, in_wl: bool, in_pool: bool, px: Option<i64>| {
            UniverseRow {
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
                bucket_opt: in_wl.then_some(crate::model::Bucket::Watch),
                latest_price: px.map(Decimal::from),
                strike_price: px.map(|_| Decimal::from(198)),
                distance_to_strike_pct: px.map(|v| Decimal::from(v - 198)),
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
            }
        };

    let comps = vec![
        make_comp("0000009101", "TOPA"),
        make_comp("0000009102", "STAL"),
        make_comp("0000009103", "DSKQ"),
        make_comp("0000009104", "MIDB"),
        make_comp("0000009105", "EVWL"),
    ];
    let mut anns = Vec::new();
    for c in &comps {
        for fy in 2021..=2025 {
            anns.push(make_ann(&c.cik, &c.ticker, fy));
        }
    }
    let snap_g1 = vec![
        make_snap("0000009101", "TOPA", 90, false, true, Some(100)),
        make_snap("0000009102", "STAL", 88, false, true, Some(99)),
        make_snap("0000009103", "DSKQ", 85, false, true, None),
        make_snap("0000009104", "MIDB", 80, false, false, None),
        make_snap("0000009105", "EVWL", 10, true, true, Some(42)),
    ];
    let meta_g1 = HashMap::from([
        (
            "0000009101".to_owned(),
            SecSnapshotMeta {
                quote_market_time_ms: Some(fresh_ms),
                quote_fetched_at_ms: Some(fresh_ms),
                assumptions_digest: None,
                assumptions: None,
                extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
                quality_score_override: None,
            },
        ),
        (
            "0000009102".to_owned(),
            SecSnapshotMeta {
                quote_market_time_ms: Some(stale_ms),
                quote_fetched_at_ms: Some(stale_ms),
                assumptions_digest: None,
                assumptions: None,
                extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
                quality_score_override: None,
            },
        ),
        (
            "0000009105".to_owned(),
            SecSnapshotMeta {
                quote_market_time_ms: Some(fresh_ms),
                quote_fetched_at_ms: Some(fresh_ms),
                assumptions_digest: None,
                assumptions: None,
                extractor_version: SEC_LAKE_EXTRACTOR_VERSION_NUM,
                quality_score_override: None,
            },
        ),
    ]);
    // Gen 1 uses batch_synced_at_ms = 0 so legacy stale DB quote on STAL ($99 at stale_ms) can seed.
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps,
        &anns,
        &[],
        &snap_g1,
        &meta_g1,
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: Some(None),
            expected_prev_assumptions_rev: None,
            batch_synced_at_ms: 0,
            post_parse_watchlist: None,
            recompute_prices_top: None,
            refreshed_disk_quotes: &empty_q,
        },
        |_| Ok(()),
    )
    .unwrap();

    // Gen 2: post-parse watchlist removes EVWL & adds MIDB; Top-3 pool is TOPA/STAL/DSKQ + MIDB.
    // Incoming snapshot has EVWL marked as initially in_watchlist=true & px=$42, STAL px=None, DSKQ px=None.
    let gen1 = db.read_sec_generation().unwrap().unwrap();
    let (rev1, _) = db.load_assumptions_state().unwrap();
    let wl_updated = crate::model::WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![crate::model::CompanyEntry {
            ticker: "MIDB".into(),
            name: "MIDB Corp".into(),
            bucket: crate::model::Bucket::Core,
            source: crate::model::DataSource::SecEdgar,
            cik: Some("0000009104".into()),
            currency: "USD".into(),
            circle: "Tech".into(),
            too_hard_reason: None,
            assumptions: crate::model::ValuationAssumptions {
                multiple_low: Decimal::from(15),
                multiple_high: Decimal::from(20),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(10),
                strike_price_override: None,
            },
        }],
    };
    let disk_quotes = HashMap::from([(
        "0000009103".to_owned(),
        crate::model::PriceSnapshot {
            schema_version: 1,
            symbol: "DSKQ".into(),
            price: Decimal::from(77),
            previous_close: Some(Decimal::from(76)),
            currency: "USD".into(),
            exchange: "NASDAQ".into(),
            market_time_ms: Some(now_ms.saturating_sub(1_000)),
            fetched_at_ms: now_ms,
            source_url: "https://disk.test/DSKQ".into(),
        },
    )]);
    let snap_g2 = vec![
        make_snap("0000009101", "TOPA", 90, false, true, None),
        make_snap("0000009102", "STAL", 88, false, true, None),
        make_snap("0000009103", "DSKQ", 85, false, true, None),
        make_snap("0000009104", "MIDB", 80, false, false, None),
        make_snap("0000009105", "EVWL", 10, true, true, Some(42)),
    ];
    db.replace_sec_lake_generation_with_meta_and_commit_hook(
        &comps,
        &anns,
        &[],
        &snap_g2,
        &HashMap::new(),
        &[],
        &SecGenerationExpectations {
            expected_prev_sec_gen: Some(Some(gen1)),
            expected_prev_assumptions_rev: Some(rev1),
            batch_synced_at_ms: now_ms,
            post_parse_watchlist: Some(Some(&wl_updated)),
            recompute_prices_top: Some(3),
            refreshed_disk_quotes: &disk_quotes,
        },
        |_| Ok(()),
    )
    .unwrap();

    let evwl = db.query_peers("EVWL", 1).unwrap().target;
    assert!(!evwl.in_watchlist);
    assert!(!evwl.in_price_pool);
    assert_eq!(evwl.bucket_opt, None);
    assert_eq!(evwl.latest_price, None);
    assert_eq!(evwl.strict_fcf_yield_pct, None);
    assert_eq!(evwl.strike_price, Some(Decimal::from(198)));
    assert_eq!(evwl.distance_to_strike_pct, None);
    let (evwl_qm, evwl_qf): (Option<i64>, Option<i64>) = db
        .conn
        .query_row(
            "SELECT quote_market_time_ms, quote_fetched_at_ms FROM universe_snapshot WHERE ticker = 'EVWL'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((evwl_qm, evwl_qf), (None, None));

    let midb = db.query_peers("MIDB", 1).unwrap().target;
    assert!(midb.in_watchlist);
    assert!(midb.in_price_pool);

    let stal = db.query_peers("STAL", 1).unwrap().target;
    assert!(stal.in_price_pool);
    assert_eq!(stal.latest_price, None);
    let stal_qm: Option<i64> = db
        .conn
        .query_row(
            "SELECT quote_market_time_ms FROM universe_snapshot WHERE ticker = 'STAL'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stal_qm, None);

    let dskq = db.query_peers("DSKQ", 1).unwrap().target;
    assert_eq!(dskq.latest_price, Some(Decimal::from(77)));
    let (dskq_pd_count, dskq_pd_px): (i64, Option<i64>) = db
        .conn
        .query_row(
            "SELECT COUNT(*), CAST(MAX(price) AS BIGINT) FROM prices_daily WHERE symbol = 'DSKQ'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(dskq_pd_count, 1);
    assert_eq!(dskq_pd_px, Some(77));

    let topa = db.query_peers("TOPA", 1).unwrap().target;
    assert_eq!(topa.latest_price, Some(Decimal::from(100)));

    drop(db);
    let _ = fs::remove_dir_all(&paths.repo_root);
}

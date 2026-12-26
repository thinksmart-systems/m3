use super::super::report_cache::*;
use super::super::sync::*;
use super::super::*;
use crate::domain_types::save_human_judgment;

#[test]
fn round13_raw_asset_resolution_rejects_broken_pointers_and_cached_quote_checks_symbol() {
    let dir = std::env::temp_dir().join(format!("m3-store-r13-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    let fresh_ms = now_ms();

    // 1. Cached quote verification rejects mismatched symbol stored under ticker path.
    let wrong_quote = PriceSnapshot {
        schema_version: 1,
        symbol: "MSFT".into(),
        price: Decimal::from(400),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NASDAQ".into(),
        market_time_ms: Some(fresh_ms),
        fetched_at_ms: fresh_ms,
        source_url: "https://yahoo.test/MSFT".into(),
    };
    write_json_atomic(&paths.price_path("AAPL"), &wrong_quote).unwrap();
    assert!(load_cached_price(&paths, "AAPL").is_none());

    // 2. True legacy workspace (no DB, no CURRENT.json) resolves flat raw/sec alias.
    let legacy_zip = paths.lake_raw_sec_dir().join("companyfacts.zip");
    fs::create_dir_all(legacy_zip.parent().unwrap()).unwrap();
    fs::write(&legacy_zip, b"legacy-zip").unwrap();
    assert_eq!(
        paths
            .resolve_active_sec_raw_file_checked("companyfacts.zip")
            .unwrap(),
        Some(legacy_zip.clone())
    );

    // 3. Corrupt or missing CURRENT.json rejects flat raw/sec fallback loudly.
    fs::write(paths.lake_raw_sec_manifest_path(), b"{corrupt").unwrap();
    assert!(
        paths
            .resolve_active_sec_raw_file_checked("companyfacts.zip")
            .is_err()
    );
    write_json_atomic(
        &paths.lake_raw_sec_manifest_path(),
        &serde_json::json!({
            "schema_version": 1,
            "generation_id": "gen-missing",
            "generation_dir": "gen-missing",
            "committed_at_ms": 1
        }),
    )
    .unwrap();
    assert!(
        paths
            .resolve_active_sec_raw_file_checked("companyfacts.zip")
            .is_err()
    );

    // 4. Valid CURRENT.json fails loudly when DB WM_SEC_INPUT_GEN points to missing generation or DB is unreadable.
    let gen_ok = paths.lake_raw_sec_generations_dir().join("gen-001");
    fs::create_dir_all(&gen_ok).unwrap();
    fs::write(gen_ok.join("companyfacts.zip"), b"gen1-zip").unwrap();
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
    assert_eq!(
        paths
            .resolve_active_sec_raw_file_checked("companyfacts.zip")
            .unwrap(),
        Some(gen_ok.join("companyfacts.zip"))
    );
    {
        let db = crate::lake::LakeDb::open(&paths).unwrap();
        db.write_watermark(&crate::lake::SyncWatermark {
            source_key: crate::lake::WM_SEC_INPUT_GEN.to_owned(),
            cursor: Some("gen-dead".to_owned()),
            etag: None,
            last_modified: None,
            synced_at_ms: 3,
        })
        .unwrap();
    }
    assert!(
        paths
            .resolve_active_sec_raw_file_checked("companyfacts.zip")
            .is_err()
    );
    fs::write(paths.lake_db_path(), b"corrupt-duckdb-bytes").unwrap();
    assert!(
        paths
            .resolve_active_sec_raw_file_checked("companyfacts.zip")
            .is_err()
    );

    #[cfg(unix)]
    {
        let _ = fs::remove_file(paths.lake_db_path());
        let _ = fs::remove_file(paths.lake_raw_sec_manifest_path());
        std::os::unix::fs::symlink(
            paths
                .lake_raw_sec_dir()
                .join("missing-manifest-target.json"),
            paths.lake_raw_sec_manifest_path(),
        )
        .unwrap();
        assert!(
            paths
                .resolve_active_sec_raw_file_checked("companyfacts.zip")
                .is_err(),
            "dangling CURRENT.json symlink must propagate error instead of falling back to legacy flat path"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round15_manifest_agreement_dot_rejection_and_v1_sync_ccz_separation() {
    let dir = std::env::temp_dir().join(format!("m3-store-r15-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    let legacy_zip = paths.lake_raw_sec_dir().join("companyfacts.zip");
    fs::create_dir_all(legacy_zip.parent().unwrap()).unwrap();
    fs::write(&legacy_zip, b"legacy").unwrap();

    // 1. CURRENT.json pointing to "." or mismatched generation_id != generation_dir must error.
    write_json_atomic(
        &paths.lake_raw_sec_manifest_path(),
        &serde_json::json!({
            "schema_version": 1,
            "generation_id": ".",
            "generation_dir": ".",
            "committed_at_ms": 1
        }),
    )
    .unwrap();
    assert!(
        paths
            .resolve_active_sec_raw_file_checked("companyfacts.zip")
            .is_err()
    );
    let gen1 = paths.lake_raw_sec_generations_dir().join("gen-001");
    fs::create_dir_all(&gen1).unwrap();
    fs::write(gen1.join("companyfacts.zip"), b"g1").unwrap();
    write_json_atomic(
        &paths.lake_raw_sec_manifest_path(),
        &serde_json::json!({
            "schema_version": 1,
            "generation_id": "gen-002",
            "generation_dir": "gen-001",
            "committed_at_ms": 1
        }),
    )
    .unwrap();
    assert!(
        paths
            .resolve_active_sec_raw_file_checked("companyfacts.zip")
            .is_err()
    );
    let _ = fs::remove_file(paths.lake_raw_sec_manifest_path());

    // 2. Present DuckDB WM_SEC_INPUT_GEN row with NULL/blank cursor fails loudly instead of falling back.
    {
        let db = crate::lake::LakeDb::open(&paths).unwrap();
        db.write_watermark(&crate::lake::SyncWatermark {
            source_key: crate::lake::WM_SEC_INPUT_GEN.to_owned(),
            cursor: None,
            etag: None,
            last_modified: None,
            synced_at_ms: 2,
        })
        .unwrap();
    }
    assert!(
        paths
            .resolve_active_sec_raw_file_checked("companyfacts.zip")
            .is_err()
    );

    // 3. Normal v1 sync path for watchlisted debenture CCZ resolves issuer facts ticker to CMCSA
    //    even when company_tickers.json lists CCZ ahead of CMCSA, enforcing SHARE_BASIS_MISMATCH.
    let _ = fs::remove_file(paths.lake_db_path());
    fs::create_dir_all(paths.sec_tickers_cache().parent().unwrap()).unwrap();
    let v1_tickers = serde_json::json!({
        "0": {"cik_str": 1166691, "ticker": "CCZ", "title": "COMCAST CORP"},
        "1": {"cik_str": 1166691, "ticker": "CMCSA", "title": "COMCAST CORP"}
    });
    write_json_atomic(&paths.sec_tickers_cache(), &v1_tickers).unwrap();

    let cmcsa_raw = serde_json::json!({
        "entityName": "COMCAST CORP",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":120000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "GrossProfit": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":80000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "OperatingIncomeLoss": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":23000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":28000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":12000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[{"end":"2025-12-31","val":6000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "LongTermDebtNoncurrent": {"units":{"USD":[{"end":"2025-12-31","val":90000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "StockholdersEquity": {"units":{"USD":[{"end":"2025-12-31","val":85000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[{"start":"2025-01-01","end":"2025-12-31","val":3900000000_i64,"form":"10-K","filed":"2026-02-01"}]}}
        }}
    });
    let raw_body = serde_json::to_vec(&cmcsa_raw).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        use std::io::{BufRead, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
        }
        let hdr = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            raw_body.len()
        );
        stream.write_all(hdr.as_bytes()).unwrap();
        stream.write_all(&raw_body).unwrap();
        stream.flush().unwrap();
    });

    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let mut ccz_co = CompanyEntry {
        ticker: "CCZ".into(),
        name: "Comcast Exchangeable Debenture".into(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0001166691".into()),
        currency: "USD".into(),
        circle: "Media".into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(20),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    };
    let facts_url = format!("http://{addr}/CIK0001166691.json");
    sync_v1_sec_company_with_url(&paths, &client, &mut ccz_co, Some(&facts_url), 1000).unwrap();
    server.join().unwrap();

    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![ccz_co.clone()],
    };
    save_watchlist(&paths, &wl).unwrap();
    let snap = PriceSnapshot {
        schema_version: 1,
        symbol: "CCZ".into(),
        price: Decimal::from(25),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NYSE".into(),
        market_time_ms: Some(now_ms()),
        fetched_at_ms: now_ms(),
        source_url: "https://test".into(),
    };
    write_json_atomic(&paths.price_path("CCZ"), &snap).unwrap();

    let summary = load_cached_facts(&paths, &ccz_co).expect("cached summary for CCZ");
    assert_eq!(summary.ticker, "CMCSA");
    let report = load_or_recompute_ticker(&paths, "CCZ").unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH")
    );
    assert_eq!(report.fy_valuation.as_ref().unwrap().strike_price, None);
    assert_eq!(
        report
            .fy_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round16_v1_unavailable_index_marks_unresolved_preserves_verified_and_suppresses_valuation() {
    let dir = std::env::temp_dir().join(format!("m3-store-r16-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.sec_tickers_cache().parent().unwrap()).unwrap();

    let make_raw = |entity_name: &str| -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "entityName": entity_name,
            "facts": { "us-gaap": {
                "Revenues": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":120000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
                "GrossProfit": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":80000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
                "OperatingIncomeLoss": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":23000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
                "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":28000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":12000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
                "ShareBasedCompensation": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":1000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
                "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[{"end":"2025-12-31","val":6000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
                "LongTermDebtNoncurrent": {"units":{"USD":[{"end":"2025-12-31","val":90000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
                "StockholdersEquity": {"units":{"USD":[{"end":"2025-12-31","val":85000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[{"start":"2025-01-01","end":"2025-12-31","val":3900000000_i64,"form":"10-K","filed":"2026-02-01"}]}}
            }}
        }))
        .unwrap()
    };
    let cmcsa_body = make_raw("COMCAST CORP");
    let aapl_body = make_raw("Apple Inc.");

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        use std::io::{BufRead, Write};
        for _ in 0..6 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            reader.read_line(&mut req_line).unwrap();
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap();
                if n == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            if req_line.contains("company_tickers.json") {
                stream
                    .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .unwrap();
            } else {
                let body = if req_line.contains("CIK0000320193") {
                    &aapl_body
                } else {
                    &cmcsa_body
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(hdr.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
            }
            stream.flush().unwrap();
        }
    });

    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let tickers_url = format!("http://{addr}/company_tickers.json");
    let ccz_facts_url = format!("http://{addr}/CIK0001166691.json");
    let aapl_facts_url = format!("http://{addr}/CIK0000320193.json");

    assert_eq!(
        resolve_v1_facts_canonical_ticker_with_url(
            &paths,
            Some(&client),
            "0001166691",
            Some(&tickers_url),
        ),
        CanonicalTickerResolution::Unresolved
    );

    let assumptions = ValuationAssumptions {
        multiple_low: Decimal::from(15),
        multiple_high: Decimal::from(20),
        target_return_pct: Decimal::from(10),
        expected_growth_pct: Decimal::from(8),
        strike_price_override: None,
    };
    let mut ccz_co = CompanyEntry {
        ticker: "CCZ".into(),
        name: "Comcast Exchangeable Debenture".into(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0001166691".into()),
        currency: "USD".into(),
        circle: "Media".into(),
        too_hard_reason: None,
        assumptions: assumptions.clone(),
    };
    let mut aapl_co = CompanyEntry {
        ticker: "AAPL".into(),
        name: "Apple Inc.".into(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0000320193".into()),
        currency: "USD".into(),
        circle: "Tech".into(),
        too_hard_reason: None,
        assumptions,
    };
    save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![ccz_co.clone(), aapl_co.clone()],
        },
    )
    .unwrap();
    for ticker in ["CCZ", "AAPL"] {
        write_json_atomic(
            &paths.price_path(ticker),
            &PriceSnapshot {
                schema_version: 1,
                symbol: ticker.into(),
                price: Decimal::from(25),
                previous_close: None,
                currency: "USD".into(),
                exchange: "NYSE".into(),
                market_time_ms: Some(now_ms()),
                fetched_at_ms: now_ms(),
                source_url: "https://test".into(),
            },
        )
        .unwrap();
    }

    // 1. Fresh v1 sync with unavailable indexes marks ticker UNRESOLVED (not "CCZ"!) and suppresses valuation.
    sync_v1_sec_company_with_urls(
        &paths,
        &client,
        &mut ccz_co,
        Some(&ccz_facts_url),
        Some(&tickers_url),
        1000,
    )
    .unwrap();
    let ccz_summary = load_cached_facts(&paths, &ccz_co).unwrap();
    assert_eq!(ccz_summary.ticker, edgar::UNRESOLVED_CANONICAL_TICKER);
    let ccz_rep = load_or_recompute_ticker(&paths, "CCZ").unwrap();
    assert!(ccz_rep.warnings.iter().any(|w| {
        w.code == "SHARE_BASIS_MISMATCH" && w.title == calculator::UNRESOLVED_SHARE_BASIS_TITLE
    }));
    assert_eq!(ccz_rep.fy_valuation.as_ref().unwrap().strike_price, None);
    assert_eq!(
        ccz_rep
            .fy_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );

    // Same for common equity synced while indexes are unavailable: suppressed until resolved!
    sync_v1_sec_company_with_urls(
        &paths,
        &client,
        &mut aapl_co,
        Some(&aapl_facts_url),
        Some(&tickers_url),
        1000,
    )
    .unwrap();
    let aapl_unres_rep = load_or_recompute_ticker(&paths, "AAPL").unwrap();
    assert_eq!(
        aapl_unres_rep.fy_valuation.as_ref().unwrap().strike_price,
        None
    );

    // 2. Once SEC index becomes available, CCZ resolves CMCSA (stays suppressed) and AAPL unlocks strike_price.
    write_json_atomic(
        &paths.sec_tickers_cache(),
        &serde_json::json!({
            "0": {"cik_str": 1166691, "ticker": "CCZ", "title": "COMCAST CORP"},
            "1": {"cik_str": 1166691, "ticker": "CMCSA", "title": "COMCAST CORP"},
            "2": {"cik_str": 320193, "ticker": "AAPL", "title": "Apple Inc."}
        }),
    )
    .unwrap();
    let ccz_resolved_summary = load_cached_facts(&paths, &ccz_co).unwrap();
    assert_eq!(ccz_resolved_summary.ticker, "CMCSA");
    let ccz_resolved_rep = load_or_recompute_ticker(&paths, "CCZ").unwrap();
    assert!(
        ccz_resolved_rep
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH")
    );
    assert_eq!(
        ccz_resolved_rep.fy_valuation.as_ref().unwrap().strike_price,
        None
    );

    let aapl_resolved_summary = load_cached_facts(&paths, &aapl_co).unwrap();
    assert_eq!(aapl_resolved_summary.ticker, "AAPL");
    let aapl_resolved_rep = load_or_recompute_ticker(&paths, "AAPL").unwrap();
    assert!(
        !aapl_resolved_rep
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH")
    );
    assert!(
        aapl_resolved_rep
            .fy_valuation
            .as_ref()
            .unwrap()
            .strike_price
            .is_some()
    );

    // 3. When a verified summary already exists on disk, unavailable SEC indexes preserve it untouched.
    let _ = fs::remove_file(paths.sec_tickers_cache());
    let preserve_res = sync_v1_sec_company_with_urls(
        &paths,
        &client,
        &mut ccz_co,
        Some(&ccz_facts_url),
        Some(&tickers_url),
        2000,
    );
    assert!(preserve_res.is_err());
    let after_summary =
        read_json::<RawCompanyFactsSummary>(&paths.sec_facts_summary_path("CCZ")).unwrap();
    assert_eq!(after_summary.ticker, "CMCSA");
    assert_eq!(after_summary.fetched_at_ms, 1000);

    server.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round16_v13_ccz_summary_with_strike_and_unavailable_indexes_suppresses_valuation() {
    let dir = std::env::temp_dir().join(format!("m3-store-r16-v13-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.sec_tickers_cache().parent().unwrap()).unwrap();

    let cmcsa_raw = serde_json::json!({
        "entityName": "COMCAST CORP",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":120000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "GrossProfit": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":80000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "OperatingIncomeLoss": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":23000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":28000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":12000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "ShareBasedCompensation": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":1000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[{"end":"2025-12-31","val":6000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "LongTermDebtNoncurrent": {"units":{"USD":[{"end":"2025-12-31","val":90000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "StockholdersEquity": {"units":{"USD":[{"end":"2025-12-31","val":85000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[{"start":"2025-01-01","end":"2025-12-31","val":3900000000_i64,"form":"10-K","filed":"2026-02-01"}]}}
        }}
    });
    let raw_bytes = serde_json::to_vec(&cmcsa_raw).unwrap();
    let mut v13_ccz_summary = edgar::parse_companyfacts_bytes(
        &raw_bytes,
        "CCZ",
        "0001166691",
        "https://sec.test/CIK0001166691.json",
        1000,
    )
    .unwrap();
    v13_ccz_summary.extractor_version = 13;

    let mut ccz_co = CompanyEntry {
        ticker: "CCZ".into(),
        name: "Comcast Exchangeable Debenture".into(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0001166691".into()),
        currency: "USD".into(),
        circle: "Media".into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(20),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    };
    save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![ccz_co.clone()],
        },
    )
    .unwrap();
    let snap = PriceSnapshot {
        schema_version: 1,
        symbol: "CCZ".into(),
        price: Decimal::from(25),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NYSE".into(),
        market_time_ms: Some(now_ms()),
        fetched_at_ms: now_ms(),
        source_url: "https://test".into(),
    };
    write_json_atomic(&paths.price_path("CCZ"), &snap).unwrap();
    write_json_atomic(&paths.sec_facts_summary_path("CCZ"), &v13_ccz_summary).unwrap();

    let mut stale_v13_report =
        calculator::build_report(&ccz_co, Some(&v13_ccz_summary), Some(&snap), 1000);
    assert!(
        stale_v13_report
            .fy_valuation
            .as_ref()
            .unwrap()
            .strike_price
            .is_some(),
        "test fixture prerequisite: v13 summary labeled as CCZ produces a non-None strike"
    );
    stale_v13_report.warnings.clear();
    write_json_atomic(&paths.computed_report_path("CCZ"), &stale_v13_report).unwrap();
    let mut stamps = BTreeMap::new();
    stamps.insert(
        "CCZ".to_owned(),
        CachedReportStamp {
            cache_version: 13,
            facts_extractor_version: 13,
            facts_raw_sha256: Some(v13_ccz_summary.raw_sha256.clone()),
        },
    );
    save_report_cache_stamps(&paths, &stamps).unwrap();

    // With raw SEC bytes absent and SEC indexes unavailable, both load and interactive recompute
    // MUST refuse treating v13 CCZ summary as verified and suppress per-share valuation.
    let loaded_rep = load_or_recompute_ticker(&paths, "CCZ").unwrap();
    assert!(
        loaded_rep
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH")
    );
    assert_eq!(loaded_rep.fy_valuation.as_ref().unwrap().strike_price, None);
    assert_eq!(
        loaded_rep
            .fy_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );

    let recomputed_rep = recompute_ticker(&paths, "CCZ").unwrap();
    assert!(
        recomputed_rep
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH")
    );
    assert_eq!(
        recomputed_rep.fy_valuation.as_ref().unwrap().strike_price,
        None
    );
    assert_eq!(
        recomputed_rep
            .fy_valuation
            .as_ref()
            .unwrap()
            .strict_fcf_yield_mcap_pct,
        None
    );

    // v1 sync with HTTP 500 index also refuses treating v13 CCZ summary as verified.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let body_serve = raw_bytes.clone();
    let server = std::thread::spawn(move || {
        use std::io::{BufRead, Write};
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            reader.read_line(&mut req_line).unwrap();
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap();
                if n == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            if req_line.contains("company_tickers.json") {
                stream
                    .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .unwrap();
            } else {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body_serve.len()
                );
                stream.write_all(hdr.as_bytes()).unwrap();
                stream.write_all(&body_serve).unwrap();
            }
            stream.flush().unwrap();
        }
    });
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let tickers_url = format!("http://{addr}/company_tickers.json");
    let facts_url = format!("http://{addr}/CIK0001166691.json");
    sync_v1_sec_company_with_urls(
        &paths,
        &client,
        &mut ccz_co,
        Some(&facts_url),
        Some(&tickers_url),
        2000,
    )
    .unwrap();
    server.join().unwrap();
    let updated_summary =
        read_json::<RawCompanyFactsSummary>(&paths.sec_facts_summary_path("CCZ")).unwrap();
    assert_eq!(updated_summary.ticker, edgar::UNRESOLVED_CANONICAL_TICKER);
    let synced_rep = load_or_recompute_ticker(&paths, "CCZ").unwrap();
    assert!(
        synced_rep
            .warnings
            .iter()
            .any(|w| w.code == "SHARE_BASIS_MISMATCH")
    );
    assert_eq!(synced_rep.fy_valuation.as_ref().unwrap().strike_price, None);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round17_v13_ccz_missing_computed_report_and_unavailable_indexes_suppresses_valuation() {
    let dir = std::env::temp_dir().join(format!("m3-store-r17-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.sec_tickers_cache().parent().unwrap()).unwrap();

    let cmcsa_raw = serde_json::json!({
        "entityName": "COMCAST CORP",
        "facts": { "us-gaap": {
            "Revenues": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":120000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "GrossProfit": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":80000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "OperatingIncomeLoss": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":23000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "NetCashProvidedByUsedInOperatingActivities": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":28000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "PaymentsToAcquirePropertyPlantAndEquipment": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":12000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "ShareBasedCompensation": {"units":{"USD":[{"start":"2025-01-01","end":"2025-12-31","val":1000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "CashAndCashEquivalentsAtCarryingValue": {"units":{"USD":[{"end":"2025-12-31","val":6000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "LongTermDebtNoncurrent": {"units":{"USD":[{"end":"2025-12-31","val":90000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "StockholdersEquity": {"units":{"USD":[{"end":"2025-12-31","val":85000000000_i64,"form":"10-K","filed":"2026-02-01"}]}},
            "WeightedAverageNumberOfDilutedSharesOutstanding": {"units":{"shares":[{"start":"2025-01-01","end":"2025-12-31","val":3900000000_i64,"form":"10-K","filed":"2026-02-01"}]}}
        }}
    });
    let raw_bytes = serde_json::to_vec(&cmcsa_raw).unwrap();
    let mut v13_ccz_summary = edgar::parse_companyfacts_bytes(
        &raw_bytes,
        "CCZ",
        "0001166691",
        "https://sec.test/CIK0001166691.json",
        1000,
    )
    .unwrap();
    v13_ccz_summary.extractor_version = 13;

    let ccz_co = CompanyEntry {
        ticker: "CCZ".into(),
        name: "Comcast Exchangeable Debenture".into(),
        bucket: Bucket::Core,
        source: DataSource::SecEdgar,
        cik: Some("0001166691".into()),
        currency: "USD".into(),
        circle: "Media".into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(20),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    };
    save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![ccz_co],
        },
    )
    .unwrap();
    let snap = PriceSnapshot {
        schema_version: 1,
        symbol: "CCZ".into(),
        price: Decimal::from(25),
        previous_close: None,
        currency: "USD".into(),
        exchange: "NYSE".into(),
        market_time_ms: Some(now_ms()),
        fetched_at_ms: now_ms(),
        source_url: "https://test".into(),
    };
    write_json_atomic(&paths.price_path("CCZ"), &snap).unwrap();
    write_json_atomic(&paths.sec_facts_summary_path("CCZ"), &v13_ccz_summary).unwrap();

    // Deliberately omit computed/CCZ.json, raw/sec/0001166691.json, SEC indexes, and DuckDB!
    assert!(!paths.computed_report_path("CCZ").exists());
    let loaded_rep = load_or_recompute_ticker(&paths, "CCZ").unwrap();
    let persisted_rep = read_json::<MungerReport>(&paths.computed_report_path("CCZ")).unwrap();
    for rep in [&loaded_rep, &persisted_rep] {
        assert_eq!(rep.annual_rows.len(), 1);
        assert_eq!(
            rep.annual_rows[0].revenue,
            Decimal::from(120_000_000_000_i64)
        );
        assert!(rep.warnings.iter().any(|w| {
            w.code == "SHARE_BASIS_MISMATCH" && w.title == calculator::UNRESOLVED_SHARE_BASIS_TITLE
        }));
        assert_eq!(rep.fy_valuation.as_ref().unwrap().strike_price, None);
        assert_eq!(
            rep.fy_valuation.as_ref().unwrap().strict_fcf_yield_mcap_pct,
            None
        );
    }

    // Subsequent interactive recompute_ticker preserves fundamental rows & keeps valuation suppressed.
    let recomputed_rep = recompute_ticker(&paths, "CCZ").unwrap();
    let persisted_recomp = read_json::<MungerReport>(&paths.computed_report_path("CCZ")).unwrap();
    for rep in [&recomputed_rep, &persisted_recomp] {
        assert_eq!(rep.annual_rows.len(), 1);
        assert!(
            rep.warnings
                .iter()
                .any(|w| w.code == "SHARE_BASIS_MISMATCH")
        );
        assert_eq!(rep.fy_valuation.as_ref().unwrap().strike_price, None);
        assert_eq!(
            rep.fy_valuation.as_ref().unwrap().strict_fcf_yield_mcap_pct,
            None
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn remove_company_from_watchlist_preserves_other_entries_and_human_artifacts() {
    let dir = std::env::temp_dir().join(format!("m3-remove-wl-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    let default_assumptions = ValuationAssumptions {
        multiple_low: Decimal::from(18),
        multiple_high: Decimal::from(22),
        target_return_pct: Decimal::from(10),
        expected_growth_pct: Decimal::from(8),
        strike_price_override: None,
    };
    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".to_owned(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![
            CompanyEntry {
                ticker: "HRMY".to_owned(),
                name: "Harmony Biosciences".to_owned(),
                bucket: Bucket::Watch,
                source: DataSource::SecEdgar,
                cik: Some("0001802665".to_owned()),
                currency: "USD".to_owned(),
                circle: "Pharma".to_owned(),
                too_hard_reason: None,
                assumptions: default_assumptions.clone(),
            },
            CompanyEntry {
                ticker: "COST".to_owned(),
                name: "Costco".to_owned(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000909832".to_owned()),
                currency: "USD".to_owned(),
                circle: "Retail".to_owned(),
                too_hard_reason: None,
                assumptions: default_assumptions,
            },
        ],
    };
    save_watchlist(&paths, &wl).unwrap();
    let memo_path = paths.workbench_dir.join("memos").join("HRMY.md");
    fs::create_dir_all(memo_path.parent().unwrap()).unwrap();
    fs::write(&memo_path, "# Human Notes\nKeep this memo.").unwrap();
    let dossier_path = paths.dossier_path("HRMY");
    fs::create_dir_all(dossier_path.parent().unwrap()).unwrap();
    fs::write(&dossier_path, "{}").unwrap();

    assert!(remove_company_from_watchlist(&paths, "hrmy").unwrap());
    assert!(!remove_company_from_watchlist(&paths, "HRMY").unwrap());
    let after = load_watchlist(&paths).unwrap();
    assert_eq!(after.companies.len(), 1);
    assert_eq!(after.companies[0].ticker, "COST");
    assert!(memo_path.exists());
    assert!(dossier_path.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dossier_human_judgment_helpers_save_deduplicate_and_sign_off_atomically() {
    let dir = std::env::temp_dir().join(format!(
        "m3-dossier-helpers-test-{}-{}",
        std::process::id(),
        now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    let init = load_or_init_dossier(&paths, " hrmy ").unwrap();
    assert_eq!(init.ticker, "HRMY");
    assert!(init.human_judgment().pending_human_review);
    assert!(init.human_judgment().falsification_metrics.is_empty());
    assert_eq!(init.human_judgment().feynman_checked_at, None);

    let hrmy = Ticker::parse("hrmy").unwrap();
    let conf_updated = HumanJudgmentConfirmation::with_falsification_metrics(
        init.human_judgment(),
        vec![
            "  Gross margin < 75% ".into(),
            "".into(),
            "Gross margin < 75%".into(),
            "ROIC < 15%".into(),
        ],
        "2026-11-26T04:00:00Z",
    )
    .unwrap();
    let updated = save_human_judgment(&paths, &hrmy, &conf_updated).unwrap();
    assert_eq!(
        updated.human_judgment().falsification_metrics,
        vec!["Gross margin < 75%", "ROIC < 15%"]
    );
    assert!(paths.dossiers_dir().join("HRMY.json").exists());

    let conf_added = HumanJudgmentConfirmation::add_falsification_metric(
        updated.human_judgment(),
        "  Net debt / OE > 2x  ",
        "2026-11-26T04:05:00Z",
    )
    .unwrap();
    let added = save_human_judgment(&paths, &hrmy, &conf_added).unwrap();
    assert_eq!(
        added.human_judgment().falsification_metrics,
        vec!["Gross margin < 75%", "ROIC < 15%", "Net debt / OE > 2x"]
    );
    // Adding duplicate or blank preserves order and does not duplicate.
    let conf_dedup = HumanJudgmentConfirmation::add_falsification_metric(
        added.human_judgment(),
        "ROIC < 15%",
        "2026-11-26T04:06:00Z",
    )
    .unwrap();
    let deduped = save_human_judgment(&paths, &hrmy, &conf_dedup).unwrap();
    assert_eq!(deduped.human_judgment().falsification_metrics.len(), 3);
    let conf_blank = HumanJudgmentConfirmation::add_falsification_metric(
        deduped.human_judgment(),
        "   ",
        "2026-11-26T04:07:00Z",
    )
    .unwrap();
    let blank_noop = save_human_judgment(&paths, &hrmy, &conf_blank).unwrap();
    assert_eq!(blank_noop.human_judgment().falsification_metrics.len(), 3);

    let conf_removed = HumanJudgmentConfirmation::remove_falsification_metric(
        blank_noop.human_judgment(),
        1,
        "2026-11-26T04:08:00Z",
    )
    .unwrap();
    let removed = save_human_judgment(&paths, &hrmy, &conf_removed).unwrap();
    assert_eq!(
        removed.human_judgment().falsification_metrics,
        vec!["Gross margin < 75%", "Net debt / OE > 2x"]
    );
    // Out-of-bounds index is a safe no-op.
    let conf_oob = HumanJudgmentConfirmation::remove_falsification_metric(
        removed.human_judgment(),
        99,
        "2026-11-26T04:09:00Z",
    )
    .unwrap();
    let oob = save_human_judgment(&paths, &hrmy, &conf_oob).unwrap();
    assert_eq!(oob.human_judgment().falsification_metrics.len(), 2);

    let signed = apply_feynman_sign_off(
        &paths,
        "hrmy",
        "  Core compounder at <= 15x owner earnings  ".into(),
        vec![
            "WAKIX Rx < 5%".into(),
            "WAKIX Rx < 5%".into(),
            "  ".into(),
            "Gross margin < 75%".into(),
        ],
        "2026-11-26T04:30:00Z".into(),
    )
    .unwrap();
    assert!(!signed.human_judgment().pending_human_review);
    assert_eq!(
        signed.human_judgment().my_stance.as_deref(),
        Some("Core compounder at <= 15x owner earnings")
    );
    assert_eq!(
        signed.human_judgment().falsification_metrics,
        vec!["WAKIX Rx < 5%", "Gross margin < 75%"]
    );
    assert_eq!(
        signed.human_judgment().feynman_checked_at.as_deref(),
        Some("2026-11-26T04:30:00Z")
    );

    let reloaded = load_or_init_dossier(&paths, "HRMY").unwrap();
    assert!(!reloaded.human_judgment().pending_human_review);
    assert_eq!(
        reloaded.human_judgment().feynman_checked_at.as_deref(),
        Some("2026-11-26T04:30:00Z")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn feynman_graduation_gate_blocks_core_and_paper_buy_until_verified() {
    let dir =
        std::env::temp_dir().join(format!("m3-store-feynman-gate-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: Vec::new(),
        },
    )
    .unwrap();
    save_journal(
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

    // Watch bucket does not require Feynman verification.
    let added = add_or_update_company(
        &paths,
        "CSU.TO",
        Bucket::Watch,
        Some("Constellation Software"),
        Some("VMS"),
        None,
    )
    .unwrap();
    assert_eq!(added.bucket, Bucket::Watch);

    // Upgrading to Core or adding directly to Core without Feynman sign-off fails closed.
    let core_err = add_or_update_company(&paths, "CSU.TO", Bucket::Core, None, None, None)
        .expect_err("unverified Core upgrade must be blocked");
    let gate_err = core_err
        .downcast_ref::<FeynmanGateError>()
        .expect("error must be typed FeynmanGateError");
    assert_eq!(gate_err.code(), FEYNMAN_GATE_ERROR_CODE);
    assert!(gate_err.remediation.contains("--allow-unverified-feynman"));
    assert_eq!(
        load_watchlist(&paths).unwrap().companies[0].bucket,
        Bucket::Watch
    );

    let direct_err = add_or_update_company_with_cik(
        &paths,
        "LVMH.PA",
        Bucket::Core,
        Some("LVMH"),
        None,
        None,
        None,
    )
    .expect_err("direct unverified Core add must be blocked");
    assert!(direct_err.downcast_ref::<FeynmanGateError>().is_some());
    assert_eq!(load_watchlist(&paths).unwrap().companies.len(), 1);

    // Moving an existing company into Core via `update_company_bucket` also fails closed.
    let bucket_err = update_company_bucket(&paths, "CSU.TO", Bucket::Core)
        .expect_err("unverified update_company_bucket to Core must be blocked");
    let bucket_gate = bucket_err
        .downcast_ref::<FeynmanGateError>()
        .expect("update_company_bucket error must be typed FeynmanGateError");
    assert_eq!(bucket_gate.code(), FEYNMAN_GATE_ERROR_CODE);
    assert_eq!(
        load_watchlist(&paths).unwrap().companies[0].bucket,
        Bucket::Watch
    );

    // Journal Wait succeeds, while PaperBuy fails closed without Feynman verification.
    let wait_entry = record_journal_entry(
        &paths,
        "CSU.TO",
        JournalAction::Wait,
        "Studying decentralization",
        None,
        None,
    )
    .unwrap();
    assert_eq!(wait_entry.action, JournalAction::Wait);

    let buy_err = record_journal_entry(
        &paths,
        "CSU.TO",
        JournalAction::PaperBuy,
        "Premature buy",
        Some(Decimal::from(5)),
        None,
    )
    .expect_err("unverified paper_buy must be blocked");
    let buy_gate = buy_err
        .downcast_ref::<FeynmanGateError>()
        .expect("paper_buy error must be typed FeynmanGateError");
    assert_eq!(buy_gate.code(), FEYNMAN_GATE_ERROR_CODE);
    assert_eq!(load_journal(&paths).unwrap().entries.len(), 1);

    // Explicit HumanOverride succeeds on an unverified ticker.
    let overridden_core = add_or_update_company_with_cik_and_gate(
        &paths,
        "LVMH.PA",
        Bucket::Core,
        Some("LVMH"),
        None,
        None,
        None,
        FeynmanGatePolicy::HumanOverride,
    )
    .unwrap();
    assert_eq!(overridden_core.bucket, Bucket::Core);
    let overridden_buy = record_journal_entry_with_gate(
        &paths,
        "LVMH.PA",
        JournalAction::PaperBuy,
        "Explicit human override",
        Some(Decimal::from(2)),
        None,
        FeynmanGatePolicy::HumanOverride,
    )
    .unwrap();
    assert_eq!(overridden_buy.action, JournalAction::PaperBuy);

    // Completing human Feynman sign-off unblocks both Core and PaperBuy under Enforce.
    apply_feynman_sign_off(
        &paths,
        "CSU.TO",
        "Serial acquirer of sticky VMS".into(),
        vec!["Organic maintenance attrition > 5%".into()],
        "2026-12-21T00:00:00Z".into(),
    )
    .unwrap();
    let promoted = add_or_update_company(&paths, "CSU.TO", Bucket::Core, None, None, None).unwrap();
    assert_eq!(promoted.bucket, Bucket::Core);
    let moved_back = update_company_bucket(&paths, "CSU.TO", Bucket::Watch).unwrap();
    assert_eq!(moved_back.bucket, Bucket::Watch);
    let re_promoted = update_company_bucket(&paths, "CSU.TO", Bucket::Core).unwrap();
    assert_eq!(re_promoted.bucket, Bucket::Core);
    let verified_buy = record_journal_entry(
        &paths,
        "CSU.TO",
        JournalAction::PaperBuy,
        "Verified thesis",
        Some(Decimal::from(5)),
        Some("Organic maintenance attrition > 5%"),
    )
    .unwrap();
    assert_eq!(verified_buy.action, JournalAction::PaperBuy);

    let _ = fs::remove_dir_all(&dir);
}

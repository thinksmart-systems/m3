use super::super::*;
use super::*;
use std::io::Write;
use zip::{ZipWriter, write::SimpleFileOptions};

#[test]
fn round14_submissions_guard_pointer_gc_safety_and_debenture_separation() {
    use std::io::BufRead;
    let dir = std::env::temp_dir().join(format!("m3-universe-r14-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.lake_raw_sec_generations_dir()).unwrap();

    // 1. Fix 3: Failed submissions.zip download with missing sic_map.json and unverified local
    //    submissions.zip must NOT reparse or stage unverified bytes into the next generation,
    //    while preserving previously verified DuckDB SIC classifications.
    let mut stale_sub_bytes = Vec::new();
    {
        let cursor = std::io::Cursor::new(&mut stale_sub_bytes);
        let mut zw = zip::ZipWriter::new(cursor);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("CIK0000320193.json", opts).unwrap();
        zw.write_all(br#"{"sic":9999,"sicDescription":"UNVERIFIED"}"#)
            .unwrap();
        zw.finish().unwrap();
    }
    let gen1 = paths.lake_raw_sec_generations_dir().join("gen-001");
    seed_valid_sec_gen_dir(&gen1, "pk-stub");
    let unverified_sub_path = gen1.join(SUBMISSIONS_ZIP_FILE);
    let sic_cache_path = gen1.join(SIC_MAP_FILE);
    fs::write(&unverified_sub_path, &stale_sub_bytes).unwrap();
    publish_sec_input_manifest_and_links(&paths, "gen-001", &gen1, 1).unwrap();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap();
                if n == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            stream.flush().unwrap();
        }
    });
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let bad_url = format!("http://{addr}/submissions.zip");
    let listed_ciks = HashSet::from(["0000320193".to_owned()]);
    let prev_sic = HashMap::from([(
        "0000320193".to_owned(),
        SicInfo {
            sic: Some(3571),
            sic_description: Some("ELECTRONIC COMPUTERS".to_owned()),
        },
    )]);

    let bad_cursor_wm = SyncWatermark {
        source_key: WM_SUBMISSIONS_ZIP.into(),
        cursor: Some("len=999;sha256=deadbeef".into()),
        etag: None,
        last_modified: None,
        synced_at_ms: 1,
    };
    let outcome_unverified = load_or_fetch_sic_map_with_url(
        &bad_url,
        &unverified_sub_path,
        &sic_cache_path,
        &client,
        Some(&bad_cursor_wm),
        &listed_ciks,
        &listed_ciks,
        &prev_sic,
        false,
        2,
    )
    .unwrap();
    assert!(!outcome_unverified.downloaded);
    assert!(matches!(
        outcome_unverified.staged_submissions,
        StagedSecFetch::Unavailable
    ));
    assert_eq!(
        outcome_unverified.map.get("0000320193").and_then(|s| s.sic),
        Some(3571),
        "previously verified DuckDB SIC must be preserved instead of parsing unverified ZIP"
    );

    let gen2 = paths.lake_raw_sec_generations_dir().join("gen-002");
    let mut guard2 = StagedSecGenerationGuard::new(
        &paths,
        "gen-002".into(),
        StagedSecFetch::NotModified,
        outcome_unverified.staged_submissions,
        StagedSecFetch::NotModified,
        outcome_unverified.map,
        resolved_paths_for_gen_dir("gen-001", &gen1),
    );
    guard2.promote_before_commit().unwrap();
    assert!(
        !gen2.join(SUBMISSIONS_ZIP_FILE).exists(),
        "unverified submissions.zip must never be staged into the next generation"
    );
    guard2.finalize(&paths, 2).unwrap();

    // When cursor matches verified ZIP bytes, failed download may safely reuse NotModified.
    let gen2_sub = gen2.join(SUBMISSIONS_ZIP_FILE);
    fs::write(&gen2_sub, &stale_sub_bytes).unwrap();
    let good_cursor = format_file_integrity_cursor(&gen2_sub).unwrap();
    let good_wm = SyncWatermark {
        source_key: WM_SUBMISSIONS_ZIP.into(),
        cursor: Some(good_cursor),
        etag: None,
        last_modified: None,
        synced_at_ms: 2,
    };
    let outcome_verified = load_or_fetch_sic_map_with_url(
        &bad_url,
        &gen2_sub,
        &gen2.join(SIC_MAP_FILE),
        &client,
        Some(&good_wm),
        &listed_ciks,
        &listed_ciks,
        &prev_sic,
        false,
        3,
    )
    .unwrap();
    assert!(matches!(
        outcome_verified.staged_submissions,
        StagedSecFetch::NotModified
    ));
    server_handle.join().unwrap();

    // 2. Fix 4: Malformed/invalid CURRENT.json or missing target generation must error BEFORE GC
    //    and NEVER wipe gen-* directories or fall back to legacy flat paths.
    let gen_keep = paths.lake_raw_sec_generations_dir().join("gen-009");
    seed_valid_sec_gen_dir(&gen_keep, "keep");
    fs::write(paths.lake_raw_sec_manifest_path(), b"{malformed-json").unwrap();
    assert!(
        reconcile_sec_input_generation_on_disk(&paths, None, 10).is_err(),
        "malformed CURRENT.json must fail recovery instead of entering legacy mode"
    );
    assert!(
        gen_keep.exists() && gen2.exists(),
        "generations must NOT be deleted when CURRENT.json is malformed"
    );
    cleanup_sec_input_generations(&paths, &paths.lake_raw_sec_generations_dir(), &[]);
    assert!(
        gen_keep.exists() && gen2.exists(),
        "GC must abort without deleting generations when CURRENT.json is unreadable"
    );
    store::write_json_atomic(
        &paths.lake_raw_sec_manifest_path(),
        &SecInputManifest {
            schema_version: 1,
            generation_id: "gen-missing".into(),
            generation_dir: "gen-missing".into(),
            committed_at_ms: 10,
        },
    )
    .unwrap();
    assert!(
        reconcile_sec_input_generation_on_disk(&paths, None, 11).is_err(),
        "CURRENT.json naming a missing directory must error before cleanup"
    );
    assert!(gen_keep.exists() && gen2.exists());

    // Only when CURRENT.json is genuinely NotFound (and no DB pointer) does legacy mode enter.
    let _ = fs::remove_file(paths.lake_raw_sec_manifest_path());
    let legacy_paths = reconcile_sec_input_generation_on_disk(&paths, None, 12).unwrap();
    assert_eq!(legacy_paths.generation_id, None);
    assert_eq!(
        legacy_paths.facts_zip_path,
        paths.lake_raw_sec_dir().join(COMPANYFACTS_ZIP_FILE)
    );

    // 3. Fix 5: Watchlisting CCZ (Comcast exchangeable debenture) must NOT displace CMCSA as
    //    canonical issuer ticker, nor leak watchlist metadata onto CMCSA.
    let comcast_sec = serde_json::to_vec(&serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": [
            [1166691, "COMCAST CORP", "CMCSA", "Nasdaq"],
            [1166691, "COMCAST CORP", "CCZ", "NYSE"],
            [1652044, "Alphabet Inc.", "GOOG", "Nasdaq"],
            [1652044, "Alphabet Inc.", "GOOGL", "Nasdaq"]
        ]
    }))
    .unwrap();
    let wl_ccz = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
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
        }],
    };
    let lookup_ccz = WatchlistLookup::from_opt(Some(&wl_ccz));
    let listed = parse_canonical_tickers_exchange(&comcast_sec, &lookup_ccz.cik_to_ticker).unwrap();
    let by_cik: HashMap<String, ListedCompany> =
        listed.into_iter().map(|c| (c.cik.clone(), c)).collect();
    assert_eq!(by_cik["0001166691"].ticker, "CMCSA");
    assert!(!by_cik["0001166691"].is_non_common_listing);
    assert!(
        lookup_ccz.find("CMCSA", "0001166691").is_none(),
        "debenture CCZ watchlist entry must stay separated from canonical CMCSA"
    );
    assert_eq!(
        lookup_ccz
            .find("CCZ", "0001166691")
            .map(|c| c.ticker.as_str()),
        Some("CCZ")
    );

    let listed_googl = parse_canonical_tickers_exchange(
        &comcast_sec,
        &HashMap::from([("0001652044".to_owned(), "GOOGL".to_owned())]),
    )
    .unwrap();
    let googl_map: HashMap<String, ListedCompany> = listed_googl
        .into_iter()
        .map(|c| (c.cik.clone(), c))
        .collect();
    assert_eq!(googl_map["0001652044"].ticker, "GOOGL");
    assert_eq!(googl_map["0001166691"].ticker, "CMCSA");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round15_gc_pointer_and_row_order_debenture_regressions() {
    let dir = std::env::temp_dir().join(format!("m3-universe-r15-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.lake_raw_sec_generations_dir()).unwrap();

    // 1. Existing good generation gen-009 (with valid ZIP & tickers) must survive every broken pointer/asset mode:
    let gen_good = paths.lake_raw_sec_generations_dir().join("gen-009");
    seed_valid_sec_gen_dir(&gen_good, "good-facts");

    // Mode A: CURRENT.json with generation_dir = "." (dot traversal / generations root).
    store::write_json_atomic(
        &paths.lake_raw_sec_manifest_path(),
        &SecInputManifest {
            schema_version: 1,
            generation_id: ".".into(),
            generation_dir: ".".into(),
            committed_at_ms: 1,
        },
    )
    .unwrap();
    assert!(reconcile_sec_input_generation_on_disk(&paths, None, 10).is_err());
    cleanup_sec_input_generations(&paths, &paths.lake_raw_sec_generations_dir(), &[]);
    assert!(gen_good.exists(), "gen-009 must survive generation_dir='.'");

    // Mode B: CURRENT.json with mismatched generation_id != generation_dir.
    store::write_json_atomic(
        &paths.lake_raw_sec_manifest_path(),
        &SecInputManifest {
            schema_version: 1,
            generation_id: "gen-001".into(),
            generation_dir: "gen-009".into(),
            committed_at_ms: 2,
        },
    )
    .unwrap();
    assert!(reconcile_sec_input_generation_on_disk(&paths, None, 11).is_err());
    cleanup_sec_input_generations(&paths, &paths.lake_raw_sec_generations_dir(), &[]);
    assert!(
        gen_good.exists(),
        "gen-009 must survive manifest id/dir mismatch"
    );

    // Mode C: CURRENT.json points to gen-empty dir missing mandatory companyfacts.zip.
    let gen_empty = paths.lake_raw_sec_generations_dir().join("gen-empty");
    fs::create_dir_all(&gen_empty).unwrap();
    store::write_json_atomic(
        &paths.lake_raw_sec_manifest_path(),
        &SecInputManifest {
            schema_version: 1,
            generation_id: "gen-empty".into(),
            generation_dir: "gen-empty".into(),
            committed_at_ms: 3,
        },
    )
    .unwrap();
    assert!(reconcile_sec_input_generation_on_disk(&paths, None, 12).is_err());
    assert!(
        gen_good.exists(),
        "gen-009 must survive when CURRENT.json target lacks companyfacts.zip"
    );
    let _ = fs::remove_file(paths.lake_raw_sec_manifest_path());
    let _ = fs::remove_dir_all(&gen_empty);

    // Mode D & E: DuckDB WM_SEC_INPUT_GEN row exists with NULL or blank cursor (CURRENT.json absent).
    {
        let db = LakeDb::open(&paths).unwrap();
        db.write_watermark(&SyncWatermark {
            source_key: WM_SEC_INPUT_GEN.to_owned(),
            cursor: None,
            etag: None,
            last_modified: None,
            synced_at_ms: 4,
        })
        .unwrap();
    }
    assert!(reconcile_sec_input_generation_on_disk(&paths, None, 13).is_err());
    cleanup_sec_input_generations(&paths, &paths.lake_raw_sec_generations_dir(), &[]);
    assert!(
        gen_good.exists(),
        "gen-009 must survive NULL WM_SEC_INPUT_GEN"
    );
    {
        let db = LakeDb::open(&paths).unwrap();
        db.write_watermark(&SyncWatermark {
            source_key: WM_SEC_INPUT_GEN.to_owned(),
            cursor: Some("   ".to_owned()),
            etag: None,
            last_modified: None,
            synced_at_ms: 5,
        })
        .unwrap();
    }
    assert!(reconcile_sec_input_generation_on_disk(&paths, None, 14).is_err());
    assert!(
        gen_good.exists(),
        "gen-009 must survive blank WM_SEC_INPUT_GEN"
    );

    // 2. Reversed SEC row ordering keeps canonical common equity (CMCSA/DTE/JPM) ahead of debentures/notes.
    let reversed_sec = serde_json::to_vec(&serde_json::json!({
        "fields": ["cik", "name", "ticker", "exchange"],
        "data": [
            [1166691, "COMCAST CORP", "CCZ", "NYSE"],
            [1166691, "COMCAST CORP", "CMCSA", "Nasdaq"],
            [936340, "DTE ENERGY CO", "DTB", "NYSE"],
            [936340, "DTE ENERGY CO", "DTW", "NYSE"],
            [936340, "DTE ENERGY CO", "DTE", "NYSE"],
            [19617, "JPMORGAN CHASE & CO", "AMJB", "NYSE"],
            [19617, "JPMORGAN CHASE & CO", "JPM-PC", "NYSE"],
            [19617, "JPMORGAN CHASE & CO", "JPM", "NYSE"]
        ]
    }))
    .unwrap();
    let listed = parse_canonical_tickers_exchange(
        &reversed_sec,
        &HashMap::from([("0001166691".to_owned(), "CCZ".to_owned())]),
    )
    .unwrap();
    let by_cik: HashMap<String, ListedCompany> =
        listed.into_iter().map(|c| (c.cik.clone(), c)).collect();
    assert_eq!(by_cik["0001166691"].ticker, "CMCSA");
    assert!(!by_cik["0001166691"].is_non_common_listing);
    assert_eq!(by_cik["0000936340"].ticker, "DTE");
    assert!(!by_cik["0000936340"].is_non_common_listing);
    assert_eq!(by_cik["0000019617"].ticker, "JPM");
    assert!(!by_cik["0000019617"].is_non_common_listing);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round16_asset_validation_deferred_gc_repair_and_dangling_duckdb_symlink_safety() {
    let dir = std::env::temp_dir().join(format!("m3-universe-r16-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    let gens_dir = paths.lake_raw_sec_generations_dir();
    fs::create_dir_all(&gens_dir).unwrap();

    // 1. Zero-byte companyfacts.zip, truncated companyfacts.zip, and missing/empty company_tickers_exchange.json
    //    must all fail strict recovery validation WITHOUT pruning existing valid gen-001.
    let gen1 = gens_dir.join("gen-001");
    seed_valid_sec_gen_dir(&gen1, "gen-001-complete");

    let gen_zero = gens_dir.join("gen-002");
    fs::create_dir_all(&gen_zero).unwrap();
    fs::write(gen_zero.join(COMPANYFACTS_ZIP_FILE), b"").unwrap();
    fs::write(
        gen_zero.join(TICKERS_EXCHANGE_FILE),
        minimal_valid_tickers_exchange_bytes(320193, "AAPL", "Apple Inc."),
    )
    .unwrap();
    store::write_json_atomic(
        &paths.lake_raw_sec_manifest_path(),
        &SecInputManifest {
            schema_version: 1,
            generation_id: "gen-002".into(),
            generation_dir: "gen-002".into(),
            committed_at_ms: 2,
        },
    )
    .unwrap();
    assert!(
        reconcile_sec_input_generation_on_disk(&paths, None, 10).is_err(),
        "zero-byte companyfacts.zip must fail recovery"
    );
    cleanup_sec_input_generations(&paths, &gens_dir, &[]);
    assert!(gen1.exists(), "gen-001 must survive zero-byte gen-002");

    // Valid ZIP header truncated mid-archive also fails recovery without deleting gen-001.
    let valid_zip =
        make_test_zip_bytes("CIK0000320193.json", &sample_companyfacts_json(320193, 900));
    let truncated_zip = &valid_zip[..valid_zip.len() / 2];
    fs::write(gen_zero.join(COMPANYFACTS_ZIP_FILE), truncated_zip).unwrap();
    assert!(reconcile_sec_input_generation_on_disk(&paths, None, 11).is_err());
    assert!(gen1.exists(), "gen-001 must survive truncated gen-002");

    // Missing or empty company_tickers_exchange.json also fails recovery without deleting gen-001.
    fs::write(gen_zero.join(COMPANYFACTS_ZIP_FILE), &valid_zip).unwrap();
    fs::write(gen_zero.join(TICKERS_EXCHANGE_FILE), b"").unwrap();
    assert!(reconcile_sec_input_generation_on_disk(&paths, None, 12).is_err());
    let _ = fs::remove_file(gen_zero.join(TICKERS_EXCHANGE_FILE));
    assert!(reconcile_sec_input_generation_on_disk(&paths, None, 13).is_err());
    assert!(gen1.exists(), "gen-001 must survive incomplete gen-002");
    let _ = fs::remove_file(paths.lake_raw_sec_manifest_path());
    let _ = fs::remove_dir_all(&gen_zero);

    // 2. Dangling DuckDB symlink must fail pre-sync read-only check WITHOUT creating the symlink target
    //    and WITHOUT pruning gen-001 when CURRENT.json is absent.
    #[cfg(unix)]
    {
        fs::create_dir_all(paths.lake_dir()).unwrap();
        let dangling_target = dir.join("missing-duckdb-target.duckdb");
        let _ = fs::remove_file(&dangling_target);
        let _ = fs::remove_file(paths.lake_db_path());
        std::os::unix::fs::symlink(&dangling_target, paths.lake_db_path()).unwrap();
        let dead_urls = SecFeedUrls {
            tickers_exchange_url: "http://127.0.0.1:9/tickers.json",
            submissions_zip_url: "http://127.0.0.1:9/submissions.zip",
            companyfacts_zip_url: "http://127.0.0.1:9/companyfacts.zip",
        };
        let res = sync_universe_with_sec_urls(
            &paths,
            &UniverseSyncOptions {
                full_sec: false,
                prices_top: 10,
                skip_prices: true,
            },
            &dead_urls,
            |_| {},
        );
        assert!(
            res.is_err(),
            "dangling lake.duckdb symlink must abort sync before recovery cleanup"
        );
        assert!(
            !dangling_target.exists(),
            "dangling DuckDB symlink target must stay absent"
        );
        assert!(
            gen1.exists(),
            "gen-001 must survive dangling DuckDB symlink failure"
        );
        let _ = fs::remove_file(paths.lake_db_path());
    }

    // 3. Two-generation sync repair test:
    //    First run full sync to create committed DuckDB + gen-1; seed gen-2 as active with
    //    truncated companyfacts.zip alongside intact gen-1; fail repair (HTTP 500) -> gen-1 survives;
    //    then succeed repair (HTTP 200) -> heals into next gen and prunes old gens cleanly.
    let tickers_bytes = minimal_valid_tickers_exchange_bytes(320193, "AAPL", "Apple Inc.");
    let mut sub_zip = Vec::new();
    {
        let cursor = std::io::Cursor::new(&mut sub_zip);
        let mut zw = ZipWriter::new(cursor);
        zw.start_file("CIK0000320193.json", SimpleFileOptions::default())
            .unwrap();
        zw.write_all(br#"{"sic":3571,"sicDescription":"ELECTRONIC COMPUTERS"}"#)
            .unwrap();
        zw.finish().unwrap();
    }
    let facts_zip =
        make_test_zip_bytes("CIK0000320193.json", &sample_companyfacts_json(320193, 900));

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let fail_facts_once = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fail_flag = fail_facts_once.clone();
    let stop_server = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_flag = stop_server.clone();
    let t_serve = tickers_bytes.clone();
    let s_serve = sub_zip.clone();
    let f_serve = facts_zip.clone();
    let server = thread::spawn(move || {
        use std::io::{BufRead, Write};
        listener.set_nonblocking(true).unwrap();
        while !stop_flag.load(std::sync::atomic::Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                    let mut req_line = String::new();
                    if reader.read_line(&mut req_line).is_err() {
                        continue;
                    }
                    loop {
                        let mut line = String::new();
                        let n = reader.read_line(&mut line).unwrap_or(0);
                        if n == 0 || line == "\r\n" || line == "\n" {
                            break;
                        }
                    }
                    if req_line.contains("companyfacts.zip")
                        && fail_flag.load(std::sync::atomic::Ordering::Acquire)
                    {
                        let _ = stream.write_all(
                            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    } else {
                        let (ctype, body): (&str, &[u8]) = if req_line.contains("tickers") {
                            ("application/json", &t_serve)
                        } else if req_line.contains("submissions") {
                            ("application/zip", &s_serve)
                        } else {
                            ("application/zip", &f_serve)
                        };
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(body);
                    }
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let feed_urls = SecFeedUrls {
        tickers_exchange_url: &format!("http://{addr}/company_tickers_exchange.json"),
        submissions_zip_url: &format!("http://{addr}/submissions.zip"),
        companyfacts_zip_url: &format!("http://{addr}/companyfacts.zip"),
    };
    let sync_opts = UniverseSyncOptions {
        full_sec: false,
        prices_top: 10,
        skip_prices: true,
    };
    // Clean pre-seeded gen-001 first so gen-1-p... creates cleanly from sync.
    let _ = fs::remove_dir_all(&gen1);
    sync_universe_with_sec_urls(&paths, &sync_opts, &feed_urls, |_| {}).unwrap();
    let first_gen_id = read_manifest_gen_id(&paths).unwrap().unwrap();
    let first_gen_dir = gens_dir.join(&first_gen_id);
    assert!(sec_gen_has_complete_assets(&first_gen_dir, "first", &first_gen_id).is_ok());

    // Create second generation gen-200 as active pointer (both DB WM_SEC_INPUT_GEN and CURRENT.json),
    // but with a TRUNCATED companyfacts.zip! Force SEC repair to fail with HTTP 500.
    let bad_gen_id = "gen-200-truncated";
    let bad_gen_dir = gens_dir.join(bad_gen_id);
    fs::create_dir_all(&bad_gen_dir).unwrap();
    fs::write(bad_gen_dir.join(TICKERS_EXCHANGE_FILE), &tickers_bytes).unwrap();
    fs::write(bad_gen_dir.join(SUBMISSIONS_ZIP_FILE), &sub_zip).unwrap();
    fs::write(
        bad_gen_dir.join(COMPANYFACTS_ZIP_FILE),
        &facts_zip[..facts_zip.len() / 2],
    )
    .unwrap();
    publish_sec_input_manifest_and_links(&paths, bad_gen_id, &bad_gen_dir, 999).unwrap();
    {
        let db = LakeDb::open(&paths).unwrap();
        db.write_watermark(&SyncWatermark {
            source_key: WM_SEC_INPUT_GEN.to_owned(),
            cursor: Some(bad_gen_id.to_owned()),
            etag: None,
            last_modified: None,
            synced_at_ms: 999,
        })
        .unwrap();
    }
    fail_facts_once.store(true, std::sync::atomic::Ordering::Release);
    let failed_repair = sync_universe_with_sec_urls(&paths, &sync_opts, &feed_urls, |_| {});
    assert!(
        failed_repair.is_err(),
        "sync must error when active generation has truncated ZIP and repair fails"
    );
    assert!(
        first_gen_dir.exists()
            && sec_gen_has_complete_assets(&first_gen_dir, "first", &first_gen_id).is_ok(),
        "complete prior generation {first_gen_id} must survive failed repair of truncated active generation"
    );

    // Now allow HTTP 200 repair: sync self-heals into a new valid generation and prunes old gens.
    fail_facts_once.store(false, std::sync::atomic::Ordering::Release);
    sync_universe_with_sec_urls(&paths, &sync_opts, &feed_urls, |_| {}).unwrap();
    let healed_gen_id = read_manifest_gen_id(&paths).unwrap().unwrap();
    assert_ne!(healed_gen_id, bad_gen_id);
    assert!(
        sec_gen_has_complete_assets(&gens_dir.join(&healed_gen_id), "healed", &healed_gen_id)
            .is_ok()
    );
    assert!(!bad_gen_dir.exists());

    stop_server.store(true, std::sync::atomic::Ordering::Release);
    server.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn round16_pre_sync_migrates_legacy_duckdb_without_extractor_version_safely() {
    let dir = std::env::temp_dir().join(format!("m3-universe-r16-mig-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.lake_dir()).unwrap();
    fs::create_dir_all(paths.lake_parquet_dir()).unwrap();
    fs::create_dir_all(paths.lake_raw_sec_generations_dir()).unwrap();

    let gen1_dir = paths.lake_raw_sec_generations_dir().join("gen-001");
    let tickers_bytes = minimal_valid_tickers_exchange_bytes(320193, "AAPL", "Apple Inc.");
    let aapl_facts_json = sample_companyfacts_json(320193, 900);
    let aapl_facts_sha = edgar::hex_digest(&aapl_facts_json);
    let facts_zip = make_test_zip_bytes("CIK0000320193.json", &aapl_facts_json);
    let mut sub_zip = Vec::new();
    {
        let cursor = std::io::Cursor::new(&mut sub_zip);
        let mut zw = ZipWriter::new(cursor);
        zw.start_file("CIK0000320193.json", SimpleFileOptions::default())
            .unwrap();
        zw.write_all(br#"{"sic":3571,"sicDescription":"ELECTRONIC COMPUTERS"}"#)
            .unwrap();
        zw.finish().unwrap();
    }
    fs::create_dir_all(&gen1_dir).unwrap();
    fs::write(gen1_dir.join(TICKERS_EXCHANGE_FILE), &tickers_bytes).unwrap();
    fs::write(gen1_dir.join(SUBMISSIONS_ZIP_FILE), &sub_zip).unwrap();
    fs::write(gen1_dir.join(COMPANYFACTS_ZIP_FILE), &facts_zip).unwrap();
    publish_sec_input_manifest_and_links(&paths, "gen-001", &gen1_dir, 1).unwrap();

    // Seed a legacy DuckDB schema lacking universe_snapshot.extractor_version and other
    // newer migration columns/nullability changes.
    {
        let conn = duckdb::Connection::open(paths.lake_db_path()).unwrap();
        conn.execute_batch(
            &"CREATE TABLE sync_watermarks (
                source_key VARCHAR PRIMARY KEY,
                cursor VARCHAR,
                etag VARCHAR,
                last_modified VARCHAR,
                synced_at_ms UBIGINT NOT NULL
            );
            CREATE TABLE companies (
                cik VARCHAR PRIMARY KEY,
                ticker VARCHAR NOT NULL,
                name VARCHAR NOT NULL,
                exchange VARCHAR NOT NULL,
                sic INTEGER,
                sic_description VARCHAR,
                is_financial BOOLEAN NOT NULL,
                is_active BOOLEAN NOT NULL
            );
            CREATE TABLE facts_annual (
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
                provenance_json VARCHAR NOT NULL
            );
            CREATE TABLE prices_daily (
                symbol VARCHAR NOT NULL, trade_date VARCHAR NOT NULL,
                price DECIMAL(38,6) NOT NULL, previous_close DECIMAL(38,6),
                currency VARCHAR NOT NULL, exchange VARCHAR NOT NULL,
                market_time_ms UBIGINT, fetched_at_ms UBIGINT NOT NULL,
                source_url VARCHAR NOT NULL, PRIMARY KEY (symbol, trade_date)
            );
            CREATE TABLE universe_snapshot (
                ticker VARCHAR NOT NULL, cik VARCHAR PRIMARY KEY, name VARCHAR NOT NULL,
                exchange VARCHAR NOT NULL, sic INTEGER, sic_description VARCHAR,
                is_financial BOOLEAN NOT NULL, latest_filing_end VARCHAR,
                years_of_data INTEGER NOT NULL, quality_score DECIMAL(38,6) NOT NULL,
                in_price_pool BOOLEAN NOT NULL, in_watchlist BOOLEAN NOT NULL,
                bucket_opt VARCHAR, latest_price DECIMAL(38,6),
                strike_price DECIMAL(38,6), distance_to_strike_pct DECIMAL(38,10),
                strict_fcf_yield_pct DECIMAL(38,10), roic_5y_avg_pct DECIMAL(38,10),
                roic_5y_stddev_pct DECIMAL(38,10), gross_margin_5y_avg_pct DECIMAL(38,10),
                gross_margin_5y_stddev_pct DECIMAL(38,10), share_change_3y_pct DECIMAL(38,10),
                sbc_to_ocf_pct DECIMAL(38,10), net_debt_to_oe DECIMAL(38,10),
                strict_owner_earnings DECIMAL(38,6), warnings_count INTEGER NOT NULL,
                warnings_json VARCHAR NOT NULL, raw_sha256 VARCHAR,
                exact_decimals_json VARCHAR NOT NULL
            );
            INSERT INTO sync_watermarks VALUES ('sec_input_generation', 'gen-001', NULL, NULL, 1);
            INSERT INTO universe_snapshot VALUES (
                'AAPL', '0000320193', 'Apple Inc.', 'Nasdaq', 3571, 'ELECTRONIC COMPUTERS',
                FALSE, '2024-12-31', 5, 80, FALSE, FALSE, NULL, NULL, NULL, NULL, NULL,
                NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 0, '[]', '__SHA__', '{}'
            );"
                .replace("__SHA__", &aapl_facts_sha),
        )
        .unwrap();
    }

    let pre = read_pre_sync_state(&paths).unwrap();
    assert_eq!(pre.prev_input_gen.as_deref(), Some("gen-001"));
    assert_eq!(pre.parsed_financial_companies, 1);
    assert!(pre.needs_schema_backfill);

    // Full sync succeeds end-to-end against migrated legacy DuckDB.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop_server = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_flag = stop_server.clone();
    let t_serve = tickers_bytes.clone();
    let s_serve = sub_zip.clone();
    let f_serve = facts_zip.clone();
    let server = thread::spawn(move || {
        use std::io::{BufRead, Write};
        listener.set_nonblocking(true).unwrap();
        while !stop_flag.load(std::sync::atomic::Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                    let mut req_line = String::new();
                    if reader.read_line(&mut req_line).is_err() {
                        continue;
                    }
                    loop {
                        let mut line = String::new();
                        let n = reader.read_line(&mut line).unwrap_or(0);
                        if n == 0 || line == "\r\n" || line == "\n" {
                            break;
                        }
                    }
                    let (ctype, body): (&str, &[u8]) = if req_line.contains("tickers") {
                        ("application/json", &t_serve)
                    } else if req_line.contains("submissions") {
                        ("application/zip", &s_serve)
                    } else {
                        ("application/zip", &f_serve)
                    };
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(body);
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let feed_urls = SecFeedUrls {
        tickers_exchange_url: &format!("http://{addr}/company_tickers_exchange.json"),
        submissions_zip_url: &format!("http://{addr}/submissions.zip"),
        companyfacts_zip_url: &format!("http://{addr}/companyfacts.zip"),
    };
    let mut events: Vec<UniverseSyncProgress> = Vec::new();
    let rep = sync_universe_with_sec_urls_structured(
        &paths,
        &UniverseSyncOptions {
            full_sec: false,
            prices_top: 10,
            skip_prices: true,
        },
        &feed_urls,
        |prog| events.push(prog),
    )
    .unwrap();
    assert_eq!(rep.parsed_companies, 1);
    assert!(events.iter().any(|p| p.lake_ready));
    assert!(events.windows(2).all(|w| w[0].fraction <= w[1].fraction));

    stop_server.store(true, std::sync::atomic::Ordering::Release);
    server.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn structured_progress_clamps_fractions_and_parses_ratios() {
    let low = UniverseSyncProgress::new(UniverseSyncStage::Index, -0.5, "start");
    let high = UniverseSyncProgress::new(UniverseSyncStage::Exporting, 1.5, "done");
    assert_eq!(low.fraction, 0.0);
    assert_eq!(high.fraction, 1.0);
    assert!(!low.lake_ready);
    assert_eq!(
        parse_progress_ratio("流式解压并并行解析 XBRL (320/6400)..."),
        Some((320, 6400))
    );
    assert_eq!(parse_progress_ratio("no parens"), None);
}

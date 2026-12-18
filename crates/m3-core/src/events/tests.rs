use super::{signals::MAX_UNREAD_RIPPLES_TOTAL, *};
use crate::{
    industry::{IndustryProfile, IndustryStatus},
    lake::{LakeCompanyRow, LakePriceDailyRow},
    lake_l1::{LakeEventRow, SignalInboxRow, SignalKind, SignalStatus},
    model::{Bucket, WarningFlag, WarningSeverity},
};
use std::fs::{self, File};
use std::io::Write as _;
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use zip::write::SimpleFileOptions;

fn temp_paths(label: &str) -> WorkspacePaths {
    let root = std::env::temp_dir().join(format!(
        "m3_events_test_{label}_{}_{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    WorkspacePaths::from_root(root)
}

#[allow(clippy::too_many_arguments)]
fn make_universe_row(
    ticker: &str,
    cik: &str,
    name: &str,
    sic_desc: &str,
    roic: i64,
    sbc_ocf: i64,
    in_watchlist: bool,
    in_price_pool: bool,
    distance_pct: Option<i64>,
    warnings: Vec<WarningFlag>,
) -> UniverseRow {
    UniverseRow {
        ticker: ticker.to_owned(),
        cik: cik.to_owned(),
        name: name.to_owned(),
        exchange: "Nasdaq".to_owned(),
        sic: Some(7372),
        sic_description: Some(sic_desc.to_owned()),
        is_financial: false,
        latest_filing_end: Some("2026-09-30".to_owned()),
        years_of_data: 6,
        quality_score: Decimal::from(88),
        in_price_pool,
        in_watchlist,
        bucket_opt: in_watchlist.then_some(Bucket::Watch),
        latest_price: Some(Decimal::from(100)),
        strike_price: Some(Decimal::from(105)),
        distance_to_strike_pct: distance_pct.map(Decimal::from),
        strict_fcf_yield_pct: Some(Decimal::from(6)),
        roic_5y_avg_pct: Some(Decimal::from(roic)),
        roic_5y_stddev_pct: Some(Decimal::from(2)),
        gross_margin_5y_avg_pct: Some(Decimal::from(72)),
        gross_margin_5y_stddev_pct: Some(Decimal::from(1)),
        share_change_3y_pct: Some(Decimal::from(-2)),
        sbc_to_ocf_pct: Some(Decimal::from(sbc_ocf)),
        net_debt_to_oe: Some(Decimal::from(0)),
        strict_owner_earnings: Some(Decimal::from(500_000_000i64)),
        warnings_count: warnings.len(),
        warnings_json: serde_json::to_string(&warnings).unwrap(),
        raw_sha256: Some("sha123".to_owned()),
    }
}

fn seed_universe(paths: &WorkspacePaths, rows: Vec<UniverseRow>) {
    let mut db = LakeDb::open(paths).unwrap();
    let companies: Vec<LakeCompanyRow> = rows
        .iter()
        .map(|r| LakeCompanyRow {
            cik: r.cik.clone(),
            ticker: r.ticker.clone(),
            name: r.name.clone(),
            exchange: r.exchange.clone(),
            sic: r.sic,
            sic_description: r.sic_description.clone(),
            is_financial: r.is_financial,
            is_active: true,
        })
        .collect();
    db.replace_sec_lake_data(&companies, &[], &[], &rows)
        .unwrap();
    let prices: Vec<LakePriceDailyRow> = rows
        .iter()
        .map(|r| LakePriceDailyRow {
            symbol: r.ticker.clone(),
            trade_date: "2026-11-23".to_owned(),
            price: Decimal::from(100),
            previous_close: Some(Decimal::from(99)),
            currency: "USD".to_owned(),
            exchange: r.exchange.clone(),
            market_time_ms: Some(1_763_900_000_000),
            fetched_at_ms: 1_763_900_000_100,
            source_url: "https://example.com".to_owned(),
        })
        .collect();
    db.upsert_prices_and_update_snapshot(&prices, &[], &[])
        .unwrap();
}

fn build_submissions_zip(path: &Path, entries: &[(&str, &str)]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let file = File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default();
    for (name, body) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn spawn_http_mock<F>(handler: F) -> (String, std::thread::JoinHandle<()>)
where
    F: Fn(&str) -> (u16, &'static str, String) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);
    let handle = std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("/");
            if path == "/__shutdown" {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
                break;
            }
            let (code, content_type, body) = handler(path);
            let reason = match code {
                200 => "OK",
                404 => "Not Found",
                429 => "Too Many Requests",
                _ => "Error",
            };
            let resp = format!(
                "HTTP/1.1 {code} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn rss_xml_parser_handles_cdata_entities_and_dates() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>Yahoo Finance</title>
    <item>
      <title>Autodesk &amp; PTC expand CAD &lt;Cloud&gt; alliance</title>
      <link>https://finance.yahoo.com/news/adsk-ptc.html</link>
      <guid isPermaLink="false">guid-001</guid>
      <pubDate>Mon, 23 Nov 2026 14:30:00 +0000</pubDate>
      <description><![CDATA[<p>Strong Q3 &quot;subscription&quot; demand across engineering &#38; manufacturing.</p>]]></description>
    </item>
    <item>
      <title>Second Headline</title>
      <link>https://finance.yahoo.com/news/second.html</link>
      <pubDate>Tue, 24 Nov 2026 09:00:00 GMT</pubDate>
      <description>Plain summary</description>
    </item>
  </channel>
</rss>"#;
    let items = parse_rss_items(xml);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].title, "Autodesk & PTC expand CAD <Cloud> alliance");
    assert_eq!(
        items[0].link,
        "https://finance.yahoo.com/news/adsk-ptc.html"
    );
    assert_eq!(items[0].guid.as_deref(), Some("guid-001"));
    assert!(items[0].description.contains("Strong Q3 \"subscription\""));
    assert!(items[0].description.contains("engineering & manufacturing"));

    let (ms, date) = parse_rss_pub_date(items[0].pub_date.as_deref().unwrap());
    assert!(ms.is_some());
    assert_eq!(date.as_deref(), Some("2026-11-23"));
    let (ms2, date2) = parse_rss_pub_date(items[1].pub_date.as_deref().unwrap());
    assert!(ms2.is_some());
    assert_eq!(date2.as_deref(), Some("2026-11-24"));
}

#[test]
fn submissions_zip_bootstrap_is_idempotent_and_streams_only_candidates() {
    let paths = temp_paths("bootstrap_idempotent");
    let adsk = make_universe_row(
        "ADSK",
        "0000769397",
        "Autodesk Inc",
        "CAD engineering software",
        28,
        12,
        true,
        true,
        Some(8),
        vec![],
    );
    let ptc = make_universe_row(
        "PTC",
        "0000857005",
        "PTC Inc",
        "Enterprise CAD engineering and manufacturing design subscription software",
        22,
        10,
        false,
        true,
        Some(-4),
        vec![],
    );
    let cprt = make_universe_row(
        "CPRT",
        "0000900075",
        "Copart Inc",
        "Online vehicle auctions",
        32,
        11,
        true,
        true,
        Some(-2),
        vec![],
    );
    seed_universe(&paths, vec![adsk, ptc, cprt]);

    // Place submissions.zip under a CURRENT.json generation
    let gen_id = "gen-00000000000000000001-1795000000000-1";
    let gen_zip = paths
        .lake_raw_sec_generations_dir()
        .join(gen_id)
        .join("submissions.zip");
    let adsk_json = serde_json::json!({
        "name": "AUTODESK, INC.",
        "filings": {
            "recent": {
                "accessionNumber": ["0000769397-26-000100", "0000769397-26-000101", "0000769397-20-000001"],
                "filingDate": ["2026-11-10", "2026-11-18", "2020-03-01"],
                "reportDate": ["2026-10-31", "2026-11-18", "2020-01-31"],
                "acceptanceDateTime": ["2026-11-10T21:00:00.000Z", "2026-11-18T18:00:00.000Z", "2020-03-01T12:00:00.000Z"],
                "form": ["10-K", "8-K", "10-K"],
                "items": ["", "4.02,9.01", ""],
                "primaryDocument": ["adsk-10k.htm", "adsk-8k.htm", "old.htm"],
                "primaryDocDescription": ["10-K", "8-K", "10-K"]
            }
        }
    })
    .to_string();
    let non_candidate_corrupt = "{broken json that should never be parsed";
    build_submissions_zip(
        &gen_zip,
        &[
            ("CIK0000769397.json", &adsk_json),
            ("CIK9999999999.json", non_candidate_corrupt),
        ],
    );
    let manifest = serde_json::json!({
        "schema_version": 1,
        "generation_id": gen_id,
        "generation_dir": gen_id,
        "committed_at_ms": 1795000000000u64,
    });
    store::write_json_atomic(&paths.lake_raw_sec_manifest_path(), &manifest).unwrap();

    let (base_url, handle) = spawn_http_mock(|path| {
        if path.contains("adsk-10k.htm") {
            (
                200,
                "text/html",
                "<html><body><h1>Item 1. Business</h1><p>Autodesk develops enterprise CAD engineering and manufacturing design subscription software.</p></body></html>".to_owned(),
            )
        } else if path.contains("adsk-8k.htm") {
            (
                200,
                "text/html",
                "<html><body><p>Item 4.02 Non-Reliance on Previously Issued Financial Statements for engineering subscription contracts.</p></body></html>".to_owned(),
            )
        } else {
            (404, "text/plain", "not found".to_owned())
        }
    });

    let now_ms = 1_795_455_000_000u64; // ~2026-11-24
    let env = CatchupEnv {
        sec_submissions_base_url: format!("{base_url}/submissions"),
        sec_archives_data_base_url: format!("{base_url}/Archives/edgar/data"),
        yahoo_rss_base_url: format!("{base_url}/rss"),
        sec_rate_limit_ms: 0,
        news_rate_limit_ms: 0,
        now_ms,
    };
    let opts = EventCatchupOptions {
        bootstrap: false,
        skip_sec: false,
        skip_news: true,
        skip_docs: false,
        max_ciks: 5,
        max_docs: 4,
        max_news_tickers: 0,
    };

    let rep1 = catchup_events_with_env(&paths, &opts, &env, |_| {}).unwrap();
    assert_eq!(rep1.flagship_tokens_used, 0);
    assert!(rep1.bootstrapped_from_zip);
    assert_eq!(rep1.sec_filings_ingested, 2); // old 2020 10-K filtered by 400-day lookback
    assert_eq!(rep1.docs_indexed, 2);
    assert!(paths.lake_parquet_dir().join("filings.parquet").exists());

    let db = LakeDb::open(&paths).unwrap();
    let inbox = db.list_inbox_signals(None, None, 50).unwrap();
    assert!(
        inbox
            .iter()
            .any(|s| s.kind == SignalKind::Discovery && s.primary_ticker == "PTC")
    );
    // Non-watchlist company PTC must NEVER emit a mechanical Strike signal even when dist = -4%.
    assert!(
        !inbox
            .iter()
            .any(|s| s.kind == SignalKind::Strike && s.primary_ticker == "PTC")
    );
    // Watchlist Watch/Core company CPRT emits a Strike signal when dist = -2%.
    assert!(
        inbox
            .iter()
            .any(|s| s.kind == SignalKind::Strike && s.primary_ticker == "CPRT")
    );
    assert!(
        inbox
            .iter()
            .any(|s| s.kind == SignalKind::RedFlag && s.primary_ticker == "ADSK")
    );
    assert!(
        inbox
            .iter()
            .any(|s| s.kind == SignalKind::Ripple && !s.evidence.is_empty())
    );

    // Triage one signal and verify offline restart never re-bootstraps, duplicates, or overwrites triage
    db.triage_signal("discovery:PTC", SignalStatus::Watch, now_ms + 10)
        .unwrap();
    drop(db);

    // Remove submissions.zip to prove second run does not touch it
    fs::remove_file(&gen_zip).unwrap();
    let env2 = CatchupEnv {
        now_ms: now_ms + 60_000,
        ..env
    };
    let rep2 = catchup_events_with_env(&paths, &opts, &env2, |_| {}).unwrap();
    assert!(!rep2.bootstrapped_from_zip);
    assert_eq!(rep2.sec_filings_ingested, 0);
    assert_eq!(rep2.flagship_tokens_used, 0);

    let db2 = LakeDb::open(&paths).unwrap();
    let ptc_watch = db2
        .list_inbox_signals(Some(SignalStatus::Watch), Some(SignalKind::Discovery), 10)
        .unwrap();
    assert_eq!(ptc_watch.len(), 1);
    assert_eq!(ptc_watch[0].signal_id, "discovery:PTC");

    let _ = reqwest::blocking::get(format!("{base_url}/__shutdown"));
    let _ = handle.join();
    let _ = fs::remove_dir_all(paths.repo_root);
}

#[test]
fn incremental_sec_and_news_rotate_cursors_and_degrade_on_429() {
    let paths = temp_paths("incremental_rotate_429");
    let c1 = make_universe_row(
        "AAA",
        "0000000001",
        "AAA Co",
        "Software",
        20,
        8,
        true,
        true,
        None,
        vec![],
    );
    let c2 = make_universe_row(
        "BBB",
        "0000000002",
        "BBB Co",
        "Software",
        20,
        8,
        false,
        true,
        None,
        vec![],
    );
    let c3 = make_universe_row(
        "CCC",
        "0000000003",
        "CCC Co",
        "Software",
        20,
        8,
        false,
        true,
        None,
        vec![],
    );
    seed_universe(&paths, vec![c1, c2, c3]);

    let db = LakeDb::open(&paths).unwrap();
    db.write_watermark(&SyncWatermark {
        source_key: WM_L1_BOOTSTRAP.to_owned(),
        cursor: Some("done".to_owned()),
        etag: None,
        last_modified: None,
        synced_at_ms: 1_795_400_000_000,
    })
    .unwrap();
    drop(db);

    let news_calls = Arc::new(AtomicUsize::new(0));
    let news_calls_ref = Arc::clone(&news_calls);
    let (base_url, handle) = spawn_http_mock(move |path| {
        if path.contains("CIK0000000001.json") {
            (
                200,
                "application/json",
                serde_json::json!({
                    "name": "AAA Co",
                    "filings": {
                        "recent": {
                            "accessionNumber": ["0000000001-26-000010"],
                            "filingDate": ["2026-11-22"],
                            "reportDate": ["2026-11-22"],
                            "acceptanceDateTime": ["2026-11-22T20:00:00.000Z"],
                            "form": ["8-K"],
                            "items": ["5.02"],
                            "primaryDocument": ["aaa-8k.htm"],
                            "primaryDocDescription": ["8-K"]
                        }
                    }
                })
                .to_string(),
            )
        } else if path.contains("CIK0000000002.json") || path.contains("CIK0000000003.json") {
            (
                200,
                "application/json",
                serde_json::json!({ "name": "Other Co", "filings": { "recent": { "accessionNumber": [] } } }).to_string(),
            )
        } else if path.contains("rss") {
            let n = news_calls_ref.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                (
                    200,
                    "application/xml",
                    r#"<rss version="2.0"><channel><item><title>AAA wins contract</title><link>https://example.com/1</link><pubDate>Mon, 23 Nov 2026 12:00:00 +0000</pubDate><description>Enterprise software win</description></item></channel></rss>"#.to_owned(),
                )
            } else {
                (429, "text/plain", "rate limited".to_owned())
            }
        } else {
            (404, "text/plain", "not found".to_owned())
        }
    });

    let env = CatchupEnv {
        sec_submissions_base_url: format!("{base_url}/submissions"),
        sec_archives_data_base_url: format!("{base_url}/Archives/edgar/data"),
        yahoo_rss_base_url: format!("{base_url}/rss"),
        sec_rate_limit_ms: 0,
        news_rate_limit_ms: 0,
        now_ms: 1_795_455_000_000,
    };
    let opts = EventCatchupOptions {
        bootstrap: false,
        skip_sec: false,
        skip_news: false,
        skip_docs: true,
        max_ciks: 2, // watchlist AAA + 1 rotating pool item (BBB)
        max_docs: 0,
        max_news_tickers: 2,
    };

    let rep1 = catchup_events_with_env(&paths, &opts, &env, |_| {}).unwrap();
    assert_eq!(rep1.sec_ciks_checked, 2);
    assert_eq!(rep1.sec_filings_ingested, 1);
    assert_eq!(rep1.news_tickers_checked, 1);
    assert_eq!(rep1.news_events_ingested, 1);
    assert!(rep1.errors_sample.iter().any(|e| e.contains("429")));

    // Run again with news skipped: rotating cursor must now visit AAA + CCC, and zero duplicate filings!
    let opts2 = EventCatchupOptions {
        skip_news: true,
        ..opts
    };
    let rep2 = catchup_events_with_env(&paths, &opts2, &env, |_| {}).unwrap();
    assert_eq!(rep2.sec_ciks_checked, 2);
    assert_eq!(rep2.sec_filings_ingested, 0);

    let _ = reqwest::blocking::get(format!("{base_url}/__shutdown"));
    let _ = handle.join();
    let _ = fs::remove_dir_all(paths.repo_root);
}

#[test]
fn red_flags_cover_high_severity_warnings_and_form4_clusters() {
    let paths = temp_paths("red_flag_cluster");
    let red_warn = WarningFlag {
        code: "NEGATIVE_STRICT_OE".to_owned(),
        severity: WarningSeverity::Red,
        title: "Negative Strict Owner Earnings".to_owned(),
        detail: "OCF - CapEx - SBC < 0".to_owned(),
    };
    let flagged = make_universe_row(
        "FLG",
        "0000000010",
        "Flagged Corp",
        "Software",
        18,
        30,
        true,
        true,
        Some(-10),
        vec![red_warn],
    );
    seed_universe(&paths, vec![flagged]);

    let now_ms = 1_795_455_000_000u64;
    let db = LakeDb::open(&paths).unwrap();
    let form4_events: Vec<LakeEventRow> = (1..=3)
        .map(|i| LakeEventRow {
            event_id: format!("sec:0000000010-26-00000{i}"),
            source: "sec_edgar".to_owned(),
            cik: Some("0000000010".to_owned()),
            ticker: Some("FLG".to_owned()),
            event_type: "4".to_owned(),
            occurred_at_ms: now_ms - i * 86_400_000,
            filing_date: Some(format!("2026-11-2{i}")),
            title: format!("FLG Form 4 #{i}"),
            summary: "Insider Form 4 disclosure".to_owned(),
            url: format!("https://www.sec.gov/Archives/edgar/data/10/f{i}.xml"),
            metadata_json: "{}".to_owned(),
            processed_mask: 0,
        })
        .collect();
    db.upsert_events(&form4_events).unwrap();
    drop(db);

    let env = CatchupEnv {
        sec_rate_limit_ms: 0,
        news_rate_limit_ms: 0,
        now_ms,
        ..CatchupEnv::live(now_ms)
    };
    let opts = EventCatchupOptions {
        bootstrap: false,
        skip_sec: true,
        skip_news: true,
        skip_docs: true,
        max_ciks: 0,
        max_docs: 0,
        max_news_tickers: 0,
    };
    let rep = catchup_events_with_env(&paths, &opts, &env, |_| {}).unwrap();
    assert_eq!(rep.flagship_tokens_used, 0);

    let db2 = LakeDb::open(&paths).unwrap();
    let red_flags = db2
        .list_inbox_signals(Some(SignalStatus::Unread), Some(SignalKind::RedFlag), 20)
        .unwrap();
    assert!(red_flags.iter().any(|s| s.signal_id == "red_flag:warn:FLG"));
    assert!(
        red_flags
            .iter()
            .any(|s| s.signal_id.starts_with("red_flag:form4_cluster:FLG:"))
    );
    // Red-flagged company must not also emit a strike signal.
    let strikes = db2
        .list_inbox_signals(None, Some(SignalKind::Strike), 20)
        .unwrap();
    assert!(strikes.is_empty());

    let _ = fs::remove_dir_all(paths.repo_root);
}

#[test]
fn empty_lake_catchup_succeeds_gracefully() {
    let paths = temp_paths("empty_lake");
    let opts = EventCatchupOptions {
        bootstrap: false,
        skip_sec: true,
        skip_news: true,
        skip_docs: true,
        max_ciks: 5,
        max_docs: 5,
        max_news_tickers: 5,
    };
    let rep = catchup_events_with_progress(&paths, &opts, |_| {}).unwrap();
    assert_eq!(rep.flagship_tokens_used, 0);
    assert_eq!(rep.candidate_pool_count, 0);
    assert_eq!(rep.signals_created_or_updated, 0);
    let _ = fs::remove_dir_all(paths.repo_root);
}

#[test]
fn prune_stale_unread_signals_removes_non_circle_strikes_and_caps_ripples_while_keeping_triage() {
    let paths = temp_paths("prune_stale_signals");
    let cprt = make_universe_row(
        "CPRT",
        "0000900075",
        "Copart Inc",
        "Online vehicle auctions",
        32,
        11,
        true,
        true,
        Some(-2),
        vec![],
    );
    let par = make_universe_row(
        "PARR",
        "0000821483",
        "Par Pacific Holdings",
        "Petroleum refining",
        12,
        4,
        false,
        true,
        Some(-82),
        vec![],
    );
    seed_universe(&paths, vec![cprt, par]);

    let now_ms = 1_795_500_000_000u64;
    let db = LakeDb::open(&paths).unwrap();
    let mut stale_seed = vec![
        SignalInboxRow {
            signal_id: "strike:PARR".to_owned(),
            kind: SignalKind::Strike,
            score: 99.3,
            primary_ticker: "PARR".to_owned(),
            tickers: vec!["PARR".to_owned()],
            title: "PARR 进入击球区".to_owned(),
            summary: "stale non-circle strike".to_owned(),
            evidence: Vec::new(),
            status: SignalStatus::Unread,
            event_id: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        },
        SignalInboxRow {
            signal_id: "strike:OLDWATCH".to_owned(),
            kind: SignalKind::Strike,
            score: 90.0,
            primary_ticker: "OLD".to_owned(),
            tickers: vec!["OLD".to_owned()],
            title: "OLD triaged".to_owned(),
            summary: "must keep".to_owned(),
            evidence: Vec::new(),
            status: SignalStatus::Watch,
            event_id: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        },
    ];
    for idx in 0..35usize {
        stale_seed.push(SignalInboxRow {
            signal_id: format!("ripple:ev{idx}:CPRT"),
            kind: SignalKind::Ripple,
            score: 60.0 + (idx as f64) * 0.5,
            primary_ticker: "CPRT".to_owned(),
            tickers: vec!["CPRT".to_owned()],
            title: format!("ripple {idx}"),
            summary: "ripple".to_owned(),
            evidence: Vec::new(),
            status: SignalStatus::Unread,
            event_id: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms + idx as u64,
        });
    }
    db.upsert_signals(&stale_seed).unwrap();
    drop(db);

    let opts = EventCatchupOptions {
        bootstrap: false,
        skip_sec: true,
        skip_news: true,
        skip_docs: true,
        max_ciks: 0,
        max_docs: 0,
        max_news_tickers: 0,
    };
    let env = CatchupEnv {
        sec_rate_limit_ms: 0,
        news_rate_limit_ms: 0,
        now_ms: now_ms + 10_000,
        ..CatchupEnv::live(now_ms + 10_000)
    };
    catchup_events_with_env(&paths, &opts, &env, |_| {}).unwrap();

    let db2 = LakeDb::open(&paths).unwrap();
    let all_signals = db2.list_inbox_signals(None, None, 200).unwrap();
    assert!(!all_signals.iter().any(|s| s.signal_id == "strike:PARR"));
    assert!(all_signals.iter().any(|s| s.signal_id == "strike:CPRT"));
    assert!(all_signals.iter().any(|s| s.signal_id == "strike:OLDWATCH"));
    let unread_ripples = all_signals
        .iter()
        .filter(|s| s.kind == SignalKind::Ripple && s.status == SignalStatus::Unread)
        .count();
    assert_eq!(unread_ripples, MAX_UNREAD_RIPPLES_TOTAL);

    let _ = fs::remove_dir_all(paths.repo_root);
}

#[test]
fn graduated_industry_unlocks_strike_at_human_multiple_and_too_hard_suppresses_discovery() {
    let paths = temp_paths("graduated_industry_strike");
    let mut grad = make_universe_row(
        "SNPS",
        "0000883241",
        "Synopsys Inc",
        "EDA software and semiconductor IP",
        25,
        8,
        false,
        true,
        None,
        vec![],
    );
    // Suppose 18x default strike = 100, price = 110 (not struck at 18x),
    // but human graduates industry with multiple_low = 21 -> strike = 116.67 (> 110 -> in strike zone!)
    grad.strike_price = Some(Decimal::from(100));
    grad.latest_price = Some(Decimal::from(110));

    let mut hard = make_universe_row(
        "BIOT",
        "0000999888",
        "Opaque Biotech",
        "Clinical phase oncology trials",
        22,
        6,
        false,
        true,
        None,
        vec![],
    );
    hard.strike_price = Some(Decimal::from(100));
    hard.latest_price = Some(Decimal::from(80));
    seed_universe(&paths, vec![grad, hard]);

    let now_ms = 1_795_500_000_000u64;
    let eda_ind = IndustryProfile {
        slug: "eda-ip".into(),
        title: "EDA & IP".into(),
        status: IndustryStatus::InsideCircle,
        sic_codes: vec![7372],
        keywords: vec![],
        bound_tickers: vec!["SNPS".into()],
        multiple_low: Some(Decimal::from(21)),
        multiple_high: Some(Decimal::from(26)),
        key_kpis: vec![],
        feynman_questions: vec![],
        feynman_checked: vec![],
        human_notes: String::new(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
        last_research_run_id: None,
    };
    let bio_ind = IndustryProfile {
        slug: "biotech".into(),
        title: "Clinical Biotech".into(),
        status: IndustryStatus::TooHard,
        sic_codes: vec![2836],
        keywords: vec![],
        bound_tickers: vec!["BIOT".into()],
        multiple_low: None,
        multiple_high: None,
        key_kpis: vec![],
        feynman_questions: vec![],
        feynman_checked: vec![],
        human_notes: String::new(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
        last_research_run_id: None,
    };
    industry::save_industry(&paths, &eda_ind).unwrap();
    industry::save_industry(&paths, &bio_ind).unwrap();

    let opts = EventCatchupOptions {
        bootstrap: false,
        skip_sec: true,
        skip_news: true,
        skip_docs: true,
        max_ciks: 0,
        max_docs: 0,
        max_news_tickers: 0,
    };
    let env = CatchupEnv {
        sec_rate_limit_ms: 0,
        news_rate_limit_ms: 0,
        now_ms,
        ..CatchupEnv::live(now_ms)
    };
    catchup_events_with_env(&paths, &opts, &env, |_| {}).unwrap();

    let db = LakeDb::open(&paths).unwrap();
    let all = db.list_inbox_signals(None, None, 100).unwrap();
    let snps_strike = all
        .iter()
        .find(|s| s.signal_id == "strike:SNPS")
        .expect("graduated industry company should emit strike signal");
    assert!(snps_strike.summary.contains("21x 锚"));
    assert!(!all.iter().any(|s| s.primary_ticker == "BIOT"));

    let _ = fs::remove_dir_all(paths.repo_root);
}

use super::*;
use crate::latent::local_embed;
use crate::{
    lake::{LakeCompanyRow, LakePriceDailyRow, SyncWatermark},
    latent::{LOCAL_EMBEDDING_DIM, LOCAL_EMBEDDING_MODEL, encode_embedding_json, sha256_hex},
    model::Bucket,
};
use std::fs;

fn temp_paths(tag: &str) -> WorkspacePaths {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root =
        std::env::temp_dir().join(format!("m3_l1_test_{tag}_{}_{}", std::process::id(), nanos));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("workbench")).unwrap();
    WorkspacePaths::from_root(root)
}

struct SampleSpec<'a> {
    ticker: &'a str,
    cik: &'a str,
    name: &'a str,
    roic_5y: i64,
    sbc_ocf: i64,
    quality: i64,
    in_pool: bool,
    in_watchlist: bool,
    is_financial: bool,
}

fn sample_universe_row(spec: SampleSpec<'_>) -> UniverseRow {
    let SampleSpec {
        ticker,
        cik,
        name,
        roic_5y,
        sbc_ocf,
        quality,
        in_pool,
        in_watchlist,
        is_financial,
    } = spec;
    UniverseRow {
        ticker: ticker.to_owned(),
        cik: cik.to_owned(),
        name: name.to_owned(),
        exchange: "NASDAQ".to_owned(),
        sic: Some(if is_financial { 6021 } else { 7372 }),
        sic_description: Some(if is_financial {
            "Commercial Banks".to_owned()
        } else {
            "Prepackaged Software".to_owned()
        }),
        is_financial,
        latest_filing_end: Some("2026-01-31".to_owned()),
        years_of_data: 8,
        quality_score: Decimal::from(quality),
        in_price_pool: in_pool,
        in_watchlist,
        bucket_opt: in_watchlist.then_some(Bucket::Watch),
        latest_price: Some(Decimal::from(120)),
        strike_price: Some(Decimal::from(150)),
        distance_to_strike_pct: Some(Decimal::from(-20)),
        strict_fcf_yield_pct: Some(Decimal::from(6)),
        roic_5y_avg_pct: Some(Decimal::from(roic_5y)),
        roic_5y_stddev_pct: Some(Decimal::from(2)),
        gross_margin_5y_avg_pct: Some(Decimal::from(78)),
        gross_margin_5y_stddev_pct: Some(Decimal::from(1)),
        share_change_3y_pct: Some(Decimal::from(-3)),
        sbc_to_ocf_pct: Some(Decimal::from(sbc_ocf)),
        net_debt_to_oe: Some(Decimal::from(0)),
        strict_owner_earnings: Some(Decimal::from(1_000_000_000i64)),
        warnings_count: 0,
        warnings_json: "[]".to_owned(),
        raw_sha256: Some("abc".to_owned()),
    }
}

fn seed_universe(db: &mut LakeDb, rows: Vec<UniverseRow>) {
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
            price: Decimal::from(120),
            previous_close: Some(Decimal::from(119)),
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

fn make_chunk(
    chunk_id: &str,
    cik: &str,
    ticker: &str,
    doc_type: &str,
    section: &str,
    content: &str,
) -> DocChunkRow {
    let vec = local_embed(content);
    DocChunkRow {
        chunk_id: chunk_id.to_owned(),
        cik: cik.to_owned(),
        ticker: ticker.to_owned(),
        doc_type: doc_type.to_owned(),
        source_id: format!("src-{chunk_id}"),
        period_end: Some("2026-01-31".to_owned()),
        filing_date: Some("2026-03-15".to_owned()),
        section: section.to_owned(),
        title: format!("{ticker} {section}"),
        content: content.to_owned(),
        content_sha256: sha256_hex(content.as_bytes()),
        source_url: format!("https://www.sec.gov/Archives/edgar/data/{cik}/{chunk_id}.htm"),
        embedding_model: LOCAL_EMBEDDING_MODEL.to_owned(),
        embedding_dim: LOCAL_EMBEDDING_DIM,
        embedding_json: encode_embedding_json(&vec),
    }
}

#[test]
fn migration_filings_parquet_events_and_chunk_hashes_are_idempotent() {
    let paths = temp_paths("migration_idempotent");
    let db = LakeDb::open(&paths).unwrap();

    assert!(db.table_exists("filings").unwrap());
    assert!(db.table_exists("events").unwrap());
    assert!(db.table_exists("doc_chunks").unwrap());
    assert!(db.table_exists("signal_inbox").unwrap());

    let filing = LakeFilingRow {
        accession_no: "0000769397-26-000010".to_owned(),
        cik: "0000769397".to_owned(),
        ticker: "ADSK".to_owned(),
        form: "10-K".to_owned(),
        filing_date: "2026-03-15".to_owned(),
        report_date: Some("2026-01-31".to_owned()),
        primary_document: Some("adsk-20260131.htm".to_owned()),
        primary_doc_description: Some("10-K".to_owned()),
        items_json: "[\"1.01\"]".to_owned(),
        filing_url:
            "https://www.sec.gov/Archives/edgar/data/769397/000076939726000010/adsk-20260131.htm"
                .to_owned(),
        ingested_at_ms: 1_700_000_000_000,
    };
    assert_eq!(filing.parsed_items(), vec!["1.01".to_owned()]);
    assert!(!db.has_filing(&filing.accession_no).unwrap());
    db.upsert_filings(std::slice::from_ref(&filing)).unwrap();
    db.upsert_filings(std::slice::from_ref(&filing)).unwrap();
    assert!(db.has_filing(&filing.accession_no).unwrap());
    let listed_filings = db.list_filings_for_cik("0000769397", 10).unwrap();
    assert_eq!(listed_filings.len(), 1);

    let pq_path = db.export_filings_parquet(&paths).unwrap();
    assert!(pq_path.exists());
    let pq_count: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM v_filings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(pq_count, 1);

    let ev = LakeEventRow {
        event_id: "sec:0000769397-26-000010".to_owned(),
        source: "sec_submissions".to_owned(),
        cik: Some("0000769397".to_owned()),
        ticker: Some("ADSK".to_owned()),
        event_type: "10-K".to_owned(),
        occurred_at_ms: 1_700_000_000_000,
        filing_date: Some("2026-03-15".to_owned()),
        title: "ADSK filed 10-K".to_owned(),
        summary: "Annual report".to_owned(),
        url: filing.filing_url.clone(),
        metadata_json: "{}".to_owned(),
        processed_mask: 0,
    };
    db.upsert_events(std::slice::from_ref(&ev)).unwrap();
    assert!(db.mark_event_processed(&ev.event_id, 1).unwrap());
    // Re-upserting with processed_mask=0 must preserve existing processed_mask=1.
    db.upsert_events(std::slice::from_ref(&ev)).unwrap();
    let events = db.list_events(Some("ADSK"), None, false, 10).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].processed_mask, 1);
    assert!(
        db.list_events(Some("ADSK"), None, true, 10)
            .unwrap()
            .is_empty()
    );
    let existing_ids = db
        .existing_event_ids(&[ev.event_id.clone(), "missing".to_owned()])
        .unwrap();
    assert!(existing_ids.contains(&ev.event_id));
    assert!(!existing_ids.contains("missing"));

    let chunk = make_chunk(
        "c1",
        "0000769397",
        "ADSK",
        "10k",
        "item_1",
        "Autodesk provides 3D engineering CAD subscription software.",
    );
    assert!(chunk.parsed_embedding().is_some());
    db.upsert_doc_chunks(std::slice::from_ref(&chunk)).unwrap();
    assert_eq!(db.doc_chunk_count().unwrap(), 1);
    assert_eq!(db.indexed_chunk_companies_count().unwrap(), 1);
    let hashes = db.existing_chunk_hashes("0000769397").unwrap();
    assert_eq!(hashes.get("c1"), Some(&chunk.content_sha256));

    let _ = fs::remove_dir_all(paths.repo_root);
}

#[test]
fn inbox_upsert_preserves_user_triage_state_and_timestamps() {
    let paths = temp_paths("inbox_triage");
    let db = LakeDb::open(&paths).unwrap();

    let s_watch = SignalInboxRow {
        signal_id: "disc:PTC".to_owned(),
        kind: SignalKind::Discovery,
        score: 82.0,
        primary_ticker: "PTC".to_owned(),
        tickers: vec!["PTC".to_owned()],
        title: "PTC quality candidate".to_owned(),
        summary: "Initial summary".to_owned(),
        evidence: vec![],
        status: SignalStatus::Unread,
        event_id: None,
        created_at_ms: 1_000,
        updated_at_ms: 1_000,
    };
    let s_unread = SignalInboxRow {
        signal_id: "disc:ANSS".to_owned(),
        kind: SignalKind::Discovery,
        score: 79.0,
        primary_ticker: "ANSS".to_owned(),
        tickers: vec!["ANSS".to_owned()],
        title: "ANSS quality candidate".to_owned(),
        summary: "Initial ANSS".to_owned(),
        evidence: vec![],
        status: SignalStatus::Unread,
        event_id: None,
        created_at_ms: 1_000,
        updated_at_ms: 1_000,
    };
    db.upsert_signals(&[s_watch.clone(), s_unread.clone()])
        .unwrap();
    assert!(
        db.triage_signal("disc:PTC", SignalStatus::Watch, 2_000)
            .unwrap()
    );

    let mut s_watch_updated = s_watch;
    s_watch_updated.summary = "Refreshed summary".to_owned();
    s_watch_updated.score = 90.0;
    s_watch_updated.created_at_ms = 3_000;
    s_watch_updated.updated_at_ms = 3_000;
    let mut s_unread_updated = s_unread;
    s_unread_updated.summary = "Refreshed ANSS".to_owned();
    s_unread_updated.updated_at_ms = 3_000;

    db.upsert_signals(&[s_watch_updated, s_unread_updated])
        .unwrap();

    let watch_rows = db
        .list_inbox_signals(Some(SignalStatus::Watch), None, 10)
        .unwrap();
    assert_eq!(watch_rows.len(), 1);
    assert_eq!(watch_rows[0].signal_id, "disc:PTC");
    assert_eq!(watch_rows[0].status, SignalStatus::Watch);
    assert_eq!(watch_rows[0].summary, "Refreshed summary");
    assert_eq!(watch_rows[0].created_at_ms, 1_000);

    let unread_rows = db
        .list_inbox_signals(Some(SignalStatus::Unread), None, 10)
        .unwrap();
    assert_eq!(unread_rows.len(), 1);
    assert_eq!(unread_rows[0].signal_id, "disc:ANSS");
    assert_eq!(unread_rows[0].summary, "Refreshed ANSS");

    db.write_watermark(&SyncWatermark {
        source_key: WM_L1_BOOTSTRAP.to_owned(),
        cursor: Some("done".to_owned()),
        etag: None,
        last_modified: None,
        synced_at_ms: 5_000,
    })
    .unwrap();
    let summary = db.l1_summary().unwrap();
    assert_eq!(summary.total_signals, 2);
    assert_eq!(summary.unread_signals, 1);
    assert_eq!(summary.discovery_unread, 1);
    assert_eq!(summary.last_sec_bootstrap_ms, Some(5_000));
    assert_eq!(summary.last_catchup_ms, Some(5_000));

    let _ = fs::remove_dir_all(paths.repo_root);
}

#[test]
fn search_similar_and_ripple_combine_sql_filters_with_hybrid_citations() {
    let paths = temp_paths("hybrid_search");
    let mut db = LakeDb::open(&paths).unwrap();

    let adsk = sample_universe_row(SampleSpec {
        ticker: "ADSK",
        cik: "0000769397",
        name: "Autodesk Inc",
        roic_5y: 26,
        sbc_ocf: 12,
        quality: 92,
        in_pool: true,
        in_watchlist: true,
        is_financial: false,
    });
    let ptc = sample_universe_row(SampleSpec {
        ticker: "PTC",
        cik: "0000857005",
        name: "PTC Inc",
        roic_5y: 21,
        sbc_ocf: 10,
        quality: 88,
        in_pool: true,
        in_watchlist: false,
        is_financial: false,
    });
    let low_roic_sw = sample_universe_row(SampleSpec {
        ticker: "LOWR",
        cik: "0000999001",
        name: "Low ROIC CAD Co",
        roic_5y: 8,
        sbc_ocf: 10,
        quality: 60,
        in_pool: true,
        in_watchlist: false,
        is_financial: false,
    });
    let bank = sample_universe_row(SampleSpec {
        ticker: "JPM",
        cik: "0000019617",
        name: "JPMorgan Chase",
        roic_5y: 15,
        sbc_ocf: 5,
        quality: 80,
        in_pool: true,
        in_watchlist: false,
        is_financial: true,
    });
    let oil = sample_universe_row(SampleSpec {
        ticker: "XOM",
        cik: "0000034088",
        name: "Exxon Mobil",
        roic_5y: 18,
        sbc_ocf: 2,
        quality: 85,
        in_pool: true,
        in_watchlist: false,
        is_financial: false,
    });
    seed_universe(&mut db, vec![adsk, ptc, low_roic_sw, bank, oil]);

    let pool = db.list_candidate_pool_companies(10).unwrap();
    assert_eq!(pool[0].ticker, "ADSK");
    assert_eq!(pool[1].ticker, "PTC");

    let chunks = vec![
        make_chunk(
            "adsk-1",
            "0000769397",
            "ADSK",
            "10k",
            "item_1",
            "Autodesk builds enterprise engineering CAD design and manufacturing subscription software for industrial customers.",
        ),
        make_chunk(
            "ptc-1",
            "0000857005",
            "PTC",
            "10k",
            "item_1",
            "PTC provides cloud CAD, PLM product lifecycle management, and engineering design subscription software for manufacturing customers.",
        ),
        make_chunk(
            "lowr-1",
            "0000999001",
            "LOWR",
            "10k",
            "item_1",
            "Enterprise engineering CAD design and manufacturing subscription software.",
        ),
        make_chunk(
            "jpm-1",
            "0000019617",
            "JPM",
            "10k",
            "item_1",
            "Banking software treasury services commercial deposits and lending.",
        ),
        make_chunk(
            "xom-1",
            "0000034088",
            "XOM",
            "10k",
            "item_1",
            "Upstream oil and natural gas exploration refining and petrochemicals.",
        ),
    ];
    db.upsert_doc_chunks(&chunks).unwrap();

    let filter = SimilarSearchFilter {
        min_roic_5y: Some(Decimal::from(15)),
        max_sbc_to_ocf: Some(Decimal::from(20)),
        exclude_financials: true,
        positive_strict_oe_only: true,
        in_price_pool_only: true,
        min_score: 0.10,
        limit: 5,
    };

    let ticker_hits = db.search_similar("ADSK", true, &filter).unwrap();
    assert!(!ticker_hits.is_empty());
    assert_eq!(ticker_hits[0].company.ticker, "PTC");
    assert!(ticker_hits.iter().all(|h| h.company.ticker != "ADSK"));
    assert!(ticker_hits.iter().all(|h| h.company.ticker != "LOWR"));
    assert!(ticker_hits.iter().all(|h| h.company.ticker != "JPM"));
    assert!(!ticker_hits[0].evidence.is_empty());
    assert!(
        ticker_hits[0].evidence[0]
            .quote
            .contains("engineering design")
    );

    let text_hits = db
        .search_similar(
            "enterprise engineering CAD subscription software",
            false,
            &filter,
        )
        .unwrap();
    assert!(text_hits.len() >= 2);
    assert!(text_hits[0].company.ticker == "ADSK" || text_hits[0].company.ticker == "PTC");

    let ripple_text =
        "Major manufacturing customers accelerate cloud CAD and PLM subscription renewals.";
    let ripple_vec = local_embed(ripple_text);
    let ripples = db
        .find_ripple_targets("ADSK", ripple_text, &ripple_vec, 0.15, 5)
        .unwrap();
    assert!(!ripples.is_empty());
    assert_eq!(ripples[0].company.ticker, "PTC");
    assert!(ripples.iter().all(|r| r.company.ticker != "ADSK"));

    // Verify legacy L0-only DB compatibility: drop L1 tables, read-only queries return empty,
    // and LakeDb::open cleanly migrates L1 tables without touching L0 universe_snapshot.
    db.conn
        .execute_batch(
            "DROP VIEW IF EXISTS v_filings;
             DROP TABLE IF EXISTS filings;
             DROP TABLE IF EXISTS events;
             DROP TABLE IF EXISTS doc_chunks;
             DROP TABLE IF EXISTS signal_inbox;",
        )
        .unwrap();
    drop(db);

    let ro_db = LakeDb::open_read_only_if_exists(&paths).unwrap().unwrap();
    assert_eq!(ro_db.doc_chunk_count().unwrap(), 0);
    assert!(ro_db.list_inbox_signals(None, None, 10).unwrap().is_empty());
    assert!(
        ro_db
            .search_similar("software", false, &filter)
            .unwrap()
            .is_empty()
    );
    drop(ro_db);

    let migrated_db = LakeDb::open(&paths).unwrap();
    assert!(migrated_db.table_exists("filings").unwrap());
    assert!(migrated_db.table_exists("signal_inbox").unwrap());
    assert_eq!(
        migrated_db.list_candidate_pool_companies(10).unwrap().len(),
        5
    );

    let _ = fs::remove_dir_all(paths.repo_root);
}

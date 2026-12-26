use super::*;
use crate::lake::LakeDb;
use crate::model::{
    Bucket, CompanyEntry, DataSource, DecisionJournal, HumanJudgment, ValuationAssumptions,
    WatchlistFile,
};
use rust_decimal::Decimal;
use serde_json::json;
use std::path::PathBuf;

fn temp_workspace(label: &str) -> (PathBuf, WorkspacePaths) {
    let dir = std::env::temp_dir().join(format!(
        "m3_fs_test_{label}_{}_{}",
        std::process::id(),
        store::now_ms()
    ));
    let paths = WorkspacePaths::from_root(dir.clone());
    std::fs::create_dir_all(paths.dossiers_dir()).unwrap();
    std::fs::create_dir_all(paths.industries_dir()).unwrap();
    std::fs::create_dir_all(paths.workbench_dir.join("memos")).unwrap();
    std::fs::create_dir_all(paths.data_dir.join("computed")).unwrap();

    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".to_string(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "AAPL".to_string(),
            name: "Apple Inc.".to_string(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: Some("0000320193".to_string()),
            currency: "USD".to_string(),
            circle: "Consumer Tech".to_string(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(18),
                multiple_high: Decimal::from(22),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
        }],
    };
    store::write_json_atomic(&paths.watchlist_path(), &wl).unwrap();
    store::write_json_atomic(
        &paths.journal_path(),
        &DecisionJournal {
            schema_version: 1,
            account_note: "TEST".to_string(),
            currency: "USD".to_string(),
            starting_cash: Decimal::from(100_000),
            cash_balance: Decimal::from(100_000),
            benchmark_symbol: "^GSPC".to_string(),
            benchmark_start_price: None,
            positions: Vec::new(),
            entries: Vec::new(),
        },
    )
    .unwrap();

    let dossier = Dossier::from_draft_and_preserved_judgment(
        1,
        "AAPL".to_string(),
        "Apple Inc.".to_string(),
        "2026-12-01".to_string(),
        "initial".to_string(),
        "Initial business summary.".to_string(),
        Latticework {
            microeconomics: "Ecosystem lock-in".to_string(),
            ecology: "High switching cost".to_string(),
            psychology_incentives: "Brand trust".to_string(),
            capital_allocation: "Buybacks".to_string(),
        },
        vec!["Platform regulation".to_string()],
        vec!["Services margin durability".to_string()],
        HumanJudgment {
            pending_human_review: false,
            my_stance: Some("Core compounder at <= 20x strict OE".to_string()),
            weight_rationale: Some("10% max sleeve".to_string()),
            falsification_metrics: vec!["Services GM < 65%".to_string()],
            feynman_checked_at: Some("2026-12-01".to_string()),
            evidence_snapshot_id: None,
        },
    );
    store::write_json_atomic(&paths.dossier_path("AAPL"), &dossier).unwrap();

    (dir, paths)
}

async fn read_file_bytes(fs: &M3WorkbenchFs, path: &[&str]) -> Vec<u8> {
    let parts: Vec<String> = path.iter().map(|s| (*s).to_string()).collect();
    let fid = Fid(200);
    fs.walk(Fid::ROOT, fid, &parts).await.unwrap();
    fs.open(fid, OpenMode::Read).await.unwrap();
    let bytes = fs.read(fid, 0, 1_048_576).await.unwrap();
    fs.clunk(fid).await.unwrap();
    bytes
}

#[tokio::test]
async fn ro_facts_and_human_judgment_are_structurally_read_only() {
    let (dir, paths) = temp_workspace("ro_facts");
    let fs = M3WorkbenchFs::new(paths.clone());

    // Verify human_judgment.json is readable and matches disk.
    let hj_bytes = read_file_bytes(&fs, &["dossiers", "AAPL", "human_judgment.json"]).await;
    let hj: HumanJudgment = serde_json::from_slice(&hj_bytes).unwrap();
    assert_eq!(
        hj.my_stance.as_deref(),
        Some("Core compounder at <= 20x strict OE")
    );
    assert!(!hj.pending_human_review);

    let ro_paths: &[&[&str]] = &[
        &["watchlist.json"],
        &["journal.json"],
        &["dossiers", "AAPL.json"],
        &["dossiers", "AAPL", "human_judgment.json"],
        &["industries", "index.json"],
        &["briefings", "latest.json"],
        &["events", "recent.json"],
    ];

    for (idx, path) in ro_paths.iter().enumerate() {
        let parts: Vec<String> = path.iter().map(|s| (*s).to_string()).collect();
        let fid = Fid(300 + idx as u64);
        fs.walk(Fid::ROOT, fid, &parts).await.unwrap();
        let st = fs.stat(fid).await.unwrap();
        assert!(!st.writable, "expected RO stat for {path:?}");
        assert_eq!(
            fs.open(fid, OpenMode::Write).await,
            Err(ErrorCode::NoAccess)
        );
        assert_eq!(
            fs.open(fid, OpenMode::ReadWrite).await,
            Err(ErrorCode::NoAccess)
        );
        assert_eq!(fs.write(fid, 0, b"{}").await, Err(ErrorCode::NoAccess));
        assert_eq!(fs.remove(fid).await, Err(ErrorCode::NoAccess));
        assert_eq!(
            fs.create(fid, Fid(900 + idx as u64), "evil", FileKind::File)
                .await,
            Err(ErrorCode::NoAccess)
        );
        fs.clunk(fid).await.unwrap();
    }

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn controlled_draft_writes_are_atomic_and_preserve_human_judgment() {
    let (dir, paths) = temp_workspace("draft_write");
    let fs = M3WorkbenchFs::new(paths.clone());

    // 0. Initial read-modify-write roundtrip: reading draft/patch.json and writing
    //    it back with an edit must succeed without stripping undocumented fields.
    let fid = Fid(401);
    fs.walk(
        Fid::ROOT,
        fid,
        &[
            "dossiers".into(),
            "AAPL".into(),
            "draft".into(),
            "patch.json".into(),
        ],
    )
    .await
    .unwrap();
    let st = fs.stat(fid).await.unwrap();
    assert!(st.writable);
    fs.open(fid, OpenMode::ReadWrite).await.unwrap();
    let initial_bytes = fs.read(fid, 0, 65536).await.unwrap();
    let mut initial_view: DossierDraftView = serde_json::from_slice(&initial_bytes).unwrap();
    initial_view.three_sentence_business = "Initial RMW roundtrip.".to_string();
    let initial_rmw = serde_json::to_vec(&initial_view).unwrap();
    assert_eq!(
        fs.write(fid, 0, &initial_rmw).await.unwrap() as usize,
        initial_rmw.len()
    );

    // 1. Write partial patch to dossiers/AAPL/draft/patch.json
    let payload = serde_json::to_vec(&json!({
        "three_sentence_business": "Updated via /mnt/m3 draft patch.",
        "open_questions": ["AI hardware cycle?", "China mix?"],
        "draft_source": "alan_ap_test"
    }))
    .unwrap();
    let written = fs.write(fid, 0, &payload).await.unwrap();
    assert_eq!(written as usize, payload.len());
    let read_back = fs.read(fid, 0, 65536).await.unwrap();
    let mut view: DossierDraftView = serde_json::from_slice(&read_back).unwrap();
    assert_eq!(
        view.three_sentence_business,
        "Updated via /mnt/m3 draft patch."
    );
    assert_eq!(
        view.open_questions,
        vec!["AI hardware cycle?", "China mix?"]
    );

    // 1b. Subsequent read-modify-write from the post-write response buffer.
    view.three_sentence_business = "Post-write RMW roundtrip.".to_string();
    let post_rmw = serde_json::to_vec(&view).unwrap();
    assert_eq!(
        fs.write(fid, 0, &post_rmw).await.unwrap() as usize,
        post_rmw.len()
    );
    let read_back_2 = fs.read(fid, 0, 65536).await.unwrap();
    let view_2: DossierDraftView = serde_json::from_slice(&read_back_2).unwrap();
    assert_eq!(view_2.three_sentence_business, "Post-write RMW roundtrip.");
    fs.clunk(fid).await.unwrap();

    // 2. Verify disk dossier preserved human_judgment verbatim.
    let on_disk = store::load_dossier(&paths, "AAPL").unwrap().unwrap();
    assert_eq!(on_disk.three_sentence_business, "Post-write RMW roundtrip.");
    assert_eq!(
        on_disk.human_judgment().my_stance.as_deref(),
        Some("Core compounder at <= 20x strict OE")
    );
    assert_eq!(
        on_disk.human_judgment().falsification_metrics,
        vec!["Services GM < 65%"]
    );
    assert!(!on_disk.human_judgment().pending_human_review);

    // 3. Smuggling human_judgment in patch.json MUST return NoAccess and leave disk untouched.
    let fid_evil = Fid(402);
    fs.walk(
        Fid::ROOT,
        fid_evil,
        &[
            "dossiers".into(),
            "AAPL".into(),
            "draft".into(),
            "patch.json".into(),
        ],
    )
    .await
    .unwrap();
    fs.open(fid_evil, OpenMode::Write).await.unwrap();
    let evil_payload = serde_json::to_vec(&json!({
        "three_sentence_business": "Should never commit",
        "human_judgment": { "my_stance": "HACKED" }
    }))
    .unwrap();
    assert_eq!(
        fs.write(fid_evil, 0, &evil_payload).await,
        Err(ErrorCode::NoAccess)
    );
    let unknown_payload = serde_json::to_vec(&json!({
        "unknown_field": 123
    }))
    .unwrap();
    assert_eq!(
        fs.write(fid_evil, 0, &unknown_payload).await,
        Err(ErrorCode::BadRequest)
    );
    fs.clunk(fid_evil).await.unwrap();

    let on_disk_after = store::load_dossier(&paths, "AAPL").unwrap().unwrap();
    assert_eq!(
        on_disk_after.three_sentence_business,
        "Post-write RMW roundtrip."
    );
    assert_eq!(
        on_disk_after.human_judgment().my_stance.as_deref(),
        Some("Core compounder at <= 20x strict OE")
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn lake_query_surface_executes_deterministic_ro_queries_and_rejects_arbitrary_sql() {
    let (dir, paths) = temp_workspace("lake_query");

    // Populate DuckDB with one deterministic universe row.
    {
        let db = LakeDb::open(&paths).unwrap();
        db.conn
            .execute(
                "INSERT INTO universe_snapshot (
                        ticker, cik, name, exchange, sic, sic_description, is_financial,
                        latest_filing_end, years_of_data, quality_score, in_price_pool,
                        in_watchlist, bucket_opt, latest_price, strike_price,
                        distance_to_strike_pct, strict_fcf_yield_pct, roic_5y_avg_pct,
                        roic_5y_stddev_pct, gross_margin_5y_avg_pct, gross_margin_5y_stddev_pct,
                        share_change_3y_pct, sbc_to_ocf_pct, net_debt_to_oe,
                        strict_owner_earnings, warnings_count, warnings_json, raw_sha256,
                        exact_decimals_json
                    ) VALUES (
                        'AAPL', '0000320193', 'Apple Inc.', 'NASDAQ', 3571,
                        'Electronic Computers', false, '2025-09-27', 5, 92.0, true,
                        true, 'core', 180.0, 120.0, 50.0, 3.0, 45.0, 3.0, 44.0, 1.0,
                        -6.0, 10.0, 0.0, 90000000000.0, 0, '[]', 'deadbeef', '{}'
                    )",
                [],
            )
            .unwrap();
    }

    let fs = M3WorkbenchFs::new(paths.clone());

    // 1. Read-only open returns capabilities schema.
    let cap_bytes = read_file_bytes(&fs, &["lake", "query"]).await;
    let cap: Value = serde_json::from_slice(&cap_bytes).unwrap();
    assert_eq!(cap["surface"], "/mnt/m3/lake/query");
    assert_eq!(cap["guarantees"]["arbitrary_sql"], false);

    // 2. ReadWrite open executes deterministic universe_screen.
    let fid = Fid(501);
    fs.walk(Fid::ROOT, fid, &["lake".into(), "query".into()])
        .await
        .unwrap();
    fs.open(fid, OpenMode::ReadWrite).await.unwrap();
    let req = serde_json::to_vec(&json!({
        "kind": "universe_screen",
        "min_roic_5y": "20",
        "limit": 5
    }))
    .unwrap();
    fs.write(fid, 0, &req).await.unwrap();
    let resp_bytes = fs.read(fid, 0, 65536).await.unwrap();
    let resp: Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["kind"], "universe_screen");
    assert_eq!(resp["count"], 1);
    assert_eq!(resp["rows"][0]["ticker"], "AAPL");

    // 3. Reject arbitrary SQL / unknown kind.
    let sql_req = serde_json::to_vec(&json!({
        "kind": "raw_sql",
        "sql": "DROP TABLE universe_snapshot"
    }))
    .unwrap();
    assert_eq!(fs.write(fid, 0, &sql_req).await, Err(ErrorCode::BadRequest));
    fs.clunk(fid).await.unwrap();

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn lake_query_only_policy_allows_queries_and_denies_draft_mutations() {
    let (dir, paths) = temp_workspace("lake_query_only_policy");
    {
        let lake = crate::lake::LakeDb::open(&paths).unwrap();
        lake.conn
            .execute(
                "INSERT INTO doc_chunks (
                    chunk_id, cik, ticker, doc_type, source_id, period_end,
                    filing_date, section, title, content, content_sha256,
                    source_url, embedding_model, embedding_dim, embedding_json
                ) VALUES (
                    'aapl-10k-item1-0', '0000320193', 'AAPL', 'sec_10k', '0000320193-25-000001',
                    '2025-09-27', '2025-11-01', 'item_1', 'Item 1. Business',
                    'Apple designs smartphones, personal computers, and services with high switching costs.',
                    'sha256-test', 'https://www.sec.gov/Archives/edgar/data/320193/aapl-10k.htm',
                    'test-model', 0, '[]'
                )",
                [],
            )
            .unwrap();
    }
    let fs = M3WorkbenchFs::new_with_policy(paths, M3FsWritePolicy::LakeQueryOnly);
    assert_eq!(fs.write_policy(), M3FsWritePolicy::LakeQueryOnly);

    // 1. lake/query open(ReadWrite) -> write(JSON) -> read(result) succeeds and returns SEC doc_chunks.
    let qfid = Fid(601);
    fs.walk(Fid::ROOT, qfid, &["lake".into(), "query".into()])
        .await
        .unwrap();
    fs.open(qfid, OpenMode::ReadWrite).await.unwrap();
    let req = serde_json::to_vec(&json!({
        "kind": "events_for_ticker",
        "ticker": "AAPL",
        "chunks_limit": 4
    }))
    .unwrap();
    fs.write(qfid, 0, &req).await.unwrap();
    let resp_bytes = fs.read(qfid, 0, 65536).await.unwrap();
    let resp: Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["doc_chunks"].as_array().unwrap().len(), 1);
    assert_eq!(resp["doc_chunks"][0]["section"], "item_1");
    assert!(
        resp["doc_chunks"][0]["excerpt"]
            .as_str()
            .unwrap()
            .contains("high switching costs")
    );
    fs.clunk(qfid).await.unwrap();

    // 2. Dossier draft writes are physically denied under LakeQueryOnly.
    for path in [
        vec![
            "dossiers".to_string(),
            "AAPL".to_string(),
            "draft".to_string(),
            "patch.json".to_string(),
        ],
        vec![
            "dossiers".to_string(),
            "AAPL".to_string(),
            "draft".to_string(),
            "three_sentence_business.txt".to_string(),
        ],
        vec![
            "dossiers".to_string(),
            "AAPL".to_string(),
            "human_judgment.json".to_string(),
        ],
        vec!["watchlist.json".to_string()],
    ] {
        let fid = Fid(610);
        fs.walk(Fid::ROOT, fid, &path).await.unwrap();
        assert_eq!(
            fs.open(fid, OpenMode::ReadWrite).await,
            Err(ErrorCode::NoAccess),
            "expected NoAccess on {path:?} under LakeQueryOnly"
        );
        assert_eq!(
            fs.open(fid, OpenMode::Write).await,
            Err(ErrorCode::NoAccess),
            "expected NoAccess for Write on {path:?} under LakeQueryOnly"
        );
        // Read-only access still works.
        fs.open(fid, OpenMode::Read).await.unwrap();
        let bytes = fs.read(fid, 0, 4096).await.unwrap();
        assert!(!bytes.is_empty());
        fs.clunk(fid).await.unwrap();
    }

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn mnt_m3_exposes_p0_p8_artifacts_read_only_and_rejects_writes() {
    let (dir, paths) = temp_workspace("p0_p8_roots");
    std::fs::create_dir_all(crate::understanding::understanding_dir(&paths)).unwrap();
    std::fs::write(
        crate::understanding::understanding_dir(&paths).join("AAPL.json"),
        r#"{"ticker":"AAPL","state":"confirmed"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(crate::valuation_plan::valuation_plans_dir(&paths)).unwrap();
    std::fs::write(
        crate::valuation_plan::valuation_plans_dir(&paths).join("AAPL.json"),
        r#"{"ticker":"AAPL","current_version":1}"#,
    )
    .unwrap();
    std::fs::create_dir_all(crate::evidence_snapshot::evidence_snapshots_dir(&paths)).unwrap();
    std::fs::write(
        crate::evidence_snapshot::evidence_snapshots_dir(&paths).join("snap-1.json"),
        r#"{"snapshot_id":"snap-1"}"#,
    )
    .unwrap();
    let monitor_reports = paths
        .workbench_dir
        .join("operating_conditions")
        .join("reports");
    std::fs::create_dir_all(&monitor_reports).unwrap();
    std::fs::write(
        paths
            .workbench_dir
            .join("operating_conditions")
            .join("AAPL.json"),
        r#"[{"id":"c1"}]"#,
    )
    .unwrap();
    std::fs::write(
        monitor_reports.join("AAPL.json"),
        r#"{"ticker":"AAPL","status":"ok"}"#,
    )
    .unwrap();
    let reviews_path = crate::today_review::today_reviews_path(&paths);
    if let Some(parent) = reviews_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&reviews_path, r#"{"entries":[]}"#).unwrap();
    let cov_path = crate::today_review::today_coverage_path(&paths);
    if let Some(parent) = cov_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&cov_path, r#"{"records":[]}"#).unwrap();

    let fs = M3WorkbenchFs::new(paths);
    for (idx, path) in [
        vec!["understanding", "AAPL.json"],
        vec!["valuation_plans", "AAPL.json"],
        vec!["evidence_snapshots", "snap-1.json"],
        vec!["monitor", "conditions", "AAPL.json"],
        vec!["monitor", "reports", "AAPL.json"],
        vec!["today", "reviews.json"],
        vec!["today", "coverage.json"],
    ]
    .into_iter()
    .enumerate()
    {
        let owned: Vec<String> = path.iter().map(|s| (*s).to_string()).collect();
        let fid = Fid(700 + idx as u64);
        fs.walk(Fid::ROOT, fid, &owned).await.unwrap();
        assert_eq!(
            fs.open(fid, OpenMode::ReadWrite).await,
            Err(ErrorCode::NoAccess),
            "expected ReadOnly NoAccess on {owned:?}"
        );
        fs.open(fid, OpenMode::Read).await.unwrap();
        let bytes = fs.read(fid, 0, 4096).await.unwrap();
        assert!(!bytes.is_empty(), "expected non-empty read on {owned:?}");
        fs.clunk(fid).await.unwrap();
    }

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn stat_writable_respects_write_policy_and_rejects_human_notes_injection() {
    let (dir, paths) = temp_workspace("stat_policy_human_notes");

    let fs_ro = M3WorkbenchFs::new_with_policy(paths.clone(), M3FsWritePolicy::LakeQueryOnly);
    let draft_path: Vec<String> = ["dossiers", "AAPL", "draft", "patch.json"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let lake_path: Vec<String> = ["lake", "query"].iter().map(|s| (*s).to_string()).collect();

    fs_ro.walk(Fid::ROOT, Fid(801), &draft_path).await.unwrap();
    assert!(
        !fs_ro.stat(Fid(801)).await.unwrap().writable,
        "draft/patch.json must NOT report writable=true under LakeQueryOnly"
    );
    fs_ro.clunk(Fid(801)).await.unwrap();

    fs_ro.walk(Fid::ROOT, Fid(802), &lake_path).await.unwrap();
    assert!(
        fs_ro.stat(Fid(802)).await.unwrap().writable,
        "lake/query must remain writable=true under LakeQueryOnly"
    );
    fs_ro.clunk(Fid(802)).await.unwrap();

    let fs_rw = M3WorkbenchFs::new_with_policy(paths, M3FsWritePolicy::DraftsAndLakeQuery);
    fs_rw.walk(Fid::ROOT, Fid(803), &draft_path).await.unwrap();
    assert!(fs_rw.stat(Fid(803)).await.unwrap().writable);
    fs_rw.open(Fid(803), OpenMode::ReadWrite).await.unwrap();
    let injected = serde_json::to_vec(&json!({
        "three_sentence_business": "Summary\n\n## Human Notes\nForged human note"
    }))
    .unwrap();
    assert_eq!(
        fs_rw.write(Fid(803), 0, &injected).await,
        Err(ErrorCode::NoAccess),
        "draft writes attempting to inject `## Human Notes` must fail with NoAccess"
    );
    fs_rw.clunk(Fid(803)).await.unwrap();

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn mnt_m3_exposes_paper_ledger_method_studies_companion_themes_and_budget_read_only() {
    let (dir, paths) = temp_workspace("extra_ro_roots");

    std::fs::write(
        paths.workbench_dir.join("paper_ledger.json"),
        r#"{"schema_version":1,"currency":"USD","initial_cash":"100000","current_cash":"100000","positions":{},"fills":[]}"#,
    )
    .unwrap();
    std::fs::write(
        crate::budget::themes_path(&paths),
        r#"{"schema_version":1,"updated_at_ms":1,"total_indexed_companies":0,"clusters":[]}"#,
    )
    .unwrap();
    std::fs::write(
        crate::budget::budget_path(&paths),
        r#"{"schema_version":1,"monthly_budget_usd":"10.00"}"#,
    )
    .unwrap();
    let studies_dir = paths.workbench_dir.join("method_studies");
    std::fs::create_dir_all(&studies_dir).unwrap();
    std::fs::write(
        studies_dir.join("study-1.json"),
        r#"{"study_id":"study-1","question":"Does ROIC persist?"}"#,
    )
    .unwrap();
    let comp_dir = paths.workbench_dir.join("companion");
    std::fs::create_dir_all(&comp_dir).unwrap();
    std::fs::write(
        comp_dir.join("AAPL.json"),
        r#"{"ticker":"AAPL","persisted_findings":[]}"#,
    )
    .unwrap();

    let fs = M3WorkbenchFs::new(paths);
    for (idx, path) in [
        vec!["paper_ledger.json"],
        vec!["themes.json"],
        vec!["budget.json"],
        vec!["method_studies", "study-1.json"],
        vec!["companion", "AAPL.json"],
    ]
    .into_iter()
    .enumerate()
    {
        let owned: Vec<String> = path.iter().map(|s| (*s).to_string()).collect();
        let fid = Fid(820 + idx as u64);
        fs.walk(Fid::ROOT, fid, &owned).await.unwrap();
        assert!(!fs.stat(fid).await.unwrap().writable);
        assert_eq!(
            fs.open(fid, OpenMode::Write).await,
            Err(ErrorCode::NoAccess),
            "{owned:?} must reject write"
        );
        fs.open(fid, OpenMode::Read).await.unwrap();
        let bytes = fs.read(fid, 0, 8192).await.unwrap();
        assert!(!bytes.is_empty());
        fs.clunk(fid).await.unwrap();
    }

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn mnt_m3_auto_refreshes_on_disk_changes_and_bumps_versions_in_o1() {
    let (dir, paths) = temp_workspace("auto_refresh_o1");
    let fs = M3WorkbenchFs::new(paths.clone());

    let wl_path = vec!["watchlist.json".to_string()];
    let q1 = fs.walk(Fid::ROOT, Fid(840), &wl_path).await.unwrap();
    fs.clunk(Fid(840)).await.unwrap();

    // Mutate watchlist.json directly on disk (simulating live M3.app edit) WITHOUT calling fs.refresh().
    let mut wl = store::load_watchlist(&paths).unwrap();
    wl.companies[0].circle = "Updated Live Circle".to_owned();
    store::save_watchlist(&paths, &wl).unwrap();

    let q2 = fs.walk(Fid::ROOT, Fid(841), &wl_path).await.unwrap();
    assert!(
        q2.version > q1.version,
        "disk edit must trigger auto-refresh and bump qid.version ({} -> {})",
        q1.version,
        q2.version
    );
    fs.open(Fid(841), OpenMode::Read).await.unwrap();
    let updated_bytes = fs.read(Fid(841), 0, 65536).await.unwrap();
    let updated_text = String::from_utf8(updated_bytes).unwrap();
    assert!(updated_text.contains("Updated Live Circle"));
    fs.clunk(Fid(841)).await.unwrap();

    // Verify repeated refreshes bump version monotonically in O(1) without quadratic slowdown.
    for _ in 0..200 {
        fs.refresh();
    }
    let q3 = fs.walk(Fid::ROOT, Fid(842), &wl_path).await.unwrap();
    assert!(q3.version >= q2.version + 200);
    fs.clunk(Fid(842)).await.unwrap();

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn serve_stream_speaks_framed_ap_protocol_over_duplex_stdio() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    let (dir, paths) = temp_workspace("stdio_ap_stream");
    let (mut client_tx, server_rx) = tokio::io::duplex(64 * 1024);
    let (server_tx, client_rx) = tokio::io::duplex(64 * 1024);

    let srv_handle = tokio::spawn(serve_stream(
        paths,
        M3FsWritePolicy::LakeQueryOnly,
        BufReader::new(server_rx),
        server_tx,
    ));

    let mut client_reader = BufReader::new(client_rx);
    let send_req =
        |tag: u64, req: alan_ap::Request| alan_ap::encode_tagged_request_frame(tag, &req).unwrap();

    // 1. Stat Fid::ROOT (mirrors Alan FileserverManager startup probe).
    let frame1 = send_req(1, alan_ap::Request::Stat { fid: Fid::ROOT });
    client_tx.write_all(&frame1).await.unwrap();
    let mut line = String::new();
    client_reader.read_line(&mut line).await.unwrap();
    let (tag1, res1) = alan_ap::decode_tagged_response_frame(line.as_bytes()).unwrap();
    assert_eq!(tag1, 1);
    assert!(matches!(res1, Ok(alan_ap::Response::Stat { .. })));

    // 2. Walk + open + read `watchlist.json` over framed aP wire.
    let frame2 = send_req(
        2,
        alan_ap::Request::Walk {
            fid: Fid::ROOT,
            newfid: Fid(10),
            names: vec!["watchlist.json".to_string()],
        },
    );
    client_tx.write_all(&frame2).await.unwrap();
    line.clear();
    client_reader.read_line(&mut line).await.unwrap();
    let (tag2, res2) = alan_ap::decode_tagged_response_frame(line.as_bytes()).unwrap();
    assert_eq!(tag2, 2);
    assert!(res2.is_ok());

    drop(client_tx);
    srv_handle.await.unwrap().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn concurrent_dossier_draft_field_writes_preserve_both_updates() {
    let (dir, paths) = temp_workspace("concurrent_draft_writes");
    let fs = std::sync::Arc::new(M3WorkbenchFs::new_with_policy(
        paths.clone(),
        M3FsWritePolicy::DraftsAndLakeQuery,
    ));

    for round in 0..8 {
        let biz = format!("Three-sentence thesis round {round}");
        let premortem =
            serde_json::to_vec(&vec![format!("Risk {round}A"), format!("Risk {round}B")]).unwrap();
        let questions = serde_json::to_vec(&vec![format!("Question {round}")]).unwrap();

        let fs1 = std::sync::Arc::clone(&fs);
        let fs2 = std::sync::Arc::clone(&fs);
        let fs3 = std::sync::Arc::clone(&fs);
        let biz_bytes = biz.as_bytes().to_vec();

        let (r1, r2, r3) = tokio::join!(
            async move {
                let fid = Fid(900 + round * 3);
                fs1.walk(
                    Fid::ROOT,
                    fid,
                    &[
                        "dossiers".into(),
                        "AAPL".into(),
                        "draft".into(),
                        "three_sentence_business.txt".into(),
                    ],
                )
                .await
                .unwrap();
                fs1.open(fid, OpenMode::Write).await.unwrap();
                fs1.write(fid, 0, &biz_bytes).await.unwrap();
                fs1.clunk(fid).await.unwrap();
            },
            async move {
                let fid = Fid(901 + round * 3);
                fs2.walk(
                    Fid::ROOT,
                    fid,
                    &[
                        "dossiers".into(),
                        "AAPL".into(),
                        "draft".into(),
                        "premortem.json".into(),
                    ],
                )
                .await
                .unwrap();
                fs2.open(fid, OpenMode::Write).await.unwrap();
                fs2.write(fid, 0, &premortem).await.unwrap();
                fs2.clunk(fid).await.unwrap();
            },
            async move {
                let fid = Fid(902 + round * 3);
                fs3.walk(
                    Fid::ROOT,
                    fid,
                    &[
                        "dossiers".into(),
                        "AAPL".into(),
                        "draft".into(),
                        "open_questions.json".into(),
                    ],
                )
                .await
                .unwrap();
                fs3.open(fid, OpenMode::Write).await.unwrap();
                fs3.write(fid, 0, &questions).await.unwrap();
                fs3.clunk(fid).await.unwrap();
            },
        );
        let _ = (r1, r2, r3);

        let saved = store::load_dossier(&paths, "AAPL")
            .unwrap()
            .expect("dossier exists");
        assert_eq!(saved.three_sentence_business, biz);
        assert_eq!(
            saved.premortem,
            vec![format!("Risk {round}A"), format!("Risk {round}B")]
        );
        assert_eq!(saved.open_questions, vec![format!("Question {round}")]);
        assert_eq!(
            saved.human_judgment().my_stance.as_deref(),
            Some("Core compounder at <= 20x strict OE"),
            "human_judgment must remain verbatim across concurrent draft writes"
        );
    }

    let _ = std::fs::remove_dir_all(dir);
}

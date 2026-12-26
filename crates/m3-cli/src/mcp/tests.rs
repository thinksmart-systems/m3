use super::*;
use m3_core::{
    budget::{BudgetConfig, ThemeCluster, ThemesFile, save_budget_config, save_themes},
    industry::{
        IndustryProfile, IndustryStatus, save_industry,
        write_industry_primer_preserving_human_notes,
    },
    lake::{LakeDb, UniverseRow},
    lake_l1::{DocChunkRow, SignalEvidence, SignalInboxRow},
    latent::{
        LOCAL_EMBEDDING_DIM, LOCAL_EMBEDDING_MODEL, encode_embedding_json, local_embed, sha256_hex,
    },
    model::{
        Bucket, CompanyEntry, DataSource, DecisionJournal, Latticework, ValuationAssumptions,
        WarningFlag, WarningSeverity, WatchlistFile,
    },
    proactive::{
        BriefingPeriod, CircleBriefing, SignalTriageRecord, TriageQuote, TriageVerdict,
        WatchdogHitItem,
    },
};
use std::fs;
use std::io::Cursor;

fn temp_workspace_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "m3-mcp-{label}-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    fs::create_dir_all(dir.join("workbench/industries")).unwrap();
    dir
}

fn seed_synthetic_workspace(dir: &std::path::Path) -> WorkspacePaths {
    let paths = WorkspacePaths::from_root(dir.to_path_buf());
    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "MCO".into(),
                name: "Moody's Corporation".into(),
                bucket: Bucket::Core,
                source: DataSource::Manual,
                cik: Some("0001059556".into()),
                currency: "USD".into(),
                circle: "Credit Ratings & Analytics".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(20),
                    multiple_high: Decimal::from(24),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(8),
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

    let draft = m3_core::DossierDraftUpdate {
        ticker: m3_core::Ticker::parse("MCO").unwrap(),
        name: Some("Moody's Corporation".into()),
        updated_at: Some("2026-11-25T00:00:00Z".into()),
        draft_source: "agent_draft".into(),
        three_sentence_business: "Sells bond ratings and credit analytics.".into(),
        latticework: Latticework {
            microeconomics: "Toll-bridge oligopoly".into(),
            ecology: "Debt capital markets".into(),
            psychology_incentives: "Issuer-pays credential".into(),
            capital_allocation: "Buybacks and dividends".into(),
        },
        premortem: vec!["Regulatory unbundling of rating mandates".into()],
        open_questions: vec!["Private credit rating share shift?".into()],
    };
    m3_core::save_ai_draft(&paths, &draft).unwrap();
    let _ = m3_core::store::apply_feynman_sign_off(
        &paths,
        "MCO",
        "Keep human stance untouched".into(),
        vec!["Operating margin < 35%".into()],
        "2026-11-01".into(),
    )
    .unwrap();
    save_budget_config(&paths, &BudgetConfig::default()).unwrap();
    save_themes(
        &paths,
        &ThemesFile {
            schema_version: 1,
            updated_at_ms: 1_700_000_000_000,
            total_indexed_companies: 2,
            clusters: vec![ThemeCluster {
                theme_id: "toll-bridge".into(),
                title: "Ratings Toll Bridges".into(),
                archetype: "Toll Bridge".into(),
                sic_codes: vec![7320],
                keywords: vec!["ratings".into(), "credit".into()],
                summary: "Oligopoly toll bridges".into(),
                tickers: vec!["MCO".into(), "SPGI".into()],
                members: Vec::new(),
                avg_similarity: 0.92,
                median_roic_5y_pct: Some(Decimal::from(35)),
                strike_zone_count: 1,
                user_notes: "Human note preserved".into(),
            }],
        },
    )
    .unwrap();

    let profile = IndustryProfile {
        slug: "credit-ratings".into(),
        title: "Credit Ratings Oligopoly".into(),
        status: IndustryStatus::InsideCircle,
        sic_codes: vec![7320],
        keywords: vec!["ratings".into(), "royalty".into()],
        bound_tickers: vec!["MCO".into()],
        multiple_low: Some(Decimal::from(20)),
        multiple_high: Some(Decimal::from(25)),
        key_kpis: vec!["Debt issuance".into()],
        feynman_questions: vec!["Why dual ratings?".into()],
        feynman_checked: vec![true],
        human_notes: "Regulatory moat.".into(),
        created_at_ms: 1000,
        updated_at_ms: 2000,
        last_research_run_id: None,
    };
    save_industry(&paths, &profile).unwrap();
    write_industry_primer_preserving_human_notes(
        &paths,
        "credit-ratings",
        "# Credit Ratings\nToll-bridge economics.",
        Some("Human memo"),
    )
    .unwrap();

    let rows = vec![
        UniverseRow {
            ticker: "MCO".into(),
            cik: "0001059556".into(),
            name: "Moody's Corporation".into(),
            exchange: "NYSE".into(),
            sic: Some(7320),
            sic_description: Some("Consumer Credit Reporting".into()),
            is_financial: false,
            latest_filing_end: Some("2025-12-31".into()),
            years_of_data: 8,
            quality_score: Decimal::from(92),
            in_price_pool: true,
            in_watchlist: true,
            bucket_opt: Some(Bucket::Core),
            latest_price: Some(Decimal::from(400)),
            strike_price: Some(Decimal::from(420)),
            distance_to_strike_pct: Some(Decimal::new(-48, 1)),
            strict_fcf_yield_pct: Some(Decimal::new(35, 1)),
            roic_5y_avg_pct: Some(Decimal::from(35)),
            roic_5y_stddev_pct: Some(Decimal::new(15, 1)),
            gross_margin_5y_avg_pct: Some(Decimal::from(72)),
            gross_margin_5y_stddev_pct: Some(Decimal::new(9, 1)),
            share_change_3y_pct: Some(Decimal::from(-3)),
            sbc_to_ocf_pct: Some(Decimal::from(7)),
            net_debt_to_oe: Some(Decimal::new(18, 1)),
            strict_owner_earnings: Some(Decimal::from(2_500_000_000i64)),
            warnings_count: 1,
            warnings_json: serde_json::to_string(&vec![WarningFlag {
                code: "INFO".into(),
                severity: WarningSeverity::Info,
                title: "Note".into(),
                detail: "Synthetic".into(),
            }])
            .unwrap(),
            raw_sha256: Some("sha-mco".into()),
        },
        UniverseRow {
            ticker: "SPGI".into(),
            cik: "0000064040".into(),
            name: "S&P Global Inc.".into(),
            exchange: "NYSE".into(),
            sic: Some(7320),
            sic_description: Some("Consumer Credit Reporting".into()),
            is_financial: false,
            latest_filing_end: Some("2025-12-31".into()),
            years_of_data: 8,
            quality_score: Decimal::from(90),
            in_price_pool: true,
            in_watchlist: false,
            bucket_opt: None,
            latest_price: Some(Decimal::from(450)),
            strike_price: Some(Decimal::from(440)),
            distance_to_strike_pct: Some(Decimal::new(23, 1)),
            strict_fcf_yield_pct: Some(Decimal::new(32, 1)),
            roic_5y_avg_pct: Some(Decimal::from(30)),
            roic_5y_stddev_pct: Some(Decimal::new(18, 1)),
            gross_margin_5y_avg_pct: Some(Decimal::from(68)),
            gross_margin_5y_stddev_pct: Some(Decimal::new(11, 1)),
            share_change_3y_pct: Some(Decimal::from(-2)),
            sbc_to_ocf_pct: Some(Decimal::from(6)),
            net_debt_to_oe: Some(Decimal::new(20, 1)),
            strict_owner_earnings: Some(Decimal::from(4_000_000_000i64)),
            warnings_count: 0,
            warnings_json: "[]".into(),
            raw_sha256: Some("sha-spgi".into()),
        },
    ];

    let mut db = LakeDb::open(&paths).unwrap();
    db.replace_sec_lake_data(&[], &[], &[], &rows).unwrap();
    db.ensure_l1_schema(&paths).unwrap();

    let mco_text = "Moody's operates a credit ratings toll bridge with high switching costs.";
    let spgi_text =
        "S&P Global provides credit ratings benchmarks and index licensing toll bridges.";
    db.upsert_doc_chunks(&[
        DocChunkRow {
            chunk_id: "mco-1".into(),
            cik: "0001059556".into(),
            ticker: "MCO".into(),
            doc_type: "10-K".into(),
            source_id: "0001059556-26-000001".into(),
            period_end: Some("2025-12-31".into()),
            filing_date: Some("2026-02-15".into()),
            section: "item_1".into(),
            title: "Business".into(),
            content: mco_text.into(),
            content_sha256: sha256_hex(mco_text.as_bytes()),
            source_url: "https://www.sec.gov/Archives/edgar/data/1059556/000105955626000001".into(),
            embedding_model: LOCAL_EMBEDDING_MODEL.into(),
            embedding_dim: LOCAL_EMBEDDING_DIM,
            embedding_json: encode_embedding_json(&local_embed(mco_text)),
        },
        DocChunkRow {
            chunk_id: "spgi-1".into(),
            cik: "0000064040".into(),
            ticker: "SPGI".into(),
            doc_type: "10-K".into(),
            source_id: "0000064040-26-000001".into(),
            period_end: Some("2025-12-31".into()),
            filing_date: Some("2026-02-14".into()),
            section: "item_1".into(),
            title: "Business".into(),
            content: spgi_text.into(),
            content_sha256: sha256_hex(spgi_text.as_bytes()),
            source_url: "https://www.sec.gov/Archives/edgar/data/64040/000006404026000001".into(),
            embedding_model: LOCAL_EMBEDDING_MODEL.into(),
            embedding_dim: LOCAL_EMBEDDING_DIM,
            embedding_json: encode_embedding_json(&local_embed(spgi_text)),
        },
    ])
    .unwrap();

    db.upsert_signals(&[SignalInboxRow {
        signal_id: "sig-mco-strike".into(),
        kind: SignalKind::Strike,
        score: 0.88,
        primary_ticker: "MCO".into(),
        tickers: vec!["MCO".into(), "SPGI".into()],
        title: "MCO entered Strike Zone".into(),
        summary: "Strict FCF yield 3.5% with 35% 5Y ROIC".into(),
        evidence: vec![SignalEvidence {
            chunk_id: Some("mco-1".into()),
            ticker: "MCO".into(),
            doc_type: "10-K".into(),
            section: "item_1".into(),
            filing_date: Some("2026-02-15".into()),
            title: "Business".into(),
            quote: mco_text.into(),
            source_url: "https://www.sec.gov/Archives/edgar/data/1059556/000105955626000001".into(),
            similarity: 0.95,
        }],
        status: SignalStatus::Unread,
        event_id: None,
        created_at_ms: 1_700_000_000_000,
        updated_at_ms: 1_700_000_000_000,
    }])
    .unwrap();

    paths
}

fn call_tool(server: &mut McpServer, id: i64, name: &str, arguments: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments,
        }
    });
    server.handle_line(&req.to_string()).unwrap()
}

fn parse_tool_payload(resp: &Value) -> (bool, Value) {
    let result = &resp["result"];
    let is_error = result["isError"].as_bool().unwrap();
    let text = result["content"][0]["text"].as_str().unwrap();
    let payload: Value = serde_json::from_str(text).unwrap();
    (is_error, payload)
}

#[test]
fn mcp_initialize_ping_notification_and_tools_list() {
    let dir = temp_workspace_dir("init");
    let paths = seed_synthetic_workspace(&dir);
    let mut server = McpServer::with_workspace(paths.clone());

    let init_resp = server
        .handle_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test-client","version":"1.0"}}}"#,
        )
        .unwrap();
    assert_eq!(init_resp["jsonrpc"], "2.0");
    assert_eq!(init_resp["id"], 1);
    assert_eq!(init_resp["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "m3");
    assert!(
        init_resp["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("human_judgment")
    );

    let notif = server.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert!(notif.is_none());

    let ping_resp = server
        .handle_line(r#"{"jsonrpc":"2.0","id":"ping-1","method":"ping"}"#)
        .unwrap();
    assert_eq!(ping_resp["id"], "ping-1");
    assert_eq!(ping_resp["result"], json!({}));

    let list_resp = server
        .handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
        .unwrap();
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    let expected_read_only = [
        "m3_status",
        "m3_doctor",
        "m3_report",
        "m3_dossier",
        "m3_universe_status",
        "m3_universe_screen",
        "m3_universe_peers",
        "m3_universe_similar",
        "m3_inbox_list",
        "m3_industry_list",
        "m3_industry_show",
        "m3_budget_status",
        "m3_themes_list",
        "m3_storage_status",
        "m3_briefing_latest",
        "m3_briefing_list",
        "m3_triage_list",
        "m3_alan_status",
        "m3_alan_session_show",
        "m3_journal_list",
        "m3_memo_read",
        "m3_events_list",
        "m3_research_status",
        "m3_app_state",
        "m3_today",
        "m3_evidence_list",
        "m3_understanding_show",
        "m3_valuation_show",
        "m3_monitor_status",
        "m3_compare",
        "m3_app_snapshot",
        "m3_app_query",
    ];
    let expected_actions = [
        "m3_alan_test",
        "m3_alan_ask",
        "m3_alan_session_clear",
        "m3_watchlist_add",
        "m3_watchlist_remove",
        "m3_sync",
        "m3_inbox_triage",
        "m3_journal_record",
        "m3_falsification_update",
        "m3_research_run",
        "m3_briefing_run",
        "m3_triage_run",
        "m3_feynman_round",
        "m3_app_navigate",
        "m3_app_alan",
        "m3_app_action",
        "m3_app_screenshot",
        "m3_app_act",
    ];
    assert_eq!(
        tools.len(),
        expected_read_only.len() + expected_actions.len()
    );
    let actual_names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for name in expected_read_only {
        assert!(
            actual_names.contains(&name),
            "missing read-only tool {name}"
        );
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(tool["annotations"]["destructiveHint"], false);
    }
    for name in expected_actions {
        assert!(actual_names.contains(&name), "missing action tool {name}");
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["annotations"]["readOnlyHint"], false);
        assert_eq!(tool["annotations"]["destructiveHint"], false);
    }

    // `--read-only` mode filters `tools/list` to readOnlyHint=true and rejects non-read-only calls.
    let mut ro_server = McpServer::with_workspace(paths).with_read_only(true);
    let ro_list = ro_server
        .handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#)
        .unwrap();
    let ro_tools = ro_list["result"]["tools"].as_array().unwrap();
    assert_eq!(ro_tools.len(), expected_read_only.len());
    for tool in ro_tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
    }
    for blocked_name in [
        "m3_watchlist_add",
        "m3_watchlist_remove",
        "m3_alan_ask",
        "m3_app_navigate",
        "m3_app_act",
        "m3_journal_record",
    ] {
        let blocked = call_tool(&mut ro_server, 4, blocked_name, json!({}));
        assert_eq!(blocked["error"]["code"], JSONRPC_INVALID_PARAMS);
        assert!(
            blocked["error"]["message"]
                .as_str()
                .unwrap()
                .contains("--read-only")
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_tools_call_executes_all_read_only_tools_and_preserves_sovereignty() {
    let dir = temp_workspace_dir("tools");
    let paths = seed_synthetic_workspace(&dir);
    let dossier_before = fs::read_to_string(paths.dossier_path("MCO")).unwrap();
    let mut server = McpServer::with_workspace(paths.clone());

    let (err, status) = parse_tool_payload(&call_tool(&mut server, 1, "m3_status", json!({})));
    assert!(!err);
    assert_eq!(status["ok"], true);
    assert_eq!(status["data"]["companies"][0]["ticker"], "MCO");

    let (err, doctor) = parse_tool_payload(&call_tool(&mut server, 2, "m3_doctor", json!({})));
    assert!(!err);
    assert_eq!(doctor["ok"], true);
    assert_eq!(doctor["data"]["healthy"], true);

    let (err, report) = parse_tool_payload(&call_tool(
        &mut server,
        3,
        "m3_report",
        json!({"ticker": "MCO"}),
    ));
    assert!(!err);
    assert_eq!(report["ok"], true);
    assert_eq!(report["data"]["ticker"], "MCO");

    let (err, dossier) = parse_tool_payload(&call_tool(
        &mut server,
        4,
        "m3_dossier",
        json!({"ticker": "MCO"}),
    ));
    assert!(!err);
    assert_eq!(dossier["ok"], true);
    assert_eq!(
        dossier["data"]["human_judgment"]["my_stance"],
        "Keep human stance untouched"
    );

    let (err, u_status) =
        parse_tool_payload(&call_tool(&mut server, 5, "m3_universe_status", json!({})));
    assert!(!err);
    assert_eq!(u_status["data"]["total_companies"], 2);

    let (err, screen) = parse_tool_payload(&call_tool(
        &mut server,
        6,
        "m3_universe_screen",
        json!({"min_roic": 32, "sort": "roic", "limit": 10}),
    ));
    assert!(!err);
    assert_eq!(screen["data"]["count"], 1);
    assert_eq!(screen["data"]["rows"][0]["ticker"], "MCO");

    let (err, peers) = parse_tool_payload(&call_tool(
        &mut server,
        7,
        "m3_universe_peers",
        json!({"ticker": "MCO", "limit": 5}),
    ));
    assert!(!err);
    assert_eq!(peers["data"]["target"]["ticker"], "MCO");
    assert_eq!(peers["data"]["top_peers"][0]["ticker"], "SPGI");

    let (err, similar) = parse_tool_payload(&call_tool(
        &mut server,
        8,
        "m3_universe_similar",
        json!({"query": "credit ratings toll bridge", "min_roic": 20, "limit": 5}),
    ));
    assert!(!err);
    assert!(similar["data"]["count"].as_u64().unwrap() >= 1);

    let (err, inbox) = parse_tool_payload(&call_tool(
        &mut server,
        9,
        "m3_inbox_list",
        json!({"status": "unread", "kind": "strike", "limit": 10}),
    ));
    assert!(!err);
    assert_eq!(inbox["data"]["count"], 1);
    assert_eq!(inbox["data"]["signals"][0]["signal_id"], "sig-mco-strike");

    let (err, ind_list) =
        parse_tool_payload(&call_tool(&mut server, 10, "m3_industry_list", json!({})));
    assert!(!err);
    assert_eq!(ind_list["data"]["count"], 1);

    let (err, ind_show) = parse_tool_payload(&call_tool(
        &mut server,
        11,
        "m3_industry_show",
        json!({"slug": "credit-ratings"}),
    ));
    assert!(!err);
    assert_eq!(
        ind_show["data"]["profile"]["title"],
        "Credit Ratings Oligopoly"
    );

    let (err, budget) =
        parse_tool_payload(&call_tool(&mut server, 12, "m3_budget_status", json!({})));
    assert!(!err);
    assert_eq!(budget["ok"], true);

    let (err, themes) =
        parse_tool_payload(&call_tool(&mut server, 13, "m3_themes_list", json!({})));
    assert!(!err);
    assert_eq!(themes["data"]["clusters"][0]["theme_id"], "toll-bridge");

    let (err, storage_res) =
        parse_tool_payload(&call_tool(&mut server, 14, "m3_storage_status", json!({})));
    assert!(!err);
    assert_eq!(storage_res["ok"], true);

    // Domain error (missing ticker) returns isError: true without crashing the server.
    let (domain_err, missing_rep) = parse_tool_payload(&call_tool(
        &mut server,
        15,
        "m3_report",
        json!({"ticker": "ZZZZ"}),
    ));
    assert!(domain_err);
    assert_eq!(missing_rep["ok"], false);
    assert!(missing_rep["error"].as_str().unwrap().contains("ZZZZ"));

    // Verify human_judgment and personal_workbench files were never mutated or deleted.
    let dossier_after = fs::read_to_string(paths.dossier_path("MCO")).unwrap();
    assert_eq!(dossier_before, dossier_after);
    assert!(paths.watchlist_path().exists());
    assert!(paths.journal_path().exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_jsonrpc_errors_and_doctor_without_workspace() {
    let mut server = McpServer::without_workspace("synthetic missing workspace");

    // Parse error
    let parse_err = server.handle_line("{not json").unwrap();
    assert_eq!(parse_err["error"]["code"], JSONRPC_PARSE_ERROR);
    assert_eq!(parse_err["id"], Value::Null);

    // Invalid request (missing jsonrpc 2.0)
    let invalid_req = server
        .handle_line(r#"{"jsonrpc":"1.0","id":10,"method":"ping"}"#)
        .unwrap();
    assert_eq!(invalid_req["error"]["code"], JSONRPC_INVALID_REQUEST);
    assert_eq!(invalid_req["id"], 10);

    // Method not found
    let method_err = server
        .handle_line(r#"{"jsonrpc":"2.0","id":11,"method":"resources/list"}"#)
        .unwrap();
    assert_eq!(method_err["error"]["code"], JSONRPC_METHOD_NOT_FOUND);

    // Unknown tool -> JSON-RPC -32602
    let unknown_tool = call_tool(&mut server, 12, "m3_nonexistent", json!({}));
    assert_eq!(unknown_tool["error"]["code"], JSONRPC_INVALID_PARAMS);

    // Bad params (missing required ticker, wrong type, unknown arg, out of range)
    let missing_ticker = call_tool(&mut server, 13, "m3_report", json!({}));
    assert_eq!(missing_ticker["error"]["code"], JSONRPC_INVALID_PARAMS);

    let wrong_type = call_tool(&mut server, 14, "m3_report", json!({"ticker": 42}));
    assert_eq!(wrong_type["error"]["code"], JSONRPC_INVALID_PARAMS);

    let extra_arg = call_tool(&mut server, 15, "m3_status", json!({"bogus": true}));
    assert_eq!(extra_arg["error"]["code"], JSONRPC_INVALID_PARAMS);

    let bad_limit = call_tool(
        &mut server,
        16,
        "m3_universe_screen",
        json!({"limit": 99999}),
    );
    assert_eq!(bad_limit["error"]["code"], JSONRPC_INVALID_PARAMS);

    let bad_sort = call_tool(
        &mut server,
        17,
        "m3_universe_screen",
        json!({"sort": "magic"}),
    );
    assert_eq!(bad_sort["error"]["code"], JSONRPC_INVALID_PARAMS);

    // m3_doctor still succeeds without a workspace
    let (doc_err, doc_payload) =
        parse_tool_payload(&call_tool(&mut server, 18, "m3_doctor", json!({})));
    assert!(!doc_err);
    assert_eq!(doc_payload["ok"], true);
    assert_eq!(doc_payload["data"]["healthy"], false);

    // Workspace tool returns isError: true cleanly when workspace is unavailable
    let (ws_err, ws_payload) =
        parse_tool_payload(&call_tool(&mut server, 19, "m3_status", json!({})));
    assert!(ws_err);
    assert_eq!(ws_payload["ok"], false);
    assert!(
        ws_payload["error"]
            .as_str()
            .unwrap()
            .contains("synthetic missing workspace")
    );
}

#[test]
fn mcp_stdio_roundtrip_over_cursor_and_vec() {
    let dir = temp_workspace_dir("stdio");
    let paths = seed_synthetic_workspace(&dir);
    let mut server = McpServer::with_workspace(paths);

    let input = concat!(
        "\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"m3_status","arguments":{}}}"#,
        "\n"
    );

    let cursor = Cursor::new(input.as_bytes());
    let mut out = Vec::<u8>::new();
    server.serve_io(cursor, &mut out).unwrap();

    let text = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    // Notification produced no response, so 4 requests -> 4 response lines.
    assert_eq!(lines.len(), 4);

    let r1: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(r1["id"], 1);
    assert_eq!(r1["result"]["protocolVersion"], "2024-11-05");

    let r2: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(r2["id"], 2);
    assert_eq!(r2["result"], json!({}));

    let r3: Value = serde_json::from_str(lines[2]).unwrap();
    assert_eq!(r3["id"], 3);
    assert_eq!(r3["result"]["tools"].as_array().unwrap().len(), 50);

    let r4: Value = serde_json::from_str(lines[3]).unwrap();
    assert_eq!(r4["id"], 4);
    assert_eq!(r4["result"]["isError"], false);
    let status_body: Value =
        serde_json::from_str(r4["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(status_body["data"]["companies"][0]["ticker"], "MCO");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_proactive_tools_handle_empty_and_seeded_workspaces_read_only() {
    let dir = temp_workspace_dir("proactive-tools");
    let paths = WorkspacePaths::from_root(dir.clone());
    let mut empty_server = McpServer::with_workspace(paths.clone());

    // Workspace without m3.duckdb returns None / empty lists gracefully without crashing.
    let (err, pre_latest) = parse_tool_payload(&call_tool(
        &mut empty_server,
        100,
        "m3_briefing_latest",
        json!({"period": "daily"}),
    ));
    assert!(!err);
    assert_eq!(pre_latest["data"]["briefing"], Value::Null);

    let (err, pre_list) = parse_tool_payload(&call_tool(
        &mut empty_server,
        101,
        "m3_briefing_list",
        json!({}),
    ));
    assert!(!err);
    assert_eq!(pre_list["data"]["count"], 0);

    let (err, pre_triage) = parse_tool_payload(&call_tool(
        &mut empty_server,
        102,
        "m3_triage_list",
        json!({}),
    ));
    assert!(!err);
    assert_eq!(pre_triage["data"]["count"], 0);
    assert_eq!(pre_triage["data"]["daily_quota"], 10);
    assert!(!paths.lake_db_path().exists());

    let paths = seed_synthetic_workspace(&dir);
    let mut server = McpServer::with_workspace(paths.clone());

    // Seed proactive briefing & triage records using LakeDb wrappers.
    let now = store::now_ms();
    {
        let db = LakeDb::open(&paths).unwrap();
        db.upsert_signal_triage(&SignalTriageRecord {
            signal_id: "sig-mco-strike".into(),
            ticker: "MCO".into(),
            verdict: TriageVerdict::Material,
            inference: Default::default(),
            headline: "MIS issuance acceleration".into(),
            rationale: "Debt issuance rebounded cleanly.".into(),
            matched_metrics: vec!["Operating margin < 35%".into()],
            suggested_metrics: vec![],
            quotes: vec![TriageQuote {
                section: "item_7".into(),
                filing_date: Some("2026-02-15".into()),
                quote: "Corporate issuance grew 18% YoY.".into(),
                source_url: "https://www.sec.gov/mco".into(),
                ..Default::default()
            }],
            fallback_no_metrics_warning: false,
            model_used: "test-model".into(),
            tokens_used: 1200,
            cost_usd: Decimal::new(1, 2),
            created_at_ms: now,
        })
        .unwrap();

        db.upsert_circle_briefing(&CircleBriefing {
            briefing_id: "briefing-daily-2026-11-26".into(),
            period: BriefingPeriod::Daily,
            period_key: "2026-11-26".into(),
            generated_at_ms: now,
            lang: m3_core::UiLang::En,
            is_quiet: false,
            pending_verification_count: 0,
            headline: "Circle Daily Briefing · 1 Watchdog Hits".into(),
            executive_summary: Some("Watchdog flagged MIS issuance acceleration.".into()),
            summary_tokens_used: 300,
            summary_cost_usd: Decimal::new(2, 3),
            strike_radar: vec![],
            filing_deltas: vec![],
            watchdog_hits: vec![WatchdogHitItem {
                signal_id: "sig-mco-strike".into(),
                ticker: "MCO".into(),
                verdict: TriageVerdict::Material,
                inference: Default::default(),
                headline: "MIS issuance acceleration".into(),
                rationale: "Debt issuance rebounded cleanly.".into(),
                fallback_no_metrics_warning: false,
                quotes: vec![],
                created_at_ms: now,
            }],
        })
        .unwrap();
    }

    let (err, latest) = parse_tool_payload(&call_tool(
        &mut server,
        103,
        "m3_briefing_latest",
        json!({"period": "daily"}),
    ));
    assert!(!err);
    let briefing = &latest["data"]["briefing"];
    assert_eq!(briefing["briefing_id"], "briefing-daily-2026-11-26");
    assert_eq!(briefing["pending_verification_count"], 0);

    let (err, list) = parse_tool_payload(&call_tool(
        &mut server,
        104,
        "m3_briefing_list",
        json!({"period": "daily", "limit": 5}),
    ));
    assert!(!err);
    assert_eq!(list["data"]["count"], 1);

    let (err, triage) = parse_tool_payload(&call_tool(
        &mut server,
        105,
        "m3_triage_list",
        json!({"ticker": "mco", "verdict": "material", "limit": 10}),
    ));
    assert!(!err);
    assert_eq!(triage["data"]["count"], 1);
    assert_eq!(triage["data"]["triages_today"], 1);
    assert_eq!(triage["data"]["remaining_today"], 9);
    assert_eq!(triage["data"]["triages"][0]["signal_id"], "sig-mco-strike");

    // Invalid params yield JSON-RPC -32602.
    let bad_period = call_tool(
        &mut server,
        106,
        "m3_briefing_latest",
        json!({"period": "monthly"}),
    );
    assert_eq!(bad_period["error"]["code"], JSONRPC_INVALID_PARAMS);

    let bad_verdict = call_tool(
        &mut server,
        107,
        "m3_triage_list",
        json!({"verdict": "bogus"}),
    );
    assert_eq!(bad_verdict["error"]["code"], JSONRPC_INVALID_PARAMS);

    let bad_limit = call_tool(&mut server, 108, "m3_briefing_list", json!({"limit": 999}));
    assert_eq!(bad_limit["error"]["code"], JSONRPC_INVALID_PARAMS);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_full_capability_read_action_and_app_tools_work_and_preserve_sovereignty() {
    use m3_core::{
        alan_session::{
            AlanMessageRole, PersistedAlanMessage, PersistedAlanSession, save_alan_session,
        },
        app_control::{AppControlResponse, AppControlState},
        budget::BudgetConfig,
        lake_l1::LakeEventRow,
        lake_l2::{DEFAULT_STALE_RESEARCH_RUN_MS, ResearchRunRow, ResearchRunStatus},
        research,
    };

    let dir = temp_workspace_dir("full-capability");
    let paths = seed_synthetic_workspace(&dir);

    // Seed memo, Feynman history, Alan session, L1 event, and stale running research run.
    let memo_path = research::memo_path_for(&paths, "MCO");
    fs::create_dir_all(memo_path.parent().unwrap()).unwrap();
    fs::write(
        &memo_path,
        "# MCO Memo\n## Human Notes\nKeep my original human note.\n",
    )
    .unwrap();

    let scope = AlanScope::Company("MCO".into());
    let mut session = PersistedAlanSession::empty(&scope);
    session.messages.push(PersistedAlanMessage {
        id: "u-1".into(),
        role: AlanMessageRole::User,
        text: "Toll bridge check".into(),
        raw_text: "Toll bridge check".into(),
        created_at_ms: 1_700_000_000_000,
    });
    save_alan_session(&paths, &session).unwrap();

    let now = store::now_ms();
    {
        let db = LakeDb::open(&paths).unwrap();
        db.upsert_events(&[LakeEventRow {
            event_id: "ev-mco-10k".into(),
            source: "sec_edgar".into(),
            cik: Some("0001059556".into()),
            ticker: Some("MCO".into()),
            event_type: "sec_10k".into(),
            occurred_at_ms: now,
            filing_date: Some("2026-02-15".into()),
            title: "Moody's 10-K".into(),
            summary: "Annual report".into(),
            url: "https://www.sec.gov/mco10k".into(),
            metadata_json: "{}".into(),
            processed_mask: 0,
        }])
        .unwrap();
        db.insert_research_run(&ResearchRunRow {
            run_id: "run-stale-mcp".into(),
            ticker: "MCO".into(),
            trigger: "cli".into(),
            focus: None,
            model: "test-model".into(),
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: Decimal::ZERO,
            started_at_ms: now.saturating_sub(DEFAULT_STALE_RESEARCH_RUN_MS + 10_000),
            finished_at_ms: None,
            status: ResearchRunStatus::Running,
            error: None,
            memo_path: None,
            perspectives_json: "[]".into(),
            citations_json: "[]".into(),
        })
        .unwrap();
    }

    // Mock desktop app Unix control socket for m3_app_* tools (keep path < SUN_LEN on macOS).
    #[cfg(unix)]
    let sock_path = PathBuf::from(format!(
        "/tmp/m3-mcp-{}-{}.sock",
        std::process::id(),
        store::now_ms()
    ));
    #[cfg(unix)]
    let _ = fs::remove_file(&sock_path);
    #[cfg(unix)]
    let app_server_thread = {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let listener = UnixListener::bind(&sock_path).unwrap();
        std::thread::spawn(move || {
            for stream_res in listener.incoming().take(5) {
                let mut stream = stream_res.unwrap();
                let mut line = String::new();
                {
                    let mut reader = BufReader::new(&stream);
                    reader.read_line(&mut line).unwrap();
                }
                let req: AppControlRequest = serde_json::from_str(line.trim()).unwrap();
                let resp = match req {
                    AppControlRequest::GetState => AppControlResponse {
                        ok: true,
                        state: Some(AppControlState {
                            active_tab: "universe".into(),
                            selected_ticker: "MCO".into(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    AppControlRequest::Navigate { tab, ticker, .. } => AppControlResponse {
                        ok: true,
                        state: Some(AppControlState {
                            active_tab: tab.unwrap_or_default(),
                            selected_ticker: ticker.unwrap_or_default(),
                            company_open: true,
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    AppControlRequest::SetAlan {
                        mode, scope, pin, ..
                    } => AppControlResponse {
                        ok: true,
                        state: Some(AppControlState {
                            alan_stage_mode: mode.unwrap_or_default(),
                            alan_scope: scope.unwrap_or_default(),
                            alan_context_pinned: pin.unwrap_or(false),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    AppControlRequest::TriggerAction { action, .. } => AppControlResponse {
                        ok: true,
                        message: Some(format!("triggered {action}")),
                        ..Default::default()
                    },
                    AppControlRequest::Screenshot { output_path } => AppControlResponse {
                        ok: true,
                        screenshot_path: Some(output_path),
                        ..Default::default()
                    },
                    _ => AppControlResponse::default(),
                };
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                stream.write_all(out.as_bytes()).unwrap();
            }
        })
    };

    #[cfg(unix)]
    let mut server =
        McpServer::with_workspace(paths.clone()).with_app_control_socket(sock_path.clone());
    #[cfg(not(unix))]
    let mut server = McpServer::with_workspace(paths.clone());

    // New read-only tools.
    let (err, alan_status) =
        parse_tool_payload(&call_tool(&mut server, 200, "m3_alan_status", json!({})));
    assert!(!err);
    assert_eq!(alan_status["ok"], true);

    let (err, session_show) = parse_tool_payload(&call_tool(
        &mut server,
        201,
        "m3_alan_session_show",
        json!({"scope": "company:mco"}),
    ));
    assert!(!err);
    assert_eq!(session_show["data"]["message_count"], 1);

    let (err, journal_list) =
        parse_tool_payload(&call_tool(&mut server, 202, "m3_journal_list", json!({})));
    assert!(!err);
    assert_eq!(journal_list["data"]["cash_balance"], "100000");

    let (err, memo) = parse_tool_payload(&call_tool(
        &mut server,
        203,
        "m3_memo_read",
        json!({"ticker": "mco"}),
    ));
    assert!(!err);
    assert_eq!(memo["data"]["memo_exists"], true);
    assert!(
        memo["data"]["memo_markdown"]
            .as_str()
            .unwrap()
            .contains("## Human Notes")
    );

    let (err, events) = parse_tool_payload(&call_tool(
        &mut server,
        204,
        "m3_events_list",
        json!({"ticker": "mco", "event_type": "sec_10k", "limit": 10}),
    ));
    assert!(!err);
    assert_eq!(events["data"]["count"], 1);

    let (err, r_status) = parse_tool_payload(&call_tool(
        &mut server,
        205,
        "m3_research_status",
        json!({"ticker": "MCO", "limit": 10}),
    ));
    assert!(!err);
    assert_eq!(r_status["data"]["reclaimed_stale_runs"], 1);
    assert_eq!(r_status["data"]["runs"][0]["status"], "failed");

    // Action tools.
    let (err, session_clear) = parse_tool_payload(&call_tool(
        &mut server,
        206,
        "m3_alan_session_clear",
        json!({"scope": "company:MCO"}),
    ));
    assert!(!err);
    assert_eq!(session_clear["data"]["cleared"], true);

    let (err, wl_add) = parse_tool_payload(&call_tool(
        &mut server,
        207,
        "m3_watchlist_add",
        json!({"ticker": "CSU.TO", "bucket": "watch", "name": "Constellation Software Inc.", "circle": "Vertical Market Software"}),
    ));
    assert!(!err);
    assert_eq!(wl_add["data"]["ticker"], "CSU.TO");
    assert_eq!(wl_add["data"]["bucket"], "watch");

    let (err, inbox_tr) = parse_tool_payload(&call_tool(
        &mut server,
        208,
        "m3_inbox_triage",
        json!({"signal_id": "sig-mco-strike", "status": "watch"}),
    ));
    assert!(!err);
    assert_eq!(inbox_tr["data"]["signal"]["status"], "watch");

    let (err, journal_rec) = parse_tool_payload(&call_tool(
        &mut server,
        209,
        "m3_journal_record",
        json!({"ticker": "MCO", "action": "wait", "note": "Wait for 20x OE"}),
    ));
    assert!(!err);
    assert_eq!(journal_rec["data"]["ticker"], "MCO");
    assert_eq!(journal_rec["data"]["action"], "WAIT");

    // `m3_falsification_update` preserves `feynman_checked_at` and `my_stance`.
    let (err, fals_add) = parse_tool_payload(&call_tool(
        &mut server,
        210,
        "m3_falsification_update",
        json!({"ticker": "MCO", "action": "add", "metric": "MIS margin < 50%"}),
    ));
    assert!(!err);
    assert_eq!(fals_add["data"]["count"], 2);
    let reloaded_dossier = store::load_dossier(&paths, "MCO").unwrap().unwrap();
    assert_eq!(
        reloaded_dossier
            .human_judgment()
            .feynman_checked_at
            .as_deref(),
        Some("2026-11-01")
    );
    assert_eq!(
        reloaded_dossier.human_judgment().my_stance.as_deref(),
        Some("Keep human stance untouched")
    );

    // `m3_briefing_run --no-llm` & `m3_triage_run --dry-run`.
    let (err, brief_run) = parse_tool_payload(&call_tool(
        &mut server,
        211,
        "m3_briefing_run",
        json!({"period": "daily", "no_llm": true}),
    ));
    assert!(!err);
    assert_eq!(brief_run["data"]["source"], "generated");

    let (err, triage_run) = parse_tool_payload(&call_tool(
        &mut server,
        212,
        "m3_triage_run",
        json!({"limit": 5, "dry_run": true}),
    ));
    assert!(!err);
    assert_eq!(triage_run["data"]["dry_run"], true);

    // `m3_research_run` respects budget gate cleanly.
    save_budget_config(
        &paths,
        &BudgetConfig {
            monthly_budget_usd: Decimal::ZERO,
            ..BudgetConfig::default()
        },
    )
    .unwrap();
    let (blocked_err, blocked_run) = parse_tool_payload(&call_tool(
        &mut server,
        213,
        "m3_research_run",
        json!({"ticker": "MCO", "focus": "moat"}),
    ));
    assert!(blocked_err);
    assert_eq!(blocked_run["data"]["status"], "blocked_budget");

    // Desktop app IPC tools over isolated socket.
    #[cfg(unix)]
    {
        let (err, app_state) =
            parse_tool_payload(&call_tool(&mut server, 214, "m3_app_state", json!({})));
        assert!(!err);
        assert_eq!(app_state["data"]["state"]["active_tab"], "universe");

        let (err, app_nav) = parse_tool_payload(&call_tool(
            &mut server,
            215,
            "m3_app_navigate",
            json!({"tab": "baskets", "ticker": "mco"}),
        ));
        assert!(!err);
        assert_eq!(app_nav["data"]["state"]["selected_ticker"], "MCO");

        let (err, app_alan) = parse_tool_payload(&call_tool(
            &mut server,
            216,
            "m3_app_alan",
            json!({"mode": "split", "scope": "company:mco", "pin": true}),
        ));
        assert!(!err);
        assert_eq!(app_alan["data"]["state"]["alan_stage_mode"], "split");
        assert_eq!(app_alan["data"]["state"]["alan_scope"], "company:MCO");

        let (err, app_act) = parse_tool_payload(&call_tool(
            &mut server,
            217,
            "m3_app_action",
            json!({"action": "toggle_sidebar"}),
        ));
        assert!(!err);
        assert_eq!(app_act["data"]["message"], "triggered toggle_sidebar");

        let (err, app_shot) = parse_tool_payload(&call_tool(
            &mut server,
            218,
            "m3_app_screenshot",
            json!({"output_path": "/tmp/m3-mcp-shot.png"}),
        ));
        assert!(!err);
        assert_eq!(app_shot["data"]["screenshot_path"], "/tmp/m3-mcp-shot.png");

        app_server_thread.join().unwrap();
    }

    // Invalid params checks on new tools.
    assert_eq!(
        call_tool(
            &mut server,
            219,
            "m3_feynman_round",
            json!({"scope": "portfolio", "round": 1, "answer": "hi"})
        )["error"]["code"],
        JSONRPC_INVALID_PARAMS
    );
    assert_eq!(
        call_tool(
            &mut server,
            220,
            "m3_alan_ask",
            json!({"scope": "bogus", "question": "hi"})
        )["error"]["code"],
        JSONRPC_INVALID_PARAMS
    );
    assert_eq!(
        call_tool(&mut server, 221, "m3_app_navigate", json!({}))["error"]["code"],
        JSONRPC_INVALID_PARAMS
    );
    assert_eq!(
        call_tool(
            &mut server,
            222,
            "m3_falsification_update",
            json!({"ticker": "MCO", "action": "add", "metric": "x", "index": 0})
        )["error"]["code"],
        JSONRPC_INVALID_PARAMS
    );

    #[cfg(unix)]
    let _ = fs::remove_file(&sock_path);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_watchlist_add_core_and_journal_paper_buy_cannot_bypass_feynman_gate() {
    let dir = temp_workspace_dir("mcp_feynman_gate");
    let paths = seed_synthetic_workspace(&dir);
    let mut server = McpServer::from_env(Some(dir.clone())).unwrap();

    // Unverified ticker cannot enter `core` via MCP.
    let (is_err, core_payload) = parse_tool_payload(&call_tool(
        &mut server,
        301,
        "m3_watchlist_add",
        json!({"ticker": "CSU.TO", "bucket": "core", "name": "Constellation Software"}),
    ));
    assert!(is_err);
    assert_eq!(core_payload["ok"], false);
    assert_eq!(core_payload["error_code"], store::FEYNMAN_GATE_ERROR_CODE);
    assert!(core_payload["remediation"].as_str().is_some());

    // MCP rejects any attempt to pass an override parameter.
    assert_eq!(
        call_tool(
            &mut server,
            302,
            "m3_watchlist_add",
            json!({"ticker": "CSU.TO", "bucket": "core", "allow_unverified_feynman": true})
        )["error"]["code"],
        JSONRPC_INVALID_PARAMS
    );

    // Unverified ticker cannot record `paper_buy` via MCP.
    let (is_err, buy_payload) = parse_tool_payload(&call_tool(
        &mut server,
        303,
        "m3_journal_record",
        json!({"ticker": "CSU.TO", "action": "paper_buy", "shares": 5, "note": "Unverified buy"}),
    ));
    assert!(is_err);
    assert_eq!(buy_payload["ok"], false);
    assert_eq!(buy_payload["error_code"], store::FEYNMAN_GATE_ERROR_CODE);
    assert!(buy_payload["remediation"].as_str().is_some());

    assert_eq!(
        call_tool(
            &mut server,
            304,
            "m3_journal_record",
            json!({"ticker": "CSU.TO", "action": "paper_buy", "note": "Bypass", "allow_unverified_feynman": true})
        )["error"]["code"],
        JSONRPC_INVALID_PARAMS
    );

    // Verified ticker (MCO in seed workspace has feynman_checked_at + pending_human_review=false) succeeds.
    let (is_err, verified_core) = parse_tool_payload(&call_tool(
        &mut server,
        305,
        "m3_watchlist_add",
        json!({"ticker": "MCO", "bucket": "core"}),
    ));
    assert!(!is_err);
    assert_eq!(verified_core["data"]["bucket"], "core");

    let (is_err, verified_buy) = parse_tool_payload(&call_tool(
        &mut server,
        306,
        "m3_journal_record",
        json!({"ticker": "MCO", "action": "paper_buy", "shares": 2, "note": "Verified buy"}),
    ));
    assert!(!is_err);
    assert_eq!(verified_buy["data"]["action"], "PAPER_BUY");

    // Verify unverified CSU.TO was never written to watchlist or journal.
    let wl = store::load_watchlist(&paths).unwrap();
    assert!(!wl.companies.iter().any(|c| c.ticker == "CSU.TO"));
    let journal = store::load_journal(&paths).unwrap();
    assert!(!journal.entries.iter().any(|e| e.ticker == "CSU.TO"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_report_projections_and_structured_error_codes_work() {
    let dir = temp_workspace_dir("mcp_report_projections");
    let paths = seed_synthetic_workspace(&dir);
    let mut server = McpServer::from_env(Some(dir.clone())).unwrap();

    // 1. Missing ticker returns structured TICKER_NOT_IN_WATCHLIST + remediation.
    let (is_err, missing) = parse_tool_payload(&call_tool(
        &mut server,
        401,
        "m3_report",
        json!({"ticker": "NOPE"}),
    ));
    assert!(is_err);
    assert_eq!(missing["ok"], false);
    assert_eq!(missing["error_code"], "TICKER_NOT_IN_WATCHLIST");
    assert!(missing["remediation"].as_str().is_some());

    // 2. `--summary` returns compact summary object without annual_rows/provenance_summary.
    let (is_err, summary) = parse_tool_payload(&call_tool(
        &mut server,
        402,
        "m3_report",
        json!({"ticker": "MCO", "summary": true}),
    ));
    assert!(!is_err);
    assert_eq!(summary["data"]["ticker"], "MCO");
    assert!(summary["data"].get("annual_rows").is_none());
    assert!(summary["data"].get("provenance_summary").is_none());
    assert!(summary["data"].get("warnings_count").is_some());

    // 3. `years` + `no_provenance` trims annual rows and clears provenance_summary.
    let (is_err, trimmed) = parse_tool_payload(&call_tool(
        &mut server,
        403,
        "m3_report",
        json!({"ticker": "MCO", "years": 1, "no_provenance": true}),
    ));
    assert!(!is_err);
    assert!(
        trimmed["data"]["annual_rows"]
            .as_array()
            .is_some_and(|rows| rows.len() <= 1)
    );
    assert_eq!(
        trimmed["data"]["provenance_summary"]
            .as_array()
            .map(Vec::len),
        Some(0)
    );

    // 4. CLI `m3 report MCO --summary` matches MCP summary contract and rounds derived ratios.
    let cli_summary =
        crate::run(&paths, &["report".into(), "MCO".into(), "--summary".into()]).unwrap();
    assert_eq!(cli_summary["ok"], true);
    assert_eq!(cli_summary["data"]["ticker"], "MCO");
    assert!(cli_summary["data"].get("annual_rows").is_none());
    for field in [
        "roic_5y_avg_pct",
        "gross_margin_5y_avg_pct",
        "net_debt_to_owner_earnings",
    ] {
        if let Some(val) = cli_summary["data"][field].as_str()
            && let Some((_, frac)) = val.split_once('.')
        {
            assert!(frac.len() <= 4, "{field} not rounded to <=4dp: {val}");
        }
    }

    // 5. P0-P8 read-only MCP tools & m3_watchlist_remove execute cleanly.
    let (is_err, today) = parse_tool_payload(&call_tool(&mut server, 404, "m3_today", json!({})));
    assert!(!is_err, "m3_today failed: {today}");
    let (is_err, ev) = parse_tool_payload(&call_tool(
        &mut server,
        405,
        "m3_evidence_list",
        json!({"ticker": "MCO"}),
    ));
    assert!(!is_err, "m3_evidence_list failed: {ev}");
    let (is_err, und) = parse_tool_payload(&call_tool(
        &mut server,
        406,
        "m3_understanding_show",
        json!({"ticker": "MCO"}),
    ));
    assert!(!is_err, "m3_understanding_show failed: {und}");
    let (is_err, mon) = parse_tool_payload(&call_tool(
        &mut server,
        407,
        "m3_monitor_status",
        json!({"ticker": "MCO"}),
    ));
    assert!(!is_err, "m3_monitor_status failed: {mon}");
    assert_eq!(mon["data"]["evaluation_state"], "unevaluated");
    assert_eq!(mon["data"]["latest_report"], Value::Null);
    let (is_err, rem) = parse_tool_payload(&call_tool(
        &mut server,
        408,
        "m3_watchlist_remove",
        json!({"ticker": "MCO"}),
    ));
    assert!(!is_err, "m3_watchlist_remove failed: {rem}");
    assert_eq!(rem["data"]["removed"], true);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_tool_count_parity_across_catalog_and_docs() {
    let all = tool_definitions();
    let ro = read_only_tool_definitions();
    let action_count = all.len() - ro.len();
    assert_eq!(all.len(), 50, "expected 50 total MCP tools");
    assert_eq!(ro.len(), 32, "expected 32 read-only MCP tools");
    assert_eq!(action_count, 18, "expected 18 action MCP tools");

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    for (rel, needle) in [
        ("README.md", "50-Tool MCP"),
        (
            "docs/mcp-server.md",
            "**50 tools** (**32 read-only** + **18",
        ),
        (
            "skills/m3/SKILL.md",
            "Complete MCP Tool Catalog (`50` Tools)",
        ),
        ("docs/agent-interface.md", "**50** 个工具（32 个只读 + 18"),
    ] {
        let body = fs::read_to_string(repo_root.join(rel)).unwrap();
        assert!(
            body.contains(needle),
            "{rel} drifted from MCP catalog count (missing `{needle}`)"
        );
    }
}

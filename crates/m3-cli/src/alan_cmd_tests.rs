use super::*;
use m3_core::model::{Bucket, CompanyEntry, DataSource, ValuationAssumptions, WatchlistFile};
use rust_decimal::Decimal;

#[test]
fn cli_memo_read_watchlist_remove_and_start_flag_validation_work() {
    let dir = std::env::temp_dir().join(format!(
        "m3-cli-parity-test-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "CSU.TO".into(),
                name: "Constellation Software".into(),
                bucket: Bucket::Watch,
                source: DataSource::Manual,
                cik: None,
                currency: "CAD".into(),
                circle: "VMS".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(18),
                    multiple_high: Decimal::from(22),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(8),
                    strike_price_override: None,
                },
            }],
        },
    )
    .unwrap();

    let memos_dir = paths.workbench_dir.join("memos");
    std::fs::create_dir_all(&memos_dir).unwrap();
    std::fs::write(
        memos_dir.join("CSU.TO.md"),
        "# CSU.TO\n\n## Human Notes\nDecentralized VMS acquirer.\n",
    )
    .unwrap();

    let memo = crate::run(&paths, &["memo".into(), "read".into(), "CSU.TO".into()]).unwrap();
    assert_eq!(memo["ok"], true);
    assert_eq!(memo["data"]["memo_exists"], true);
    assert!(
        memo["data"]["memo_markdown"]
            .as_str()
            .is_some_and(|c| c.contains("Decentralized VMS"))
    );

    let removed = crate::run(
        &paths,
        &["watchlist".into(), "remove".into(), "CSU.TO".into()],
    )
    .unwrap();
    assert_eq!(removed["ok"], true);
    assert_eq!(removed["data"]["removed"], true);
    assert!(store::load_watchlist(&paths).unwrap().companies.is_empty());

    let start_err = crate::run(&paths, &["start".into(), "--bogus".into()]).unwrap_err();
    assert!(start_err.to_string().contains("--background"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn cli_and_mcp_nsh_agent_typed_roundtrip_against_real_registry_server() {
    use nsh_ui_agent::ipc::{DispatchOptions, IpcServer, IpcServerOptions, dispatch_request_with};
    use nsh_ui_agent::{
        AgentActionRequest, AgentItem, AgentRegistry, AgentScopeMeta, AllowDecision,
        ComponentDescriptor,
    };
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    let sock = std::env::temp_dir().join(format!(
        "m3-cli-nsh-agent-{}-{}.sock",
        std::process::id(),
        store::now_ms()
    ));
    let _ = std::fs::remove_file(&sock);

    let registry = AgentRegistry::new();
    let active_tab = Arc::new(Mutex::new("inbox".to_owned()));
    let tab_for_state = Arc::clone(&active_tab);
    let tab_for_action = Arc::clone(&active_tab);
    let _tabs_guard = registry.register(
        ComponentDescriptor::new("tabs")
            .id("m3.workspace.tabs")
            .label("Workspace Tabs")
            .scope(AgentScopeMeta {
                section: Some("Workspace".to_owned()),
                ..AgentScopeMeta::default()
            })
            .items(vec![
                AgentItem::new("inbox", "Inbox"),
                AgentItem::new("universe", "Universe Radar"),
            ])
            .state_fn(move || {
                let mut map = BTreeMap::new();
                let cur = tab_for_state.lock().unwrap().clone();
                map.insert("value".to_owned(), json!(cur));
                map
            })
            .action("select", move |args| {
                let Some(next) = args.first().and_then(serde_json::Value::as_str) else {
                    return nsh_ui_agent::ActionOutcome::Error("missing tab value".into());
                };
                *tab_for_action.lock().unwrap() = next.to_owned();
                nsh_ui_agent::ActionOutcome::Ok
            }),
    );

    let circle_tier = Arc::new(Mutex::new("watch".to_owned()));
    let tier_for_state = Arc::clone(&circle_tier);
    let tier_for_action = Arc::clone(&circle_tier);
    let _tier_guard = registry.register(
        ComponentDescriptor::new("select")
            .id("m3.governance.circle_tier")
            .label("Move Company Circle Tier")
            .scope(AgentScopeMeta {
                section: Some("Governance".to_owned()),
                ..AgentScopeMeta::default()
            })
            .confirm("Confirm moving company circle tier")
            .state_fn(move || {
                let mut map = BTreeMap::new();
                let cur = tier_for_state.lock().unwrap().clone();
                map.insert("value".to_owned(), json!(cur));
                map
            })
            .action("setValue", move |args| {
                let Some(next) = args.first().and_then(serde_json::Value::as_str) else {
                    return nsh_ui_agent::ActionOutcome::Error("missing tier value".into());
                };
                *tier_for_action.lock().unwrap() = next.to_owned();
                nsh_ui_agent::ActionOutcome::Ok
            }),
    );

    let reg_for_server = registry.clone();
    let server = IpcServer::bind_with(
        &sock,
        IpcServerOptions::dispatched(move |req| {
            let policy = |action_req: &AgentActionRequest| {
                if action_req.confirm.is_some() {
                    AllowDecision::RequireConfirmation
                } else {
                    AllowDecision::Allow
                }
            };
            dispatch_request_with(
                &reg_for_server,
                &req,
                DispatchOptions::new().with_allow_decision(&policy),
            )
        }),
    )
    .unwrap();

    // 1. Typed snapshot roundtrip
    let snap = execute_app_snapshot_at(Some(&sock), &AgentSnapshotOptions::default(), 5).unwrap();
    assert_eq!(snap["ok"], true);
    let snap_res: SnapshotResult = serde_json::from_value(snap["data"].clone()).unwrap();
    assert_eq!(snap_res.components.len(), 2);

    // 2. Typed query roundtrip using canonical `component` filter (not drifted `role`)
    let query = execute_app_query_at(
        Some(&sock),
        &AgentQueryOptions {
            within: Some("Workspace Tabs".to_owned()),
            text: Some("radar".to_owned()),
            component: Some("tabs".to_owned()),
            section: Some("Workspace".to_owned()),
            ..AgentQueryOptions::default()
        },
        5,
    )
    .unwrap();
    assert_eq!(query["ok"], true);
    let query_res: AgentQueryResult = serde_json::from_value(query["data"].clone()).unwrap();
    assert_eq!(query_res.components.len(), 1);
    assert_eq!(
        query_res.components[0].label.as_deref(),
        Some("Workspace Tabs")
    );
    assert_eq!(
        query_res
            .items
            .as_ref()
            .and_then(|items| items.first())
            .map(|i| i.value.as_str()),
        Some("universe")
    );

    // 3. Typed act roundtrip mutating real control state
    let act = execute_app_act_at(
        Some(&sock),
        &ActParams {
            steps: vec![AgentStep::new("Workspace Tabs", "select").with_arg(json!("universe"))],
            continue_on_error: false,
        },
        5,
    )
    .unwrap();
    assert_eq!(act["ok"], true);
    let act_res: ActResult = serde_json::from_value(act["data"].clone()).unwrap();
    assert!(act_res.ok);
    assert_eq!(active_tab.lock().unwrap().as_str(), "universe");

    // 4. Two-phase confirmToken gate returns typed `confirmation-required` + detail, then succeeds
    let gated = execute_app_act_at(
        Some(&sock),
        &ActParams {
            steps: vec![
                AgentStep::new("Move Company Circle Tier", "setValue").with_arg(json!("core")),
            ],
            continue_on_error: false,
        },
        5,
    )
    .unwrap();
    assert_eq!(gated["ok"], false);
    assert_eq!(gated["error_code"], "confirmation-required");
    let minted_tok = gated["data"]["results"][0]["confirmToken"]
        .as_str()
        .expect("minted confirmToken")
        .to_owned();

    let confirmed = execute_app_act_at(
        Some(&sock),
        &ActParams {
            steps: vec![
                AgentStep::new("Move Company Circle Tier", "setValue")
                    .with_arg(json!("core"))
                    .with_confirm_token(minted_tok),
            ],
            continue_on_error: false,
        },
        5,
    )
    .unwrap();
    assert_eq!(confirmed["ok"], true);
    assert_eq!(circle_tier.lock().unwrap().as_str(), "core");

    // 5. MCP surface roundtrip (`m3_app_snapshot`, `m3_app_query` with `component` & `role` alias, `m3_app_act`)
    let mut mcp =
        crate::mcp::McpServer::without_workspace("unused").with_app_control_socket(sock.clone());
    let mcp_query_resp = mcp
        .handle_line(
            &json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "m3_app_query",
                    "arguments": { "role": "tabs", "section": "Workspace" }
                }
            })
            .to_string(),
        )
        .unwrap();
    let mcp_query_payload: serde_json::Value = serde_json::from_str(
        mcp_query_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(mcp_query_payload["ok"], true);
    assert_eq!(
        mcp_query_payload["data"]["components"][0]["label"],
        "Workspace Tabs"
    );

    let mcp_act_resp = mcp
        .handle_line(
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "m3_app_act",
                    "arguments": {
                        "ref": "Workspace Tabs",
                        "action": "select",
                        "args": ["inbox"]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
    let mcp_act_payload: serde_json::Value = serde_json::from_str(
        mcp_act_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(mcp_act_payload["ok"], true);
    assert_eq!(active_tab.lock().unwrap().as_str(), "inbox");

    // 6. Protocol error on unknown method surfaces typed `IpcError`
    let err = call_nsh_agent_at(Some(&sock), "unknown_method", json!({}), 5).unwrap_err();
    assert!(err.to_string().contains("unknown_method"));

    server.shutdown();
    let _ = std::fs::remove_file(&sock);
}

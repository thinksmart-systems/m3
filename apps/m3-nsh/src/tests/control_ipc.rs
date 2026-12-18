use super::*;

#[test]
fn control_ipc_dispatch_handles_ping_state_navigate_set_alan_and_actions() {
    use crate::control_ipc::dispatch_app_control_request;
    use m3_core::app_control::AppControlRequest;

    let root = temp_workspace("control_ipc_dispatch");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            // Ping & GetState
            let ping = dispatch_app_control_request(store, AppControlRequest::Ping);
            assert!(ping.ok);
            assert_eq!(ping.message.as_deref(), Some("pong"));
            let ping_state = ping.state.expect("ping state");
            assert_eq!(ping_state.active_tab, "inbox");
            assert_eq!(ping_state.alan_stage_mode, "closed");

            let state_resp = dispatch_app_control_request(store, AppControlRequest::GetState);
            assert!(state_resp.ok);
            assert!(state_resp.message.is_none());
            assert_eq!(
                state_resp.state.expect("get_state").alan_scope,
                "briefing:latest"
            );

            // Navigate: switch tab, open company overlay, close company overlay, select industry
            let nav_uni = dispatch_app_control_request(
                store,
                AppControlRequest::Navigate {
                    tab: Some("universe".to_owned()),
                    ticker: None,
                    industry: None,
                },
            );
            assert!(nav_uni.ok);
            let st = nav_uni.state.expect("nav universe state");
            assert_eq!(st.active_tab, "universe");
            assert!(!st.company_open);

            let nav_company = dispatch_app_control_request(
                store,
                AppControlRequest::Navigate {
                    tab: Some("baskets".to_owned()),
                    ticker: Some("aapl".to_owned()),
                    industry: None,
                },
            );
            assert!(nav_company.ok);
            let st = nav_company.state.expect("nav company state");
            assert_eq!(st.active_tab, "baskets");
            assert!(st.company_open);
            assert_eq!(st.selected_ticker, "AAPL");

            let nav_close_company = dispatch_app_control_request(
                store,
                AppControlRequest::Navigate {
                    tab: None,
                    ticker: Some(String::new()),
                    industry: None,
                },
            );
            assert!(nav_close_company.ok);
            assert!(!nav_close_company.state.expect("closed").company_open);

            let nav_ind = dispatch_app_control_request(
                store,
                AppControlRequest::Navigate {
                    tab: None,
                    ticker: None,
                    industry: Some("specialty-pharma".to_owned()),
                },
            );
            assert!(nav_ind.ok);
            let st = nav_ind.state.expect("nav industry state");
            assert_eq!(st.active_tab, "industry");
            assert_eq!(
                st.selected_industry_slug.as_deref(),
                Some("specialty-pharma")
            );
            assert_eq!(st.alan_scope, "industry:specialty-pharma");

            let nav_settings = dispatch_app_control_request(
                store,
                AppControlRequest::Navigate {
                    tab: Some("settings".to_owned()),
                    ticker: None,
                    industry: None,
                },
            );
            assert!(nav_settings.ok);
            assert_eq!(nav_settings.state.expect("settings").active_tab, "settings");

            let nav_bad = dispatch_app_control_request(
                store,
                AppControlRequest::Navigate {
                    tab: Some("unknown_tab".to_owned()),
                    ticker: None,
                    industry: None,
                },
            );
            assert!(!nav_bad.ok);
            assert!(nav_bad.error.is_some());

            // SetAlan: split, pin, scope, anchor, prompt -> immersive + feynman -> closed
            let alan_split = dispatch_app_control_request(
                store,
                AppControlRequest::SetAlan {
                    mode: Some("split".to_owned()),
                    tab: Some("interrogate".to_owned()),
                    scope: Some("company:cost".to_owned()),
                    pin: Some(true),
                    anchor_label: Some("ROIC".to_owned()),
                    prompt: Some("Inspect Costco moat".to_owned()),
                    submit: false,
                },
            );
            assert!(alan_split.ok);
            let st = alan_split.state.expect("alan split state");
            assert_eq!(st.alan_stage_mode, "split");
            assert_eq!(st.alan_canvas_tab, "interrogate");
            assert_eq!(st.alan_scope, "company:COST");
            assert!(st.alan_context_pinned);
            assert_eq!(
                store.alan_anchor_label.get_untracked().as_deref(),
                Some("ROIC")
            );
            assert_eq!(
                store.agent_input_draft.get_untracked(),
                "Inspect Costco moat"
            );

            let alan_imm = dispatch_app_control_request(
                store,
                AppControlRequest::SetAlan {
                    mode: Some("immersive".to_owned()),
                    tab: Some("feynman".to_owned()),
                    scope: None,
                    pin: None,
                    anchor_label: None,
                    prompt: None,
                    submit: false,
                },
            );
            assert!(alan_imm.ok);
            let st = alan_imm.state.expect("alan immersive state");
            assert_eq!(st.alan_stage_mode, "immersive");
            assert_eq!(st.alan_canvas_tab, "feynman");
            assert_eq!(st.alan_scope, "company:COST");
            assert!(store.feynman_mode_active.get_untracked());

            let alan_closed = dispatch_app_control_request(
                store,
                AppControlRequest::SetAlan {
                    mode: Some("closed".to_owned()),
                    tab: None,
                    scope: Some("portfolio".to_owned()),
                    pin: Some(false),
                    anchor_label: Some(String::new()),
                    prompt: None,
                    submit: false,
                },
            );
            assert!(alan_closed.ok);
            let st = alan_closed.state.expect("alan closed state");
            assert_eq!(st.alan_stage_mode, "closed");
            assert_eq!(st.alan_scope, "portfolio");
            assert!(!st.alan_context_pinned);
            assert!(store.alan_anchor_label.get_untracked().is_none());

            let alan_bad_scope = dispatch_app_control_request(
                store,
                AppControlRequest::SetAlan {
                    mode: None,
                    tab: None,
                    scope: Some("invalid_scope".to_owned()),
                    pin: None,
                    anchor_label: None,
                    prompt: None,
                    submit: false,
                },
            );
            assert!(!alan_bad_scope.ok);
            assert!(alan_bad_scope.error.is_some());

            // TriggerAction: toggle_sidebar, open_palette, close_palette, close_company, reset_alan
            let initial_collapsed = store.sidebar_collapsed.get_untracked();
            let toggle_sb = dispatch_app_control_request(
                store,
                AppControlRequest::TriggerAction {
                    action: "toggle_sidebar".to_owned(),
                    ticker: None,
                },
            );
            assert!(toggle_sb.ok);
            assert_eq!(
                toggle_sb.state.expect("toggle_sidebar").sidebar_collapsed,
                !initial_collapsed
            );

            let open_pal = dispatch_app_control_request(
                store,
                AppControlRequest::TriggerAction {
                    action: "open_palette".to_owned(),
                    ticker: None,
                },
            );
            assert!(open_pal.ok);
            assert!(open_pal.state.expect("open_palette").palette_open);

            let close_pal = dispatch_app_control_request(
                store,
                AppControlRequest::TriggerAction {
                    action: "close_palette".to_owned(),
                    ticker: None,
                },
            );
            assert!(close_pal.ok);
            assert!(!close_pal.state.expect("close_palette").palette_open);

            let _ = dispatch_app_control_request(
                store,
                AppControlRequest::Navigate {
                    tab: None,
                    ticker: Some("MSFT".to_owned()),
                    industry: None,
                },
            );
            assert!(store.company_open.get_untracked());
            let close_co = dispatch_app_control_request(
                store,
                AppControlRequest::TriggerAction {
                    action: "close_company".to_owned(),
                    ticker: None,
                },
            );
            assert!(close_co.ok);
            assert!(!close_co.state.expect("close_company").company_open);

            let reset_alan = dispatch_app_control_request(
                store,
                AppControlRequest::TriggerAction {
                    action: "reset_alan".to_owned(),
                    ticker: None,
                },
            );
            assert!(reset_alan.ok);
            assert_eq!(reset_alan.state.expect("reset_alan").alan_message_count, 0);

            let unknown_act = dispatch_app_control_request(
                store,
                AppControlRequest::TriggerAction {
                    action: "nonexistent_action".to_owned(),
                    ticker: None,
                },
            );
            assert!(!unknown_act.ok);
            assert!(unknown_act.error.is_some());
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn control_ipc_socket_bind_replaces_stale_socket_and_sets_0600() {
    use crate::control_ipc::bind_control_listener;
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::net::UnixListener;

    let root = temp_workspace("control_ipc_sock");
    let sock_path = root.join("nested").join("control.sock");
    std::fs::create_dir_all(sock_path.parent().expect("parent")).expect("mkdir");

    // Create a stale unconnected socket file by binding and immediately dropping its listener.
    {
        let _stale = UnixListener::bind(&sock_path).expect("bind stale");
    }
    assert!(sock_path.exists());

    // Binding over the stale socket succeeds and enforces 0600 permissions.
    let live_listener = bind_control_listener(&sock_path).expect("rebind stale socket");
    let mode = std::fs::metadata(&sock_path)
        .expect("stat")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    // Binding while another listener is live refuses to clobber it.
    let err = bind_control_listener(&sock_path).expect_err("must not clobber live socket");
    assert!(err.to_string().contains("already owned"));
    drop(live_listener);

    // Non-socket regular file is never deleted.
    let non_sock = root.join("not_a_socket.txt");
    std::fs::write(&non_sock, "keep me").expect("write");
    let err = bind_control_listener(&non_sock).expect_err("must not remove regular file");
    assert!(err.to_string().contains("non-socket"));
    assert!(non_sock.exists());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reload_preserves_open_non_watchlist_ticker_and_set_alan_tab_opens_split() {
    use crate::control_ipc::dispatch_app_control_request;
    use m3_core::app_control::AppControlRequest;

    let root = temp_workspace("preserve_ticker_and_set_alan");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            // Empty watchlist must not clear `selected_ticker` while viewing a company overlay.
            store.open_company("COST", CompanyViewTab::FinancialsMemo);
            assert!(store.company_open.get_untracked());
            assert_eq!(store.selected_ticker.get_untracked(), "COST");

            store.reload_from_disk();
            assert!(store.company_open.get_untracked());
            assert_eq!(store.selected_ticker.get_untracked(), "COST");

            // Switching to `feynman` tab while `Closed` opens `Split` automatically.
            store.set_alan_stage_mode(AlanStageMode::Closed);
            let resp = dispatch_app_control_request(
                store,
                AppControlRequest::SetAlan {
                    mode: None,
                    tab: Some("feynman".to_owned()),
                    scope: None,
                    pin: Some(true),
                    anchor_label: None,
                    prompt: None,
                    submit: false,
                },
            );
            assert!(resp.ok);
            let st = resp.state.expect("set alan state");
            assert_eq!(st.alan_stage_mode, "split");
            assert_eq!(st.alan_canvas_tab, "feynman");
            assert!(st.alan_context_pinned);
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn universe_split_auto_collapses_sidebar_and_promote_ticker_adds_to_watch() {
    let root = temp_workspace("universe_split_and_promote");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");
    let _ = m3_core::store::apply_feynman_sign_off(
        &paths,
        "COST",
        "Keep intact".into(),
        vec![],
        "2026-12-01".into(),
    )
    .expect("save");
    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            // Opening Split on Universe auto-collapses the left sidebar to protect table width;
            // closing Split restores it cleanly.
            store.open_tab(WorkspaceTab::Universe);
            assert!(!store.sidebar_collapsed.get_untracked());
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
            assert!(store.sidebar_collapsed.get_untracked());
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);
            assert!(!store.sidebar_collapsed.get_untracked());

            // Promoting a non-watchlist ticker from Company Desk adds it to WATCH and preserves human_judgment.
            store.promote_ticker_to_watch(
                "COST",
                Some("Costco Wholesale Corp."),
                Some("0000909832"),
                Some("Retail"),
            );
            let paths = store.paths.get_untracked();
            let wl = m3_core::store::load_watchlist(&paths).expect("watchlist");
            assert!(wl.companies.iter().any(|c| c.ticker == "COST"
                && c.bucket == m3_core::model::Bucket::Watch
                && c.name == "Costco Wholesale Corp."));
            let dos = m3_core::store::load_dossier(&paths, "COST")
                .expect("load")
                .expect("dos");
            assert_eq!(
                dos.human_judgment().my_stance.as_deref(),
                Some("Keep intact")
            );
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn control_ipc_end_to_end_unix_socket_coexists_nsh_agent_and_legacy_requests() {
    use crate::agent_bridge::install_agent_bridge;
    use crate::control_ipc::{
        ControlEnvelope, bind_control_listener, dispatch_control_envelope,
        handle_control_connection,
    };
    use m3_core::app_control::{AppControlRequest, send_app_control_request_at};
    use nsh_ui_sdk::nsh_ui_agent::{self, IpcRequest, PingResult};
    use nsh_ui_sdk::{ActResult, AgentQueryResult, IpcClient, SnapshotResult};
    use std::time::Duration;

    let root = temp_workspace("control_ipc_coexist_agent");
    let sock_path = root.join("control.sock");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    let sock_for_test = sock_path.clone();
    run_with_reactive_runtime(
        move || {
            let store = AppStore::new(paths);
            let registry = install_agent_bridge(store);
            let _inbox = crate::views::inbox::inbox_view(store);
            (store, registry)
        },
        move |(store, registry)| {
            store.open_settings();
            let listener = bind_control_listener(&sock_for_test).expect("bind 0600 socket");
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ControlEnvelope>();

            let server_reg = registry.clone();
            let server_thread = std::thread::spawn(move || {
                // Exactly 4 client connections below:
                // 1) legacy Ping, 2) legacy GetState, 3) persistent nsh-agent/0.2 IpcClient,
                // 4) legacy GetState verifying mutations applied over nsh-agent/0.2.
                for stream_res in listener.incoming().take(4) {
                    let stream = stream_res.expect("accept connection");
                    handle_control_connection(stream, &tx, Some(&server_reg));
                }
            });

            let client_sock = sock_for_test.clone();
            let client_thread = std::thread::spawn(move || {
                let timeout = Duration::from_secs(5);

                // 1. Legacy AppControlRequest::Ping
                let ping =
                    send_app_control_request_at(&client_sock, &AppControlRequest::Ping, timeout)
                        .expect("legacy ping");
                assert!(ping.ok);
                assert_eq!(ping.message.as_deref(), Some("pong"));
                assert_eq!(
                    ping.state.as_ref().map(|s| s.active_tab.as_str()),
                    Some("inbox")
                );

                // 2. Legacy AppControlRequest::GetState
                let state_before = send_app_control_request_at(
                    &client_sock,
                    &AppControlRequest::GetState,
                    timeout,
                )
                .expect("legacy get_state");
                assert!(state_before.ok);
                assert_eq!(
                    state_before
                        .state
                        .as_ref()
                        .map(|s| s.alan_stage_mode.as_str()),
                    Some("closed")
                );

                // 3. Standard nsh-agent/0.2 NDJSON round-trip (`ping`, `snapshot`, `query`, `act`)
                {
                    let mut agent =
                        IpcClient::connect(&client_sock, timeout).expect("connect nsh-agent");

                    let ping_resp = agent
                        .send(&IpcRequest::new(1, "ping", serde_json::json!({})))
                        .expect("agent ping");
                    assert!(ping_resp.ok);
                    let ping_res: PingResult =
                        serde_json::from_value(ping_resp.result.expect("ping result"))
                            .expect("decode PingResult");
                    assert_eq!(ping_res.protocol, nsh_ui_agent::PROTOCOL_VERSION);
                    assert_eq!(ping_res.runtime, "rust");

                    let snap_resp = agent
                        .send(&IpcRequest::new(2, "snapshot", serde_json::json!({})))
                        .expect("agent snapshot");
                    assert!(snap_resp.ok);
                    let snap: SnapshotResult =
                        serde_json::from_value(snap_resp.result.expect("snapshot result"))
                            .expect("decode SnapshotResult");
                    assert!(
                        snap.components
                            .iter()
                            .any(|c| c.label.as_deref() == Some("Workspace Tabs"))
                    );

                    let query_resp = agent
                        .send(&IpcRequest::new(
                            3,
                            "query",
                            serde_json::json!({
                                "within": "Workspace Tabs",
                                "text": "radar"
                            }),
                        ))
                        .expect("agent query");
                    assert!(query_resp.ok);
                    let query: AgentQueryResult =
                        serde_json::from_value(query_resp.result.expect("query result"))
                            .expect("decode AgentQueryResult");
                    assert_eq!(
                        query
                            .items
                            .as_ref()
                            .and_then(|v| v.first())
                            .map(|i| i.value.as_str()),
                        Some("universe")
                    );

                    let obs_resp = agent
                        .send(&IpcRequest::new(
                            4,
                            "observe",
                            serde_json::json!({ "section": "Workspace" }),
                        ))
                        .expect("agent observe");
                    assert!(obs_resp.ok);
                    let obs_res: nsh_ui_agent::ObserveResult =
                        serde_json::from_value(obs_resp.result.expect("observe result"))
                            .expect("decode ObserveResult");

                    let act_resp = agent
                        .send(&IpcRequest::new(
                            5,
                            "act",
                            serde_json::json!({
                                "steps": [
                                    { "ref": "Workspace Tabs", "action": "select", "args": ["universe"] },
                                    { "ref": "Alan Stage Mode", "action": "open" },
                                    { "ref": "Move Company Circle Tier", "action": "setValue", "args": ["core"] }
                                ]
                            }),
                        ))
                        .expect("agent act");
                    assert!(act_resp.ok);
                    let act_res: ActResult =
                        serde_json::from_value(act_resp.result.expect("act result"))
                            .expect("decode ActResult");
                    assert_eq!(act_res.results.len(), 3);
                    assert!(act_res.results[0].ok);
                    assert!(act_res.results[1].ok);
                    assert!(!act_res.results[2].ok);
                    assert_eq!(
                        act_res.results[2].error,
                        Some(nsh_ui_agent::AgentErrorCode::ConfirmationRequired)
                    );
                    assert!(
                        act_res.results[2].confirm_token.is_some(),
                        "confirm-gated IPC step should mint a two-phase confirmToken"
                    );

                    // Tampered confirmToken over IPC must fail closed with ConfirmationDenied.
                    let bad_token_resp = agent
                        .send(&IpcRequest::new(
                            6,
                            "act",
                            serde_json::json!({
                                "steps": [{
                                    "ref": "Move Company Circle Tier",
                                    "action": "setValue",
                                    "args": ["core"],
                                    "confirmToken": "tampered-invalid-token"
                                }]
                            }),
                        ))
                        .expect("tampered confirmToken ipc");
                    assert!(bad_token_resp.ok);
                    let bad_res: ActResult =
                        serde_json::from_value(bad_token_resp.result.expect("tampered act result"))
                            .expect("decode tampered ActResult");
                    assert_eq!(
                        bad_res.results[0].error,
                        Some(nsh_ui_agent::AgentErrorCode::ConfirmationDenied)
                    );

                    let ev = agent.read_event().expect("observed change event");
                    assert_eq!(ev.event, "change");
                    assert_eq!(ev.subscription_id, obs_res.subscription_id);
                    assert_eq!(ev.data.value, serde_json::json!("universe"));
                    assert_eq!(ev.data.source, nsh_ui_agent::ChangeSource::Agent);

                    let unobs_resp = agent
                        .send(&IpcRequest::new(
                            7,
                            "unobserve",
                            serde_json::json!({ "subscriptionId": obs_res.subscription_id }),
                        ))
                        .expect("agent unobserve");
                    assert!(unobs_resp.ok);
                }

                // 4. Legacy GetState sees mutations applied over nsh-agent/0.2 IPC!
                let state_after = send_app_control_request_at(
                    &client_sock,
                    &AppControlRequest::GetState,
                    timeout,
                )
                .expect("legacy get_state after agent act");
                assert!(state_after.ok);
                let st = state_after.state.expect("post-act state");
                assert_eq!(st.active_tab, "universe");
                assert_eq!(st.alan_stage_mode, "split");
            });

            // Pump all engine-thread control envelopes until the server thread drops `tx`.
            while let Some(env) = rx.blocking_recv() {
                dispatch_control_envelope(store, Some(&registry), env);
            }

            client_thread.join().expect("client thread");
            server_thread.join().expect("server thread");

            assert_eq!(store.active_tab.get_untracked(), WorkspaceTab::Universe);
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

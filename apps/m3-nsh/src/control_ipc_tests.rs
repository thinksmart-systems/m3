//! Co-use Unix socket IPC and `LiveAgentBridge` lifecycle tests for `apps/m3-nsh`.

#[cfg(unix)]
mod unix_co_use_ipc_tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;

    use crate::agent_bridge::{ids, install_live_agent_bridge};
    use crate::control_ipc::{
        ControlEnvelope, bind_control_listener, dispatch_control_envelope_with_bridge,
        handle_control_connection,
    };
    use crate::stores::{AppStore, WorkspaceTab};
    use m3_core::store::WorkspacePaths;
    use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
    use nsh_core::prelude::{px, size};
    use nsh_core::{ApproxTextEngine, Core, Op};
    use nsh_ui_sdk::nsh_ui_agent::IpcRequest;
    use nsh_ui_sdk::{ActResult, IpcClient, SnapshotResult};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_workspace(prefix: &str) -> PathBuf {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(format!("/tmp/m3_{prefix}_{}_{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let init_res = m3_core::app_config::ensure_initialized_workspace(&dir);
        assert!(init_res.is_ok(), "init workspace failed: {init_res:?}");
        dir
    }

    #[test]
    fn verify_peer_same_uid_accepts_same_process_unix_stream() {
        use std::os::unix::net::UnixStream;

        let (a, _b) = UnixStream::pair().expect("create unix stream pair");
        assert!(
            crate::platform_desktop::verify_peer_same_uid(&a),
            "same-UID peer socket must be accepted"
        );
    }

    #[test]
    fn control_ipc_live_bridge_fails_closed_after_root_dispose() {
        let root = temp_workspace("bd");
        let paths = WorkspacePaths::from_root(root.clone());
        let completed = Arc::new(AtomicBool::new(false));
        let completed_in = Arc::clone(&completed);
        let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));

        let apply_res = core.apply(Op::Rust(RustOp {
            call: 1,
            run: RustCall::Op(Box::new(move |_| {
                let (owner, (store, registry, bridge)) = create_root(move || {
                    let store = AppStore::new(paths);
                    let (registry, bridge) = install_live_agent_bridge(store);
                    (store, registry, bridge)
                });

                let (tx_ok, rx_ok) = std::sync::mpsc::sync_channel(1);
                dispatch_control_envelope_with_bridge(
                    store,
                    Some(&registry),
                    Some(&bridge),
                    ControlEnvelope::Agent {
                        request: IpcRequest::new(1, "ping", serde_json::json!({})),
                        reply_tx: tx_ok,
                    },
                );
                let ok_resp = rx_ok.recv().expect("attached ping response");
                assert!(ok_resp.ok, "attached bridge must serve ping: {ok_resp:?}");

                owner.dispose();
                assert!(!bridge.is_attached());

                let (tx_detached, rx_detached) = std::sync::mpsc::sync_channel(1);
                dispatch_control_envelope_with_bridge(
                    store,
                    Some(&registry),
                    Some(&bridge),
                    ControlEnvelope::Agent {
                        request: IpcRequest::new(2, "snapshot", serde_json::json!({})),
                        reply_tx: tx_detached,
                    },
                );
                let detached_resp = rx_detached.recv().expect("detached snapshot response");
                assert!(
                    !detached_resp.ok,
                    "detached bridge must fail closed: {detached_resp:?}"
                );
                assert_eq!(
                    detached_resp.error.as_ref().map(|e| e.code.as_str()),
                    Some("unavailable")
                );

                completed_in.store(true, Ordering::SeqCst);
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }));
        assert!(apply_res.is_ok(), "reactive runtime failed: {apply_res:?}");
        assert!(
            completed.load(Ordering::SeqCst),
            "reactive test body did not complete (panicked inside Core::apply)"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn control_ipc_unix_socket_drives_co_use_flows_via_nsh_agent() {
        let root = temp_workspace("cu");
        let sock_path = root.join("c.sock");
        let paths = WorkspacePaths::from_root(root.clone());
        let sock_for_test = sock_path.clone();
        let completed = Arc::new(AtomicBool::new(false));
        let completed_in = Arc::clone(&completed);

        let mut core = Core::new(ApproxTextEngine, size(px(1024.0), px(720.0)));
        let apply_res = core.apply(Op::Rust(RustOp {
            call: 1,
            run: RustCall::Op(Box::new(move |_| {
                let (owner, (store, registry, bridge)) = create_root(move || {
                    let store = AppStore::new(paths);
                    let (registry, bridge) = install_live_agent_bridge(store);
                    (store, registry, bridge)
                });

                let listener = bind_control_listener(&sock_for_test).expect("bind 0600 socket");
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ControlEnvelope>();
                let server_reg = registry.clone();
                let server_thread = std::thread::spawn(move || {
                    if let Some(Ok(stream)) = listener.incoming().next() {
                        assert!(crate::platform_desktop::verify_peer_same_uid(&stream));
                        handle_control_connection(stream, &tx, Some(&server_reg));
                    }
                });

                let client_sock = sock_for_test.clone();
                let client_thread = std::thread::spawn(move || {
                    let timeout = Duration::from_secs(5);
                    let mut agent =
                        IpcClient::connect(&client_sock, timeout).expect("connect nsh-agent");

                    // 1. Snapshot includes all co-use controls (tabs, palette, ticker, reload).
                    let snap_resp = agent
                        .send(&IpcRequest::new(1, "snapshot", serde_json::json!({})))
                        .expect("snapshot");
                    assert!(snap_resp.ok, "snapshot failed: {snap_resp:?}");
                    let snap: SnapshotResult =
                        serde_json::from_value(snap_resp.result.expect("snapshot result"))
                            .expect("decode snapshot");
                    for expected_label in [
                        "Workspace Tabs",
                        "Command Palette",
                        "Command Palette Search",
                        "Reload Workspace",
                        "Active Company Ticker",
                    ] {
                        assert!(
                            snap.components
                                .iter()
                                .any(|c| c.label.as_deref() == Some(expected_label)),
                            "missing control `{expected_label}` in snapshot"
                        );
                    }

                    // 2. Act: switch tab -> open palette -> set query -> close palette -> select ticker -> reload.
                    let act_resp = agent
                        .send(&IpcRequest::new(
                            2,
                            "act",
                            serde_json::json!({
                                "steps": [
                                    { "ref": ids::WORKSPACE_TABS, "action": "select", "args": ["universe"] },
                                    { "ref": ids::WORKSPACE_PALETTE, "action": "open" },
                                    { "ref": ids::WORKSPACE_PALETTE_QUERY, "action": "setQuery", "args": ["AAPL"] },
                                    { "ref": ids::WORKSPACE_PALETTE, "action": "close" },
                                    { "ref": ids::COMPANY_TICKER, "action": "select", "args": ["AAPL"] },
                                    { "ref": ids::WORKSPACE_RELOAD, "action": "press" }
                                ]
                            }),
                        ))
                        .expect("act co-use steps");
                    assert!(act_resp.ok, "act failed: {act_resp:?}");
                    let act_res: ActResult =
                        serde_json::from_value(act_resp.result.expect("act result"))
                            .expect("decode ActResult");
                    assert!(act_res.ok, "act steps failed: {act_res:?}");
                    assert_eq!(act_res.results.len(), 6);
                    assert!(act_res.results.iter().all(|s| s.ok));
                });

                while let Some(env) = rx.blocking_recv() {
                    dispatch_control_envelope_with_bridge(
                        store,
                        Some(&registry),
                        Some(&bridge),
                        env,
                    );
                }

                client_thread.join().expect("client thread");
                server_thread.join().expect("server thread");

                assert_eq!(store.active_tab.get_untracked(), WorkspaceTab::Universe);
                assert!(!store.palette_open.get_untracked());
                assert!(store.company_open.get_untracked());
                assert_eq!(store.selected_ticker.get_untracked(), "AAPL");

                owner.dispose();
                completed_in.store(true, Ordering::SeqCst);
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }));
        assert!(apply_res.is_ok(), "reactive runtime failed: {apply_res:?}");
        assert!(
            completed.load(Ordering::SeqCst),
            "reactive test body did not complete (panicked inside Core::apply)"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn control_ipc_writes_0600_app_json_discovery_manifest_and_removes_safely() {
        use crate::control_ipc::{
            bind_control_listener, remove_app_discovery_manifest_if_owned,
            write_app_discovery_manifest,
        };
        use std::os::unix::fs::PermissionsExt as _;

        let root = std::env::temp_dir().join(format!(
            "m3_app_json_manifest_{}_{}",
            std::process::id(),
            m3_core::store::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let sock_path = root.join("control.sock");
        let _listener = bind_control_listener(&sock_path).expect("bind 0600 control socket");
        let manifest_path =
            write_app_discovery_manifest(&sock_path).expect("write atomic 0600 app.json");
        assert_eq!(manifest_path, root.join("app.json"));

        let mode = std::fs::metadata(&manifest_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "app.json must be 0o600, got {mode:#o}");

        let doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
        assert_eq!(doc["protocol"], "nsh-agent/0.3");
        assert_eq!(doc["app"], "m3");
        assert_eq!(doc["app_id"], "systems.thinksmart.m3");
        assert_eq!(doc["pid"], serde_json::json!(std::process::id()));
        assert!(doc["uid"].as_u64().is_some());
        assert_eq!(doc["socketPath"], sock_path.to_string_lossy().as_ref());
        assert_eq!(doc["socket"], sock_path.to_string_lossy().as_ref());
        assert!(doc["startedAtMs"].as_u64().is_some_and(|v| v > 0));

        // Cleanup with a mismatched PID must NOT delete another instance's manifest.
        remove_app_discovery_manifest_if_owned(&manifest_path, std::process::id().wrapping_add(1));
        assert!(manifest_path.exists());

        // Cleanup with the owning PID removes app.json cleanly.
        remove_app_discovery_manifest_if_owned(&manifest_path, std::process::id());
        assert!(!manifest_path.exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}

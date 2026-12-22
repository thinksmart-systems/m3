use super::*;
use m3_core::{
    app_control::AppControlState,
    lake_l1::{SignalInboxRow, SignalKind},
    model::{CompanyEntry, DataSource, ValuationAssumptions, WatchlistFile},
};
use rust_decimal::Decimal;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

fn seed_workspace_with_lake(label: &str) -> (PathBuf, WorkspacePaths) {
    let dir = std::env::temp_dir().join(format!(
        "m3-lake-proxy-{label}-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());
    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "COST".into(),
                name: "Costco".into(),
                bucket: Bucket::Watch,
                source: DataSource::Manual,
                cik: None,
                currency: "USD".into(),
                circle: "Retail".into(),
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
    let db = LakeDb::open(&paths).unwrap();
    db.upsert_signals(&[SignalInboxRow {
        signal_id: "sig-proxy-1".into(),
        created_at_ms: store::now_ms(),
        kind: SignalKind::Discovery,
        status: SignalStatus::Unread,
        primary_ticker: "MCO".into(),
        tickers: vec!["MCO".into()],
        title: "Moody's margin expansion".into(),
        summary: "Operating leverage improved".into(),
        evidence: vec![],
        event_id: None,
        score: 85.0,
        updated_at_ms: store::now_ms(),
    }])
    .unwrap();
    (dir, paths)
}

#[cfg(unix)]
fn spawn_control_proxy_server(
    sock: &Path,
    served_workspace_root: String,
    request_count: usize,
) -> std::thread::JoinHandle<()> {
    let _ = std::fs::remove_file(sock);
    let listener = UnixListener::bind(sock).unwrap();
    std::thread::spawn(move || {
        for _ in 0..request_count {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: AppControlRequest = serde_json::from_str(line.trim()).unwrap();
            let resp = match req {
                AppControlRequest::Ping => AppControlResponse {
                    ok: true,
                    state: Some(AppControlState {
                        workspace_root: served_workspace_root.clone(),
                        ..Default::default()
                    }),
                    message: Some("pong".to_owned()),
                    ..Default::default()
                },
                AppControlRequest::LakeWrite { workspace_root, op } => {
                    if !workspaces_match(
                        Path::new(&served_workspace_root),
                        Path::new(&workspace_root),
                    ) {
                        AppControlResponse {
                            ok: false,
                            error: Some(format!("{WORKSPACE_MISMATCH_PREFIX}workspace mismatch")),
                            ..Default::default()
                        }
                    } else {
                        let paths =
                            WorkspacePaths::from_root(PathBuf::from(&served_workspace_root));
                        match execute_lake_write_direct(&paths, &op) {
                            Ok(payload) => AppControlResponse {
                                ok: true,
                                data: Some(payload),
                                message: Some("lake write completed".to_owned()),
                                ..Default::default()
                            },
                            Err(err) => AppControlResponse {
                                ok: false,
                                error: Some(format!("{err:#}")),
                                ..Default::default()
                            },
                        }
                    }
                }
                _ => AppControlResponse::default(),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            stream.write_all(out.as_bytes()).unwrap();
        }
    })
}

#[cfg(unix)]
#[test]
fn lake_write_proxy_executes_watchlist_and_inbox_triage_transparently_on_duckdb_lock() {
    let (dir, paths) = seed_workspace_with_lake("proxy-ok");
    // Hold a live in-process READ_WRITE LakeDb connection (simulating M3.app holding m3.duckdb)
    // to prove proxied writes never open a conflicting AccessMode::ReadOnly handle.
    let _held_rw_db = LakeDb::open(&paths).unwrap();
    let sock = PathBuf::from(format!(
        "/tmp/m3-lp-ok-{}-{}.sock",
        std::process::id(),
        store::now_ms()
    ));
    let server = spawn_control_proxy_server(&sock, dir.display().to_string(), 4);

    let fake_lock = || {
        anyhow::Error::new(DuckDbLockError {
            path: paths.lake_db_path(),
            detail: "Conflicting lock is held".into(),
        })
    };

    // 1. Watchlist flag refresh probes Ping -> matches workspace -> proxies RefreshWatchlistFlags.
    let handle = probe_watchlist_lake_proxy_on_lock(&paths, Some(&sock), fake_lock()).unwrap();
    assert!(matches!(handle, WatchlistLakeHandle::Proxy { .. }));
    handle.refresh_watchlist_flags(&paths).unwrap();

    // 2. InboxTriage proxies transparently over control.sock and promotes MCO to WATCH.
    let triaged = proxy_lake_write_on_lock(
        &paths,
        Some(&sock),
        &LakeWriteOp::InboxTriage {
            signal_id: "sig-proxy-1".into(),
            status: "watch".into(),
            promote_watch: true,
        },
        Duration::from_secs(5),
        fake_lock(),
    )
    .unwrap();
    assert_eq!(triaged["ok"], true);
    assert_eq!(triaged["data"]["signal"]["status"], "watch");
    assert_eq!(triaged["data"]["promoted_to_watch"]["ticker"], "MCO");
    let wl = store::load_watchlist(&paths).unwrap();
    assert!(wl.companies.iter().any(|c| c.ticker == "MCO"));

    // 3. Domain error from proxy surfaces cleanly (NOT misreported as DUCKDB_LOCKED).
    let missing_err = proxy_lake_write_on_lock(
        &paths,
        Some(&sock),
        &LakeWriteOp::InboxTriage {
            signal_id: "nonexistent".into(),
            status: "archived".into(),
            promote_watch: false,
        },
        Duration::from_secs(5),
        fake_lock(),
    )
    .unwrap_err();
    assert!(!is_duckdb_lock_anyhow(&missing_err));
    assert!(missing_err.to_string().contains("nonexistent"));

    server.join().unwrap();
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn lake_write_proxy_preserves_duckdb_locked_when_unreachable_or_wrong_workspace() {
    let (dir, paths) = seed_workspace_with_lake("proxy-fail");
    let missing_sock = PathBuf::from(format!(
        "/tmp/m3-lp-miss-{}-{}.sock",
        std::process::id(),
        store::now_ms()
    ));

    let fake_lock = || {
        anyhow::Error::new(DuckDbLockError {
            path: paths.lake_db_path(),
            detail: "Conflicting lock is held".into(),
        })
    };

    // 1. Unreachable socket preserves structured DUCKDB_LOCKED error with remediation.
    let err = proxy_lake_write_on_lock(
        &paths,
        Some(&missing_sock),
        &LakeWriteOp::InboxTriage {
            signal_id: "sig-proxy-1".into(),
            status: "watch".into(),
            promote_watch: false,
        },
        Duration::from_secs(2),
        fake_lock(),
    )
    .unwrap_err();
    let payload = crate::error_payload(&err);
    assert_eq!(payload["error_code"], "DUCKDB_LOCKED");
    assert!(payload["remediation"].as_str().is_some());

    // 2. Wrong workspace served on control.sock fails closed and preserves DUCKDB_LOCKED.
    let other_dir = std::env::temp_dir().join(format!(
        "m3-lake-proxy-other-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    std::fs::create_dir_all(&other_dir).unwrap();
    let sock = PathBuf::from(format!(
        "/tmp/m3-lp-wr-{}-{}.sock",
        std::process::id(),
        store::now_ms()
    ));
    let server = spawn_control_proxy_server(&sock, other_dir.display().to_string(), 2);

    let probe_err = probe_watchlist_lake_proxy_on_lock(&paths, Some(&sock), fake_lock())
        .err()
        .unwrap();
    assert_eq!(
        crate::error_payload(&probe_err)["error_code"],
        "DUCKDB_LOCKED"
    );

    let mismatch_err = proxy_lake_write_on_lock(
        &paths,
        Some(&sock),
        &LakeWriteOp::InboxTriage {
            signal_id: "sig-proxy-1".into(),
            status: "watch".into(),
            promote_watch: false,
        },
        Duration::from_secs(2),
        fake_lock(),
    )
    .unwrap_err();
    assert_eq!(
        crate::error_payload(&mismatch_err)["error_code"],
        "DUCKDB_LOCKED"
    );

    server.join().unwrap();
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_dir_all(&other_dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn lake_write_proxy_uses_per_op_timeouts_and_does_not_mask_in_flight_timeout_as_locked() {
    assert!(
        proxy_timeout_for(&LakeWriteOp::TriageRun {
            limit: 5,
            dry_run: false,
        }) > Duration::from_secs(60)
    );
    assert!(
        proxy_timeout_for(&LakeWriteOp::EventsCatchup {
            options: m3_core::events::EventCatchupOptions::default(),
        }) > Duration::from_secs(60)
    );
    assert_eq!(
        proxy_timeout_for(&LakeWriteOp::RefreshWatchlistFlags),
        Duration::from_secs(15)
    );

    let (dir, paths) = seed_workspace_with_lake("proxy-timeout");
    let sock = PathBuf::from(format!(
        "/tmp/m3-lp-to-{}-{}.sock",
        std::process::id(),
        store::now_ms()
    ));
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        let (_stream, _) = listener.accept().unwrap();
        // Hold connection open without replying so the client hits a post-connect read timeout.
        std::thread::sleep(Duration::from_millis(1500));
    });

    let fake_lock = anyhow::Error::new(DuckDbLockError {
        path: paths.lake_db_path(),
        detail: "Conflicting lock is held".into(),
    });
    let err = proxy_lake_write_on_lock(
        &paths,
        Some(&sock),
        &LakeWriteOp::RefreshWatchlistFlags,
        Duration::from_secs(1),
        fake_lock,
    )
    .unwrap_err();
    assert!(!is_duckdb_lock_anyhow(&err));
    assert_ne!(crate::error_payload(&err)["error_code"], "DUCKDB_LOCKED");
    assert!(err.to_string().contains("inspect state before retrying"));

    server.join().unwrap();
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_dir_all(&dir);
}

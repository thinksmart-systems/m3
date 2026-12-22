//! Transparent `control.sock` IPC write proxy for DuckDB lake operations.
//!
//! When `M3.app` holds the exclusive cross-process write lock on `m3.duckdb`,
//! direct `LakeDb::open(paths)` from `m3` CLI or `m3 mcp` returns [`DuckDbLockError`].
//! This module transparently proxies lake writes to the running `M3.app` process over
//! its `0600` same-UID `control.sock` (after verifying matching canonical `workspace_root`),
//! and falls back to the original structured `DUCKDB_LOCKED` error if `M3.app` is not
//! reachable or belongs to a different workspace.

use anyhow::{Context, Result, ensure};
use m3_core::{
    app_config,
    app_control::{self, AppControlRequest, AppControlResponse, LakeWriteOp},
    events,
    lake::{self, DuckDbLockError, LakeDb, UniverseFilter},
    lake_l1::SignalStatus,
    model::Bucket,
    proactive::{self, BriefingPeriod},
    store::{self, WorkspacePaths},
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

/// Prefix used by `M3.app` when rejecting a `LakeWrite` for a different workspace.
pub const WORKSPACE_MISMATCH_PREFIX: &str = "workspace_mismatch:";

const PROXY_PING_TIMEOUT: Duration = Duration::from_secs(2);
const PROXY_FAST_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const PROXY_BRIEFING_LLM_TIMEOUT: Duration = Duration::from_secs(120);
const PROXY_EVENTS_CATCHUP_TIMEOUT: Duration = Duration::from_secs(300);
const PROXY_MAX_BATCH_TIMEOUT: Duration = Duration::from_secs(600);

/// Returns an operation-appropriate IPC timeout for a proxied [`LakeWriteOp`].
pub(crate) fn proxy_timeout_for(op: &LakeWriteOp) -> Duration {
    match op {
        LakeWriteOp::RefreshWatchlistFlags | LakeWriteOp::InboxTriage { .. } => {
            PROXY_FAST_WRITE_TIMEOUT
        }
        LakeWriteOp::BriefingRun { no_llm: true, .. } => PROXY_FAST_WRITE_TIMEOUT,
        LakeWriteOp::BriefingRun { no_llm: false, .. } => PROXY_BRIEFING_LLM_TIMEOUT,
        LakeWriteOp::TriageRun { dry_run: true, .. } => Duration::from_secs(30),
        LakeWriteOp::TriageRun {
            limit,
            dry_run: false,
        } => {
            let secs = ((*limit).clamp(1, 10) as u64)
                .saturating_mul(60)
                .saturating_add(30);
            Duration::from_secs(secs).min(PROXY_MAX_BATCH_TIMEOUT)
        }
        LakeWriteOp::EventsCatchup { .. } => PROXY_EVENTS_CATCHUP_TIMEOUT,
    }
}

/// Returns `true` when an IPC client error means `control.sock` was unreachable before any
/// request was accepted by `M3.app` (safe to fall back to `DUCKDB_LOCKED`).
fn is_socket_unreachable(err: &anyhow::Error) -> bool {
    for cause in err.chain() {
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>()
            && matches!(
                io_err.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::PermissionDenied
            )
        {
            return true;
        }
    }
    false
}

/// Returns `true` when `err` represents DuckDB cross-process file lock contention.
pub fn is_duckdb_lock_anyhow(err: &anyhow::Error) -> bool {
    err.chain()
        .any(|cause| cause.downcast_ref::<DuckDbLockError>().is_some())
        || lake::is_duckdb_lock_error(&format!("{err:#}"))
}

/// Returns `true` when `a` and `b` refer to the same canonical workspace directory.
pub fn workspaces_match(a: &Path, b: &Path) -> bool {
    let ca = a.canonicalize().unwrap_or_else(|_| a.to_path_buf());
    let cb = b.canonicalize().unwrap_or_else(|_| b.to_path_buf());
    ca == cb
}

fn send_control_opt(
    socket_override: Option<&Path>,
    req: &AppControlRequest,
    timeout: Duration,
) -> Result<AppControlResponse> {
    match socket_override {
        Some(path) => app_control::send_app_control_request_at(path, req, timeout),
        None => app_control::send_app_control_request(req, timeout),
    }
}

/// Executes a [`LakeWriteOp`] directly against `m3.duckdb` without IPC proxying.
///
/// Called both by `m3-cli` direct execution and by `apps/m3-nsh` when handling
/// `AppControlRequest::LakeWrite` inside the `M3.app` process (never recurses into IPC).
pub fn execute_lake_write_direct(
    paths: &WorkspacePaths,
    op: &LakeWriteOp,
) -> Result<serde_json::Value> {
    match op {
        LakeWriteOp::RefreshWatchlistFlags => {
            if paths.lake_db_path().exists() {
                let db = LakeDb::open(paths)?;
                db.refresh_watchlist_flags(paths)?;
            }
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": { "refreshed": true }
            }))
        }
        LakeWriteOp::InboxTriage {
            signal_id,
            status,
            promote_watch,
        } => {
            let target_status = SignalStatus::from_str(status)
                .map_err(|err| anyhow::anyhow!("invalid status: {err}"))?;
            execute_inbox_triage_direct(paths, signal_id, target_status, *promote_watch)
        }
        LakeWriteOp::BriefingRun { period, no_llm } => {
            let parsed_period = BriefingPeriod::from_str(period)
                .map_err(|err| anyhow::anyhow!("invalid briefing period: {err}"))?;
            let db = LakeDb::open(paths)?;
            let lang = app_config::read_ui_language();
            let briefing = proactive::generate_and_save_briefing_blocking(
                paths,
                &db,
                parsed_period,
                lang,
                !*no_llm,
            )?;
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": {
                    "source": "generated",
                    "briefing": briefing,
                }
            }))
        }
        LakeWriteOp::TriageRun { limit, dry_run } => {
            let db = LakeDb::open(paths)?;
            let summary = proactive::run_l15_circle_triage_blocking(paths, &db, *limit, *dry_run)?;
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": summary,
            }))
        }
        LakeWriteOp::EventsCatchup { options } => {
            let report = events::catchup_events_with_progress(paths, options, |_msg| {})?;
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": report,
            }))
        }
    }
}

pub(crate) fn execute_inbox_triage_direct(
    paths: &WorkspacePaths,
    signal_id: &str,
    target_status: SignalStatus,
    promote_watch: bool,
) -> Result<serde_json::Value> {
    ensure!(
        m3_core::durable_research::inbox_triage_path(paths).exists()
            || paths.lake_db_path().exists(),
        "universe lake has not been synced yet; run `m3 universe sync` first"
    );
    let db = LakeDb::open(paths)?;
    let updated = db.triage_signal(signal_id, target_status, store::now_ms())?;
    ensure!(updated, "signal '{signal_id}' not found in signal_inbox");

    let signal = db
        .list_inbox_signals(None, None, 10_000)?
        .into_iter()
        .find(|s| s.signal_id == signal_id)
        .context("triaged signal disappeared from signal_inbox")?;

    let promoted = if promote_watch {
        let ticker = signal.primary_ticker.trim().to_ascii_uppercase();
        let u_row = db
            .screen_universe(&UniverseFilter {
                exclude_financials: false,
                query: Some(ticker.clone()),
                limit: 20,
                ..Default::default()
            })
            .ok()
            .and_then(|rows| {
                rows.into_iter()
                    .find(|r| r.ticker.eq_ignore_ascii_case(&ticker))
            });
        let (name_opt, cik_opt, circle_opt) = if let Some(row) = &u_row {
            let circle = match (row.sic, row.sic_description.as_deref()) {
                (Some(sic), Some(desc)) if !desc.trim().is_empty() => {
                    Some(format!("{} / SIC {sic}", desc.trim()))
                }
                (None, Some(desc)) if !desc.trim().is_empty() => Some(desc.trim().to_owned()),
                (Some(sic), _) => Some(format!("SIC {sic}")),
                _ => None,
            };
            let cik = (!row.cik.trim().is_empty()).then_some(row.cik.as_str());
            (Some(row.name.as_str()), cik, circle)
        } else {
            (None, None, None)
        };
        let entry = store::add_or_update_company_with_cik(
            paths,
            &ticker,
            Bucket::Watch,
            name_opt,
            cik_opt,
            circle_opt.as_deref(),
            None,
        )?;
        db.refresh_watchlist_flags(paths)?;
        Some(entry)
    } else {
        None
    };

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "signal": signal,
            "promoted_to_watch": promoted,
        }
    }))
}

pub(crate) enum WatchlistLakeHandle {
    Direct(LakeDb),
    Proxy {
        socket_override: Option<PathBuf>,
        workspace_root: String,
    },
}

impl WatchlistLakeHandle {
    pub(crate) fn refresh_watchlist_flags(self, paths: &WorkspacePaths) -> Result<()> {
        match self {
            Self::Direct(db) => db.refresh_watchlist_flags(paths),
            Self::Proxy {
                socket_override,
                workspace_root,
            } => {
                let req = AppControlRequest::LakeWrite {
                    workspace_root,
                    op: LakeWriteOp::RefreshWatchlistFlags,
                };
                let resp = send_control_opt(
                    socket_override.as_deref(),
                    &req,
                    proxy_timeout_for(&LakeWriteOp::RefreshWatchlistFlags),
                )
                .context(
                    "watchlist updated, but failed to proxy refresh_watchlist_flags via control.sock",
                )?;
                if !resp.ok {
                    anyhow::bail!(
                        "watchlist updated, but M3.app failed to refresh DuckDB watchlist flags: {}",
                        resp.error
                            .unwrap_or_else(|| "unknown control.sock error".to_owned())
                    );
                }
                Ok(())
            }
        }
    }
}

/// Probes `control.sock` before mutating `watchlist.json` when `m3.duckdb` is locked.
///
/// Only returns [`WatchlistLakeHandle::Proxy`] when `M3.app` responds `ok: true` for the
/// same canonical workspace; otherwise preserves the original [`DuckDbLockError`].
pub(crate) fn probe_watchlist_lake_proxy_on_lock(
    paths: &WorkspacePaths,
    socket_override: Option<&Path>,
    lock_err: anyhow::Error,
) -> Result<WatchlistLakeHandle> {
    let ping = send_control_opt(
        socket_override,
        &AppControlRequest::Ping,
        PROXY_PING_TIMEOUT,
    );
    if let Ok(resp) = ping
        && resp.ok
        && let Some(state) = resp.state
        && workspaces_match(Path::new(&state.workspace_root), &paths.repo_root)
    {
        return Ok(WatchlistLakeHandle::Proxy {
            socket_override: socket_override.map(Path::to_path_buf),
            workspace_root: paths.repo_root.display().to_string(),
        });
    }
    Err(lock_err)
}

pub(crate) fn prepare_watchlist_lake_write(
    paths: &WorkspacePaths,
    socket_override: Option<&Path>,
    open_context: &str,
) -> Result<Option<WatchlistLakeHandle>> {
    if !paths.lake_db_path().exists() {
        return Ok(None);
    }
    match LakeDb::open(paths) {
        Ok(db) => Ok(Some(WatchlistLakeHandle::Direct(db))),
        Err(err) if is_duckdb_lock_anyhow(&err) => probe_watchlist_lake_proxy_on_lock(
            paths,
            socket_override,
            err.context(open_context.to_owned()),
        )
        .map(Some),
        Err(err) => Err(err.context(open_context.to_owned())),
    }
}

pub(crate) fn proxy_lake_write_on_lock(
    paths: &WorkspacePaths,
    socket_override: Option<&Path>,
    op: &LakeWriteOp,
    timeout: Duration,
    lock_err: anyhow::Error,
) -> Result<serde_json::Value> {
    let req = AppControlRequest::LakeWrite {
        workspace_root: paths.repo_root.display().to_string(),
        op: op.clone(),
    };
    let resp = match send_control_opt(socket_override, &req, timeout) {
        Ok(resp) => resp,
        Err(ipc_err) if is_socket_unreachable(&ipc_err) => return Err(lock_err),
        Err(ipc_err) => {
            return Err(ipc_err.context(
                "proxied DuckDB lake write over control.sock did not receive a reply before timeout/disconnect; M3.app may still be executing the operation — inspect state before retrying",
            ));
        }
    };
    if !resp.ok {
        let msg = resp
            .error
            .unwrap_or_else(|| "M3.app lake write proxy failed".to_owned());
        if msg.starts_with(WORKSPACE_MISMATCH_PREFIX) {
            return Err(lock_err);
        }
        anyhow::bail!("{msg}");
    }
    resp.data
        .context("M3.app lake write proxy returned ok without data payload")
}

/// Executes a [`LakeWriteOp`] directly, transparently proxying over `control.sock` on `DUCKDB_LOCKED`.
pub(crate) fn execute_lake_write_with_proxy(
    paths: &WorkspacePaths,
    socket_override: Option<&Path>,
    op: &LakeWriteOp,
    timeout: Duration,
) -> Result<serde_json::Value> {
    match execute_lake_write_direct(paths, op) {
        Ok(val) => Ok(val),
        Err(err) if is_duckdb_lock_anyhow(&err) => {
            proxy_lake_write_on_lock(paths, socket_override, op, timeout, err)
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
#[path = "lake_proxy_tests.rs"]
mod tests;

//! Thin `alan-app-sdk` / `alan host serve` client adapter for Project M3 (ADR-0069).
//!
//! Replaces heavy in-process `EmbeddedAlan` linking with bidirectional `aP`
//! decoupling via `alan-app-sdk`:
//! - **Export (`M3 -> Alan`)**: serves [`M3WorkbenchFs`] over a private `0o600`
//!   Unix socket (`peer_uid == current_uid`) mounted at `/mnt/m3`.
//! - **Attach (`M3 -> alan host serve`)**: discovers `alan` (`explicit -> ALAN_BIN
//!   -> ~/.local/bin/alan -> PATH -> bundled Contents/Resources/bin/alan`), spawns
//!   a lifecycle-bound foreground `alan host serve` (`--app-id m3`, shared global
//!   Connection Service + Host Store, isolated M3 state dir, zero ambient daemon),
//!   and streams [`AppEvent`]s into M3's [`TuringTapeEntry`] and [`InterrogatorEvent`].

use std::fmt;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub use alan_app_sdk::{
    AlanAppClient, AlanBinary, AlanBinarySource, AlanRuntime, AlanRuntimeConfig, AppEvent,
    AppEventStream, ExportServerHandle, ExternalMountSpec, InstanceReadyInfo, MountAccess,
    discover_alan_binary, serve_fileserver_unix,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::alan_interrogator::{InterrogatorEvent, TuringTapeEntry, TuringTapeKind};
use crate::app_config::M3Paths;
use crate::m3_fs::{M3FsWritePolicy, M3WorkbenchFs};
use crate::store::WorkspacePaths;

/// Canonical Alan `--app-id` for Project M3.
pub const M3_APP_ID: &str = "m3";

/// Canonical namespace mount path for M3's exported `aP` [`M3WorkbenchFs`].
pub const M3_MOUNT_PATH: &str = "/mnt/m3";

/// Default Unix socket filename for M3's exported `aP` FileServer.
pub const M3_AP_SOCKET_FILENAME: &str = "m3.ap.sock";

static DEF_DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Returns the default `m3.ap.sock` path under M3's config directory.
pub fn default_m3_socket_path(paths: &M3Paths) -> PathBuf {
    paths.config_dir.join(M3_AP_SOCKET_FILENAME)
}

/// Returns the default macOS bundled `alan` fallback path (`Contents/Resources/bin/alan`)
/// relative to a running executable inside `M3.app/Contents/MacOS/...`.
pub fn bundled_alan_path_for_executable(exe_path: &Path) -> Option<PathBuf> {
    let macos_dir = exe_path.parent()?;
    let contents_dir = macos_dir.parent()?;
    Some(contents_dir.join("Resources/bin/alan"))
}

/// M3 analyst workstreams executed over `alan-app-sdk`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M3WorkstreamKind {
    InteractiveInterrogation,
    CompanyDeepResearch,
    IndustryDeepResearch,
    ProactiveWatchdog,
    FeynmanCoach,
}

impl M3WorkstreamKind {
    /// Minimum `/mnt/m3` mount authority required by this workstream.
    ///
    /// Company and industry deep research require `MountAccess::ReadWrite` at
    /// the kernel mount boundary solely to run the read-only DuckDB query
    /// protocol on `/mnt/m3/lake/query` (`open(ReadWrite) -> write(JSON) ->
    /// read(result)`); their [`M3WorkbenchFs`] is configured with
    /// [`M3FsWritePolicy::LakeQueryOnly`] so all dossier draft and fact
    /// mutations are structurally denied with `ErrorCode::NoAccess`.
    pub fn recommended_mount_access(self) -> MountAccess {
        match self {
            Self::InteractiveInterrogation
            | Self::CompanyDeepResearch
            | Self::IndustryDeepResearch => MountAccess::ReadWrite,
            Self::ProactiveWatchdog | Self::FeynmanCoach => MountAccess::ReadOnly,
        }
    }

    /// Structural write policy enforced inside [`M3WorkbenchFs`] for this workstream.
    pub fn recommended_fs_write_policy(self) -> M3FsWritePolicy {
        match self {
            Self::InteractiveInterrogation => M3FsWritePolicy::DraftsAndLakeQuery,
            Self::CompanyDeepResearch
            | Self::IndustryDeepResearch
            | Self::ProactiveWatchdog
            | Self::FeynmanCoach => M3FsWritePolicy::LakeQueryOnly,
        }
    }

    /// Number of parallel analyst lanes for this workstream.
    pub fn parallel_lanes(self) -> usize {
        match self {
            Self::CompanyDeepResearch | Self::IndustryDeepResearch => 4,
            Self::InteractiveInterrogation | Self::ProactiveWatchdog | Self::FeynmanCoach => 1,
        }
    }
}

/// Temporary Agent Definition directory containing `persona/ROLE.md` for `alan host serve --definition`.
/// Automatically cleaned up on drop.
pub struct TempDefinitionDir {
    path: PathBuf,
}

impl TempDefinitionDir {
    /// Creates a private temporary definition directory with `persona/ROLE.md` set to `system_prompt`.
    pub fn create(tag: &str, system_prompt: &str) -> Result<Self> {
        let seq = DEF_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("m3-alan-def-{tag}-{}-{seq}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .with_context(|| format!("failed to create temp definition dir {}", dir.display()))?;
        let definition = Self { path: dir };
        // Alan snapshots the entire tree, but only persona files are injected into the prompt.
        let persona = definition.path.join("persona");
        std::fs::create_dir(&persona)
            .with_context(|| format!("failed to create {}", persona.display()))?;
        std::fs::write(persona.join("ROLE.md"), system_prompt)
            .with_context(|| format!("failed to write ROLE.md in {}", persona.display()))?;
        Ok(definition)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDefinitionDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Builds a baseline [`AlanRuntimeConfig`] for Project M3 (`--app-id m3`,
/// `no_auto_mount = true`, bundled fallback resolved from current executable).
pub fn build_m3_runtime_config(
    definition_dir: Option<PathBuf>,
    ephemeral: bool,
) -> AlanRuntimeConfig {
    let mut cfg = AlanRuntimeConfig::for_app(M3_APP_ID).with_ephemeral(ephemeral);
    if let Some(def) = definition_dir {
        cfg = cfg.with_definition_dir(def);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(bundled) = bundled_alan_path_for_executable(&exe)
        && bundled.is_file()
    {
        cfg = cfg.with_bundled_alan(bundled);
    }
    cfg
}

/// Spawns a lifecycle-bound `alan host serve` instance mounting M3's [`M3WorkbenchFs`]
/// at `/mnt/m3` with least-privilege [`MountAccess`] and [`M3FsWritePolicy`].
pub async fn spawn_m3_runtime(
    paths: WorkspacePaths,
    workstream: M3WorkstreamKind,
    definition_dir: Option<PathBuf>,
    ephemeral: bool,
) -> Result<(AlanRuntime, Arc<M3WorkbenchFs>)> {
    let fs = Arc::new(M3WorkbenchFs::new_with_policy(
        paths,
        workstream.recommended_fs_write_policy(),
    ));
    let fs_dyn: Arc<dyn alan_ap::FileServer> = fs.clone();
    let config = build_m3_runtime_config(definition_dir, ephemeral);
    let runtime = AlanRuntime::spawn_with_server(
        config,
        M3_MOUNT_PATH,
        fs_dyn,
        workstream.recommended_mount_access(),
    )
    .await?;
    Ok((runtime, fs))
}

#[derive(Debug, Clone, Default, Deserialize)]
struct AlanUiUsageSnapshot {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    session_input_tokens: u64,
    #[serde(default)]
    session_output_tokens: u64,
}

/// Reads cumulative `(input_tokens, output_tokens)` reported by Alan's
/// AgentFS `{agent_path}/machine/ui/usage` snapshot over `aP`.
///
/// Returns `None` when the usage file is not yet populated or unreadable.
pub async fn read_agent_usage(client: &AlanAppClient) -> Option<(u64, u64)> {
    let path = format!("{}/machine/ui/usage", client.agent_path());
    let bytes = client.ap().read_file(&path).await.ok()?;
    if bytes.is_empty() {
        return None;
    }
    let snap: AlanUiUsageSnapshot = serde_json::from_slice(&bytes).ok()?;
    Some((
        snap.session_input_tokens.max(snap.input_tokens),
        snap.session_output_tokens.max(snap.output_tokens),
    ))
}

/// Deterministic mock reply returned by [`M3MockResponder`] in offline tests.
#[derive(Clone, Debug, Default)]
pub struct M3MockReply {
    pub text: String,
    pub events: Vec<AppEvent>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub error: Option<String>,
}

/// Trait implemented by deterministic offline test doubles for M3 Alan turns.
pub trait M3MockResponder: Send + Sync {
    fn respond(&self, prompt: &str) -> Result<M3MockReply>;
}

/// Closure-backed [`M3MockResponder`] for ergonomic unit tests.
pub struct FnMockResponder<F>(pub F)
where
    F: Fn(&str) -> Result<M3MockReply> + Send + Sync;

impl<F> M3MockResponder for FnMockResponder<F>
where
    F: Fn(&str) -> Result<M3MockReply> + Send + Sync,
{
    fn respond(&self, prompt: &str) -> Result<M3MockReply> {
        (self.0)(prompt)
    }
}

/// Execution backend for M3 Alan sessions: real `alan-app-sdk` in production,
/// deterministic offline mock in unit/integration tests.
#[derive(Clone, Default)]
pub enum M3AlanBackend {
    #[default]
    Live,
    Mock(Arc<dyn M3MockResponder>),
}

impl fmt::Debug for M3AlanBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Live => f.write_str("M3AlanBackend::Live"),
            Self::Mock(_) => f.write_str("M3AlanBackend::Mock(..)"),
        }
    }
}

impl M3AlanBackend {
    /// Creates a deterministic mock backend backed by a closure.
    pub fn mock_fn<F>(f: F) -> Self
    where
        F: Fn(&str) -> Result<M3MockReply> + Send + Sync + 'static,
    {
        Self::Mock(Arc::new(FnMockResponder(f)))
    }
}

/// Result of a single prompt turn executed over [`M3AlanBackend`].
#[derive(Clone, Debug, Default)]
pub struct M3TurnOutcome {
    pub prose: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub completed: bool,
    pub error: Option<String>,
}

/// Executes one prompt turn against either a live `alan host serve` instance
/// (via `alan-app-sdk`, mounting `/mnt/m3`) or a deterministic [`M3AlanBackend::Mock`].
pub async fn run_m3_single_turn<F>(
    paths: &WorkspacePaths,
    backend: &M3AlanBackend,
    workstream: M3WorkstreamKind,
    system_prompt: &str,
    prompt: &str,
    timeout: Duration,
    mut on_event: F,
) -> Result<M3TurnOutcome>
where
    F: FnMut(&AppEvent),
{
    match backend {
        M3AlanBackend::Mock(responder) => {
            let reply = responder.respond(prompt)?;
            for ev in &reply.events {
                on_event(ev);
            }
            if !reply.text.is_empty() {
                let delta = AppEvent::TextDelta {
                    submission_id: Some("mock-sub-1".to_owned()),
                    chunk: reply.text.clone(),
                    is_final: true,
                };
                on_event(&delta);
            }
            let finished = AppEvent::TurnFinished {
                submission_id: "mock-sub-1".to_owned(),
                status: if reply.error.is_some() {
                    "failed".to_owned()
                } else {
                    "completed".to_owned()
                },
                error: reply.error.clone(),
            };
            on_event(&finished);
            Ok(M3TurnOutcome {
                prose: reply.text,
                input_tokens: reply.input_tokens,
                output_tokens: reply.output_tokens,
                completed: reply.error.is_none(),
                error: reply.error,
            })
        }
        M3AlanBackend::Live => {
            let def_dir = TempDefinitionDir::create("turn", system_prompt)?;
            let (runtime, _fs) = spawn_m3_runtime(
                paths.clone(),
                workstream,
                Some(def_dir.path().to_path_buf()),
                true,
            )
            .await?;

            let result = async {
                let mut stream = runtime.client().event_stream().await?;
                let submission_id = runtime.client().submit_text(prompt).await?;
                let mut prose = String::new();
                let mut completed = false;
                let turn_error;
                let deadline = tokio::time::Instant::now() + timeout;

                loop {
                    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        let _ = runtime.client().interrupt(Some(&submission_id)).await;
                        bail!("Alan turn timed out after {}s", timeout.as_secs());
                    }
                    let next = tokio::time::timeout(remaining, stream.next_event()).await;
                    let Ok(ev_res) = next else {
                        let _ = runtime.client().interrupt(Some(&submission_id)).await;
                        bail!("Alan turn timed out after {}s", timeout.as_secs());
                    };
                    let ev = ev_res?;
                    on_event(&ev);
                    match ev {
                        AppEvent::TextDelta {
                            submission_id: ev_sub,
                            chunk,
                            ..
                        } => {
                            if ev_sub.as_deref().is_none_or(|s| s == submission_id) {
                                prose.push_str(&chunk);
                            }
                        }
                        AppEvent::TurnFinished {
                            submission_id: ev_sub,
                            status,
                            error,
                        } => {
                            if ev_sub == submission_id {
                                completed = status.eq_ignore_ascii_case("completed");
                                turn_error = error;
                                break;
                            }
                        }
                        AppEvent::PendingRequest { request_id, .. } => {
                            let _ = runtime
                                .client()
                                .respond_request(&request_id, "reject")
                                .await;
                        }
                        AppEvent::Error {
                            message,
                            recoverable: false,
                        } => {
                            turn_error = Some(message);
                            break;
                        }
                        _ => {}
                    }
                }

                let (input_tokens, output_tokens) =
                    read_agent_usage(&runtime.client()).await.unwrap_or((0, 0));

                Ok::<M3TurnOutcome, anyhow::Error>(M3TurnOutcome {
                    prose,
                    input_tokens,
                    output_tokens,
                    completed,
                    error: turn_error,
                })
            }
            .await;

            if let Err(err) = runtime.shutdown().await {
                log::warn!("AlanRuntime shutdown warning: {err:#}");
            }
            result
        }
    }
}

/// Translates an [`alan_app_sdk::AppEvent`] into M3's [`TuringTapeEntry`] and
/// [`InterrogatorEvent`] so M3's UI Turing Tape and Acme evidence cards remain unchanged.
pub fn translate_app_event(
    event: &AppEvent,
    next_seq: &mut usize,
) -> (Option<TuringTapeEntry>, Option<InterrogatorEvent>) {
    match event {
        AppEvent::TextDelta {
            submission_id,
            chunk,
            is_final,
        } => (
            None,
            Some(InterrogatorEvent::TextDelta {
                submission_id: submission_id.clone(),
                chunk: chunk.clone(),
                is_final: *is_final,
            }),
        ),
        AppEvent::ThinkingDelta { .. } => (None, None),
        AppEvent::ToolStarted {
            call_id,
            name,
            title,
        } => {
            *next_seq = next_seq.saturating_add(1);
            let tape = TuringTapeEntry {
                seq: *next_seq,
                call_id: Some(call_id.clone()),
                kind: TuringTapeKind::Tool,
                summary: format!("{name}: {title}"),
                detail: None,
                status: "running".to_owned(),
            };
            let ev = InterrogatorEvent::ToolStarted {
                call_id: call_id.clone(),
                name: name.clone(),
                title: title.clone(),
            };
            (Some(tape), Some(ev))
        }
        AppEvent::ToolProgress { call_id, preview } => (
            None,
            Some(InterrogatorEvent::ToolProgress {
                call_id: call_id.clone(),
                preview: preview.clone(),
            }),
        ),
        AppEvent::ToolFinished {
            call_id,
            name,
            status,
            preview,
        } => {
            *next_seq = next_seq.saturating_add(1);
            let kind = if status.eq_ignore_ascii_case("denied")
                || status.eq_ignore_ascii_case("no_access")
                || status.eq_ignore_ascii_case("rejected")
            {
                TuringTapeKind::Policy
            } else if status.eq_ignore_ascii_case("error") || status.eq_ignore_ascii_case("failed")
            {
                TuringTapeKind::Error
            } else {
                TuringTapeKind::Out
            };
            let preview_str = preview.clone().unwrap_or_default();
            let tape = TuringTapeEntry {
                seq: *next_seq,
                call_id: Some(call_id.clone()),
                kind,
                summary: format!("{name} ({status})"),
                detail: preview.clone().filter(|s| !s.is_empty()),
                status: status.clone(),
            };
            let ev = InterrogatorEvent::ToolFinished {
                call_id: call_id.clone(),
                name: name.clone(),
                status: status.clone(),
                preview: preview_str,
            };
            (Some(tape), Some(ev))
        }
        AppEvent::PendingRequest {
            request_id,
            title,
            prompt,
            ..
        } => {
            *next_seq = next_seq.saturating_add(1);
            let summary = title
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| prompt.clone());
            let tape = TuringTapeEntry {
                seq: *next_seq,
                call_id: Some(request_id.clone()),
                kind: TuringTapeKind::Policy,
                summary,
                detail: None,
                status: "pending".to_owned(),
            };
            (Some(tape), None)
        }
        AppEvent::YieldResolved { request_id, status } => {
            *next_seq = next_seq.saturating_add(1);
            let tape = TuringTapeEntry {
                seq: *next_seq,
                call_id: Some(request_id.clone()),
                kind: TuringTapeKind::Policy,
                summary: format!("request resolved: {status}"),
                detail: None,
                status: "resolved".to_owned(),
            };
            (Some(tape), None)
        }
        AppEvent::Error { message, .. } => {
            *next_seq = next_seq.saturating_add(1);
            let tape = TuringTapeEntry {
                seq: *next_seq,
                call_id: None,
                kind: TuringTapeKind::Error,
                summary: message.clone(),
                detail: None,
                status: "error".to_owned(),
            };
            (
                Some(tape),
                Some(InterrogatorEvent::Error {
                    message: message.clone(),
                }),
            )
        }
        AppEvent::TurnFinished {
            submission_id,
            status,
            error,
        } => (
            None,
            Some(InterrogatorEvent::TurnDone {
                submission_id: submission_id.clone(),
                completed: status.eq_ignore_ascii_case("completed"),
                error: error.clone(),
            }),
        ),
        AppEvent::AgentSettled { .. } => (None, Some(InterrogatorEvent::Ready)),
        AppEvent::ControlResult {
            command,
            ok,
            detail,
            ..
        } => {
            *next_seq = next_seq.saturating_add(1);
            let tape = TuringTapeEntry {
                seq: *next_seq,
                call_id: None,
                kind: if *ok {
                    TuringTapeKind::Out
                } else {
                    TuringTapeKind::Error
                },
                summary: format!("ctl {command}"),
                detail: detail.clone(),
                status: if *ok { "ok" } else { "error" }.to_owned(),
            };
            (Some(tape), None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_alan_path_resolves_resources_bin_alan() {
        let exe = Path::new("/Applications/M3.app/Contents/MacOS/m3-desktop");
        assert_eq!(
            bundled_alan_path_for_executable(exe),
            Some(PathBuf::from(
                "/Applications/M3.app/Contents/Resources/bin/alan"
            ))
        );
    }

    #[test]
    fn host_definition_exposes_the_prompt_as_a_persona_only_during_the_session() {
        let definition = TempDefinitionDir::create("test", "M3 analyst").unwrap();
        let root = definition.path().to_owned();
        assert_eq!(
            std::fs::read_to_string(root.join("persona/ROLE.md")).unwrap(),
            "M3 analyst"
        );
        drop(definition);
        assert!(!root.exists());
    }

    #[test]
    fn runtime_config_matches_adr_0069_contract() {
        let cfg = AlanRuntimeConfig::for_app(M3_APP_ID)
            .with_state_dir("/tmp/m3-state")
            .with_definition_dir("/tmp/m3-def")
            .with_mount(M3_MOUNT_PATH, "/tmp/m3.ap.sock", MountAccess::ReadWrite);

        let args = cfg.to_cli_args();
        assert_eq!(
            args,
            vec![
                "host",
                "serve",
                "--app-id",
                "m3",
                "--state-dir",
                "/tmp/m3-state",
                "--definition",
                "/tmp/m3-def",
                "--no-auto-mount",
                "--mount",
                "/mnt/m3=/tmp/m3.ap.sock:rw",
            ]
        );
    }

    #[test]
    fn workstream_mount_access_enforces_least_privilege() {
        assert_eq!(
            M3WorkstreamKind::InteractiveInterrogation.recommended_mount_access(),
            MountAccess::ReadWrite
        );
        assert_eq!(
            M3WorkstreamKind::InteractiveInterrogation.recommended_fs_write_policy(),
            M3FsWritePolicy::DraftsAndLakeQuery
        );
        assert_eq!(
            M3WorkstreamKind::CompanyDeepResearch.recommended_mount_access(),
            MountAccess::ReadWrite
        );
        assert_eq!(
            M3WorkstreamKind::CompanyDeepResearch.recommended_fs_write_policy(),
            M3FsWritePolicy::LakeQueryOnly
        );
        assert_eq!(
            M3WorkstreamKind::IndustryDeepResearch.recommended_mount_access(),
            MountAccess::ReadWrite
        );
        assert_eq!(
            M3WorkstreamKind::IndustryDeepResearch.recommended_fs_write_policy(),
            M3FsWritePolicy::LakeQueryOnly
        );
        assert_eq!(M3WorkstreamKind::CompanyDeepResearch.parallel_lanes(), 4);
        assert_eq!(M3WorkstreamKind::IndustryDeepResearch.parallel_lanes(), 4);
        assert_eq!(
            M3WorkstreamKind::ProactiveWatchdog.recommended_mount_access(),
            MountAccess::ReadOnly
        );
        assert_eq!(
            M3WorkstreamKind::FeynmanCoach.recommended_mount_access(),
            MountAccess::ReadOnly
        );
        assert_eq!(
            M3WorkstreamKind::FeynmanCoach.recommended_fs_write_policy(),
            M3FsWritePolicy::LakeQueryOnly
        );
    }

    #[test]
    fn app_event_translation_preserves_turing_tape_and_policy_rows() {
        let mut seq = 0usize;
        let (tape, ev) = translate_app_event(
            &AppEvent::ToolStarted {
                call_id: "c1".into(),
                name: "read_file".into(),
                title: "/mnt/m3/computed/AAPL.json".into(),
            },
            &mut seq,
        );
        assert_eq!(seq, 1);
        assert_eq!(tape.unwrap().kind, TuringTapeKind::Tool);
        assert!(matches!(ev, Some(InterrogatorEvent::ToolStarted { .. })));

        let (policy_tape, _) = translate_app_event(
            &AppEvent::ToolFinished {
                call_id: "c2".into(),
                name: "write_file".into(),
                status: "rejected".into(),
                preview: Some("/mnt/m3/dossiers/AAPL/human_judgment.json".into()),
            },
            &mut seq,
        );
        assert_eq!(seq, 2);
        assert_eq!(policy_tape.unwrap().kind, TuringTapeKind::Policy);
    }

    #[tokio::test]
    async fn serve_fileserver_unix_exports_m3_workbench_fs_over_socket() {
        let dir = std::env::temp_dir().join(format!(
            "m3_ap_export_test_{}_{}",
            std::process::id(),
            crate::store::now_ms()
        ));
        let paths = WorkspacePaths::from_root(dir.clone());
        std::fs::create_dir_all(paths.dossiers_dir()).unwrap();
        std::fs::create_dir_all(paths.industries_dir()).unwrap();
        let sock = dir.join("m3.ap.sock");

        let fs = Arc::new(M3WorkbenchFs::new(paths));
        let handle = serve_fileserver_unix(&sock, fs).await.unwrap();
        assert!(sock.exists());

        handle.shutdown().await.unwrap();
        assert!(!sock.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn read_agent_usage_decodes_machine_ui_usage_over_ap() {
        use alan_ap::{ErrorCode, Fid, FileKind, FileServer, Offset, OpenMode, Qid, Stat};
        use alan_app_sdk::ApClient;

        struct UsageStubFs {
            usage_json: Vec<u8>,
        }

        #[async_trait::async_trait]
        impl FileServer for UsageStubFs {
            async fn walk(
                &self,
                _fid: Fid,
                _newfid: Fid,
                names: &[String],
            ) -> Result<Qid, ErrorCode> {
                if names == ["agent", "root", "machine", "ui", "usage"] {
                    Ok(Qid {
                        kind: FileKind::File,
                        version: 1,
                        path: 42,
                    })
                } else {
                    Err(ErrorCode::NotFound)
                }
            }

            async fn open(&self, _fid: Fid, _mode: OpenMode) -> Result<Qid, ErrorCode> {
                Ok(Qid {
                    kind: FileKind::File,
                    version: 1,
                    path: 42,
                })
            }

            async fn read(
                &self,
                _fid: Fid,
                offset: Offset,
                count: u32,
            ) -> Result<Vec<u8>, ErrorCode> {
                let start = (offset as usize).min(self.usage_json.len());
                let end = self.usage_json.len().min(start + count as usize);
                Ok(self.usage_json[start..end].to_vec())
            }

            async fn write(
                &self,
                _fid: Fid,
                _offset: Offset,
                _data: &[u8],
            ) -> Result<u32, ErrorCode> {
                Err(ErrorCode::NoAccess)
            }

            async fn clunk(&self, _fid: Fid) -> Result<(), ErrorCode> {
                Ok(())
            }

            async fn stat(&self, _fid: Fid) -> Result<Stat, ErrorCode> {
                Ok(Stat {
                    qid: Qid {
                        kind: FileKind::File,
                        version: 1,
                        path: 42,
                    },
                    length: self.usage_json.len() as u64,
                    writable: false,
                    executable: false,
                    name: "usage".to_owned(),
                })
            }

            async fn create(
                &self,
                _fid: Fid,
                _newfid: Fid,
                _name: &str,
                _kind: FileKind,
            ) -> Result<Qid, ErrorCode> {
                Err(ErrorCode::NoAccess)
            }

            async fn remove(&self, _fid: Fid) -> Result<(), ErrorCode> {
                Err(ErrorCode::NoAccess)
            }
        }

        let payload = serde_json::json!({
            "version": 1,
            "input_tokens": 1_200,
            "output_tokens": 350,
            "session_input_tokens": 4_800,
            "session_output_tokens": 1_150
        });
        let fs: Arc<dyn FileServer> = Arc::new(UsageStubFs {
            usage_json: serde_json::to_vec(&payload).unwrap(),
        });
        let client = AlanAppClient::from_ap_client(ApClient::new(fs), "/agent/root");
        let usage = read_agent_usage(&client).await;
        assert_eq!(usage, Some((4_800, 1_150)));
    }
}

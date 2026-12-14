//! Thin `alan-app-sdk` / `alan host serve` client adapter for Project M3.
//!
//! Aligns M3's attach side with Alan ADR-0069 (`replace-embedded-alan-with-app-sdk`):
//! - Zero dependencies on heavy Alan runtime crates (`alan-os-host`, `alan-kernel`,
//!   `alan-agent-engine`, `alan-llm`, `alan-auth`, `alan-service-manager`, `alan-shell`).
//! - Discovers `alan` in strict system-first order (`explicit -> ALAN_BIN ->
//!   ~/.local/bin/alan -> PATH -> bundled Contents/Resources/bin/alan`).
//! - Builds lifecycle-bound `alan host serve` launch specs sharing global
//!   `Connection Service` + `Host Store` credentials while isolating M3's
//!   `memfs` and rollouts via `--app-id m3` / `--state-dir` and mounting `/mnt/m3`.
//! - Translates `alan_app_sdk::AppEvent` records into M3's [`TuringTapeEntry`]
//!   and [`InterrogatorEvent`] streams so Turing Tape, clickable Acme evidence
//!   cards (`[report:TICKER]`, `[xbrl:TICKER]`, `[dossier:TICKER]`), and 4-lens
//!   parallel analyst workstreams remain intact.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::alan_interrogator::{InterrogatorEvent, TuringTapeEntry, TuringTapeKind};
use crate::app_config::M3Paths;

/// Canonical Alan `--app-id` for Project M3.
pub const M3_APP_ID: &str = "m3";

/// Canonical namespace mount path for M3's exported `aP` [`crate::m3_fs::M3WorkbenchFs`].
pub const M3_MOUNT_PATH: &str = "/mnt/m3";

/// Default Unix socket filename for M3's exported `aP` FileServer.
pub const M3_AP_SOCKET_FILENAME: &str = "m3.ap.sock";

/// Mount permission requested when attaching an exported `aP` FileServer to `alan host serve`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MountAccess {
    ReadOnly,
    ReadWrite,
}

impl MountAccess {
    /// CLI suffix expected by `alan host serve --mount <ns-path>=<sock>[:ro|:rw]`.
    pub fn as_flag_suffix(self) -> &'static str {
        match self {
            Self::ReadOnly => "ro",
            Self::ReadWrite => "rw",
        }
    }
}

/// One `--mount <ns-path>=<unix-sock>[:ro|:rw]` mount specification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlanMountSpec {
    pub ns_path: String,
    pub socket_path: PathBuf,
    pub access: MountAccess,
}

impl AlanMountSpec {
    /// Formats this mount for `alan host serve --mount`.
    pub fn to_cli_arg(&self) -> String {
        format!(
            "{}={}:{}",
            self.ns_path,
            self.socket_path.display(),
            self.access.as_flag_suffix()
        )
    }
}

/// Where the `alan` binary was resolved from during discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlanBinarySource {
    Explicit,
    EnvVar,
    LocalBin,
    Path,
    Bundled,
}

/// Resolved `alan` executable path and its discovery source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlanBinary {
    pub path: PathBuf,
    pub source: AlanBinarySource,
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Discovers the `alan` binary using the exact ADR-0069 priority order:
/// `explicit -> ALAN_BIN -> ~/.local/bin/alan -> PATH -> bundled`.
pub fn discover_alan_binary(explicit: Option<&Path>, bundled: Option<&Path>) -> Result<AlanBinary> {
    let env_alan_bin = std::env::var_os("ALAN_BIN")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let home_dir = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let path_env = std::env::var_os("PATH");
    discover_alan_binary_with_env(
        explicit,
        env_alan_bin.as_deref(),
        home_dir.as_deref(),
        path_env.as_deref(),
        bundled,
    )
}

/// Deterministic, testable binary discovery matching `alan_app_sdk::discover_alan_binary`.
pub fn discover_alan_binary_with_env(
    explicit: Option<&Path>,
    env_alan_bin: Option<&Path>,
    home_dir: Option<&Path>,
    path_env: Option<&std::ffi::OsStr>,
    bundled: Option<&Path>,
) -> Result<AlanBinary> {
    if let Some(p) = explicit {
        if is_executable_file(p) {
            return Ok(AlanBinary {
                path: p.to_path_buf(),
                source: AlanBinarySource::Explicit,
            });
        }
        bail!(
            "Explicit alan binary `{}` does not exist or is not executable",
            p.display()
        );
    }

    if let Some(p) = env_alan_bin
        && is_executable_file(p)
    {
        return Ok(AlanBinary {
            path: p.to_path_buf(),
            source: AlanBinarySource::EnvVar,
        });
    }

    if let Some(home) = home_dir {
        let local_bin = home.join(".local/bin/alan");
        if is_executable_file(&local_bin) {
            return Ok(AlanBinary {
                path: local_bin,
                source: AlanBinarySource::LocalBin,
            });
        }
    }

    if let Some(paths) = path_env {
        for dir in std::env::split_paths(paths) {
            let candidate = dir.join("alan");
            if is_executable_file(&candidate) {
                return Ok(AlanBinary {
                    path: candidate,
                    source: AlanBinarySource::Path,
                });
            }
        }
    }

    if let Some(p) = bundled
        && is_executable_file(p)
    {
        return Ok(AlanBinary {
            path: p.to_path_buf(),
            source: AlanBinarySource::Bundled,
        });
    }

    bail!(
        "Could not locate an executable `alan` binary (checked explicit, ALAN_BIN, ~/.local/bin/alan, PATH, and bundled fallback)"
    )
}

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

/// Runtime launch configuration mirroring `alan_app_sdk::AlanRuntimeConfig`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct M3AlanRuntimeConfig {
    pub app_id: String,
    pub state_dir: Option<PathBuf>,
    pub definition_dir: Option<PathBuf>,
    pub mounts: Vec<AlanMountSpec>,
    pub bundled_alan: Option<PathBuf>,
    pub explicit_alan: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub ephemeral: bool,
    pub no_auto_mount: bool,
}

impl M3AlanRuntimeConfig {
    /// Creates a baseline M3 runtime configuration (`--app-id m3`, `no_auto_mount = true`).
    /// Shares the user's global `Connection Service` + `Host Store` while isolating
    /// M3's `memfs` and rollouts under `<System Store>/apps/m3/` (or explicit `state_dir`).
    pub fn for_m3() -> Self {
        Self {
            app_id: M3_APP_ID.to_owned(),
            state_dir: None,
            definition_dir: None,
            mounts: Vec::new(),
            bundled_alan: None,
            explicit_alan: None,
            cwd: None,
            ephemeral: false,
            no_auto_mount: true,
        }
    }

    pub fn with_state_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.state_dir = Some(dir.into());
        self
    }

    pub fn with_definition_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.definition_dir = Some(dir.into());
        self
    }

    pub fn with_m3_mount(mut self, socket_path: impl Into<PathBuf>, access: MountAccess) -> Self {
        self.mounts.push(AlanMountSpec {
            ns_path: M3_MOUNT_PATH.to_owned(),
            socket_path: socket_path.into(),
            access,
        });
        self
    }

    pub fn with_mount(
        mut self,
        ns_path: impl Into<String>,
        socket_path: impl Into<PathBuf>,
        access: MountAccess,
    ) -> Self {
        self.mounts.push(AlanMountSpec {
            ns_path: ns_path.into(),
            socket_path: socket_path.into(),
            access,
        });
        self
    }

    pub fn with_bundled_alan(mut self, path: impl Into<PathBuf>) -> Self {
        self.bundled_alan = Some(path.into());
        self
    }

    pub fn with_explicit_alan(mut self, path: impl Into<PathBuf>) -> Self {
        self.explicit_alan = Some(path.into());
        self
    }

    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn with_ephemeral(mut self, ephemeral: bool) -> Self {
        self.ephemeral = ephemeral;
        self
    }

    /// Builds the exact `alan host serve` CLI arguments matching ADR-0069.
    /// Never embeds credentials or secrets in CLI arguments.
    pub fn build_host_serve_args(&self) -> Vec<String> {
        let mut args = vec![
            "host".to_owned(),
            "serve".to_owned(),
            "--app-id".to_owned(),
            self.app_id.clone(),
        ];

        if let Some(state_dir) = &self.state_dir {
            args.push("--state-dir".to_owned());
            args.push(state_dir.display().to_string());
        }

        if let Some(def_dir) = &self.definition_dir {
            args.push("--definition".to_owned());
            args.push(def_dir.display().to_string());
        }

        if self.ephemeral {
            args.push("--ephemeral".to_owned());
        }

        if self.no_auto_mount {
            args.push("--no-auto-mount".to_owned());
        }

        for mount in &self.mounts {
            args.push("--mount".to_owned());
            args.push(mount.to_cli_arg());
        }

        args
    }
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
    pub fn recommended_mount_access(self) -> MountAccess {
        match self {
            Self::InteractiveInterrogation => MountAccess::ReadWrite,
            Self::CompanyDeepResearch
            | Self::IndustryDeepResearch
            | Self::ProactiveWatchdog
            | Self::FeynmanCoach => MountAccess::ReadOnly,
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

/// Wire-compatible mirror of `alan_app_sdk::AppEvent` for M3 event translation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum M3AppEvent {
    TextDelta {
        submission_id: Option<String>,
        chunk: String,
        is_final: bool,
    },
    ThinkingDelta {
        submission_id: Option<String>,
        chunk: String,
    },
    ToolStarted {
        call_id: String,
        name: String,
        title: String,
    },
    ToolProgress {
        call_id: String,
        preview: String,
    },
    ToolFinished {
        call_id: String,
        name: String,
        status: String,
        preview: String,
    },
    PendingRequest {
        request_id: String,
        summary: String,
    },
    YieldResolved {
        request_id: String,
        outcome: String,
    },
    Error {
        message: String,
    },
    TurnFinished {
        submission_id: String,
        completed: bool,
        error: Option<String>,
    },
    AgentSettled,
    ControlResult {
        command: String,
        ok: bool,
        detail: Option<String>,
    },
}

/// Translates an `alan-app-sdk` [`M3AppEvent`] into M3's [`TuringTapeEntry`] and
/// [`InterrogatorEvent`] so M3's UI Turing Tape and Acme evidence cards remain unchanged.
pub fn translate_app_event(
    event: &M3AppEvent,
    next_seq: &mut usize,
) -> (Option<TuringTapeEntry>, Option<InterrogatorEvent>) {
    match event {
        M3AppEvent::TextDelta {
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
        M3AppEvent::ThinkingDelta { .. } => (None, None),
        M3AppEvent::ToolStarted {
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
        M3AppEvent::ToolProgress { call_id, preview } => (
            None,
            Some(InterrogatorEvent::ToolProgress {
                call_id: call_id.clone(),
                preview: preview.clone(),
            }),
        ),
        M3AppEvent::ToolFinished {
            call_id,
            name,
            status,
            preview,
        } => {
            *next_seq = next_seq.saturating_add(1);
            let kind = if status.eq_ignore_ascii_case("denied")
                || status.eq_ignore_ascii_case("no_access")
            {
                TuringTapeKind::Policy
            } else if status.eq_ignore_ascii_case("error") || status.eq_ignore_ascii_case("failed")
            {
                TuringTapeKind::Error
            } else {
                TuringTapeKind::Out
            };
            let tape = TuringTapeEntry {
                seq: *next_seq,
                call_id: Some(call_id.clone()),
                kind,
                summary: format!("{name} ({status})"),
                detail: if preview.is_empty() {
                    None
                } else {
                    Some(preview.clone())
                },
                status: status.clone(),
            };
            let ev = InterrogatorEvent::ToolFinished {
                call_id: call_id.clone(),
                name: name.clone(),
                status: status.clone(),
                preview: preview.clone(),
            };
            (Some(tape), Some(ev))
        }
        M3AppEvent::PendingRequest {
            request_id,
            summary,
        } => {
            *next_seq = next_seq.saturating_add(1);
            let tape = TuringTapeEntry {
                seq: *next_seq,
                call_id: Some(request_id.clone()),
                kind: TuringTapeKind::Policy,
                summary: summary.clone(),
                detail: None,
                status: "pending".to_owned(),
            };
            (Some(tape), None)
        }
        M3AppEvent::YieldResolved {
            request_id,
            outcome,
        } => {
            *next_seq = next_seq.saturating_add(1);
            let tape = TuringTapeEntry {
                seq: *next_seq,
                call_id: Some(request_id.clone()),
                kind: TuringTapeKind::Policy,
                summary: format!("request resolved: {outcome}"),
                detail: None,
                status: "resolved".to_owned(),
            };
            (Some(tape), None)
        }
        M3AppEvent::Error { message } => {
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
        M3AppEvent::TurnFinished {
            submission_id,
            completed,
            error,
        } => (
            None,
            Some(InterrogatorEvent::TurnDone {
                submission_id: submission_id.clone(),
                completed: *completed,
                error: error.clone(),
            }),
        ),
        M3AppEvent::AgentSettled => (None, Some(InterrogatorEvent::Ready)),
        M3AppEvent::ControlResult {
            command,
            ok,
            detail,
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
    use std::ffi::OsString;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn make_fake_exec(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn binary_discovery_follows_system_first_then_bundled_priority() {
        let root = std::env::temp_dir().join(format!(
            "m3_alan_disc_{}_{}",
            std::process::id(),
            crate::store::now_ms()
        ));
        let explicit = root.join("explicit/alan");
        let env_bin = root.join("env/alan");
        let home = root.join("home");
        let local_bin = home.join(".local/bin/alan");
        let path_dir = root.join("pathbin");
        let path_bin = path_dir.join("alan");
        let bundled = root.join("M3.app/Contents/Resources/bin/alan");

        make_fake_exec(&bundled);

        // 1. Only bundled exists -> Bundled
        let found =
            discover_alan_binary_with_env(None, None, Some(&home), None, Some(&bundled)).unwrap();
        assert_eq!(found.source, AlanBinarySource::Bundled);
        assert_eq!(found.path, bundled);

        // 2. PATH overrides bundled
        make_fake_exec(&path_bin);
        let path_env = OsString::from(path_dir.as_os_str());
        let found = discover_alan_binary_with_env(
            None,
            None,
            Some(&home),
            Some(path_env.as_os_str()),
            Some(&bundled),
        )
        .unwrap();
        assert_eq!(found.source, AlanBinarySource::Path);
        assert_eq!(found.path, path_bin);

        // 3. ~/.local/bin/alan overrides PATH
        make_fake_exec(&local_bin);
        let found = discover_alan_binary_with_env(
            None,
            None,
            Some(&home),
            Some(path_env.as_os_str()),
            Some(&bundled),
        )
        .unwrap();
        assert_eq!(found.source, AlanBinarySource::LocalBin);
        assert_eq!(found.path, local_bin);

        // 4. ALAN_BIN overrides ~/.local/bin/alan
        make_fake_exec(&env_bin);
        let found = discover_alan_binary_with_env(
            None,
            Some(&env_bin),
            Some(&home),
            Some(path_env.as_os_str()),
            Some(&bundled),
        )
        .unwrap();
        assert_eq!(found.source, AlanBinarySource::EnvVar);
        assert_eq!(found.path, env_bin);

        // 5. explicit overrides everything
        make_fake_exec(&explicit);
        let found = discover_alan_binary_with_env(
            Some(&explicit),
            Some(&env_bin),
            Some(&home),
            Some(path_env.as_os_str()),
            Some(&bundled),
        )
        .unwrap();
        assert_eq!(found.source, AlanBinarySource::Explicit);
        assert_eq!(found.path, explicit);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn host_serve_args_match_adr_0069_contract() {
        let cfg = M3AlanRuntimeConfig::for_m3()
            .with_state_dir("/tmp/m3-state")
            .with_definition_dir("/tmp/m3-def")
            .with_m3_mount("/tmp/m3.ap.sock", MountAccess::ReadWrite);

        let args = cfg.build_host_serve_args();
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
            M3WorkstreamKind::CompanyDeepResearch.recommended_mount_access(),
            MountAccess::ReadOnly
        );
        assert_eq!(M3WorkstreamKind::CompanyDeepResearch.parallel_lanes(), 4);
        assert_eq!(M3WorkstreamKind::IndustryDeepResearch.parallel_lanes(), 4);
        assert_eq!(
            M3WorkstreamKind::FeynmanCoach.recommended_mount_access(),
            MountAccess::ReadOnly
        );
    }

    #[test]
    fn app_event_translation_preserves_turing_tape_and_policy_rows() {
        let mut seq = 0usize;
        let (tape, ev) = translate_app_event(
            &M3AppEvent::ToolStarted {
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
            &M3AppEvent::ToolFinished {
                call_id: "c2".into(),
                name: "write_file".into(),
                status: "no_access".into(),
                preview: "/mnt/m3/dossiers/AAPL/human_judgment.json".into(),
            },
            &mut seq,
        );
        assert_eq!(seq, 2);
        assert_eq!(policy_tape.unwrap().kind, TuringTapeKind::Policy);
    }
}

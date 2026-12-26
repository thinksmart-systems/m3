//! Standalone `m3 fileserver` stdio `aP` FileServer subcommand.
//!
//! Exports [`m3_core::m3_fs::M3WorkbenchFs`] over framed stdin/stdout (`alan_ap::export_file_server`)
//! so standalone Alan (via Quartermaster `packages/m3-fileserver`) can mount `/mnt/m3` whether
//! or not `M3.app` is currently running.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use m3_core::{
    app_config::{self, M3Paths},
    m3_fs::{self, M3FsWritePolicy},
    store::WorkspacePaths,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileserverCliArgs {
    pub workspace: Option<PathBuf>,
    pub write_policy: M3FsWritePolicy,
}

pub(crate) fn parse_fileserver_args(args: &[String]) -> Result<FileserverCliArgs> {
    let mut workspace: Option<PathBuf> = None;
    let mut write_policy = M3FsWritePolicy::LakeQueryOnly;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--workspace" => {
                i += 1;
                let Some(raw) = args.get(i).filter(|s| !s.trim().is_empty()) else {
                    bail!("--workspace requires a non-empty path");
                };
                workspace = Some(PathBuf::from(raw.trim()));
            }
            "--write-policy" => {
                i += 1;
                let Some(raw) = args.get(i) else {
                    bail!("--write-policy requires `lake-query-only` or `drafts-and-lake-query`");
                };
                write_policy = parse_write_policy(raw)?;
            }
            other => {
                bail!(
                    "unknown flag `{other}` for `m3 fileserver` (expected `--workspace <PATH>` or `--write-policy lake-query-only|drafts-and-lake-query`)"
                );
            }
        }
        i += 1;
    }
    Ok(FileserverCliArgs {
        workspace,
        write_policy,
    })
}

fn parse_write_policy(raw: &str) -> Result<M3FsWritePolicy> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "lake-query-only" | "lake_query_only" => Ok(M3FsWritePolicy::LakeQueryOnly),
        "drafts-and-lake-query" | "drafts_and_lake_query" => {
            Ok(M3FsWritePolicy::DraftsAndLakeQuery)
        }
        other => bail!(
            "invalid --write-policy `{other}` (expected `lake-query-only` or `drafts-and-lake-query`)"
        ),
    }
}

/// Resolves a candidate directory that may be EITHER an M3 workspace root (containing `workbench/`)
/// OR an M3 application support root (containing `config.json` / `workspace/`).
fn resolve_workspace_or_support_dir(dir: &Path) -> PathBuf {
    if dir.join("workbench/watchlist.json").is_file() || dir.join("workbench").is_dir() {
        return dir.to_path_buf();
    }
    let m3_paths = M3Paths::from_root(dir);
    if let Some(configured) = app_config::read_workspace_root_with_paths(&m3_paths) {
        return configured;
    }
    let nested = m3_paths.default_workspace_dir();
    if nested.join("workbench").is_dir() || dir.join("config.json").is_file() {
        return nested;
    }
    dir.to_path_buf()
}

/// Resolves the M3 workspace root for `m3 fileserver` in priority order:
/// 1. Explicit `--workspace <PATH>`
/// 2. `ALAN_FILESERVER_DATA_DIR`
/// 3. `M3_APP_SUPPORT_DIR`
/// 4. OS default (`~/Library/Application Support/M3` on macOS, or XDG fallback)
pub(crate) fn resolve_fileserver_workspace_with(
    explicit_workspace: Option<&Path>,
    alan_data_dir: Option<&str>,
    m3_support_dir: Option<&str>,
) -> Result<WorkspacePaths> {
    if let Some(ws) = explicit_workspace {
        return Ok(WorkspacePaths::from_root(resolve_workspace_or_support_dir(
            ws,
        )));
    }
    if let Some(raw) = alan_data_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(WorkspacePaths::from_root(resolve_workspace_or_support_dir(
            Path::new(raw),
        )));
    }
    if let Some(raw) = m3_support_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let m3_paths = M3Paths::from_root(PathBuf::from(raw));
        let root = app_config::read_workspace_root_with_paths(&m3_paths)
            .unwrap_or_else(|| m3_paths.default_workspace_dir());
        return Ok(WorkspacePaths::from_root(root));
    }
    let m3_paths = M3Paths::resolve().context("resolve OS default M3 application support dir")?;
    let root = app_config::read_workspace_root_with_paths(&m3_paths)
        .unwrap_or_else(|| m3_paths.default_workspace_dir());
    Ok(WorkspacePaths::from_root(root))
}

fn write_stderr_line(msg: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "{msg}");
}

/// CLI entrypoint for `m3 fileserver [--workspace <PATH>] [--write-policy ...]`.
///
/// Bypasses CLI JSON formatting so `stdout` carries framed `aP` wire responses exclusively.
pub fn run_cli_fileserver(args: &[String]) -> Result<i32> {
    let parsed = match parse_fileserver_args(args) {
        Ok(p) => p,
        Err(err) => {
            write_stderr_line(&format!("m3 fileserver argument error: {err:#}"));
            return Ok(1);
        }
    };
    let alan_data_dir = std::env::var("ALAN_FILESERVER_DATA_DIR").ok();
    let m3_support_dir = std::env::var("M3_APP_SUPPORT_DIR").ok();
    let paths = match resolve_fileserver_workspace_with(
        parsed.workspace.as_deref(),
        alan_data_dir.as_deref(),
        m3_support_dir.as_deref(),
    ) {
        Ok(p) => p,
        Err(err) => {
            write_stderr_line(&format!(
                "m3 fileserver failed to resolve workspace: {err:#}"
            ));
            return Ok(1);
        }
    };

    if let Err(err) = m3_fs::serve_stdio_blocking(paths, parsed.write_policy) {
        write_stderr_line(&format!("m3 fileserver exited with error: {err:#}"));
        return Ok(1);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parse_fileserver_args_defaults_to_lake_query_only_and_parses_flags() {
        let def = parse_fileserver_args(&[]).unwrap();
        assert_eq!(def.workspace, None);
        assert_eq!(def.write_policy, M3FsWritePolicy::LakeQueryOnly);

        let custom = parse_fileserver_args(&[
            "--workspace".to_owned(),
            "/tmp/ws".to_owned(),
            "--write-policy".to_owned(),
            "drafts-and-lake-query".to_owned(),
        ])
        .unwrap();
        assert_eq!(custom.workspace, Some(PathBuf::from("/tmp/ws")));
        assert_eq!(custom.write_policy, M3FsWritePolicy::DraftsAndLakeQuery);

        assert!(
            parse_fileserver_args(&["--write-policy".to_owned(), "invalid".to_owned()]).is_err()
        );
        assert!(parse_fileserver_args(&["--unknown".to_owned()]).is_err());
    }

    #[test]
    fn resolve_fileserver_workspace_honors_priority_and_app_support_layout() {
        let root = std::env::temp_dir().join(format!(
            "m3_fs_cli_res_{}_{}",
            std::process::id(),
            m3_core::store::now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let direct_ws = root.join("direct_ws");
        fs::create_dir_all(direct_ws.join("workbench")).unwrap();
        fs::write(direct_ws.join("workbench/watchlist.json"), b"{}").unwrap();

        let support_dir = root.join("app_support");
        fs::create_dir_all(support_dir.join("workspace/workbench")).unwrap();
        fs::write(
            support_dir.join("workspace/workbench/watchlist.json"),
            b"{}",
        )
        .unwrap();

        // 1. Explicit --workspace wins over env vars.
        let p1 = resolve_fileserver_workspace_with(
            Some(&direct_ws),
            Some(support_dir.to_str().unwrap()),
            Some("/nonexistent"),
        )
        .unwrap();
        assert_eq!(p1.repo_root, direct_ws);

        // 2. ALAN_FILESERVER_DATA_DIR pointing at M3 AppSupport resolves its nested workspace/.
        let p2 = resolve_fileserver_workspace_with(
            None,
            Some(support_dir.to_str().unwrap()),
            Some("/nonexistent"),
        )
        .unwrap();
        assert_eq!(p2.repo_root, support_dir.join("workspace"));

        // 3. ALAN_FILESERVER_DATA_DIR pointing directly at a workspace root resolves it directly.
        let p3 = resolve_fileserver_workspace_with(None, Some(direct_ws.to_str().unwrap()), None)
            .unwrap();
        assert_eq!(p3.repo_root, direct_ws);

        // 4. M3_APP_SUPPORT_DIR fallback resolves nested workspace/.
        let p4 = resolve_fileserver_workspace_with(None, None, Some(support_dir.to_str().unwrap()))
            .unwrap();
        assert_eq!(p4.repo_root, support_dir.join("workspace"));

        let _ = fs::remove_dir_all(&root);
    }
}

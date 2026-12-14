//! `m3 backup` CLI subcommand handlers (`create`, `verify`, `restore`).

use anyhow::{Context, Result, bail};
use m3_core::{
    backup::{self, RestoreMode},
    storage,
    store::WorkspacePaths,
};
use serde_json::json;
use std::path::Path;

const BACKUP_USAGE: &str = "usage: m3 backup <create <DEST_DIR> | verify <BACKUP_DIR> | restore <BACKUP_DIR> --target <TARGET_DIR> [--replace]>";

pub(crate) fn cmd_backup_standalone(args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "verify" => cmd_backup_verify(rest),
        "restore" => cmd_backup_restore(rest),
        _ => bail!("{BACKUP_USAGE}"),
    }
}

pub(crate) fn cmd_backup(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "create" => cmd_backup_create(paths, rest),
        "verify" => cmd_backup_verify(rest),
        "restore" => cmd_backup_restore(rest),
        _ => bail!("{BACKUP_USAGE}"),
    }
}

fn cmd_backup_create(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut dest_dir: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            flag if flag.starts_with('-') => bail!("unknown backup create flag: {flag}"),
            value if dest_dir.is_none() => dest_dir = Some(value),
            extra => bail!("unexpected extra argument for backup create: {extra}"),
        }
    }
    let dest_dir = dest_dir.context("usage: m3 backup create <DEST_DIR>")?;
    let report = backup::create_workspace_backup(paths, Path::new(dest_dir))?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "backup_dir": report.backup_dir.display().to_string(),
            "manifest_path": report.manifest_path.display().to_string(),
            "schema_version": report.manifest.schema_version,
            "m3_version": report.manifest.m3_version,
            "created_at_ms": report.manifest.created_at_ms,
            "file_count": report.file_count,
            "total_bytes": report.total_bytes,
            "total_human": storage::format_bytes(report.total_bytes),
            "skipped_symlinks": report.skipped_symlinks,
        }
    }))
}

fn cmd_backup_verify(args: &[String]) -> Result<serde_json::Value> {
    let mut backup_dir: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            flag if flag.starts_with('-') => bail!("unknown backup verify flag: {flag}"),
            value if backup_dir.is_none() => backup_dir = Some(value),
            extra => bail!("unexpected extra argument for backup verify: {extra}"),
        }
    }
    let backup_dir = backup_dir.context("usage: m3 backup verify <BACKUP_DIR>")?;
    let report = backup::verify_workspace_backup(Path::new(backup_dir))?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "backup_dir": report.backup_dir.display().to_string(),
            "valid": true,
            "schema_version": report.schema_version,
            "m3_version": report.m3_version,
            "created_at_ms": report.created_at_ms,
            "verified_files": report.verified_files,
            "total_bytes": report.total_bytes,
            "total_human": storage::format_bytes(report.total_bytes),
        }
    }))
}

fn cmd_backup_restore(args: &[String]) -> Result<serde_json::Value> {
    let mut backup_dir: Option<&str> = None;
    let mut target_dir: Option<&str> = None;
    let mut replace = false;

    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "--target" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .context("missing value for --target (expected <TARGET_DIR>)")?;
                target_dir = Some(value.as_str());
            }
            "--replace" => replace = true,
            flag if flag.starts_with('-') => bail!("unknown backup restore flag: {flag}"),
            value if backup_dir.is_none() => backup_dir = Some(value),
            extra => bail!("unexpected extra argument for backup restore: {extra}"),
        }
        idx += 1;
    }

    let backup_dir = backup_dir
        .context("usage: m3 backup restore <BACKUP_DIR> --target <TARGET_DIR> [--replace]")?;
    let target_dir =
        target_dir.context("missing required --target <TARGET_DIR> for m3 backup restore")?;
    let mode = if replace {
        RestoreMode::ReplaceExisting
    } else {
        RestoreMode::IntoCopy
    };

    let report =
        backup::restore_workspace_backup(Path::new(backup_dir), Path::new(target_dir), mode)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "backup_dir": report.backup_dir.display().to_string(),
            "target_root": report.target_root.display().to_string(),
            "mode": report.mode,
            "restored_files": report.restored_files,
            "restored_bytes": report.restored_bytes,
            "restored_human": storage::format_bytes(report.restored_bytes),
            "safety_snapshot_dir": report.safety_snapshot_dir.map(|p| p.display().to_string()),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{run, run_standalone};
    use m3_core::store;
    use std::fs;

    #[test]
    fn cli_backup_create_verify_restore_and_tamper_rejection() -> Result<()> {
        let base = std::env::temp_dir().join(format!(
            "m3-cli-backup-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&base);
        let ws_root = base.join("ws");
        let backup_dir = base.join("bundle");
        let copy_dir = base.join("restored-copy");
        let live_dir = base.join("live-target");

        let paths = WorkspacePaths::from_root(ws_root.clone());
        fs::create_dir_all(paths.dossiers_dir())?;
        fs::create_dir_all(paths.lake_preserved_raw_sec_dir())?;
        fs::write(
            paths.watchlist_path(),
            br#"{"schema_version":1,"companies":[]}"#,
        )?;
        fs::write(paths.dossier_path("AAPL"), br#"{"ticker":"AAPL"}"#)?;
        fs::write(
            paths
                .lake_preserved_raw_sec_dir()
                .join("CIK0000320193.json"),
            br#"{"cik":"0000320193"}"#,
        )?;

        let created = run(
            &paths,
            &[
                "backup".into(),
                "create".into(),
                backup_dir.display().to_string(),
            ],
        )?;
        assert_eq!(created["ok"], true);
        assert_eq!(created["data"]["file_count"], 3);

        // `verify` and `restore` work standalone without an initialized workspace.
        let verified = run_standalone(&[
            "backup".into(),
            "verify".into(),
            backup_dir.display().to_string(),
        ])
        .context("backup verify must be handled standalone")??;
        assert_eq!(verified["ok"], true);
        assert_eq!(verified["data"]["valid"], true);
        assert_eq!(verified["data"]["verified_files"], 3);

        let restored = run_standalone(&[
            "backup".into(),
            "restore".into(),
            backup_dir.display().to_string(),
            "--target".into(),
            copy_dir.display().to_string(),
        ])
        .context("backup restore must be handled standalone")??;
        assert_eq!(restored["ok"], true);
        assert_eq!(restored["data"]["mode"], "into_copy");
        assert_eq!(restored["data"]["restored_files"], 3);
        assert_eq!(
            fs::read(copy_dir.join("workbench/watchlist.json"))?,
            fs::read(paths.watchlist_path())?
        );

        // Seed live target, tamper backup, verify restore --replace aborts and preserves original.
        fs::create_dir_all(live_dir.join("workbench"))?;
        let sentinel = br#"{"sentinel":"intact"}"#;
        fs::write(live_dir.join("workbench/watchlist.json"), sentinel)?;

        let tampered = backup_dir.join("files/workbench/watchlist.json");
        fs::write(&tampered, b"corrupted")?;

        assert!(
            run_standalone(&[
                "backup".into(),
                "verify".into(),
                backup_dir.display().to_string(),
            ])
            .context("standalone verify")?
            .is_err()
        );
        assert!(
            run_standalone(&[
                "backup".into(),
                "restore".into(),
                backup_dir.display().to_string(),
                "--target".into(),
                live_dir.display().to_string(),
                "--replace".into(),
            ])
            .context("standalone restore")?
            .is_err()
        );
        assert_eq!(
            fs::read(live_dir.join("workbench/watchlist.json"))?,
            sentinel
        );

        let _ = fs::remove_dir_all(&base);
        Ok(())
    }
}

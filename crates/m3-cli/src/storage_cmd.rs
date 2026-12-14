//! `m3 storage` CLI subcommand handlers (`status`, `audit`, `clean [--dry-run]`).

use anyhow::{Context, Result};
use m3_core::{
    app_config,
    storage::{self, StorageCategory, StorageReport},
    store::WorkspacePaths,
};
use serde_json::json;

fn storage_report_to_json(report: &StorageReport) -> serde_json::Value {
    let categories = report
        .categories
        .iter()
        .map(|cat| {
            json!({
                "category": cat.category,
                "bytes": cat.bytes,
                "human": storage::format_bytes(cat.bytes),
                "file_count": cat.file_count,
                "cleanable": cat.cleanable,
                "policy": cat.policy,
                "policy_reason": cat.policy_reason,
                "protected_records": cat.protected_records,
                "reveal_path": cat.reveal_path.display().to_string(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "total_bytes": report.total_bytes,
        "total_human": storage::format_bytes(report.total_bytes),
        "cleanable_bytes": report.cleanable_bytes,
        "cleanable_human": storage::format_bytes(report.cleanable_bytes),
        "protected_bytes": report.protected_bytes,
        "protected_human": storage::format_bytes(report.protected_bytes),
        "scanned_at_ms": report.scanned_at_ms,
        "categories": categories,
    })
}

fn storage_audit_to_json(audit: &storage::StorageCleanupAudit) -> serde_json::Value {
    json!({
        "storage": storage_report_to_json(&audit.report),
        "cleanable_categories": audit.cleanable_categories,
        "blocked_categories": audit.blocked_categories,
        "protected_categories": audit.protected_categories,
        "preserved_sec_snapshot_files": audit.preserved_sec_snapshot_files,
        "preserved_sec_snapshot_bytes": audit.preserved_sec_snapshot_bytes,
        "preserved_sec_snapshot_human": storage::format_bytes(audit.preserved_sec_snapshot_bytes),
        "lake_mixed_tables": audit.lake_mixed_tables,
        "lake_audit_warning": audit.lake_audit_warning,
    })
}

fn parse_storage_clean_targets(raw: &str) -> Result<Vec<StorageCategory>> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "sec_bulk_archives" | "sec-bulk" => Ok(vec![StorageCategory::SecBulkArchives]),
        "sec_filings_cache" | "sec-filings" => Ok(vec![StorageCategory::SecFilingsCache]),
        "duckdb_lakehouse" | "duck_db_lakehouse" | "duckdb" => {
            Ok(vec![StorageCategory::DuckDbLakehouse])
        }
        "quotes_and_cache" | "quotes" => Ok(vec![StorageCategory::QuotesAndCache]),
        "personal_workbench" | "workbench" => Ok(vec![StorageCategory::PersonalWorkbench]),
        "all" => Ok(vec![
            StorageCategory::SecBulkArchives,
            StorageCategory::SecFilingsCache,
            StorageCategory::QuotesAndCache,
        ]),
        _ => anyhow::bail!(
            "unknown storage category `{raw}`; use sec_bulk_archives | sec_filings_cache | quotes_and_cache | all"
        ),
    }
}

pub(crate) fn cmd_storage(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let updater_dir = app_config::M3Paths::resolve().ok().map(|p| p.updater_dir());
    cmd_storage_with_updater(paths, args, updater_dir.as_deref())
}

pub(crate) fn cmd_storage_with_updater(
    paths: &WorkspacePaths,
    args: &[String],
    updater_dir: Option<&std::path::Path>,
) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "status" => {
            if let Some(unexpected) = rest.first() {
                anyhow::bail!("unknown storage status argument: {unexpected}");
            }
            let report = storage::scan_workspace_storage(paths, updater_dir);
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": storage_report_to_json(&report),
            }))
        }
        "audit" => {
            if let Some(unexpected) = rest.first() {
                anyhow::bail!("unknown storage audit argument: {unexpected}");
            }
            let audit = storage::audit_workspace_storage(paths, updater_dir);
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": storage_audit_to_json(&audit),
            }))
        }
        "clean" => {
            let mut dry_run = false;
            let mut target_raw: Option<&str> = None;
            for arg in rest {
                match arg.as_str() {
                    "--dry-run" => dry_run = true,
                    flag if flag.starts_with('-') => {
                        anyhow::bail!("unknown storage clean flag: {flag}");
                    }
                    value if target_raw.is_none() => target_raw = Some(value),
                    extra => {
                        anyhow::bail!("unexpected extra argument for storage clean: {extra}");
                    }
                }
            }
            let target_raw =
                target_raw.context("usage: m3 storage clean <CATEGORY|all> [--dry-run]")?;
            let targets = parse_storage_clean_targets(target_raw)?;
            if dry_run {
                let audit = storage::audit_workspace_storage(paths, updater_dir);
                let planned = targets
                    .iter()
                    .filter_map(|target| {
                        audit
                            .report
                            .categories
                            .iter()
                            .find(|c| c.category == *target)
                    })
                    .map(|cat| {
                        let would_free = if cat.cleanable { cat.bytes } else { 0 };
                        json!({
                            "category": cat.category,
                            "cleanable": cat.cleanable,
                            "policy": cat.policy,
                            "policy_reason": cat.policy_reason,
                            "would_free_bytes": would_free,
                            "would_free_human": storage::format_bytes(would_free),
                            "protected_records": cat.protected_records,
                        })
                    })
                    .collect::<Vec<_>>();
                let would_free_bytes: u64 = targets
                    .iter()
                    .filter_map(|target| {
                        audit
                            .report
                            .categories
                            .iter()
                            .find(|c| c.category == *target && c.cleanable)
                    })
                    .map(|c| c.bytes)
                    .sum();
                return Ok(json!({
                    "schema_version": 1,
                    "ok": true,
                    "data": {
                        "dry_run": true,
                        "targets": planned,
                        "would_free_bytes": would_free_bytes,
                        "would_free_human": storage::format_bytes(would_free_bytes),
                        "audit": storage_audit_to_json(&audit),
                    }
                }));
            }
            let mut freed_bytes = 0u64;
            for category in &targets {
                let freed = storage::clean_storage_category(paths, updater_dir, *category)?;
                freed_bytes = freed_bytes.saturating_add(freed);
            }
            let after = storage::scan_workspace_storage(paths, updater_dir);
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": {
                    "cleaned_categories": targets,
                    "freed_bytes": freed_bytes,
                    "freed_human": storage::format_bytes(freed_bytes),
                    "storage": storage_report_to_json(&after),
                }
            }))
        }
        _ => anyhow::bail!("usage: m3 storage [status | audit | clean <CATEGORY|all> [--dry-run]]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run;
    use m3_core::store;
    use std::fs;

    #[test]
    fn cli_storage_status_audit_and_clean_protects_workbench_and_mixed_duckdb() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-storage-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        let paths = WorkspacePaths::from_root(dir.clone());
        fs::create_dir_all(paths.lake_raw_sec_dir()).unwrap();
        fs::create_dir_all(paths.lake_preserved_raw_sec_dir()).unwrap();
        fs::create_dir_all(paths.data_dir.join("raw")).unwrap();
        fs::create_dir_all(&paths.workbench_dir).unwrap();

        fs::write(paths.lake_raw_sec_dir().join("bulk.zip"), vec![b's'; 1500]).unwrap();
        let preserved_snap = paths
            .lake_preserved_raw_sec_dir()
            .join("CIK0000320193-abc.json");
        fs::write(&preserved_snap, vec![b'p'; 250]).unwrap();
        fs::write(paths.data_dir.join("raw/prices.json"), vec![b'q'; 400]).unwrap();
        let lake_db = paths.lake_db_path();
        fs::create_dir_all(paths.lake_dir()).unwrap();
        fs::write(&lake_db, vec![b'd'; 300]).unwrap();
        let watchlist = paths.workbench_dir.join("watchlist.json");
        fs::write(&watchlist, br#"{"schema_version":1,"companies":[]}"#).unwrap();
        let wl_len = fs::metadata(&watchlist).unwrap().len();

        let status = cmd_storage_with_updater(&paths, &["status".into()], None).unwrap();
        assert_eq!(status["schema_version"], 1);
        assert_eq!(status["ok"], true);
        assert_eq!(status["data"]["cleanable_bytes"].as_u64().unwrap(), 1900);
        assert_eq!(
            status["data"]["protected_bytes"].as_u64().unwrap(),
            300 + 250 + wl_len
        );

        let audit = cmd_storage_with_updater(&paths, &["audit".into()], None).unwrap();
        assert_eq!(audit["ok"], true);
        assert_eq!(audit["data"]["preserved_sec_snapshot_files"], 1);
        assert_eq!(audit["data"]["preserved_sec_snapshot_bytes"], 250);
        assert_eq!(
            audit["data"]["blocked_categories"],
            json!(["duck_db_lakehouse"])
        );

        let dry_run = cmd_storage_with_updater(
            &paths,
            &["clean".into(), "all".into(), "--dry-run".into()],
            None,
        )
        .unwrap();
        assert_eq!(dry_run["ok"], true);
        assert_eq!(dry_run["data"]["dry_run"], true);
        assert_eq!(dry_run["data"]["would_free_bytes"], 1900);
        assert!(paths.lake_raw_sec_dir().join("bulk.zip").exists());

        let via_run = run(&paths, &["storage".into(), "status".into()]).unwrap();
        assert_eq!(via_run["ok"], true);

        let blocked_err =
            cmd_storage_with_updater(&paths, &["clean".into(), "personal_workbench".into()], None)
                .unwrap_err();
        assert!(blocked_err.to_string().contains("protected"));
        assert!(watchlist.exists());

        let blocked_db_err =
            cmd_storage_with_updater(&paths, &["clean".into(), "duckdb_lakehouse".into()], None)
                .unwrap_err();
        assert!(blocked_db_err.to_string().contains("research_runs"));
        assert!(lake_db.exists());

        let cleaned_sec =
            cmd_storage_with_updater(&paths, &["clean".into(), "sec_bulk_archives".into()], None)
                .unwrap();
        assert_eq!(cleaned_sec["ok"], true);
        assert_eq!(cleaned_sec["data"]["freed_bytes"], 1500);
        assert!(watchlist.exists());
        assert!(preserved_snap.exists());

        let cleaned_all =
            cmd_storage_with_updater(&paths, &["clean".into(), "all".into()], None).unwrap();
        assert_eq!(cleaned_all["ok"], true);
        assert_eq!(cleaned_all["data"]["freed_bytes"], 400);
        assert_eq!(cleaned_all["data"]["storage"]["cleanable_bytes"], 0);
        assert!(watchlist.exists());
        assert!(lake_db.exists());
        assert!(preserved_snap.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}

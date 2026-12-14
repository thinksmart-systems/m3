//! `m3 discovery` CLI subcommand handler (P1 first-run discovery without LLM).

use anyhow::{Context, Result, bail};
use m3_core::{
    discovery::{self, DiscoveryOptions},
    store::WorkspacePaths,
};
use serde_json::json;

const DISCOVERY_USAGE: &str = "usage: m3 discovery [--limit N] [--query TEXT] [--demo] [--exclude TICKER] [--scanning] [--offline REASON]";

pub(crate) fn cmd_discovery(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut options = DiscoveryOptions::default();
    let mut idx = 0usize;

    while idx < args.len() {
        match args[idx].as_str() {
            "--limit" => {
                idx += 1;
                let raw = args
                    .get(idx)
                    .context("missing value for --limit (expected positive integer)")?;
                let parsed: usize = raw
                    .parse()
                    .with_context(|| format!("invalid --limit `{raw}`; expected integer"))?;
                if parsed == 0 {
                    bail!("--limit must be at least 1");
                }
                options.limit = parsed;
            }
            "--query" => {
                idx += 1;
                let raw = args
                    .get(idx)
                    .context("missing value for --query (expected search text)")?;
                options.query = Some(raw.clone());
            }
            "--exclude" => {
                idx += 1;
                let raw = args
                    .get(idx)
                    .context("missing value for --exclude (expected ticker)")?;
                options.exclude_tickers.push(raw.clone());
            }
            "--demo" => {
                options.demo = true;
            }
            "--scanning" => {
                options.is_scanning = true;
            }
            "--offline" => {
                idx += 1;
                let raw = args
                    .get(idx)
                    .context("missing value for --offline (expected reason text)")?;
                options.offline_reason = Some(raw.clone());
            }
            flag if flag.starts_with('-') => {
                bail!("unknown discovery flag: {flag}\n{DISCOVERY_USAGE}");
            }
            extra => {
                bail!("unexpected argument for discovery: {extra}\n{DISCOVERY_USAGE}");
            }
        }
        idx += 1;
    }

    let feed = discovery::build_discovery_feed(paths, None, &options)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": feed,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_empty_workspace(label: &str) -> WorkspacePaths {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3_cli_discovery_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        WorkspacePaths::from_root(root)
    }

    #[test]
    fn cli_discovery_demo_and_empty_workspace_are_readonly() {
        let paths = temp_empty_workspace("demo");

        // 1. Empty workspace without LLM or lakehouse -> distinct scanning state, zero mutations.
        let empty_res = cmd_discovery(&paths, &[]).unwrap();
        assert_eq!(empty_res["ok"], true);
        assert_eq!(empty_res["data"]["state"]["kind"], "scanning");
        assert_eq!(empty_res["data"]["llm_required"], false);
        assert_eq!(empty_res["data"]["mutates_personal_watchlist"], false);

        // 2. Offline hint -> distinct offline state.
        let offline_res = cmd_discovery(
            &paths,
            &["--offline".to_owned(), "network unreachable".to_owned()],
        )
        .unwrap();
        assert_eq!(offline_res["data"]["state"]["kind"], "offline");

        // 3. Demo mode -> expensive stable candidate included + cheap incomplete held back.
        let demo_res = cmd_discovery(
            &paths,
            &["--demo".to_owned(), "--limit".to_owned(), "3".to_owned()],
        )
        .unwrap();
        assert_eq!(demo_res["data"]["demo_mode"], true);
        assert_eq!(demo_res["data"]["state"]["kind"], "ready");
        assert_eq!(demo_res["data"]["candidates"].as_array().unwrap().len(), 1);
        assert_eq!(demo_res["data"]["candidates"][0]["is_expensive"], true);
        assert_eq!(
            demo_res["data"]["incomplete_skipped"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // Personal files must remain untouched/non-existent.
        assert!(!paths.watchlist_path().exists());
        assert!(!paths.dossiers_dir().exists());
        assert!(!paths.journal_path().exists());
        assert!(!paths.lake_db_path().exists());

        let _ = fs::remove_dir_all(&paths.repo_root);
    }
}

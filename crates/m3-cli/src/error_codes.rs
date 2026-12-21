use m3_core::{lake, store};
use serde_json::{Value, json};

/// Builds the canonical structured JSON error envelope shared by CLI (`--json`) and MCP tool calls:
/// `{ schema_version: 1, ok: false, error_code, error, remediation? }`.
pub(crate) fn error_payload(err: &anyhow::Error) -> Value {
    for cause in err.chain() {
        if let Some(gate_err) = cause.downcast_ref::<store::FeynmanGateError>() {
            return build_payload(
                gate_err.code(),
                gate_err.message.clone(),
                Some(gate_err.remediation.as_str()),
            );
        }
        if let Some(lock_err) = cause.downcast_ref::<lake::DuckDbLockError>() {
            return build_payload(
                lock_err.code(),
                format!(
                    "m3.duckdb at {} is locked by another process ({})",
                    lock_err.path.display(),
                    lock_err.detail
                ),
                Some(&lock_err.remediation()),
            );
        }
    }

    let rendered = format!("{err:#}");
    let lower = rendered.to_ascii_lowercase();

    if lake::is_duckdb_lock_error(&rendered) {
        return build_payload(
            lake::DUCKDB_LOCKED_ERROR_CODE,
            rendered,
            Some(
                "Another process (such as M3.app or `m3 universe sync`) holds the DuckDB write lock. Retry shortly or wait for it to finish.",
            ),
        );
    }

    if rendered.contains("观察池中不存在") || lower.contains("not in watchlist") {
        return build_payload(
            "TICKER_NOT_IN_WATCHLIST",
            rendered,
            Some(
                "Add the ticker to the watchlist first with `m3 add <TICKER> --bucket watch` (or `m3_watchlist_add`).",
            ),
        );
    }

    if (rendered.contains("未找到") && rendered.contains("审讯档案"))
        || lower.contains("dossier not found")
    {
        return build_payload(
            "DOSSIER_NOT_FOUND",
            rendered,
            Some(
                "Add the ticker to your watchlist (`m3 add <TICKER> --bucket watch`) to initialize its dossier.",
            ),
        );
    }

    if lower.contains("invalid bucket") {
        return build_payload(
            "INVALID_BUCKET",
            rendered,
            Some("Use one of: core, in, watch, out, too_hard."),
        );
    }

    if lower.contains("invalid journal action") {
        return build_payload(
            "INVALID_ACTION",
            rendered,
            Some("Use one of: wait, out, too_hard, paper_buy, paper_sell."),
        );
    }

    if lower.contains("budget")
        || lower.contains("quota")
        || rendered.contains("预算")
        || rendered.contains("配额")
    {
        return build_payload(
            "BUDGET_EXCEEDED",
            rendered,
            Some(
                "Check or raise limits in workbench/budget.json, or retry after the quota window resets.",
            ),
        );
    }

    if lower.contains("universe lake has not been synced")
        || lower.contains("lakehouse has not been synced")
    {
        return build_payload(
            "LAKE_NOT_SYNCED",
            rendered,
            Some("Run `m3 universe sync` first to populate the local DuckDB lakehouse."),
        );
    }

    if (lower.contains("workspace")
        && (lower.contains("not found")
            || lower.contains("not initialized")
            || lower.contains("not configured")))
        || rendered.contains("未初始化")
    {
        return build_payload(
            "WORKSPACE_NOT_FOUND",
            rendered,
            Some("Run `m3 workspace init` or pass `--workspace <PATH>`."),
        );
    }

    if lower.starts_with("usage:")
        || lower.contains("unknown ")
        || lower.contains("requires ")
        || lower.contains("invalid ")
        || lower.contains("must be between")
    {
        return build_payload("INVALID_ARGUMENT", rendered, None);
    }

    build_payload("INTERNAL_ERROR", rendered, None)
}

fn build_payload(code: &str, error: String, remediation: Option<&str>) -> Value {
    match remediation {
        Some(rem) if !rem.trim().is_empty() => json!({
            "schema_version": 1,
            "ok": false,
            "error_code": code,
            "error": error,
            "remediation": rem,
        }),
        _ => json!({
            "schema_version": 1,
            "ok": false,
            "error_code": code,
            "error": error,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn error_payload_classifies_typed_and_domain_errors_with_remediation() {
        let lock_err: anyhow::Error = Err::<(), _>(anyhow::Error::new(lake::DuckDbLockError {
            path: std::path::PathBuf::from("/tmp/m3.duckdb"),
            detail: "IO Error: Could not set lock on file".into(),
        }))
        .context("failed to open m3.duckdb before updating watchlist")
        .unwrap_err();
        let lock_json = error_payload(&lock_err);
        assert_eq!(lock_json["ok"], false);
        assert_eq!(lock_json["error_code"], "DUCKDB_LOCKED");
        assert!(lock_json["remediation"].as_str().is_some());

        for (msg, expected_code, expects_remediation) in [
            ("观察池中不存在 NVDA", "TICKER_NOT_IN_WATCHLIST", true),
            ("未找到 NVDA 的审讯档案", "DOSSIER_NOT_FOUND", true),
            ("invalid bucket foo", "INVALID_BUCKET", true),
            ("invalid journal action buy", "INVALID_ACTION", true),
            ("daily research budget exceeded", "BUDGET_EXCEEDED", true),
            (
                "universe lake has not been synced yet",
                "LAKE_NOT_SYNCED",
                true,
            ),
            ("workspace not initialized", "WORKSPACE_NOT_FOUND", true),
            ("unknown report flag: --bogus", "INVALID_ARGUMENT", false),
        ] {
            let payload = error_payload(&anyhow::anyhow!(msg));
            assert_eq!(payload["ok"], false, "msg={msg}");
            assert_eq!(payload["error_code"], expected_code, "msg={msg}");
            assert_eq!(
                payload.get("remediation").is_some(),
                expects_remediation,
                "msg={msg}"
            );
        }
    }
}

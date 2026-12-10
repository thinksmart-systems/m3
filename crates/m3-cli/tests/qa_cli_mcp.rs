//! Black-box integration tests automating `skills/m3-qa` Steps 2 & 4.
//!
//! Invokes the real `m3` binary against an isolated temporary workspace (`M3_REPO_ROOT`)
//! without ever touching or contaminating the repository's real `workbench/` or `data/`.

use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempWorkspace {
    root: PathBuf,
}

impl TempWorkspace {
    fn new(tag: &str) -> Result<Self> {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("m3-cli-qa-{tag}-{}-{seq}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        fs::create_dir_all(root.join("workbench/dossiers"))?;
        fs::create_dir_all(root.join("workbench/memos"))?;
        fs::create_dir_all(root.join("workbench/industries"))?;
        fs::create_dir_all(root.join("data/munger/computed"))?;

        // Seed canonical watchlist.json (bucket = "core"), journal.json, dossier, memo, industry.
        fs::write(
            root.join("workbench/watchlist.json"),
            r#"{
  "schema_version": 1,
  "benchmark_symbol": "^GSPC",
  "default_target_return_pct": "10",
  "companies": [
    {
      "ticker": "COST",
      "name": "Costco Wholesale Corporation",
      "bucket": "core",
      "source": "sec_edgar",
      "cik": "0000909832",
      "currency": "USD",
      "circle": "Membership Warehouse Club",
      "too_hard_reason": null,
      "assumptions": {
        "multiple_low": "24",
        "multiple_high": "30",
        "target_return_pct": "10",
        "expected_growth_pct": "8"
      }
    }
  ]
}
"#,
        )?;

        fs::write(
            root.join("workbench/journal.json"),
            r#"{
  "schema_version": 1,
  "account_note": "PAPER RESEARCH",
  "currency": "USD",
  "starting_cash": "100000",
  "cash_balance": "100000",
  "benchmark_symbol": "^GSPC",
  "benchmark_start_price": null,
  "positions": [],
  "entries": []
}
"#,
        )?;

        fs::write(
            root.join("workbench/dossiers/COST.json"),
            r#"{
  "schema_version": 1,
  "ticker": "COST",
  "name": "Costco Wholesale Corporation",
  "updated_at": "2026-01-01",
  "draft_source": "agent_draft",
  "three_sentence_business": "Membership warehouse club.",
  "latticework": {
    "microeconomics": "Scale economies shared.",
    "ecology": "Low-cost warehouse club.",
    "psychology_incentives": "Membership renewal flywheel.",
    "capital_allocation": "Disciplined store expansion."
  },
  "premortem": ["Valuation compression risk."],
  "open_questions": ["Target strike multiple?"],
  "human_judgment": {
    "pending_human_review": false,
    "my_stance": "core_compounder",
    "weight_rationale": "Durable membership economics",
    "falsification_metrics": [
      "US/Canada renewal rate < 90%"
    ],
    "feynman_checked_at": null
  }
}
"#,
        )?;

        fs::write(
            root.join("workbench/memos/COST.md"),
            "# COST Living Research Memo\n\n## Human Notes\nQA check: keep intact.\n",
        )?;

        fs::write(
            root.join("workbench/industries/retail.json"),
            r#"{
  "slug": "retail",
  "title": "Membership & Scale Retail",
  "status": "studying",
  "sic_codes": [5331],
  "keywords": ["warehouse club", "membership fee"],
  "bound_tickers": ["COST"],
  "multiple_low": "20",
  "multiple_high": "28",
  "key_kpis": ["Renewal Rate", "Sales per Sq Ft"],
  "feynman_questions": ["Why doesn't Costco raise gross margin above ~11%?"],
  "feynman_checked": [false],
  "human_notes": ""
}
"#,
        )?;

        Ok(Self { root })
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn m3_bin() -> &'static str {
    env!("CARGO_BIN_EXE_m3")
}

fn run_m3_json(ws: &Path, args: &[&str]) -> Result<Value> {
    let output = Command::new(m3_bin())
        .env("M3_REPO_ROOT", ws)
        .env("M3_NO_UPDATE_CHECK", "1")
        .arg("--json")
        .args(args)
        .output()
        .with_context(|| format!("failed to invoke m3 --json {}", args.join(" ")))?;

    let stdout = String::from_utf8(output.stdout).context("m3 stdout is not utf-8")?;
    let stderr = String::from_utf8(output.stderr).context("m3 stderr is not utf-8")?;
    anyhow::ensure!(
        !stdout.trim().is_empty(),
        "m3 --json {} produced empty stdout (status={}, stderr={})",
        args.join(" "),
        output.status,
        stderr
    );
    let parsed: Value = serde_json::from_str(&stdout).with_context(|| {
        format!(
            "m3 --json {} stdout was not valid JSON:\n{stdout}\nstderr:\n{stderr}",
            args.join(" ")
        )
    })?;
    Ok(parsed)
}

fn run_mcp_session(ws: &Path, extra_args: &[&str], requests: &[&str]) -> Result<Vec<Value>> {
    let mut cmd = Command::new(m3_bin());
    cmd.env("M3_REPO_ROOT", ws)
        .env("M3_NO_UPDATE_CHECK", "1")
        .arg("mcp")
        .arg("--workspace")
        .arg(ws)
        .args(extra_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().context("failed to spawn m3 mcp")?;
    if let Some(mut stdin) = child.stdin.take() {
        for req in requests {
            writeln!(stdin, "{req}")?;
        }
        stdin.flush()?;
    }

    let output = child.wait_with_output().context("wait for m3 mcp")?;
    let stdout = String::from_utf8(output.stdout).context("m3 mcp stdout is not utf-8")?;
    let stderr = String::from_utf8(output.stderr).context("m3 mcp stderr is not utf-8")?;
    anyhow::ensure!(
        output.status.success(),
        "m3 mcp exited non-zero ({}): stderr={stderr}",
        output.status
    );

    // Every non-empty stdout line must be pure JSON-RPC 2.0 (zero diagnostic pollution).
    let mut responses = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val: Value = serde_json::from_str(trimmed).with_context(|| {
            format!("non-JSON diagnostic pollution on m3 mcp stdout: {trimmed}")
        })?;
        anyhow::ensure!(
            val.get("jsonrpc").and_then(Value::as_str) == Some("2.0"),
            "stdout line missing jsonrpc=2.0: {val}"
        );
        responses.push(val);
    }
    Ok(responses)
}

#[test]
fn qa_step2_cli_json_doctor_research_status_and_watchlist() -> Result<()> {
    let ws = TempWorkspace::new("step2")?;
    let canon_ws = ws.path().canonicalize()?;

    // 1. m3 --json doctor
    let doctor = run_m3_json(ws.path(), &["doctor"])?;
    assert_eq!(
        doctor.get("schema_version").and_then(Value::as_u64),
        Some(1)
    );
    let ws_root = doctor
        .pointer("/data/workspace/root")
        .and_then(Value::as_str)
        .context("missing data.workspace.root")?;
    assert_eq!(PathBuf::from(ws_root).canonicalize()?, canon_ws);

    let checks = doctor
        .pointer("/data/checks")
        .and_then(Value::as_array)
        .context("missing data.checks")?;
    assert!(
        checks
            .iter()
            .any(|c| c.get("id").and_then(Value::as_str) == Some("alan_connection")),
        "doctor checks missing alan_connection: {checks:?}"
    );
    let stale_check = checks
        .iter()
        .find(|c| c.get("id").and_then(Value::as_str) == Some("stale_research_runs"))
        .context("doctor checks missing stale_research_runs")?;
    assert_eq!(stale_check.get("ok").and_then(Value::as_bool), Some(true));

    // 2. m3 --json research status
    let research_status = run_m3_json(ws.path(), &["research", "status"])?;
    assert_eq!(
        research_status.get("ok").and_then(Value::as_bool),
        Some(true)
    );
    assert!(
        research_status
            .pointer("/data/reclaimed_stale_runs")
            .is_some(),
        "research status missing data.reclaimed_stale_runs: {research_status}"
    );

    // 3. m3 --json status
    let status = run_m3_json(ws.path(), &["status"])?;
    assert_eq!(status.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        status.get("schema_version").and_then(Value::as_u64),
        Some(1)
    );

    Ok(())
}

#[test]
fn qa_step4_mcp_full_capability_and_read_only_contracts() -> Result<()> {
    let ws = TempWorkspace::new("step4")?;

    // 1. Full-capability MCP server (default mode)
    let full_responses = run_mcp_session(
        ws.path(),
        &[],
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"m3_alan_status","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"m3_alan_session_show","arguments":{"scope":"company:COST"}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"m3_falsification_update","arguments":{"ticker":"COST","action":"add","metric":"US/Canada renewal rate < 88%"}}}"#,
        ],
    )?;
    assert_eq!(full_responses.len(), 5, "expected 5 JSON-RPC responses");

    let tools = full_responses[1]
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .context("missing tools/list result.tools")?;
    assert_eq!(tools.len(), 40, "default MCP mode must expose 40 tools");

    let readonly_count = tools
        .iter()
        .filter(|t| {
            t.pointer("/annotations/readOnlyHint")
                .and_then(Value::as_bool)
                == Some(true)
        })
        .count();
    let action_count = tools
        .iter()
        .filter(|t| {
            t.pointer("/annotations/readOnlyHint")
                .and_then(Value::as_bool)
                == Some(false)
        })
        .count();
    let destructive_count = tools
        .iter()
        .filter(|t| {
            t.pointer("/annotations/destructiveHint")
                .and_then(Value::as_bool)
                != Some(false)
        })
        .count();
    assert_eq!(readonly_count, 24, "expected 24 readOnlyHint=true tools");
    assert_eq!(action_count, 16, "expected 16 readOnlyHint=false tools");
    assert_eq!(
        destructive_count, 0,
        "all tools must have destructiveHint=false"
    );

    for (idx, resp) in full_responses[2..].iter().enumerate() {
        assert_eq!(
            resp.pointer("/result/isError").and_then(Value::as_bool),
            Some(false),
            "tool call response #{} failed: {resp}",
            idx + 3
        );
    }

    // Verify COST dossier preserved human_judgment.feynman_checked_at = null & my_stance
    // while appending the new falsification metric.
    let dossier_raw = fs::read_to_string(ws.path().join("workbench/dossiers/COST.json"))?;
    let dossier: Value = serde_json::from_str(&dossier_raw)?;
    assert_eq!(
        dossier
            .pointer("/human_judgment/my_stance")
            .and_then(Value::as_str),
        Some("core_compounder")
    );
    assert!(
        dossier
            .pointer("/human_judgment/feynman_checked_at")
            .is_some_and(Value::is_null),
        "feynman_checked_at must remain null"
    );
    let metrics = dossier
        .pointer("/human_judgment/falsification_metrics")
        .and_then(Value::as_array)
        .context("missing falsification_metrics")?;
    assert!(
        metrics
            .iter()
            .any(|m| m.as_str() == Some("US/Canada renewal rate < 88%")),
        "new falsification metric not persisted: {metrics:?}"
    );

    // 2. --read-only MCP mode
    let ro_responses = run_mcp_session(
        ws.path(),
        &["--read-only"],
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"m3_watchlist_add","arguments":{"ticker":"MCO","bucket":"watch"}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"m3_falsification_update","arguments":{"ticker":"COST","action":"add","metric":"Should be rejected"}}}"#,
        ],
    )?;
    assert_eq!(
        ro_responses.len(),
        4,
        "expected 4 JSON-RPC responses in read-only mode"
    );

    let ro_tools = ro_responses[1]
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .context("missing read-only tools/list result.tools")?;
    assert_eq!(ro_tools.len(), 24, "--read-only mode must expose 24 tools");
    assert!(
        ro_tools.iter().all(|t| {
            t.pointer("/annotations/readOnlyHint")
                .and_then(Value::as_bool)
                == Some(true)
        }),
        "every tool in --read-only mode must have readOnlyHint=true"
    );

    for (id, resp) in [(3, &ro_responses[2]), (4, &ro_responses[3])] {
        assert_eq!(
            resp.pointer("/error/code").and_then(Value::as_i64),
            Some(-32602),
            "read-only mode must reject write tool (id={id}) with -32602, got: {resp}"
        );
    }

    Ok(())
}

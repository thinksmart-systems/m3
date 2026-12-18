//! L2 Multi-perspective Deep Research orchestrator built on `alan-app-sdk` (`/mnt/m3` RO).
//!
//! - Enforces a hard pre-flight budget gate (`budget::evaluate_budget_gate` + `LakeDb::monthly_budget_usage`)
//!   before launching any Alan analyst session or invoking any LLM.
//! - Runs 4 parallel analyst sessions (`Moat`, `Accounting`, `LatentPeers`, `Premortem`)
//!   over `alan-app-sdk` with `/mnt/m3` mounted read-only (`MountAccess::ReadOnly`).
//! - Synthesizes deterministic financial facts (`store::recompute_ticker` / `LakeDb::query_peers`),
//!   `SignalEvidence` citations (`LakeDb::search_similar` / `doc_chunks`), and the 4 analyst perspectives
//!   into an atomic Living Research Memo at `workbench/memos/<SAFE_TICKER>.md`, preserving any
//!   human-authored `## Human Notes` footer verbatim.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;

use anyhow::Result;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::alan_client::M3AlanBackend;
use crate::alan_interrogator::friendly_m3_credentials_error;
use crate::budget::{self, BudgetConfig};
use crate::lake::{LakeDb, PeerComparison, UniverseRow};
use crate::lake_l1::SignalEvidence;
use crate::lake_l2::{DEFAULT_STALE_RESEARCH_RUN_MS, ResearchRunRow, ResearchRunStatus};
use crate::market::safe_symbol_filename;
use crate::model::serde_decimal;
use crate::store::{self, WorkspacePaths};

const DEFAULT_SESSION_TIMEOUT_SECS: u64 = 180;
const HUMAN_NOTES_HEADER: &str = "## Human Notes";
static RUN_SEQ: AtomicU64 = AtomicU64::new(1);

/// Request parameters for triggering an L2 Deep Research run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeepResearchRequest {
    pub ticker: String,
    pub focus: Option<String>,
    /// `"manual"`, `"inbox"`, `"cli"`, or `"auto"`.
    pub trigger: String,
}

/// The four specialized analyst perspectives executed in parallel per Deep Research run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeepResearchPerspective {
    Moat,
    Accounting,
    LatentPeers,
    Premortem,
}

impl DeepResearchPerspective {
    /// Returns all four perspectives in canonical presentation order.
    pub fn all() -> [Self; 4] {
        [
            Self::Moat,
            Self::Accounting,
            Self::LatentPeers,
            Self::Premortem,
        ]
    }

    /// Stable machine identifier for this perspective.
    pub fn id(&self) -> &'static str {
        match self {
            Self::Moat => "moat",
            Self::Accounting => "accounting",
            Self::LatentPeers => "latent_peers",
            Self::Premortem => "premortem",
        }
    }

    /// Concise Chinese title shown in Research Desk and memos.
    pub fn title_cn(&self) -> &'static str {
        match self {
            Self::Moat => "护城河",
            Self::Accounting => "会计排雷",
            Self::LatentPeers => "隐空间同行",
            Self::Premortem => "5年逆向验尸",
        }
    }
}

/// Real-time streaming event emitted via `std::sync::mpsc::Sender` for UI/CLI telemetry.
#[derive(Debug, Clone, PartialEq)]
pub enum DeepResearchEvent {
    Started {
        run_id: String,
        ticker: String,
    },
    BudgetBlocked {
        run_id: String,
        ticker: String,
        reason: String,
    },
    PerspectiveStarted {
        perspective: String,
        label: String,
    },
    ToolStarted {
        perspective: String,
        name: String,
        title: String,
    },
    ToolFinished {
        perspective: String,
        name: String,
        status: String,
    },
    PerspectiveDelta {
        perspective: String,
        chunk: String,
    },
    PerspectiveFinished {
        perspective: String,
        summary_chars: usize,
    },
    Synthesizing {
        ticker: String,
    },
    Completed {
        result: Box<DeepResearchResult>,
    },
    Failed {
        run_id: String,
        ticker: String,
        error: String,
    },
}

/// Output captured from one parallel analyst child session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerspectiveOutcome {
    pub perspective: String,
    pub title: String,
    pub content: String,
    pub tools_used: Vec<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Final outcome of a Deep Research run, returned to CLI/UI and persisted to `research_runs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeepResearchResult {
    pub run_id: String,
    pub ticker: String,
    pub trigger: String,
    /// `"completed"` | `"blocked_budget"` | `"failed"`.
    pub status: String,
    pub model: String,
    pub memo_path: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(with = "serde_decimal")]
    pub cost_usd: Decimal,
    pub perspectives: Vec<PerspectiveOutcome>,
    pub citations: Vec<SignalEvidence>,
    pub error: Option<String>,
    pub finished_at_ms: u64,
}

/// Canonical filesystem path to `workbench/memos/<SAFE_TICKER>.md`.
pub fn memo_path_for(paths: &WorkspacePaths, ticker: &str) -> PathBuf {
    let upper = ticker.trim().to_ascii_uppercase();
    let safe = safe_symbol_filename(&upper);
    paths.workbench_dir.join("memos").join(format!("{safe}.md"))
}

/// Loads an existing Living Research Memo if present on disk.
pub fn load_research_memo(paths: &WorkspacePaths, ticker: &str) -> Option<String> {
    let path = memo_path_for(paths, ticker);
    fs::read_to_string(path).ok()
}

/// Executes a Deep Research run using the user's configured `alan` connection profile
/// (`M3AlanBackend::Live`) after enforcing the hard pre-flight budget gate.
pub fn run_deep_research(
    paths: &WorkspacePaths,
    req: &DeepResearchRequest,
    event_tx: Option<Sender<DeepResearchEvent>>,
) -> Result<DeepResearchResult> {
    run_deep_research_with_backend(paths, req, M3AlanBackend::Live, event_tx)
}

/// Executes a Deep Research run with an explicit [`M3AlanBackend`] (live `alan-app-sdk` or deterministic mock).
pub fn run_deep_research_with_backend(
    paths: &WorkspacePaths,
    req: &DeepResearchRequest,
    llm: M3AlanBackend,
    event_tx: Option<Sender<DeepResearchEvent>>,
) -> Result<DeepResearchResult> {
    let ticker = req.ticker.trim().to_ascii_uppercase();
    anyhow::ensure!(!ticker.is_empty(), "Deep Research 缺少 ticker 参数");

    let trigger = normalize_trigger(&req.trigger);
    let is_auto_trigger = trigger == "auto";
    let focus = req
        .focus
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let started_at_ms = store::now_ms();
    let seq = RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let run_id = format!("dr-{ticker}-{started_at_ms}-{seq}");

    // 1. Hard pre-flight budget gate BEFORE launching Alan or invoking any LLM.
    // Reclaim any stale zombie `running` runs first so crashed runs never masquerade as active.
    let budget_cfg = budget::load_budget_config(paths)?;
    let db = LakeDb::open(paths)?;
    let _reclaimed = db.reclaim_stale_running_runs(started_at_ms, DEFAULT_STALE_RESEARCH_RUN_MS)?;
    let monthly_usage = db.monthly_budget_usage(started_at_ms)?;
    let monthly_tokens = monthly_usage
        .total_input_tokens
        .saturating_add(monthly_usage.total_output_tokens);
    let decision = budget::evaluate_budget_gate(
        &budget_cfg,
        monthly_tokens,
        monthly_usage.total_cost_usd,
        monthly_usage.weekly_auto_runs,
        is_auto_trigger,
    );

    if !decision.allowed {
        let reason = decision
            .reason
            .unwrap_or_else(|| "AI 预算或配额上限已达，Deep Research 已硬拦截".to_owned());
        let finished_at_ms = store::now_ms();
        db.insert_research_run(&ResearchRunRow {
            run_id: run_id.clone(),
            ticker: ticker.clone(),
            trigger: trigger.clone(),
            focus,
            model: "budget-gate".to_owned(),
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: Decimal::ZERO,
            started_at_ms,
            finished_at_ms: Some(finished_at_ms),
            status: ResearchRunStatus::BlockedBudget,
            error: Some(reason.clone()),
            memo_path: None,
            perspectives_json: "[]".to_owned(),
            citations_json: "[]".to_owned(),
        })?;
        drop(db);

        emit_event(
            &event_tx,
            DeepResearchEvent::BudgetBlocked {
                run_id: run_id.clone(),
                ticker: ticker.clone(),
                reason: reason.clone(),
            },
        );

        return Ok(DeepResearchResult {
            run_id,
            ticker,
            trigger,
            status: ResearchRunStatus::BlockedBudget.as_str().to_owned(),
            model: "budget-gate".to_owned(),
            memo_path: None,
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: Decimal::ZERO,
            perspectives: Vec::new(),
            citations: Vec::new(),
            error: Some(reason),
            finished_at_ms,
        });
    }

    // 2. Insert `Running` row in `research_runs`, then drop RW LakeDb before launching Alan.
    // so read-only Lakehouse tools (`LakeDb::open_read_only_if_exists`) never hit an RW/RO lock conflict.
    let model_label = model_label_for_llm(&llm);
    db.insert_research_run(&ResearchRunRow {
        run_id: run_id.clone(),
        ticker: ticker.clone(),
        trigger: trigger.clone(),
        focus: focus.clone(),
        model: model_label.clone(),
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: Decimal::ZERO,
        started_at_ms,
        finished_at_ms: None,
        status: ResearchRunStatus::Running,
        error: None,
        memo_path: None,
        perspectives_json: "[]".to_owned(),
        citations_json: "[]".to_owned(),
    })?;
    drop(db);

    emit_event(
        &event_tx,
        DeepResearchEvent::Started {
            run_id: run_id.clone(),
            ticker: ticker.clone(),
        },
    );

    // 3. Launch 4 parallel analyst sessions via `alan-app-sdk` on a dedicated runtime thread.
    let batch_outcome = run_parallel_sessions(
        paths.clone(),
        ticker.clone(),
        focus.clone(),
        llm,
        event_tx.clone(),
    );

    match batch_outcome {
        Err(boot_or_runtime_err) => {
            let friendly = friendly_m3_credentials_error(&format!("{boot_or_runtime_err:#}"));
            let finished_at_ms = store::now_ms();
            record_failed_run(
                paths,
                &run_id,
                0,
                0,
                Decimal::ZERO,
                finished_at_ms,
                &friendly,
                "[]",
                "[]",
            )?;
            emit_event(
                &event_tx,
                DeepResearchEvent::Failed {
                    run_id: run_id.clone(),
                    ticker: ticker.clone(),
                    error: friendly.clone(),
                },
            );
            Ok(DeepResearchResult {
                run_id,
                ticker,
                trigger,
                status: ResearchRunStatus::Failed.as_str().to_owned(),
                model: model_label,
                memo_path: None,
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: Decimal::ZERO,
                perspectives: Vec::new(),
                citations: Vec::new(),
                error: Some(friendly),
                finished_at_ms,
            })
        }
        Ok(session_batch) => {
            let total_input_tokens: u64 = session_batch
                .outcomes
                .iter()
                .fold(0u64, |acc, o| acc.saturating_add(o.input_tokens));
            let total_output_tokens: u64 = session_batch
                .outcomes
                .iter()
                .fold(0u64, |acc, o| acc.saturating_add(o.output_tokens));
            let total_tokens = total_input_tokens.saturating_add(total_output_tokens);
            let cost_usd =
                budget::estimate_cost_usd(&budget_cfg, total_input_tokens, total_output_tokens);
            let perspectives_json =
                serde_json::to_string(&session_batch.outcomes).unwrap_or_else(|_| "[]".to_owned());

            // 4. Enforce per-run ceiling and session failure checks before synthesizing memo.
            if let Some(ceiling_err) = check_per_run_ceiling(
                &budget_cfg,
                total_tokens,
                cost_usd,
                &session_batch.session_errors,
                session_batch.outcomes.len(),
            ) {
                let finished_at_ms = store::now_ms();
                record_failed_run(
                    paths,
                    &run_id,
                    total_input_tokens,
                    total_output_tokens,
                    cost_usd,
                    finished_at_ms,
                    &ceiling_err,
                    &perspectives_json,
                    "[]",
                )?;
                emit_event(
                    &event_tx,
                    DeepResearchEvent::Failed {
                        run_id: run_id.clone(),
                        ticker: ticker.clone(),
                        error: ceiling_err.clone(),
                    },
                );
                return Ok(DeepResearchResult {
                    run_id,
                    ticker,
                    trigger,
                    status: ResearchRunStatus::Failed.as_str().to_owned(),
                    model: model_label,
                    memo_path: None,
                    input_tokens: total_input_tokens,
                    output_tokens: total_output_tokens,
                    cost_usd,
                    perspectives: session_batch.outcomes,
                    citations: Vec::new(),
                    error: Some(ceiling_err),
                    finished_at_ms,
                });
            }

            // 5. Gather deterministic facts (`store::recompute_ticker` / `LakeDb::query_peers` / `search_similar`)
            // and synthesize atomic Living Research Memo preserving `## Human Notes`.
            emit_event(
                &event_tx,
                DeepResearchEvent::Synthesizing {
                    ticker: ticker.clone(),
                },
            );

            let deterministic_report = store::recompute_ticker(paths, &ticker).ok();
            let db = LakeDb::open(paths)?;
            let facts =
                gather_deterministic_lake_facts(&db, &ticker, deterministic_report.as_ref());
            let citations_json =
                serde_json::to_string(&facts.citations).unwrap_or_else(|_| "[]".to_owned());

            let rel_memo_path = format!("workbench/memos/{}.md", safe_symbol_filename(&ticker));
            let memo_abs_path = memo_path_for(paths, &ticker);
            let finished_at_ms = store::now_ms();

            let memo_markdown = render_living_memo(
                &MemoRenderContext {
                    run_id: &run_id,
                    ticker: &ticker,
                    trigger: &trigger,
                    focus: focus.as_deref(),
                    model: &model_label,
                    input_tokens: total_input_tokens,
                    output_tokens: total_output_tokens,
                    cost_usd,
                    finished_at_ms,
                },
                deterministic_report.as_ref(),
                &facts,
                &session_batch.outcomes,
                &session_batch.session_errors,
                fs::read_to_string(&memo_abs_path).ok().as_deref(),
            );

            write_text_atomic(&memo_abs_path, &memo_markdown)?;
            let non_fatal_note = (!session_batch.session_errors.is_empty())
                .then(|| session_batch.session_errors.join(" | "));
            let usage_unknown = session_batch
                .outcomes
                .iter()
                .any(|o| o.input_tokens == 0 && o.output_tokens == 0);
            let _ = db.finish_research_run_with_usage_unknown(
                &run_id,
                ResearchRunStatus::Completed,
                total_input_tokens,
                total_output_tokens,
                cost_usd,
                finished_at_ms,
                non_fatal_note.as_deref(),
                Some(&rel_memo_path),
                &perspectives_json,
                &citations_json,
                usage_unknown,
            )?;

            let result = DeepResearchResult {
                run_id,
                ticker,
                trigger,
                status: ResearchRunStatus::Completed.as_str().to_owned(),
                model: model_label,
                memo_path: Some(rel_memo_path),
                input_tokens: total_input_tokens,
                output_tokens: total_output_tokens,
                cost_usd,
                perspectives: session_batch.outcomes,
                citations: facts.citations,
                error: non_fatal_note,
                finished_at_ms,
            };

            emit_event(
                &event_tx,
                DeepResearchEvent::Completed {
                    result: Box::new(result.clone()),
                },
            );

            Ok(result)
        }
    }
}

struct SessionBatchOutput {
    outcomes: Vec<PerspectiveOutcome>,
    session_errors: Vec<String>,
}

struct DeterministicLakeFacts {
    universe_row: Option<UniverseRow>,
    peers: Option<PeerComparison>,
    citations: Vec<SignalEvidence>,
}

struct MemoRenderContext<'a> {
    run_id: &'a str,
    ticker: &'a str,
    trigger: &'a str,
    focus: Option<&'a str>,
    model: &'a str,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: Decimal,
    finished_at_ms: u64,
}

fn normalize_trigger(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "manual" | "inbox" | "cli" | "auto" => trimmed,
        "" => "manual".to_owned(),
        other => other.to_owned(),
    }
}

fn model_label_for_llm(llm: &M3AlanBackend) -> String {
    match llm {
        M3AlanBackend::Live => "connection-service-default".to_owned(),
        M3AlanBackend::Mock(_) => "mock-alan-backend".to_owned(),
    }
}

fn emit_event(tx: &Option<Sender<DeepResearchEvent>>, event: DeepResearchEvent) {
    if let Some(sender) = tx {
        let _ = sender.send(event);
    }
}

#[allow(clippy::too_many_arguments)]
fn record_failed_run(
    paths: &WorkspacePaths,
    run_id: &str,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: Decimal,
    finished_at_ms: u64,
    error: &str,
    perspectives_json: &str,
    citations_json: &str,
) -> Result<()> {
    let db = LakeDb::open(paths)?;
    let _ = db.finish_research_run(
        run_id,
        ResearchRunStatus::Failed,
        input_tokens,
        output_tokens,
        cost_usd,
        finished_at_ms,
        Some(error),
        None,
        perspectives_json,
        citations_json,
    )?;
    Ok(())
}

fn check_per_run_ceiling(
    cfg: &BudgetConfig,
    total_tokens: u64,
    cost_usd: Decimal,
    session_errors: &[String],
    outcome_count: usize,
) -> Option<String> {
    if outcome_count == 0 || session_errors.len() >= 4 {
        let joined = if session_errors.is_empty() {
            "全部 4 个研究视角均未返回有效结论".to_owned()
        } else {
            session_errors.join("; ")
        };
        return Some(friendly_m3_credentials_error(&joined));
    }
    if total_tokens > cfg.per_run_token_limit {
        return Some(format!(
            "单次 Deep Research Token 消耗 ({total_tokens}) 超过单次上限 ({})",
            cfg.per_run_token_limit
        ));
    }
    if cost_usd > cfg.per_run_budget_usd {
        return Some(format!(
            "单次 Deep Research 费用 (${}) 超过单次上限 (${})",
            cost_usd.round_dp(4).normalize(),
            cfg.per_run_budget_usd.round_dp(2).normalize()
        ));
    }
    None
}

mod memo;
mod sessions;
#[cfg(test)]
mod tests;

use memo::{gather_deterministic_lake_facts, render_living_memo, write_text_atomic};
use sessions::run_parallel_sessions;

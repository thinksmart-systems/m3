use std::collections::HashSet;
use std::sync::mpsc::Sender;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::alan_client::{AppEvent, M3AlanBackend, M3WorkstreamKind, run_m3_single_turn};
use crate::alan_interrogator::friendly_m3_credentials_error;
use crate::store::WorkspacePaths;

use super::{
    DEFAULT_SESSION_TIMEOUT_SECS, DeepResearchEvent, DeepResearchPerspective, PerspectiveOutcome,
    SessionBatchOutput, emit_event,
};

pub(super) fn run_parallel_sessions(
    paths: WorkspacePaths,
    ticker: String,
    focus: Option<String>,
    backend: M3AlanBackend,
    event_tx: Option<Sender<DeepResearchEvent>>,
) -> Result<SessionBatchOutput> {
    let handle = std::thread::Builder::new()
        .name(format!("m3-deep-research-{ticker}"))
        .stack_size(8 * 1024 * 1024)
        .spawn(move || -> Result<SessionBatchOutput> {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
                .context("无法创建 Deep Research Tokio 运行时")?;

            rt.block_on(async move {
                let (r_moat, r_acc, r_peers, r_pre) = tokio::join!(
                    run_single_perspective(
                        &paths,
                        &backend,
                        DeepResearchPerspective::Moat,
                        &ticker,
                        focus.as_deref(),
                        &event_tx,
                    ),
                    run_single_perspective(
                        &paths,
                        &backend,
                        DeepResearchPerspective::Accounting,
                        &ticker,
                        focus.as_deref(),
                        &event_tx,
                    ),
                    run_single_perspective(
                        &paths,
                        &backend,
                        DeepResearchPerspective::LatentPeers,
                        &ticker,
                        focus.as_deref(),
                        &event_tx,
                    ),
                    run_single_perspective(
                        &paths,
                        &backend,
                        DeepResearchPerspective::Premortem,
                        &ticker,
                        focus.as_deref(),
                        &event_tx,
                    ),
                );

                let mut outcomes = Vec::with_capacity(4);
                let mut session_errors = Vec::new();
                for (perspective, res) in [
                    (DeepResearchPerspective::Moat, r_moat),
                    (DeepResearchPerspective::Accounting, r_acc),
                    (DeepResearchPerspective::LatentPeers, r_peers),
                    (DeepResearchPerspective::Premortem, r_pre),
                ] {
                    match res {
                        Ok(outcome) => outcomes.push(outcome),
                        Err(err) => {
                            let msg = friendly_m3_credentials_error(&format!("{err:#}"));
                            session_errors.push(format!(
                                "{} ({}): {msg}",
                                perspective.title_cn(),
                                perspective.id()
                            ));
                            outcomes.push(PerspectiveOutcome {
                                perspective: perspective.id().to_owned(),
                                title: perspective.title_cn().to_owned(),
                                content: format!("_视角执行失败：{msg}_"),
                                tools_used: Vec::new(),
                                input_tokens: 0,
                                output_tokens: 0,
                            });
                        }
                    }
                }

                Ok(SessionBatchOutput {
                    outcomes,
                    session_errors,
                })
            })
        })
        .context("无法启动 Deep Research 工作线程")?;

    match handle.join() {
        Ok(res) => res,
        Err(_) => anyhow::bail!("Deep Research 执行线程意外中止"),
    }
}

async fn run_single_perspective(
    paths: &WorkspacePaths,
    backend: &M3AlanBackend,
    perspective: DeepResearchPerspective,
    ticker: &str,
    focus: Option<&str>,
    event_tx: &Option<Sender<DeepResearchEvent>>,
) -> Result<PerspectiveOutcome> {
    let perspective_id = perspective.id().to_owned();
    let label = perspective.title_cn().to_owned();

    emit_event(
        event_tx,
        DeepResearchEvent::PerspectiveStarted {
            perspective: perspective_id.clone(),
            label: label.clone(),
        },
    );

    let system_prompt = perspective_system_prompt(perspective);
    let prompt = compose_perspective_prompt(perspective, ticker, focus);
    let mut tools_used = Vec::new();
    let mut seen_tools = HashSet::new();

    let outcome = run_m3_single_turn(
        paths,
        backend,
        M3WorkstreamKind::CompanyDeepResearch,
        &system_prompt,
        &prompt,
        Duration::from_secs(DEFAULT_SESSION_TIMEOUT_SECS),
        |ev| match ev {
            AppEvent::TextDelta { chunk, .. } if !chunk.is_empty() => {
                emit_event(
                    event_tx,
                    DeepResearchEvent::PerspectiveDelta {
                        perspective: perspective_id.clone(),
                        chunk: chunk.clone(),
                    },
                );
            }
            AppEvent::ToolStarted { name, title, .. } => {
                if seen_tools.insert(name.clone()) {
                    tools_used.push(name.clone());
                }
                emit_event(
                    event_tx,
                    DeepResearchEvent::ToolStarted {
                        perspective: perspective_id.clone(),
                        name: name.clone(),
                        title: title.clone(),
                    },
                );
            }
            AppEvent::ToolFinished { name, status, .. } => {
                if seen_tools.insert(name.clone()) {
                    tools_used.push(name.clone());
                }
                emit_event(
                    event_tx,
                    DeepResearchEvent::ToolFinished {
                        perspective: perspective_id.clone(),
                        name: name.clone(),
                        status: status.clone(),
                    },
                );
            }
            _ => {}
        },
    )
    .await?;

    if !outcome.completed {
        let msg = outcome
            .error
            .unwrap_or_else(|| format!("子会话 {perspective_id} 未完成"));
        anyhow::bail!("{msg}");
    }

    let trimmed_content = outcome.prose.trim().to_owned();
    let summary_chars = trimmed_content.chars().count();
    emit_event(
        event_tx,
        DeepResearchEvent::PerspectiveFinished {
            perspective: perspective_id.clone(),
            summary_chars,
        },
    );

    Ok(PerspectiveOutcome {
        perspective: perspective_id,
        title: label,
        content: trimmed_content,
        tools_used,
        input_tokens: outcome.input_tokens,
        output_tokens: outcome.output_tokens,
    })
}

fn perspective_system_prompt(perspective: DeepResearchPerspective) -> String {
    let role_focus = match perspective {
        DeepResearchPerspective::Moat => {
            "你的专责视角是【护城河与商业生态 (Moat)】。\
             优先读取 `/mnt/m3/computed/<TICKER>.json`、`/mnt/m3/dossiers/<TICKER>.json`，并通过 `/mnt/m3/lake/query` 查询 `events_for_ticker` 与 `universe_screen`，\
             聚焦单位经济模型、转换成本、网络效应、定价权、资本配置（回购/再投资效率）与 10-K 业务壁垒。"
        }
        DeepResearchPerspective::Accounting => {
            "你的专责视角是【会计排雷与现金流真相 (Accounting)】。\
             优先读取 `/mnt/m3/computed/<TICKER>.json` 并通过 `/mnt/m3/lake/query` 查询 `events_for_ticker` 与 `universe_screen`，\
             严查 OCF 与营业利润背离、CapEx 资本化比例、SBC 对经营现金流的侵蚀 (`sbc_to_ocf_pct`)、\
             净负债覆盖率、`warnings` 预警条目及 XBRL 溯源异常。"
        }
        DeepResearchPerspective::LatentPeers => {
            "你的专责视角是【隐空间同行与相对位置 (LatentPeers)】。\
             优先读取 `/mnt/m3/computed/<TICKER>.json` 并通过 `/mnt/m3/lake/query` 查询 `peer_percentiles` 与 `semantic_neighbors`，\
             将目标公司的 5 年 ROIC、毛利率、严格股东盈余收益率放入 SIC 同行分位数与隐空间相似商业原型中对比，\
             引用 `SignalEvidence` 一手原文摘要说明竞争格局差异。"
        }
        DeepResearchPerspective::Premortem => {
            "你的专责视角是【5 年逆向事前验尸 (Premortem)】。\
             优先读取 `/mnt/m3/dossiers/<TICKER>.json`、`/mnt/m3/computed/<TICKER>.json`，并通过 `/mnt/m3/lake/query` 查询 `events_for_ticker` 与 `semantic_neighbors`，\
             假设 5 年后该公司内在价值永久损失 50%，逆向推演最可能的 3–5 条致死路径、证伪指标与待向管理层/人机审讯台提出的费曼尖锐问题。"
        }
    };

    format!(
        "你是 Project-M3 Deep Research 并行研究团队的资深芒格派分析师。\n\
         {role_focus}\n\
         铁律：\n\
         1. 严禁自行心算、编造或篡改任何财务数字、估值倍数、ROIC 或击球价；所有财务数据必须来自 `/mnt/m3` 只读文件或 `/mnt/m3/lake/query`（读取该文件可查看请求 Schema；以读写模式写入 JSON 请求如 `{{\"kind\":\"peer_percentiles\",\"ticker\":\"...\"}}` 后读回 JSON 结果）。\n\
         2. 严禁修改或试图写入任何档案草稿、`human_judgment`、`watchlist.json`、`journal.json`、`computed/` 或数据库文件（挂载层已物理锁定为仅允许 `/mnt/m3/lake/query` 只读查询）。\n\
         3. 引用确定性数据时附上证据标记 `[report:TICKER]`、`[xbrl:TICKER]`、`[dossier:TICKER]`；严禁给出直接买卖指令。\n\
         4. 输出精炼、结构化的中文分析要点（300–600 字），直击事实与反脆弱边界。"
    )
}

fn compose_perspective_prompt(
    perspective: DeepResearchPerspective,
    ticker: &str,
    focus: Option<&str>,
) -> String {
    let focus_line = focus
        .map(|f| format!("\n人类研究聚焦问题：{f}"))
        .unwrap_or_default();
    let tools_hint = match perspective {
        DeepResearchPerspective::Moat => {
            "`/mnt/m3/computed/{ticker}.json`、`/mnt/m3/dossiers/{ticker}.json` 及 `/mnt/m3/lake/query`（`events_for_ticker` / `universe_screen`）"
        }
        DeepResearchPerspective::Accounting => {
            "`/mnt/m3/computed/{ticker}.json` 及 `/mnt/m3/lake/query`（`events_for_ticker` / `universe_screen`）"
        }
        DeepResearchPerspective::LatentPeers => {
            "`/mnt/m3/computed/{ticker}.json` 及 `/mnt/m3/lake/query`（`peer_percentiles` / `semantic_neighbors`）"
        }
        DeepResearchPerspective::Premortem => {
            "`/mnt/m3/dossiers/{ticker}.json`、`/mnt/m3/computed/{ticker}.json` 及 `/mnt/m3/lake/query`（`events_for_ticker` / `semantic_neighbors`）"
        }
    };

    format!(
        "[Deep Research 并行视角：{} ({}) | 标的：{ticker}]{focus_line}\n\
         请先读取并查询 {tools_hint} 核对一手确定性事实与财报/事件切片，再给出该视角的独立研究结论。",
        perspective.title_cn(),
        perspective.id()
    )
}

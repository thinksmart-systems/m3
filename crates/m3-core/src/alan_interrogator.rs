//! Alan interrogator for Project-M3 backed by `alan-app-sdk` and `/mnt/m3` (ADR-0069).
//!
//! - Mounts `/mnt/m3` (`M3WorkbenchFs`) exposing read-only facts (`watchlist.json`,
//!   `journal.json`, `computed/<TICKER>.json`, `dossiers/<TICKER>.json`,
//!   `dossiers/<TICKER>/human_judgment.json`, `industries/*`, `memos/*`,
//!   `briefings/latest.json`, `events/recent.json`), controlled draft writes
//!   (`dossiers/<TICKER>/draft/*`), and deterministic read-only DuckDB queries
//!   (`/mnt/m3/lake/query`).
//! - Emits live streamed prose, `alanworks.app`-style Turing Tape rows,
//!   clickable Acme evidence tokens (`[report:TICKER]`, `[xbrl:TICKER]`,
//!   `[dossier:TICKER]`), and deterministic [`InlineEvidenceCard`] summaries.

use rust_decimal::Decimal;
use std::sync::{Arc, Mutex as StdMutex};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc as tokio_mpsc;

use crate::alan_client::{
    AppEvent, M3AlanBackend, M3WorkstreamKind, TempDefinitionDir, read_agent_usage,
    spawn_m3_runtime, translate_app_event,
};
use crate::i18n::UiLang;
use crate::model::{Bucket, serde_decimal_opt};
use crate::store::WorkspacePaths;

const M3_INTERROGATOR_SYSTEM_PROMPT: &str = "\
你是 Project-M3 的查理·芒格跨学科研究幕僚 Alan（费曼审讯台）。请严格遵循以下纪律：
1. 严禁自行心算、编造或篡改任何财务数字、估值倍数、ROIC 或击球价；所有事实必须直接读取 `/mnt/m3` 挂载文件系统（`/mnt/m3/watchlist.json`、`/mnt/m3/journal.json`、`/mnt/m3/computed/<TICKER>.json`、`/mnt/m3/dossiers/<TICKER>.json`、`/mnt/m3/industries/*`、`/mnt/m3/memos/*`、`/mnt/m3/briefings/latest.json`、`/mnt/m3/events/recent.json`），或通过 `/mnt/m3/lake/query` 执行只读湖仓查询（读取该文件可查看请求 Schema；以读写模式写入 JSON 请求，支持 `kind` 为 `universe_screen`、`peer_percentiles`、`semantic_neighbors`、`events_for_ticker`、`industry_matrix`，再读回 JSON 结果）。
2. 如需更新公司档案草稿，仅允许写入 `/mnt/m3/dossiers/<TICKER>/draft/patch.json`（或对应草稿字段文件 `three_sentence_business.txt`、`latticework.json`、`premortem.json`、`open_questions.json`）；严禁修改或代填 `human_judgment`、`computed/`、`watchlist.json`、`journal.json`、`industries/` 或 `memos/`（文件系统已物理只读锁定）。
3. 回答中引用确定性数据与档案时，附上可点击证据标记 `[report:TICKER]`、`[xbrl:TICKER]`、`[dossier:TICKER]`。
4. 先核对财务与护城河事实，再提出锋利的 5 年逆向事前验尸问题与费曼追问；严禁直接给出买卖指令。";

/// One entry in the `alanworks.app`-style Turing Tape displayed in `2 Alan 审讯台`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuringTapeKind {
    Input,
    Tool,
    Out,
    Policy,
    Error,
}

impl TuringTapeKind {
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Input => "in",
            Self::Tool => "tool",
            Self::Out => "out",
            Self::Policy => "policy",
            Self::Error => "err",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TuringTapeEntry {
    pub seq: usize,
    pub call_id: Option<String>,
    pub kind: TuringTapeKind,
    pub summary: String,
    pub detail: Option<String>,
    pub status: String,
}

/// Clickable Acme evidence token resolved from Alan prose & tool executions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AcmeEvidenceKind {
    Report,
    Xbrl,
    Dossier,
}

impl AcmeEvidenceKind {
    pub fn prefix(&self) -> &'static str {
        match self {
            Self::Report => "report",
            Self::Xbrl => "xbrl",
            Self::Dossier => "dossier",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcmeEvidenceToken {
    pub id: String,
    pub kind: AcmeEvidenceKind,
    pub ticker: String,
    pub label: String,
    pub summary: String,
}

/// Deterministic inline evidence card resolved without LLM calls from local
/// computed reports, watchlist entries, dossiers, and DuckDB universe rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineEvidenceCard {
    pub ticker: String,
    pub name: String,
    pub bucket: Option<Bucket>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default, with = "serde_decimal_opt")]
    pub latest_price: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strike_price: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strike_gap_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub roic_5y: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub fcf_conversion_or_yield: Option<Decimal>,
    pub warning_count: usize,
    pub source_kind: AcmeEvidenceKind,
    #[serde(default)]
    pub has_dossier: bool,
}

/// Unified interrogation scope across Company, Industry, Briefing, and Portfolio views.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AlanScope {
    Company(String),
    Industry(String),
    Briefing(String),
    Portfolio,
}

fn sanitize_scope_slug(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback.to_owned();
    }
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    while out.contains("..") {
        out = out.replace("..", "_");
    }
    let cleaned = out.trim_matches(|c| c == '-' || c == '.');
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned.to_owned()
    }
}

impl AlanScope {
    /// Returns a canonically normalized copy of this scope.
    pub fn normalized(&self) -> Self {
        match self {
            Self::Company(ticker) => Self::Company(ticker.trim().to_ascii_uppercase()),
            Self::Industry(slug) => Self::Industry(slug.trim().to_owned()),
            Self::Briefing(id) => {
                let trimmed = id.trim();
                Self::Briefing(if trimmed.is_empty() {
                    "latest".to_owned()
                } else {
                    trimmed.to_owned()
                })
            }
            Self::Portfolio => Self::Portfolio,
        }
    }

    /// Safe filename slug for session persistence and routing
    /// (e.g. `company-COST`, `industry-retail`, `briefing-latest`, `portfolio`).
    pub fn scope_key(&self) -> String {
        match self {
            Self::Company(ticker) => {
                let norm = ticker.trim().to_ascii_uppercase();
                format!("company-{}", sanitize_scope_slug(&norm, "unknown"))
            }
            Self::Industry(slug) => {
                format!("industry-{}", sanitize_scope_slug(slug, "unknown"))
            }
            Self::Briefing(id) => {
                let trimmed = id.trim();
                let key = if trimmed.is_empty() {
                    "latest"
                } else {
                    trimmed
                };
                format!("briefing-{}", sanitize_scope_slug(key, "latest"))
            }
            Self::Portfolio => "portfolio".to_owned(),
        }
    }

    /// Localized scope badge label shown in the Alan Canvas header.
    pub fn label_for(&self, lang: UiLang) -> String {
        match self {
            Self::Company(ticker) => {
                let upper = ticker.trim().to_ascii_uppercase();
                if upper.is_empty() {
                    lang.t("公司", "Company").to_owned()
                } else {
                    upper
                }
            }
            Self::Industry(slug) => {
                let trimmed = slug.trim();
                if trimmed.is_empty() {
                    lang.t("行业", "Industry").to_owned()
                } else {
                    trimmed.to_owned()
                }
            }
            Self::Briefing(id) => {
                let trimmed = id.trim();
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("latest") {
                    lang.t("简报", "Briefing").to_owned()
                } else {
                    format!("{} · {trimmed}", lang.t("简报", "Briefing"))
                }
            }
            Self::Portfolio => lang.t("全局能力圈", "Portfolio").to_owned(),
        }
    }

    /// Builds a grounded, bounded deterministic context preamble for this scope
    /// from local workspace files and read-only DuckDB tables.
    pub fn context_preamble(&self, paths: &WorkspacePaths, lang: UiLang) -> String {
        match self {
            Self::Company(ticker) => build_company_context_preamble(paths, ticker, lang),
            Self::Industry(slug) => build_industry_context_preamble(paths, slug, lang),
            Self::Briefing(id) => build_briefing_context_preamble(paths, id, lang),
            Self::Portfolio => build_portfolio_context_preamble(paths, lang),
        }
    }

    /// Composes a full interrogation turn combining [`AlanScope::context_preamble`]
    /// with the user's question.
    pub fn compose_interrogation_turn(
        &self,
        paths: &WorkspacePaths,
        lang: UiLang,
        question: &str,
    ) -> String {
        let preamble = self.context_preamble(paths, lang);
        format!("{preamble}\n\n{}", question.trim())
    }
}

/// Events streamed into the M3 UI and CLI consumers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InterrogatorEvent {
    Ready,
    UserSubmitted {
        submission_id: String,
        prompt: String,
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
    TextDelta {
        submission_id: Option<String>,
        chunk: String,
        is_final: bool,
    },
    TurnDone {
        submission_id: String,
        completed: bool,
        error: Option<String>,
    },
    ResetDone,
    Error {
        message: String,
    },
}

pub use crate::m3_fs::{
    M3_FS_MAX_READ_BYTES, M3FsListEntry, M3FsReadOutput, M3WorkbenchFs, RECENT_EVENTS_MOUNT_CAP,
};

enum InterrogatorCommand {
    RefreshFs,
    Submit {
        ticker: String,
        name: String,
        bucket: Bucket,
        question: String,
    },
    SubmitScoped {
        scope: AlanScope,
        lang: UiLang,
        question: String,
    },
    SubmitPrompt {
        display_prompt: String,
        full_prompt: String,
    },
    Interrupt,
    Reset,
    Shutdown,
}

/// Asynchronous controller hosting Alan across Company, Industry, Briefing, and Portfolio scopes
/// over `alan-app-sdk` -> lifecycle-bound `alan host serve` mounting `/mnt/m3`.
#[derive(Clone)]
pub struct M3InterrogatorHandle {
    paths: WorkspacePaths,
    fs: Arc<M3WorkbenchFs>,
    cmd_tx: tokio_mpsc::UnboundedSender<InterrogatorCommand>,
    events: Arc<StdMutex<Vec<InterrogatorEvent>>>,
    #[allow(dead_code)]
    usage: Arc<StdMutex<(u64, u64)>>,
}

/// Canonical alias for [`M3InterrogatorHandle`].
pub type M3AlanInterrogator = M3InterrogatorHandle;

impl M3InterrogatorHandle {
    pub fn start_shared_credentials(paths: WorkspacePaths) -> Self {
        Self::start_with_backend(paths, M3AlanBackend::Live)
    }

    /// Starts Alan with an async wakeup notifier fired whenever an event is pushed.
    pub fn start_shared_credentials_notified(
        paths: WorkspacePaths,
        notify: Arc<tokio::sync::Notify>,
    ) -> Self {
        Self::start_with_backend_inner(paths, M3AlanBackend::Live, Some(notify))
    }

    pub fn start_with_backend(paths: WorkspacePaths, backend: M3AlanBackend) -> Self {
        Self::start_with_backend_inner(paths, backend, None)
    }

    fn start_with_backend_inner(
        paths: WorkspacePaths,
        backend: M3AlanBackend,
        notify: Option<Arc<tokio::sync::Notify>>,
    ) -> Self {
        let fs = Arc::new(M3WorkbenchFs::new(paths.clone()));
        let (cmd_tx, mut cmd_rx) = tokio_mpsc::unbounded_channel::<InterrogatorCommand>();
        let events = Arc::new(StdMutex::new(Vec::new()));
        let usage = Arc::new(StdMutex::new((0u64, 0u64)));
        let fs_worker = Arc::clone(&fs);
        let worker_paths = paths.clone();
        let events_worker = EventSink {
            events: Arc::clone(&events),
            notify: notify.clone(),
        };
        let events_spawn_err = EventSink {
            events: Arc::clone(&events),
            notify,
        };
        let usage_worker = Arc::clone(&usage);

        if let Err(err) = std::thread::Builder::new()
            .name("m3-alan-interrogator".to_string())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        push_event(
                            &events_worker,
                            InterrogatorEvent::Error {
                                message: format!("无法启动 Alan 异步运行时: {err}"),
                            },
                        );
                        return;
                    }
                };

                rt.block_on(async move {
                    match backend {
                        M3AlanBackend::Mock(responder) => {
                            push_event(&events_worker, InterrogatorEvent::Ready);
                            let mut seq = 0usize;
                            let mut sub_counter = 0u64;
                            while let Some(cmd) = cmd_rx.recv().await {
                                match cmd {
                                    InterrogatorCommand::RefreshFs => fs_worker.refresh(),
                                    InterrogatorCommand::Interrupt => {}
                                    InterrogatorCommand::Reset => {
                                        push_event(&events_worker, InterrogatorEvent::ResetDone);
                                    }
                                    InterrogatorCommand::Shutdown => break,
                                    InterrogatorCommand::Submit {
                                        ticker,
                                        name,
                                        bucket,
                                        question,
                                    } => {
                                        fs_worker.refresh();
                                        let prompt = compose_interrogation_turn(
                                            &ticker, &name, bucket, &question,
                                        );
                                        sub_counter += 1;
                                        let sub_id = format!("mock-{sub_counter}");
                                        push_event(
                                            &events_worker,
                                            InterrogatorEvent::UserSubmitted {
                                                submission_id: sub_id.clone(),
                                                prompt: question,
                                            },
                                        );
                                        match responder.respond(&prompt) {
                                            Ok(reply) => {
                                                if let Ok(mut u) = usage_worker.lock() {
                                                    u.0 = u.0.saturating_add(reply.input_tokens);
                                                    u.1 = u.1.saturating_add(reply.output_tokens);
                                                }
                                                for ev in &reply.events {
                                                    let (_, maybe_iev) =
                                                        translate_app_event(ev, &mut seq);
                                                    if let Some(iev) = maybe_iev {
                                                        push_event(&events_worker, iev);
                                                    }
                                                }
                                                if !reply.text.is_empty() {
                                                    push_event(
                                                        &events_worker,
                                                        InterrogatorEvent::TextDelta {
                                                            submission_id: Some(sub_id.clone()),
                                                            chunk: reply.text,
                                                            is_final: true,
                                                        },
                                                    );
                                                }
                                                push_event(
                                                    &events_worker,
                                                    InterrogatorEvent::TurnDone {
                                                        submission_id: sub_id,
                                                        completed: reply.error.is_none(),
                                                        error: reply.error,
                                                    },
                                                );
                                            }
                                            Err(err) => {
                                                push_event(
                                                    &events_worker,
                                                    InterrogatorEvent::TurnDone {
                                                        submission_id: sub_id,
                                                        completed: false,
                                                        error: Some(format!("{err:#}")),
                                                    },
                                                );
                                            }
                                        }
                                    }
                                    InterrogatorCommand::SubmitScoped {
                                        scope,
                                        lang,
                                        question,
                                    } => {
                                        fs_worker.refresh();
                                        let prompt = scope.compose_interrogation_turn(
                                            &worker_paths,
                                            lang,
                                            &question,
                                        );
                                        sub_counter += 1;
                                        let sub_id = format!("mock-{sub_counter}");
                                        push_event(
                                            &events_worker,
                                            InterrogatorEvent::UserSubmitted {
                                                submission_id: sub_id.clone(),
                                                prompt: question,
                                            },
                                        );
                                        match responder.respond(&prompt) {
                                            Ok(reply) => {
                                                if let Ok(mut u) = usage_worker.lock() {
                                                    u.0 = u.0.saturating_add(reply.input_tokens);
                                                    u.1 = u.1.saturating_add(reply.output_tokens);
                                                }
                                                for ev in &reply.events {
                                                    let (_, maybe_iev) =
                                                        translate_app_event(ev, &mut seq);
                                                    if let Some(iev) = maybe_iev {
                                                        push_event(&events_worker, iev);
                                                    }
                                                }
                                                if !reply.text.is_empty() {
                                                    push_event(
                                                        &events_worker,
                                                        InterrogatorEvent::TextDelta {
                                                            submission_id: Some(sub_id.clone()),
                                                            chunk: reply.text,
                                                            is_final: true,
                                                        },
                                                    );
                                                }
                                                push_event(
                                                    &events_worker,
                                                    InterrogatorEvent::TurnDone {
                                                        submission_id: sub_id,
                                                        completed: reply.error.is_none(),
                                                        error: reply.error,
                                                    },
                                                );
                                            }
                                            Err(err) => {
                                                push_event(
                                                    &events_worker,
                                                    InterrogatorEvent::TurnDone {
                                                        submission_id: sub_id,
                                                        completed: false,
                                                        error: Some(format!("{err:#}")),
                                                    },
                                                );
                                            }
                                        }
                                    }
                                    InterrogatorCommand::SubmitPrompt {
                                        display_prompt,
                                        full_prompt,
                                    } => {
                                        fs_worker.refresh();
                                        sub_counter += 1;
                                        let sub_id = format!("mock-{sub_counter}");
                                        push_event(
                                            &events_worker,
                                            InterrogatorEvent::UserSubmitted {
                                                submission_id: sub_id.clone(),
                                                prompt: display_prompt,
                                            },
                                        );
                                        match responder.respond(&full_prompt) {
                                            Ok(reply) => {
                                                if let Ok(mut u) = usage_worker.lock() {
                                                    u.0 = u.0.saturating_add(reply.input_tokens);
                                                    u.1 = u.1.saturating_add(reply.output_tokens);
                                                }
                                                for ev in &reply.events {
                                                    let (_, maybe_iev) =
                                                        translate_app_event(ev, &mut seq);
                                                    if let Some(iev) = maybe_iev {
                                                        push_event(&events_worker, iev);
                                                    }
                                                }
                                                if !reply.text.is_empty() {
                                                    push_event(
                                                        &events_worker,
                                                        InterrogatorEvent::TextDelta {
                                                            submission_id: Some(sub_id.clone()),
                                                            chunk: reply.text,
                                                            is_final: true,
                                                        },
                                                    );
                                                }
                                                push_event(
                                                    &events_worker,
                                                    InterrogatorEvent::TurnDone {
                                                        submission_id: sub_id,
                                                        completed: reply.error.is_none(),
                                                        error: reply.error,
                                                    },
                                                );
                                            }
                                            Err(err) => {
                                                push_event(
                                                    &events_worker,
                                                    InterrogatorEvent::TurnDone {
                                                        submission_id: sub_id,
                                                        completed: false,
                                                        error: Some(format!("{err:#}")),
                                                    },
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        M3AlanBackend::Live => {
                            let def_dir = match TempDefinitionDir::create(
                                "interrogator",
                                M3_INTERROGATOR_SYSTEM_PROMPT,
                            ) {
                                Ok(d) => d,
                                Err(err) => {
                                    push_event(
                                        &events_worker,
                                        InterrogatorEvent::Error {
                                            message: format!("无法初始化 Alan 定义目录: {err:#}"),
                                        },
                                    );
                                    return;
                                }
                            };
                            let (runtime, runtime_fs) = match spawn_m3_runtime(
                                worker_paths.clone(),
                                M3WorkstreamKind::InteractiveInterrogation,
                                Some(def_dir.path().to_path_buf()),
                                false,
                            )
                            .await
                            {
                                Ok(pair) => pair,
                                Err(err) => {
                                    push_event(
                                        &events_worker,
                                        InterrogatorEvent::Error {
                                            message: friendly_m3_credentials_error(&format!(
                                                "{err:#}"
                                            )),
                                        },
                                    );
                                    return;
                                }
                            };

                            let mut stream = match runtime.client().event_stream().await {
                                Ok(s) => s,
                                Err(err) => {
                                    push_event(
                                        &events_worker,
                                        InterrogatorEvent::Error {
                                            message: format!("打开 Alan 事件流失败: {err:#}"),
                                        },
                                    );
                                    let _ = runtime.shutdown().await;
                                    return;
                                }
                            };
                            push_event(&events_worker, InterrogatorEvent::Ready);
                            let mut seq = 0usize;

                            loop {
                                tokio::select! {
                                    maybe_cmd = cmd_rx.recv() => {
                                        let Some(cmd) = maybe_cmd else {
                                            break;
                                        };
                                        match cmd {
                                            InterrogatorCommand::RefreshFs => {
                                                fs_worker.refresh();
                                                runtime_fs.refresh();
                                            }
                                            InterrogatorCommand::Submit { ticker, name, bucket, question } => {
                                                let prompt = compose_interrogation_turn(&ticker, &name, bucket, &question);
                                                submit_live_turn(&fs_worker, &runtime_fs, &runtime.client(), &events_worker, &prompt, question).await;
                                            }
                                            InterrogatorCommand::SubmitScoped { scope, lang, question } => {
                                                let prompt = scope.compose_interrogation_turn(&worker_paths, lang, &question);
                                                submit_live_turn(&fs_worker, &runtime_fs, &runtime.client(), &events_worker, &prompt, question).await;
                                            }
                                            InterrogatorCommand::SubmitPrompt { display_prompt, full_prompt } => {
                                                submit_live_turn(&fs_worker, &runtime_fs, &runtime.client(), &events_worker, &full_prompt, display_prompt).await;
                                            }
                                            InterrogatorCommand::Interrupt => { let _ = runtime.client().interrupt(None).await; }
                                            InterrogatorCommand::Reset => {
                                                let _ = runtime.client().write_ctl("reset").await;
                                                push_event(&events_worker, InterrogatorEvent::ResetDone);
                                            }
                                            InterrogatorCommand::Shutdown => break,
                                        }
                                    }
                                    ev_res = stream.next_event() => {
                                        let ev = match ev_res {
                                            Ok(ev) => ev,
                                            Err(err) => {
                                                push_event(&events_worker, InterrogatorEvent::Error {
                                                    message: format!("Alan 事件流中断: {err:#}"),
                                                });
                                                break;
                                            }
                                        };
                                        if matches!(
                                            ev,
                                            AppEvent::TurnFinished { .. } | AppEvent::AgentSettled { .. }
                                        ) && let Some((in_tok, out_tok)) =
                                            read_agent_usage(&runtime.client()).await
                                            && let Ok(mut guard) = usage_worker.lock()
                                        {
                                            guard.0 = guard.0.max(in_tok);
                                            guard.1 = guard.1.max(out_tok);
                                        }
                                        if matches!(ev, AppEvent::AgentSettled { .. }) {
                                            continue;
                                        }
                                        if let (_, Some(iev)) = translate_app_event(&ev, &mut seq) {
                                            push_event(&events_worker, iev);
                                        }
                                    }
                                }
                            }

                            let _ = runtime.shutdown().await;
                        }
                    }
                });
            })
        {
            push_event(
                &events_spawn_err,
                InterrogatorEvent::Error {
                    message: format!("无法创建 Alan 工作线程: {err}"),
                },
            );
        }

        Self {
            paths,
            fs,
            cmd_tx,
            events,
            usage,
        }
    }

    pub fn paths(&self) -> &WorkspacePaths {
        &self.paths
    }

    #[allow(dead_code)]
    pub fn session_usage(&self) -> (u64, u64) {
        self.usage.lock().map(|g| *g).unwrap_or((0, 0))
    }

    pub fn refresh_fs(&self) {
        self.fs.refresh();
        let _ = self.cmd_tx.send(InterrogatorCommand::RefreshFs);
    }

    pub fn submit(
        &self,
        ticker: impl Into<String>,
        name: impl Into<String>,
        bucket: Bucket,
        question: impl Into<String>,
    ) {
        let q = question.into();
        if q.trim().is_empty() {
            return;
        }
        let _ = self.cmd_tx.send(InterrogatorCommand::Submit {
            ticker: ticker.into(),
            name: name.into(),
            bucket,
            question: q,
        });
    }

    /// Submits a scoped interrogation turn across any [`AlanScope`] variant using
    /// the shared `/mnt/m3` pure `aP` FileServer mount.
    pub fn submit_scoped(&self, scope: &AlanScope, lang: UiLang, question: impl Into<String>) {
        let q = question.into();
        if q.trim().is_empty() {
            return;
        }
        let _ = self.cmd_tx.send(InterrogatorCommand::SubmitScoped {
            scope: scope.normalized(),
            lang,
            question: q,
        });
    }

    pub fn submit_prompt(&self, display_prompt: impl Into<String>, full_prompt: impl Into<String>) {
        let display = display_prompt.into();
        let full = full_prompt.into();
        if display.trim().is_empty() || full.trim().is_empty() {
            return;
        }
        let _ = self.cmd_tx.send(InterrogatorCommand::SubmitPrompt {
            display_prompt: display,
            full_prompt: full,
        });
    }

    pub fn interrupt(&self) {
        let _ = self.cmd_tx.send(InterrogatorCommand::Interrupt);
    }

    pub fn reset(&self) {
        let _ = self.cmd_tx.send(InterrogatorCommand::Reset);
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(InterrogatorCommand::Shutdown);
    }

    pub fn drain_events(&self) -> Vec<InterrogatorEvent> {
        self.events
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let prefix: String = text.chars().take(max_chars).collect();
    format!("{prefix}…")
}

struct EventSink {
    events: Arc<StdMutex<Vec<InterrogatorEvent>>>,
    notify: Option<Arc<tokio::sync::Notify>>,
}

fn push_event(sink: &EventSink, event: InterrogatorEvent) {
    if let Ok(mut guard) = sink.events.lock() {
        guard.push(event);
    }
    if let Some(notify) = &sink.notify {
        notify.notify_one();
    }
}

async fn submit_live_turn(
    fs_worker: &crate::m3_fs::M3WorkbenchFs,
    runtime_fs: &crate::m3_fs::M3WorkbenchFs,
    client: &crate::alan_client::AlanAppClient,
    sink: &EventSink,
    full_prompt: &str,
    display_prompt: String,
) {
    fs_worker.refresh();
    runtime_fs.refresh();
    match client.submit_text(full_prompt).await {
        Ok(sub_id) => push_event(
            sink,
            InterrogatorEvent::UserSubmitted {
                submission_id: sub_id,
                prompt: display_prompt,
            },
        ),
        Err(err) => push_event(
            sink,
            InterrogatorEvent::Error {
                message: format!("提交 Alan 问题失败: {err:#}"),
            },
        ),
    }
}

mod context;
mod evidence;
mod scoped;
#[cfg(test)]
mod tests;

pub use context::{
    compose_feynman_quiz_turn, compose_industry_tutor_turn, compose_interrogation_turn,
    friendly_m3_credentials_error,
};
pub use evidence::{parse_acme_evidence_tokens, resolve_inline_evidence_cards};
pub use scoped::{ScopedAlanReply, ask_scoped_blocking, ask_scoped_blocking_with_backend};

use context::{
    build_briefing_context_preamble, build_company_context_preamble,
    build_industry_context_preamble, build_portfolio_context_preamble,
};

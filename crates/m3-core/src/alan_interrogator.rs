//! Alan interrogator for Project-M3 backed by `alan-app-sdk` and `/mnt/m3` (ADR-0069).
//!
//! - Mounts read-only `/mnt/m3` exposing `watchlist.json`, `journal.json`,
//!   `computed/<TICKER>.json`, `dossiers/<TICKER>.json`, `industries/index.json`,
//!   `industries/<slug>.json`, `memos/<TICKER>.md`, `memos/<TICKER>-feynman.md`,
//!   `briefings/latest.json`, and `events/recent.json`.
//! - Registers deterministic M3 tools (`m3_status`, `m3_report`, `m3_dossier`,
//!   `m3_update_draft`, `m3_fs_list`, `m3_fs_read`, `m3_universe_query`,
//!   `m3_peer_percentiles`, `m3_semantic_neighbors`, `m3_events_for_ticker`,
//!   `m3_industry_matrix`, `m3_web_search`) backed directly by `M3WorkbenchFs`,
//!   `store.rs`, `calculator.rs`, `industry.rs`, `lake.rs`, and `lake_l1.rs`.
//! - Enforces structural RO/RW boundaries at the `/mnt/m3` `aP` `FileServer`
//!   layer (`m3_fs`), protecting `human_judgment`, `computed/`, `raw/`,
//!   `data/munger/`, `m3.duckdb`, `.parquet`, `lake/`, `journal.json`,
//!   `watchlist.json`, `budget.json`, `themes.json`, `memos/`, `industries/`,
//!   `briefings/`, and `events/`.
//! - Emits live streamed prose, `alanworks.app`-style Turing Tape rows,
//!   clickable Acme evidence tokens (`[report:TICKER]`, `[xbrl:TICKER]`,
//!   `[dossier:TICKER]`), and deterministic [`InlineEvidenceCard`] summaries.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc as tokio_mpsc;

use crate::alan_client::{
    AppEvent, M3AlanBackend, M3WorkstreamKind, TempDefinitionDir, spawn_m3_runtime,
    translate_app_event,
};
use crate::alan_connection;
use crate::alan_session::{self, AlanMessageRole, PersistedAlanMessage};
use crate::i18n::UiLang;
use crate::industry::{self, IndustryProfile};
use crate::lake::{LakeDb, UniverseRow};
use crate::model::{Bucket, Dossier, MungerReport, PriceSnapshot, serde_decimal_opt};
use crate::store::{self, WorkspacePaths};

const M3_INTERROGATOR_SYSTEM_PROMPT: &str = "\
你是 Project-M3 的查理·芒格跨学科研究幕僚 Alan（费曼审讯台）。请严格遵循以下纪律：
1. 严禁自行心算、编造或篡改任何财务数字、估值倍数、ROIC 或击球价；需要数据时必须调用 `m3_status`、`m3_report`、`m3_dossier`、只读湖仓工具（`m3_universe_query`、`m3_peer_percentiles`、`m3_semantic_neighbors`、`m3_events_for_ticker`、`m3_industry_matrix`），或使用只读 `/mnt/m3` 文件工具 `m3_fs_list` 与 `m3_fs_read`（可读取 `/mnt/m3/watchlist.json`、`/mnt/m3/industries/*`、`/mnt/m3/memos/*`、`/mnt/m3/briefings/latest.json`、`/mnt/m3/events/recent.json`、`/mnt/m3/computed/*`、`/mnt/m3/dossiers/*`）。
2. 允许通过 `m3_update_draft` 更新公司档案草稿区（`three_sentence_business`、`latticework`、`premortem`、`open_questions`），但严禁修改或代填 `human_judgment`、`computed/`、`raw/`、`data/munger/`、`m3.duckdb`、`.parquet`、`watchlist.json`、`journal.json`、`budget.json`、`themes.json` 与 `memos/`（系统会在工具策略层硬拦截）。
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
                                                fs_worker.refresh();
                                                runtime_fs.refresh();
                                                let prompt = compose_interrogation_turn(&ticker, &name, bucket, &question);
                                                match runtime.client().submit_text(&prompt).await {
                                                    Ok(sub_id) => push_event(
                                                        &events_worker,
                                                        InterrogatorEvent::UserSubmitted {
                                                            submission_id: sub_id,
                                                            prompt: question,
                                                        },
                                                    ),
                                                    Err(err) => push_event(
                                                        &events_worker,
                                                        InterrogatorEvent::Error {
                                                            message: format!("提交 Alan 问题失败: {err:#}"),
                                                        },
                                                    ),
                                                }
                                            }
                                            InterrogatorCommand::SubmitScoped { scope, lang, question } => {
                                                fs_worker.refresh();
                                                runtime_fs.refresh();
                                                let prompt = scope.compose_interrogation_turn(&worker_paths, lang, &question);
                                                match runtime.client().submit_text(&prompt).await {
                                                    Ok(sub_id) => push_event(
                                                        &events_worker,
                                                        InterrogatorEvent::UserSubmitted {
                                                            submission_id: sub_id,
                                                            prompt: question,
                                                        },
                                                    ),
                                                    Err(err) => push_event(
                                                        &events_worker,
                                                        InterrogatorEvent::Error {
                                                            message: format!("提交 Alan 问题失败: {err:#}"),
                                                        },
                                                    ),
                                                }
                                            }
                                            InterrogatorCommand::SubmitPrompt { display_prompt, full_prompt } => {
                                                fs_worker.refresh();
                                                runtime_fs.refresh();
                                                match runtime.client().submit_text(&full_prompt).await {
                                                    Ok(sub_id) => push_event(
                                                        &events_worker,
                                                        InterrogatorEvent::UserSubmitted {
                                                            submission_id: sub_id,
                                                            prompt: display_prompt,
                                                        },
                                                    ),
                                                    Err(err) => push_event(
                                                        &events_worker,
                                                        InterrogatorEvent::Error {
                                                            message: format!("提交 Alan 问题失败: {err:#}"),
                                                        },
                                                    ),
                                                }
                                            }
                                            InterrogatorCommand::Interrupt => {
                                                let _ = runtime.client().interrupt(None).await;
                                            }
                                            InterrogatorCommand::Reset => {
                                                let _ = runtime.client().write_ctl("reset").await;
                                                push_event(&events_worker, InterrogatorEvent::ResetDone);
                                            }
                                            InterrogatorCommand::Shutdown => break,
                                        }
                                    }
                                    ev_res = stream.next_event() => {
                                        let Ok(ev) = ev_res else {
                                            break;
                                        };
                                        if matches!(ev, AppEvent::AgentSettled { .. }) {
                                            continue;
                                        }
                                        let (_, maybe_iev) = translate_app_event(&ev, &mut seq);
                                        if let Some(iev) = maybe_iev {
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

pub fn compose_interrogation_turn(
    ticker: &str,
    name: &str,
    bucket: Bucket,
    question: &str,
) -> String {
    format!(
        "[当前审讯标的: {ticker} · {name} · 分桶 {}]\n\
         请先借助 `m3_report` / `m3_dossier` 核对确定性数据，再用 `[report:{ticker}]`、`[xbrl:{ticker}]`、`[dossier:{ticker}]` 标注核心依据：\n\n\
         {question}",
        bucket.code()
    )
}

pub fn compose_industry_tutor_turn(
    profile: &IndustryProfile,
    primer_excerpt: &str,
    question: &str,
) -> String {
    let tickers = if profile.bound_tickers.is_empty() {
        "暂无绑定标的".to_owned()
    } else {
        profile.bound_tickers.join(", ")
    };
    let anchor = profile
        .valuation_anchor_label()
        .unwrap_or_else(|| "尚未由人类设定".to_owned());
    let excerpt = if primer_excerpt.trim().is_empty() {
        "（尚未生成行业活手册正文，请直接调用工具检索代表公司 10-K、DuckDB 财务矩阵与公开网页资料）"
            .to_owned()
    } else {
        truncate_chars(primer_excerpt, 2000)
    };
    format!(
        "[当前行业学习台：{} (slug: `{}`) | 代表公司池：{tickers} | 人类估值锚：{anchor}]\n\
         请务必调用 `m3_industry_matrix`、`m3_events_for_ticker`（按需）或 `m3_web_search` 核对事实；\n\
         并在引用出处时严格区分 `[SEC 10-K: TICKER]`（一手官方年报/财务）与 `[Web: 标题 (URL)]`（公开网页资料）；严禁给出买卖建议或代改人类判断。\n\n\
         当前行业活手册摘要：\n{excerpt}\n\n\
         人类提问：{question}",
        profile.title, profile.slug
    )
}

pub fn compose_feynman_quiz_turn(profile: &IndustryProfile, primer_excerpt: &str) -> String {
    let tickers = if profile.bound_tickers.is_empty() {
        "暂无绑定标的".to_owned()
    } else {
        profile.bound_tickers.join(", ")
    };
    let excerpt = truncate_chars(primer_excerpt, 2000);
    format!(
        "[费曼通关自测：{} (slug: `{}`) | 代表公司池：{tickers}]\n\
         请先用 `m3_industry_matrix` 查看代表公司 5Y ROIC、毛利与资本开支差异，然后严格模仿查理·芒格，向我提出 **4 道极具穿透力的费曼通关拷问**（编号 1–4）：\n\
         1. 利润池与单位经济（为什么不是最赚钱的环节在承担周期风险？）\n\
         2. 护城河与替代品边界（客户为什么不能自己做，或者几年后会被谁颠覆？）\n\
         3. 历史死法与杠杆反噬（这个行业过去 20 年破产或长期毁灭股东价值的公司通常犯了什么错？）\n\
         4. 估值锚验证（我能否用一句话说清它合理的股东盈余倍数区间，以及什么指标变化说明我判断错了？）\n\
         不要直接帮我作答！列出这 4 个问题后等待我用大白话回答，再由你指出逻辑漏洞。\n\n\
         行业手册参考：\n{excerpt}",
        profile.title, profile.slug
    )
}

fn fmt_opt_dec(v: Option<Decimal>, dp: u32) -> String {
    v.map(|d| d.round_dp(dp).normalize().to_string())
        .unwrap_or_else(|| "—".to_owned())
}

fn build_company_context_preamble(paths: &WorkspacePaths, ticker: &str, lang: UiLang) -> String {
    let upper = ticker.trim().to_ascii_uppercase();
    let safe = crate::market::safe_symbol_filename(&upper);
    let rep_opt = store::read_json::<MungerReport>(&paths.computed_report_path(&upper))
        .ok()
        .or_else(|| store::load_or_recompute_ticker(paths, &upper).ok());
    let dossier_opt = store::load_dossier(paths, &upper).ok().flatten();
    let has_memo = paths
        .workbench_dir
        .join("memos")
        .join(format!("{safe}.md"))
        .is_file();
    let has_feynman = paths
        .workbench_dir
        .join("memos")
        .join(format!("{safe}-feynman.md"))
        .is_file();

    let mut lines = Vec::new();
    match rep_opt {
        Some(rep) => {
            let val = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref());
            let price = fmt_opt_dec(rep.price.as_ref().map(|p| p.price), 2);
            let strike = fmt_opt_dec(val.and_then(|v| v.strike_price), 2);
            let gap = fmt_opt_dec(val.and_then(|v| v.distance_to_strike_pct), 2);
            let roic = fmt_opt_dec(rep.roic_5y_avg_pct, 2);
            lines.push(match lang {
                UiLang::Zh => format!(
                    "[当前研究范围：公司 {upper} · {} | 分桶 {} | 状态 {} | 现价 {price} {} | 击球价 {strike} ({gap}%) | 5Y ROIC {roic}% | 预警 {} 项]",
                    rep.name,
                    rep.bucket.code(),
                    rep.status.label_for(lang),
                    rep.currency,
                    rep.warnings.len(),
                ),
                UiLang::En => format!(
                    "[Active Scope: Company {upper} · {} | Bucket {} | Status {} | Price {price} {} | Strike {strike} ({gap}%) | 5Y ROIC {roic}% | Warnings {}]",
                    rep.name,
                    rep.bucket.code(),
                    rep.status.label_for(lang),
                    rep.currency,
                    rep.warnings.len(),
                ),
            });
        }
        None => {
            lines.push(match lang {
                UiLang::Zh => format!("[当前研究范围：公司 {upper}（观察池/计算报告尚未生成）]"),
                UiLang::En => {
                    format!("[Active Scope: Company {upper} (no saved computed report yet)]")
                }
            });
        }
    }

    if let Some(d) = dossier_opt {
        let stance = d.human_judgment.my_stance.as_deref().unwrap_or("UNDECIDED");
        let excerpt = truncate_chars(d.three_sentence_business.trim(), 240);
        lines.push(match lang {
            UiLang::Zh => format!(
                "现有档案摘要（人类立场只读 {stance} | 待人类答辩 {}）：{excerpt}",
                d.human_judgment.pending_human_review
            ),
            UiLang::En => format!(
                "Existing dossier (read-only human stance {stance} | pending_review={}): {excerpt}",
                d.human_judgment.pending_human_review
            ),
        });
    }

    lines.push(match lang {
        UiLang::Zh => format!(
            "请优先调用 `m3_report`、`m3_dossier`、`m3_events_for_ticker`，或使用 `m3_fs_list` / `m3_fs_read` 读取只读 `/mnt/m3/computed/{safe}.json`、`/mnt/m3/dossiers/{safe}.json`{}{}; 引用依据时请标注 `[report:{upper}]`、`[xbrl:{upper}]`、`[dossier:{upper}]`，严禁修改 `human_judgment` 或直接给出买卖指令。",
            if has_memo { format!("、`/mnt/m3/memos/{safe}.md`") } else { String::new() },
            if has_feynman { format!("、`/mnt/m3/memos/{safe}-feynman.md`") } else { String::new() },
        ),
        UiLang::En => format!(
            "Verify facts via `m3_report`, `m3_dossier`, `m3_events_for_ticker`, or use `m3_fs_list` / `m3_fs_read` on read-only `/mnt/m3/computed/{safe}.json` and `/mnt/m3/dossiers/{safe}.json`{}{}; cite `[report:{upper}]`, `[xbrl:{upper}]`, `[dossier:{upper}]`. Never modify `human_judgment` or issue buy/sell commands.",
            if has_memo { format!(", `/mnt/m3/memos/{safe}.md`") } else { String::new() },
            if has_feynman { format!(", `/mnt/m3/memos/{safe}-feynman.md`") } else { String::new() },
        ),
    });

    lines.join("\n")
}

fn build_industry_context_preamble(paths: &WorkspacePaths, slug: &str, lang: UiLang) -> String {
    let trimmed = slug.trim();
    if let Ok(profile) = industry::load_industry(paths, trimmed) {
        let primer = industry::load_industry_primer_md(paths, trimmed).unwrap_or_default();
        let tickers = if profile.bound_tickers.is_empty() {
            lang.t("暂无绑定标的", "none bound").to_owned()
        } else {
            profile.bound_tickers.join(", ")
        };
        let anchor = profile
            .valuation_anchor_label()
            .unwrap_or_else(|| lang.t("尚未设定", "not set").to_owned());
        let excerpt = if primer.trim().is_empty() {
            lang.t("（暂无行业活手册正文）", "(No industry living primer yet)")
                .to_owned()
        } else {
            truncate_chars(&primer, 1600)
        };
        return match lang {
            UiLang::Zh => format!(
                "[当前研究范围：行业 {} (slug: `{}`) | 状态 {} | 代表公司池：{tickers} | 人类估值锚：{anchor}]\n\
                 请使用 `m3_industry_matrix`、`m3_events_for_ticker`、`m3_web_search` 及 `m3_fs_list` / `m3_fs_read` 读取只读 `/mnt/m3/industries/{}.json` 核对事实；严格区分 `[SEC 10-K: TICKER]` 与 `[Web: 标题 (URL)]`，禁止修改人类判断。\n\
                 行业活手册摘要：\n{excerpt}",
                profile.title,
                profile.slug,
                profile.status.label_for(lang),
                profile.slug
            ),
            UiLang::En => format!(
                "[Active Scope: Industry {} (slug: `{}`) | Status {} | Bound Tickers: {tickers} | Human Valuation Anchor: {anchor}]\n\
                 Verify facts via `m3_industry_matrix`, `m3_events_for_ticker`, `m3_web_search`, and `m3_fs_list` / `m3_fs_read` on read-only `/mnt/m3/industries/{}.json`; distinguish `[SEC 10-K: TICKER]` from `[Web: Title (URL)]`. Never alter human judgment.\n\
                 Primer Excerpt:\n{excerpt}",
                profile.title,
                profile.slug,
                profile.status.label_for(lang),
                profile.slug
            ),
        };
    }

    match lang {
        UiLang::Zh => format!(
            "[当前研究范围：行业 `{trimmed}`]\n\
             未找到该行业档案，可先调用 `m3_fs_list` / `m3_fs_read` 读取只读 `/mnt/m3/industries/index.json` 或调用 `m3_universe_query` 核对。"
        ),
        UiLang::En => format!(
            "[Active Scope: Industry `{trimmed}`]\n\
             Industry profile not found on disk; use `m3_fs_list` / `m3_fs_read` on `/mnt/m3/industries/index.json` or call `m3_universe_query`."
        ),
    }
}

fn build_briefing_context_preamble(
    paths: &WorkspacePaths,
    briefing_id: &str,
    lang: UiLang,
) -> String {
    let trimmed = briefing_id.trim();
    let target_id = if trimmed.is_empty() {
        "latest"
    } else {
        trimmed
    };

    let (briefing_opt, recent_signals_count, recent_triages_count) =
        crate::durable_research::load_alan_briefing_context(
            paths,
            target_id,
            RECENT_EVENTS_MOUNT_CAP,
        );

    match briefing_opt {
        Some(b) => {
            let radar_tickers: Vec<&str> = b
                .strike_radar
                .iter()
                .take(8)
                .map(|r| r.ticker.as_str())
                .collect();
            let radar_label = if radar_tickers.is_empty() {
                lang.t("无", "none").to_owned()
            } else {
                radar_tickers.join(", ")
            };
            let exec_summary = b
                .executive_summary
                .as_deref()
                .map(|s| truncate_chars(s.trim(), 500))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    lang.t(
                        "（静默期或未生成 LLM 摘要）",
                        "(Quiet period or deterministic preview)",
                    )
                    .to_owned()
                });
            match lang {
                UiLang::Zh => format!(
                    "[当前研究范围：能力圈简报 {} ({}) | 击球雷达 {} 项: {radar_label} | 财报异动 {} 项 | L1.5 哨兵命中 {} 项 | 近 40 条信号 {recent_signals_count} / 研判 {recent_triages_count}]\n\
                     简报标题：{}\n\
                     摘要：{exec_summary}\n\
                     请使用 `m3_fs_read` 读取只读 `/mnt/m3/briefings/latest.json`、`/mnt/m3/events/recent.json`，并结合 `m3_report` / `m3_events_for_ticker` 回答，并用 `[report:TICKER]` / `[xbrl:TICKER]` 标注相关标的。",
                    b.period_key,
                    b.period.as_str(),
                    b.strike_radar.len(),
                    b.filing_deltas.len(),
                    b.watchdog_hits.len(),
                    b.headline,
                ),
                UiLang::En => format!(
                    "[Active Scope: Circle Briefing {} ({}) | Strike Radar {}: {radar_label} | Filing Deltas {} | Watchdog Hits {} | Recent signals {recent_signals_count} / triages {recent_triages_count}]\n\
                     Headline: {}\n\
                     Summary: {exec_summary}\n\
                     Use `m3_fs_read` on `/mnt/m3/briefings/latest.json` and `/mnt/m3/events/recent.json`, plus `m3_report` and `m3_events_for_ticker`, citing `[report:TICKER]` / `[xbrl:TICKER]`.",
                    b.period_key,
                    b.period.as_str(),
                    b.strike_radar.len(),
                    b.filing_deltas.len(),
                    b.watchdog_hits.len(),
                    b.headline,
                ),
            }
        }
        None => match lang {
            UiLang::Zh => format!(
                "[当前研究范围：能力圈简报 `{target_id}`（暂未持久化简报）| 近 40 条信号 {recent_signals_count} / 研判 {recent_triages_count}]\n\
                 请调用 `m3_fs_read` 读取只读 `/mnt/m3/briefings/latest.json`、`/mnt/m3/events/recent.json` 及 `m3_status` 核对最新观察池与事件动态。"
            ),
            UiLang::En => format!(
                "[Active Scope: Circle Briefing `{target_id}` (no persisted briefing yet) | Recent signals {recent_signals_count} / triages {recent_triages_count}]\n\
                 Use `m3_fs_read` on `/mnt/m3/briefings/latest.json` and `/mnt/m3/events/recent.json`, plus `m3_status` for current circle and event state."
            ),
        },
    }
}

fn build_portfolio_context_preamble(paths: &WorkspacePaths, lang: UiLang) -> String {
    let wl = store::load_watchlist(paths).ok();
    let journal = store::load_journal(paths).ok();
    let reports = store::load_or_compute_reports(paths).unwrap_or_default();
    let industries = industry::list_industries(paths).unwrap_or_default();

    let (core_n, watch_n, out_n, hard_n) = wl.as_ref().map_or((0, 0, 0, 0), |w| {
        let mut c = 0usize;
        let mut wa = 0usize;
        let mut o = 0usize;
        let mut h = 0usize;
        for co in &w.companies {
            match co.bucket {
                Bucket::Core => c += 1,
                Bucket::Watch => wa += 1,
                Bucket::Out => o += 1,
                Bucket::TooHard => h += 1,
            }
        }
        (c, wa, o, h)
    });

    let strike_tickers: Vec<String> = reports
        .iter()
        .filter(|r| {
            matches!(
                r.status,
                crate::model::StrikeZoneStatus::InStrikeZone
                    | crate::model::StrikeZoneStatus::NearStrikeZone
            )
        })
        .take(8)
        .map(|r| r.ticker.clone())
        .collect();
    let strike_summary = if strike_tickers.is_empty() {
        lang.t("暂无接近或进入击球区标的", "none in/near strike zone")
            .to_owned()
    } else {
        strike_tickers.join(", ")
    };

    let (positions_n, cash_label) = journal.as_ref().map_or((0, "—".to_owned()), |j| {
        (
            j.positions.len(),
            format!("{} {}", j.cash_balance.round_dp(2).normalize(), j.currency),
        )
    });

    match lang {
        UiLang::Zh => format!(
            "[当前研究范围：全局能力圈组合 | 观察池 IN={core_n}, WATCH={watch_n}, OUT={out_n}, TOO_HARD={hard_n} | 击球雷达：{strike_summary} | 模拟持仓 {positions_n} 笔 · 现金 {cash_label} | 行业研究 {} 个]\n\
             请调用 `m3_status`、`m3_universe_query`、`m3_industry_matrix` 或使用 `m3_fs_list` / `m3_fs_read` 读取只读 `/mnt/m3/watchlist.json`、`/mnt/m3/journal.json`、`/mnt/m3/industries/index.json` 核对全盘数据；引用标的时标注 `[report:TICKER]`、`[xbrl:TICKER]`、`[dossier:TICKER]`，严禁篡改 `watchlist.json`、`journal.json` 或 `human_judgment`。",
            industries.len()
        ),
        UiLang::En => format!(
            "[Active Scope: Circle Portfolio | Watchlist IN={core_n}, WATCH={watch_n}, OUT={out_n}, TOO_HARD={hard_n} | Strike Radar: {strike_summary} | Paper Positions: {positions_n} · Cash {cash_label} | Industry Studies: {}]\n\
             Call `m3_status`, `m3_universe_query`, `m3_industry_matrix`, or use `m3_fs_list` / `m3_fs_read` on `/mnt/m3/watchlist.json`, `/mnt/m3/journal.json`, `/mnt/m3/industries/index.json`; cite `[report:TICKER]`, `[xbrl:TICKER]`, `[dossier:TICKER]`. Never mutate `watchlist.json`, `journal.json`, or `human_judgment`.",
            industries.len()
        ),
    }
}

pub fn friendly_m3_credentials_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("no connection service profile")
        || lower.contains("connection profile")
        || lower.contains("missing secret")
        || lower.contains("api key")
        || lower.contains("unconfigured")
        || lower.contains("not configured")
    {
        return "尚未配置 Alan 模型连接（不影响计算器底表与手动档案）。\n\
                可在终端运行：\n  \
                alan connection add openrouter --profile main\n  \
                alan connection set-secret main\n  \
                alan connection default set main\n\
                或直接点击右上角「复制审讯 Prompt (p)」交由外部会话运行。"
            .to_string();
    }
    raw.to_string()
}

/// Parses clickable Acme evidence tokens such as `[report:AAPL]`, `[xbrl:AAPL]`,
/// `[xbrl]`, and `[dossier:AAPL]` from Alan's response, anchored to real `MungerReport`s.
pub fn parse_acme_evidence_tokens(
    raw: &str,
    default_ticker: &str,
    reports: &[MungerReport],
    dossiers: &HashMap<String, Option<Dossier>>,
) -> (String, Vec<AcmeEvidenceToken>) {
    let mut cleaned = String::with_capacity(raw.len());
    let mut tokens = Vec::new();
    let mut seen = BTreeSet::new();
    let mut rest = raw;

    while let Some(start) = rest.find('[') {
        cleaned.push_str(&rest[..start]);
        let after_open = &rest[start + 1..];
        if let Some(end) = after_open.find(']') {
            let inner = after_open[..end].trim();
            if let Some((kind, ticker)) = parse_bracket_token(inner, default_ticker) {
                let id = format!("{}:{ticker}", kind.prefix());
                if seen.insert(id.clone()) {
                    tokens.push(build_evidence_token(
                        kind.clone(),
                        &ticker,
                        reports,
                        dossiers,
                    ));
                }
                cleaned.push_str(&format!("[{}:{ticker}]", kind.prefix()));
            } else {
                cleaned.push_str(&rest[start..start + 1 + end + 1]);
            }
            rest = &after_open[end + 1..];
        } else {
            cleaned.push('[');
            rest = after_open;
        }
    }
    cleaned.push_str(rest);

    // Ensure any mentioned known ticker also carries its clickable [report:TICKER] / [xbrl:TICKER].
    for rep in reports {
        if contains_ticker_word(&cleaned, &rep.ticker) {
            let id = format!("report:{}", rep.ticker);
            if seen.insert(id) {
                tokens.push(build_evidence_token(
                    AcmeEvidenceKind::Report,
                    &rep.ticker,
                    reports,
                    dossiers,
                ));
            }
        }
    }

    (cleaned, tokens)
}

fn parse_bracket_token(inner: &str, default_ticker: &str) -> Option<(AcmeEvidenceKind, String)> {
    let lower = inner.to_ascii_lowercase();
    if lower == "xbrl" && !default_ticker.trim().is_empty() {
        return Some((AcmeEvidenceKind::Xbrl, default_ticker.to_ascii_uppercase()));
    }
    if lower == "report" && !default_ticker.trim().is_empty() {
        return Some((
            AcmeEvidenceKind::Report,
            default_ticker.to_ascii_uppercase(),
        ));
    }
    if lower == "dossier" && !default_ticker.trim().is_empty() {
        return Some((
            AcmeEvidenceKind::Dossier,
            default_ticker.to_ascii_uppercase(),
        ));
    }
    let (prefix, sym) = inner.split_once(':')?;
    let sym = sym.trim().to_ascii_uppercase();
    if sym.is_empty()
        || sym.len() > 16
        || !sym
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return None;
    }
    match prefix.trim().to_ascii_lowercase().as_str() {
        "report" => Some((AcmeEvidenceKind::Report, sym)),
        "xbrl" => Some((AcmeEvidenceKind::Xbrl, sym)),
        "dossier" => Some((AcmeEvidenceKind::Dossier, sym)),
        _ => None,
    }
}

fn contains_ticker_word(haystack: &str, ticker: &str) -> bool {
    if ticker.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(ticker) {
        let abs = start + pos;
        let before_ok = haystack[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let after_ok = haystack[abs + ticker.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = abs + ticker.len();
    }
    false
}

fn build_evidence_token(
    kind: AcmeEvidenceKind,
    ticker: &str,
    reports: &[MungerReport],
    dossiers: &HashMap<String, Option<Dossier>>,
) -> AcmeEvidenceToken {
    let rep = reports
        .iter()
        .find(|r| r.ticker.eq_ignore_ascii_case(ticker));
    let dossier = dossiers.get(ticker).and_then(|d| d.as_ref());

    match kind {
        AcmeEvidenceKind::Report => {
            let summary = if let Some(r) = rep {
                let val = r.ttm_valuation.as_ref().or(r.fy_valuation.as_ref());
                let strike = val
                    .and_then(|v| v.strike_price.map(|s| format!("${}", s.round_dp(2))))
                    .unwrap_or_else(|| "—".into());
                let roic = r
                    .roic_5y_avg_pct
                    .map(|v| format!("{:.1}%", v))
                    .unwrap_or_else(|| "—".into());
                format!(
                    "{} ({}) · 分桶 {} · 状态 {} · 5Y ROIC均值 {roic} · 击球价 {strike} · 预警 {} 项",
                    r.name,
                    r.ticker,
                    r.bucket.code(),
                    r.status.label(),
                    r.warnings.len()
                )
            } else {
                format!("暂未在计算报告中找到 {ticker}。")
            };
            AcmeEvidenceToken {
                id: format!("report:{ticker}"),
                kind,
                ticker: ticker.to_string(),
                label: format!("[report:{ticker}]"),
                summary,
            }
        }
        AcmeEvidenceKind::Xbrl => {
            let summary = if let Some(r) = rep {
                let filing = r.latest_filing_end.as_deref().unwrap_or("—");
                let prov = r
                    .provenance_summary
                    .first()
                    .map(|p| format!("{} · {}", p.field, p.source_tag))
                    .unwrap_or_else(|| "SEC EDGAR XBRL 底表".into());
                let sha = r
                    .raw_sha256
                    .as_deref()
                    .map(|s| s.chars().take(12).collect::<String>())
                    .unwrap_or_else(|| "manual".into());
                format!(
                    "{} XBRL 底表 · 最近财报期 {filing} · 样本溯源 {prov} · SHA {sha} · 点击可直达「3 XBRL 底表」",
                    r.ticker
                )
            } else {
                format!("点击前往「3 XBRL 底表」查看 {ticker} 原始财务溯源。")
            };
            AcmeEvidenceToken {
                id: format!("xbrl:{ticker}"),
                kind,
                ticker: ticker.to_string(),
                label: format!("[xbrl:{ticker}]"),
                summary,
            }
        }
        AcmeEvidenceKind::Dossier => {
            let summary = if let Some(d) = dossier {
                let review = if d.human_judgment.pending_human_review {
                    "human_judgment 待人类答辩拍板"
                } else {
                    "已完成人类答辩"
                };
                format!(
                    "{} 审讯档案（更新 {} · {review}）：{}",
                    d.ticker, d.updated_at, d.three_sentence_business
                )
            } else {
                format!("尚无 workbench/dossiers/{ticker}.json 草稿，可要求 Alan 起草。")
            };
            AcmeEvidenceToken {
                id: format!("dossier:{ticker}"),
                kind,
                ticker: ticker.to_string(),
                label: format!("[dossier:{ticker}]"),
                summary,
            }
        }
    }
}

/// Resolves clickable [`AcmeEvidenceToken`]s into deterministic, deduplicated
/// [`InlineEvidenceCard`]s using saved computed reports, watchlist entries,
/// dossiers, and read-only DuckDB universe snapshots (zero LLM calls).
pub fn resolve_inline_evidence_cards(
    paths: &WorkspacePaths,
    tokens: &[AcmeEvidenceToken],
) -> Vec<InlineEvidenceCard> {
    if tokens.is_empty() {
        return Vec::new();
    }

    struct GroupedTicker {
        ticker: String,
        source_kind: AcmeEvidenceKind,
        has_dossier_token: bool,
    }

    let mut grouped: Vec<GroupedTicker> = Vec::new();
    let mut ticker_idx: HashMap<String, usize> = HashMap::new();
    for tok in tokens {
        let upper = tok.ticker.trim().to_ascii_uppercase();
        if upper.is_empty() {
            continue;
        }
        if let Some(&idx) = ticker_idx.get(&upper) {
            if tok.kind == AcmeEvidenceKind::Report {
                grouped[idx].source_kind = AcmeEvidenceKind::Report;
            } else if tok.kind == AcmeEvidenceKind::Xbrl
                && grouped[idx].source_kind == AcmeEvidenceKind::Dossier
            {
                grouped[idx].source_kind = AcmeEvidenceKind::Xbrl;
            }
            if tok.kind == AcmeEvidenceKind::Dossier {
                grouped[idx].has_dossier_token = true;
            }
        } else {
            ticker_idx.insert(upper.clone(), grouped.len());
            grouped.push(GroupedTicker {
                ticker: upper,
                source_kind: tok.kind.clone(),
                has_dossier_token: tok.kind == AcmeEvidenceKind::Dossier,
            });
        }
    }

    if grouped.is_empty() {
        return Vec::new();
    }

    let watchlist = store::load_watchlist(paths).ok();
    let mut lake_rows: HashMap<String, UniverseRow> = HashMap::new();
    let mut lake_loaded = false;

    let mut cards = Vec::with_capacity(grouped.len());
    for item in grouped {
        let ticker = &item.ticker;
        let wl_entry = watchlist.as_ref().and_then(|wl| {
            wl.companies
                .iter()
                .find(|c| c.ticker.eq_ignore_ascii_case(ticker))
        });

        let report = store::read_json::<MungerReport>(&paths.computed_report_path(ticker))
            .ok()
            .or_else(|| {
                wl_entry
                    .is_some()
                    .then(|| store::load_or_recompute_ticker(paths, ticker).ok())
                    .flatten()
            });

        let dossier = store::load_dossier(paths, ticker).ok().flatten();
        let has_dossier = dossier.is_some() || item.has_dossier_token;

        if let Some(rep) = report {
            let val = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref());
            let fcf_yield =
                val.and_then(|v| v.strict_fcf_yield_mcap_pct.or(v.strict_fcf_yield_ev_pct));
            let name = wl_entry
                .map(|c| c.name.trim())
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .unwrap_or(rep.name);
            let bucket = wl_entry.map(|c| c.bucket).or(Some(rep.bucket));
            cards.push(InlineEvidenceCard {
                ticker: rep.ticker,
                name,
                bucket,
                currency: Some(rep.currency),
                latest_price: rep.price.as_ref().map(|p| p.price),
                strike_price: val.and_then(|v| v.strike_price),
                strike_gap_pct: val.and_then(|v| v.distance_to_strike_pct),
                roic_5y: rep.roic_5y_avg_pct,
                fcf_conversion_or_yield: fcf_yield,
                warning_count: rep.warnings.len(),
                source_kind: item.source_kind,
                has_dossier,
            });
            continue;
        }

        if !lake_loaded {
            lake_loaded = true;
            if let Ok(Some(db)) = LakeDb::open_read_only_if_exists(paths) {
                let all_tickers: Vec<String> = vec![ticker.clone()];
                if let Ok(rows) = db.load_universe_rows_by_tickers(&all_tickers) {
                    for r in rows {
                        lake_rows.insert(r.ticker.to_ascii_uppercase(), r);
                    }
                }
            }
        } else if !lake_rows.contains_key(ticker)
            && let Ok(Some(db)) = LakeDb::open_read_only_if_exists(paths)
            && let Ok(rows) = db.load_universe_rows_by_tickers(std::slice::from_ref(ticker))
        {
            for r in rows {
                lake_rows.insert(r.ticker.to_ascii_uppercase(), r);
            }
        }

        if let Some(row) = lake_rows.get(ticker) {
            cards.push(InlineEvidenceCard {
                ticker: row.ticker.clone(),
                name: wl_entry
                    .map(|c| c.name.trim())
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| row.name.clone()),
                bucket: wl_entry.map(|c| c.bucket).or(row.bucket_opt),
                currency: wl_entry
                    .map(|c| c.currency.clone())
                    .or(Some("USD".to_owned())),
                latest_price: row.latest_price,
                strike_price: row.strike_price,
                strike_gap_pct: row.distance_to_strike_pct,
                roic_5y: row.roic_5y_avg_pct,
                fcf_conversion_or_yield: row.strict_fcf_yield_pct,
                warning_count: row.warnings_count,
                source_kind: item.source_kind,
                has_dossier,
            });
            continue;
        }

        if let Some(company) = wl_entry {
            let price_snap = store::read_json::<PriceSnapshot>(&paths.price_path(ticker)).ok();
            cards.push(InlineEvidenceCard {
                ticker: company.ticker.clone(),
                name: company.name.clone(),
                bucket: Some(company.bucket),
                currency: Some(company.currency.clone()),
                latest_price: price_snap.map(|p| p.price),
                strike_price: None,
                strike_gap_pct: None,
                roic_5y: None,
                fcf_conversion_or_yield: None,
                warning_count: 0,
                source_kind: item.source_kind,
                has_dossier,
            });
            continue;
        }

        if let Some(d) = dossier {
            cards.push(InlineEvidenceCard {
                ticker: d.ticker,
                name: d.name,
                bucket: None,
                currency: None,
                latest_price: None,
                strike_price: None,
                strike_gap_pct: None,
                roic_5y: None,
                fcf_conversion_or_yield: None,
                warning_count: 0,
                source_kind: item.source_kind,
                has_dossier: true,
            });
        }
    }

    cards
}

/// Complete reply returned by [`ask_scoped_blocking`] for CLI/MCP consumers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedAlanReply {
    pub scope: AlanScope,
    pub scope_key: String,
    pub prose: String,
    pub turing_tape: Vec<TuringTapeEntry>,
    pub evidence_tokens: Vec<AcmeEvidenceToken>,
    pub evidence_cards: Vec<InlineEvidenceCard>,
    pub session_path: PathBuf,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub elapsed_ms: u64,
}

/// Executes one synchronous scoped Alan interrogation turn using the configured
/// shared Alan connection profile (`M3AlanBackend::Live`),
/// loading and persisting the scope's [`alan_session`] file.
pub fn ask_scoped_blocking(
    paths: &WorkspacePaths,
    scope: &AlanScope,
    lang: UiLang,
    question: &str,
    timeout: Duration,
) -> Result<ScopedAlanReply> {
    match alan_connection::list_alan_connection_status() {
        Ok(status) if status.active_profile().is_none() => {
            anyhow::bail!(
                "{}",
                friendly_m3_credentials_error("no connection service profile configured")
            );
        }
        Ok(_) => {}
        Err(err) => {
            anyhow::bail!("{}", friendly_m3_credentials_error(&format!("{err:#}")));
        }
    }
    ask_scoped_blocking_with_backend(paths, scope, lang, question, timeout, M3AlanBackend::Live)
}

/// Executes one synchronous scoped Alan interrogation turn with an explicit [`M3AlanBackend`].
pub fn ask_scoped_blocking_with_backend(
    paths: &WorkspacePaths,
    scope: &AlanScope,
    lang: UiLang,
    question: &str,
    timeout: Duration,
    backend: M3AlanBackend,
) -> Result<ScopedAlanReply> {
    let trimmed_q = question.trim();
    anyhow::ensure!(
        !trimmed_q.is_empty(),
        "{}",
        lang.t("提问内容不能为空。", "Question cannot be empty.")
    );

    let started = Instant::now();
    let norm_scope = scope.normalized();
    let scope_key = norm_scope.scope_key();
    let _span = tracing::info_span!("alan_ask_scoped", scope = %scope_key).entered();
    let default_ticker = match &norm_scope {
        AlanScope::Company(t) => t.as_str(),
        _ => "",
    };
    let effective_timeout = if timeout.is_zero() {
        Duration::from_secs(120)
    } else {
        timeout
    };

    let mut session = alan_session::load_alan_session(paths, &norm_scope);
    let session_path = alan_session::alan_session_path(paths, &norm_scope);
    let full_prompt =
        compose_scoped_prompt_with_history(paths, &norm_scope, lang, &session.messages, trimmed_q);
    let handle = M3InterrogatorHandle::start_with_backend(paths.clone(), backend);
    handle.submit_prompt(trimmed_q, full_prompt);
    let mut active_submission_id: Option<String> = None;
    let mut raw_prose = String::new();
    let mut turing_tape: Vec<TuringTapeEntry> = Vec::new();
    let deadline = started + effective_timeout;

    let loop_res: Result<()> = 'wait: loop {
        for ev in handle.drain_events() {
            match ev {
                InterrogatorEvent::Ready | InterrogatorEvent::ResetDone => {}
                InterrogatorEvent::UserSubmitted {
                    submission_id,
                    prompt,
                } => {
                    if active_submission_id.is_none() {
                        active_submission_id = Some(submission_id);
                        let seq = turing_tape.len() + 1;
                        turing_tape.push(TuringTapeEntry {
                            seq,
                            call_id: None,
                            kind: TuringTapeKind::Input,
                            summary: truncate_chars(prompt.trim(), 120),
                            detail: None,
                            status: "submitted".to_owned(),
                        });
                    }
                }
                InterrogatorEvent::ToolStarted {
                    call_id,
                    name,
                    title,
                } => {
                    if active_submission_id.is_some() {
                        let seq = turing_tape.len() + 1;
                        let summary = if title.is_empty() || title == name {
                            name
                        } else {
                            format!("{name} · {title}")
                        };
                        turing_tape.push(TuringTapeEntry {
                            seq,
                            call_id: Some(call_id),
                            kind: TuringTapeKind::Tool,
                            summary,
                            detail: None,
                            status: "running".to_owned(),
                        });
                    }
                }
                InterrogatorEvent::ToolProgress { call_id, preview } => {
                    if active_submission_id.is_some()
                        && let Some(row) = turing_tape
                            .iter_mut()
                            .rev()
                            .find(|r| r.call_id.as_deref() == Some(call_id.as_str()))
                    {
                        row.detail = Some(preview);
                    }
                }
                InterrogatorEvent::ToolFinished {
                    call_id,
                    name,
                    status,
                    preview,
                } => {
                    if active_submission_id.is_some() {
                        let blocked_by_redline = preview.contains("红线拦截")
                            || preview.to_ascii_lowercase().contains("redline");
                        let final_status = if blocked_by_redline {
                            "denied".to_owned()
                        } else {
                            status
                        };
                        if let Some(row) = turing_tape
                            .iter_mut()
                            .rev()
                            .find(|r| r.call_id.as_deref() == Some(call_id.as_str()))
                        {
                            row.status = final_status;
                            if blocked_by_redline {
                                row.kind = TuringTapeKind::Policy;
                            }
                            if !preview.is_empty() {
                                row.detail = Some(preview);
                            }
                        } else {
                            let seq = turing_tape.len() + 1;
                            turing_tape.push(TuringTapeEntry {
                                seq,
                                call_id: Some(call_id),
                                kind: if blocked_by_redline {
                                    TuringTapeKind::Policy
                                } else {
                                    TuringTapeKind::Tool
                                },
                                summary: name,
                                detail: (!preview.is_empty()).then_some(preview),
                                status: final_status,
                            });
                        }
                    }
                }
                InterrogatorEvent::TextDelta {
                    submission_id,
                    chunk,
                    is_final: _,
                } => {
                    let matches_active = match (&active_submission_id, submission_id.as_deref()) {
                        (Some(active), Some(sid)) => active == sid,
                        (Some(_), None) => true,
                        (None, _) => false,
                    };
                    if matches_active && !chunk.is_empty() {
                        raw_prose.push_str(&chunk);
                    }
                }
                InterrogatorEvent::TurnDone {
                    submission_id,
                    completed,
                    error,
                } => {
                    if active_submission_id.as_deref() == Some(submission_id.as_str()) {
                        if let Some(err) = error {
                            let seq = turing_tape.len() + 1;
                            turing_tape.push(TuringTapeEntry {
                                seq,
                                call_id: None,
                                kind: TuringTapeKind::Error,
                                summary: lang
                                    .t("审讯未能完成", "Interrogation did not complete")
                                    .to_owned(),
                                detail: Some(err.clone()),
                                status: "error".to_owned(),
                            });
                            break 'wait Err(anyhow::anyhow!("{err}"));
                        }
                        if !completed {
                            break 'wait Err(anyhow::anyhow!(
                                "{}",
                                lang.t(
                                    "Alan 审讯未正常完成。",
                                    "Alan interrogation did not complete."
                                )
                            ));
                        }
                        break 'wait Ok(());
                    }
                }
                InterrogatorEvent::Error { message } => {
                    let seq = turing_tape.len() + 1;
                    turing_tape.push(TuringTapeEntry {
                        seq,
                        call_id: None,
                        kind: TuringTapeKind::Error,
                        summary: lang.t("Alan 状态提示", "Alan status notice").to_owned(),
                        detail: Some(message.clone()),
                        status: "error".to_owned(),
                    });
                    break 'wait Err(anyhow::anyhow!("{message}"));
                }
            }
        }

        if Instant::now() >= deadline {
            handle.interrupt();
            break 'wait Err(anyhow::anyhow!(
                "{} ({}s)",
                lang.t("Alan 审讯超时", "Alan interrogation timed out"),
                effective_timeout.as_secs(),
            ));
        }
        std::thread::sleep(Duration::from_millis(15));
    };

    if let Err(err) = loop_res {
        handle.shutdown();
        return Err(err);
    }

    let (input_tokens, output_tokens) = handle.session_usage();
    handle.shutdown();

    let reports = store::load_or_compute_reports(paths).unwrap_or_default();
    let mut dossiers: HashMap<String, Option<Dossier>> = HashMap::new();
    for rep in &reports {
        let up = rep.ticker.to_ascii_uppercase();
        dossiers
            .entry(up.clone())
            .or_insert_with(|| store::load_dossier(paths, &up).ok().flatten());
    }
    if !default_ticker.is_empty() {
        let up = default_ticker.to_ascii_uppercase();
        dossiers
            .entry(up.clone())
            .or_insert_with(|| store::load_dossier(paths, &up).ok().flatten());
    }
    for cited in extract_bracket_tickers(&raw_prose) {
        dossiers
            .entry(cited.clone())
            .or_insert_with(|| store::load_dossier(paths, &cited).ok().flatten());
    }

    let (prose, evidence_tokens) =
        parse_acme_evidence_tokens(raw_prose.trim(), default_ticker, &reports, &dossiers);
    let evidence_cards = resolve_inline_evidence_cards(paths, &evidence_tokens);

    let seq = turing_tape.len() + 1;
    turing_tape.push(TuringTapeEntry {
        seq,
        call_id: None,
        kind: TuringTapeKind::Out,
        summary: match lang {
            UiLang::Zh => format!("回答完成 · 引用 Acme 证据 {} 项", evidence_tokens.len()),
            UiLang::En => format!(
                "Answer complete · {} Acme evidence citations",
                evidence_tokens.len()
            ),
        },
        detail: None,
        status: "done".to_owned(),
    });

    let now_ms = store::now_ms();
    let msg_idx = session.messages.len();
    session.messages.push(PersistedAlanMessage {
        id: format!("u-{now_ms}-{msg_idx}"),
        role: AlanMessageRole::User,
        text: trimmed_q.to_owned(),
        raw_text: trimmed_q.to_owned(),
        created_at_ms: now_ms,
    });
    session.messages.push(PersistedAlanMessage {
        id: format!("a-{now_ms}-{}", msg_idx + 1),
        role: AlanMessageRole::Assistant,
        text: prose.clone(),
        raw_text: raw_prose.trim().to_owned(),
        created_at_ms: now_ms.saturating_add(1),
    });
    session.updated_at_ms = now_ms.saturating_add(1);
    alan_session::save_alan_session(paths, &session)?;

    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(ScopedAlanReply {
        scope: norm_scope,
        scope_key,
        prose,
        turing_tape,
        evidence_tokens,
        evidence_cards,
        session_path,
        input_tokens,
        output_tokens,
        elapsed_ms,
    })
}

fn compose_scoped_prompt_with_history(
    paths: &WorkspacePaths,
    scope: &AlanScope,
    lang: UiLang,
    prior_messages: &[PersistedAlanMessage],
    question: &str,
) -> String {
    let base = scope.compose_interrogation_turn(paths, lang, question);
    let recent: Vec<&PersistedAlanMessage> = prior_messages
        .iter()
        .filter(|m| matches!(m.role, AlanMessageRole::User | AlanMessageRole::Assistant))
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if recent.is_empty() {
        return base;
    }

    let preamble = scope.context_preamble(paths, lang);
    let mut history_lines = Vec::with_capacity(recent.len() + 1);
    history_lines.push(
        lang.t(
            "[历史会话上下文（最近轮次摘要）]",
            "[Prior Session Context (recent turns)]",
        )
        .to_owned(),
    );
    for msg in recent {
        let role_label = match msg.role {
            AlanMessageRole::User => lang.t("人类", "Human"),
            AlanMessageRole::Assistant => "Alan",
            AlanMessageRole::SystemNote => "System",
        };
        history_lines.push(format!(
            "{role_label}: {}",
            truncate_chars(msg.text.trim(), 500)
        ));
    }

    format!(
        "{preamble}\n\n{}\n\n{}",
        history_lines.join("\n"),
        question.trim()
    )
}

fn extract_bracket_tickers(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find('[') {
        let after = &rest[start + 1..];
        let Some(end) = after.find(']') else {
            break;
        };
        if let Some((_, sym)) = parse_bracket_token(after[..end].trim(), "") {
            out.push(sym);
        }
        rest = &after[end + 1..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alan_client::M3MockReply;
    use crate::model::{
        CompanyEntry, DataSource, DecisionJournal, Latticework, ValuationAssumptions, WatchlistFile,
    };

    fn make_test_workspace(label: &str) -> (PathBuf, WorkspacePaths) {
        let dir = std::env::temp_dir().join(format!(
            "m3_interrogator_test_{label}_{}_{}",
            std::process::id(),
            store::now_ms()
        ));
        let paths = WorkspacePaths::from_root(dir.clone());
        std::fs::create_dir_all(paths.dossiers_dir()).unwrap();
        std::fs::create_dir_all(paths.industries_dir()).unwrap();
        std::fs::create_dir_all(paths.data_dir.join("computed")).unwrap();

        let wl = WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "AAPL".into(),
                name: "Apple Inc.".into(),
                bucket: Bucket::Core,
                source: DataSource::SecEdgar,
                cik: Some("0000320193".into()),
                currency: "USD".into(),
                circle: "Consumer Tech".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(18),
                    multiple_high: Decimal::from(22),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(8),
                    strike_price_override: None,
                },
            }],
        };
        store::save_watchlist(&paths, &wl).unwrap();
        store::save_journal(
            &paths,
            &DecisionJournal {
                schema_version: 1,
                account_note: "TEST".into(),
                currency: "USD".into(),
                starting_cash: Decimal::from(100_000),
                cash_balance: Decimal::from(100_000),
                benchmark_symbol: "^GSPC".into(),
                benchmark_start_price: None,
                positions: Vec::new(),
                entries: Vec::new(),
            },
        )
        .unwrap();
        store::save_dossier(
            &paths,
            &Dossier {
                schema_version: 1,
                ticker: "AAPL".into(),
                name: "Apple Inc.".into(),
                updated_at: "2026-12-01".into(),
                draft_source: "test".into(),
                three_sentence_business: "Ecosystem lock-in.".into(),
                latticework: Latticework {
                    microeconomics: String::new(),
                    ecology: String::new(),
                    psychology_incentives: String::new(),
                    capital_allocation: String::new(),
                },
                premortem: vec!["Antitrust".into()],
                open_questions: vec!["Services durability".into()],
                human_judgment: crate::model::HumanJudgment {
                    pending_human_review: false,
                    my_stance: Some("Core compounder".into()),
                    weight_rationale: None,
                    falsification_metrics: vec!["Services GM < 65%".into()],
                    feynman_checked_at: Some("2026-12-01".into()),
                    evidence_snapshot_id: None,
                },
            },
        )
        .unwrap();

        (dir, paths)
    }

    #[test]
    fn parse_acme_evidence_tokens_supports_report_xbrl_and_dossier() {
        let (dir, paths) = make_test_workspace("acme_tokens");
        let prose = "Check [report:AAPL], [xbrl:AAPL], and [dossier:AAPL] for facts.";
        let reports: Vec<MungerReport> = Vec::new();
        let mut dossiers: HashMap<String, Option<Dossier>> = HashMap::new();
        dossiers.insert(
            "AAPL".to_owned(),
            store::load_dossier(&paths, "AAPL").unwrap(),
        );
        let (_clean, tokens) = parse_acme_evidence_tokens(prose, "AAPL", &reports, &dossiers);
        assert_eq!(tokens.len(), 3);
        assert_eq!(tokens[0].kind, AcmeEvidenceKind::Report);
        assert_eq!(tokens[1].kind, AcmeEvidenceKind::Xbrl);
        assert_eq!(tokens[2].kind, AcmeEvidenceKind::Dossier);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ask_scoped_blocking_persists_session_and_resolves_evidence_cards() {
        let (dir, paths) = make_test_workspace("ask_scoped");
        let backend = M3AlanBackend::mock_fn(|_prompt| {
            Ok(M3MockReply {
                text: "See [report:AAPL] and [dossier:AAPL] for verified numbers.".to_owned(),
                events: vec![
                    AppEvent::ToolStarted {
                        call_id: "c1".into(),
                        name: "read_file".into(),
                        title: "/mnt/m3/computed/AAPL.json".into(),
                    },
                    AppEvent::ToolFinished {
                        call_id: "c1".into(),
                        name: "read_file".into(),
                        status: "completed".into(),
                        preview: Some("AAPL computed report".into()),
                    },
                ],
                input_tokens: 100,
                output_tokens: 50,
                error: None,
            })
        });

        let scope = AlanScope::Company("AAPL".into());
        let reply = ask_scoped_blocking_with_backend(
            &paths,
            &scope,
            UiLang::En,
            "What is AAPL's moat?",
            Duration::from_secs(10),
            backend,
        )
        .unwrap();

        assert!(reply.prose.contains("[report:AAPL]"));
        assert!(!reply.evidence_tokens.is_empty());
        assert!(!reply.turing_tape.is_empty());
        assert!(reply.session_path.is_file());

        let persisted = alan_session::load_alan_session(&paths, &scope);
        assert_eq!(persisted.messages.len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}

//! Complete reactive Signal store for Project M3 (`apps/m3-nsh`).
//!
//! `AppStore` is a `Copy` handle containing NSH `Signal<T>` and `Stored<T>` handles,
//! providing complete MungerWorkbench state and action parity
//! while executing background DuckDB, SEC EDGAR, Updater, Deep Research, and Alan
//! workflows over event-driven Tokio -> NSH channels with zero idle polling.

use crate::format::{
    McpClientTarget, apply_deep_research_event_compat, collect_circle_tags, filter_inbox_signals,
    filter_reports_for_basket, format_universe_sync_progress, parse_research_memo,
    resolve_active_inbox_signal, should_skip_auto_catchup, signal_status_badge_for,
    step_inbox_selection,
};
use crate::stores::async_bridge::{
    can_open_duckdb_read_only, can_start_duckdb_writer, run_blocking_or_err, run_blocking_result,
    run_streamed_blocking, spawn_notify_listener,
};
use crate::stores::types::{
    AgentMessageRole, AgentUiMessage, AlanCanvasTab, AlanReplyTarget, AlanScope, AlanStageMode,
    BasketsViewMode, BriefingPeriod, ChartTimeframe, CircleBriefing, CompanyViewTab,
    DeepResearchPerspectiveUi, FeynmanRound, FeynmanScope, FeynmanTurn, InboxFilter, InboxViewMode,
    InboxViewState, InlineEvidenceCard, JournalViewTab, OnboardingStep, PaletteItem,
    ParsedResearchMemo, SettingsTab, SignalTriageRecord, SortCol, StatusQuickFilter,
    StoredAppMessage, UniversePreset, UniverseSearchMode, UniverseViewState, WorkspaceTab,
    apply_ui_row_guards, default_deep_research_perspectives,
};
use m3_core::alan_connection::{
    self, AlanConnectionBrowserLoginResult, AlanConnectionProfileSummary, AlanConnectionProvider,
    AlanConnectionStatus, AlanConnectionTestResult, BrowserLoginAlanConnectionRequest,
    SaveAlanConnectionRequest,
};
use m3_core::alan_interrogator::{
    InterrogatorEvent, M3InterrogatorHandle, TuringTapeEntry, TuringTapeKind,
    compose_feynman_quiz_turn, compose_industry_tutor_turn, parse_acme_evidence_tokens,
    resolve_inline_evidence_cards,
};
use m3_core::alan_session::{
    self, AlanMessageRole as PersistedAlanRole, PersistedAlanMessage, PersistedAlanSession,
};
use m3_core::budget::{self, BudgetConfig, ThemeCluster, ThemesFile};
use m3_core::events::{
    self, CompanyProfileFetchReport, EventCatchupOptions, EventCatchupReport,
    catchup_events_with_progress, fetch_company_10k_profile,
};
use m3_core::feynman;
use m3_core::i18n::UiLang;
use m3_core::industry::{self, IndustryProfile, IndustryStatus};
use m3_core::industry_research::{self, IndustryResearchEvent};
use m3_core::lake::{
    LakeAnnualRow, LakeDb, PeerComparison, UniverseDrawerDetails, UniverseRow, UniverseSortBy,
    UniverseSummary,
};
use m3_core::lake_l1::{
    L1Summary, SignalEvidence, SignalInboxRow, SignalStatus, SimilarCompanyHit, SimilarSearchFilter,
};
use m3_core::lake_l2::{self, BudgetStatusReport, ResearchRunRow};
use m3_core::model::{
    Bucket, DecisionJournal, Dossier, JournalAction, MungerReport, PriceHistorySnapshot,
    PriceSnapshot, SyncStatusFile, ValuationAssumptions,
};
use m3_core::proactive::{self, TriageRunSummary};
use m3_core::research::{self, DeepResearchEvent, DeepResearchRequest, DeepResearchResult};
use m3_core::storage::{self, StorageCategory, StorageReport};
use m3_core::store::{self, WorkspacePaths};
use m3_core::universe::{self, UniverseSyncOptions, UniverseSyncProgress, UniverseSyncReport};
use m3_core::update::{self, PassiveUpdateNotice, ReleaseChannel, UpdateOptions, UpdateReport};
use m3_core::{app_config, durable_research};
use nsh_core::prelude::*;
use rust_decimal::Decimal;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Notify;

mod alan;
mod alan_events;
mod company;
mod feynman_ops;
mod inbox;
mod industry_ops;
mod navigation;
mod proactive_ops;
mod secondary_startup;
mod settings;
mod startup;
mod sync;
mod universe_ops;
mod update_ops;

#[cfg(test)]
pub(crate) use alan_events::apply_interrogator_event;
use alan_events::{
    append_text_deltas, apply_interrogator_event_buffered, enrich_cross_ticker_tokens,
    is_pure_streaming_delta_batch, refresh_evidence_cards_map,
};
pub(crate) use feynman_ops::should_open_graduation_gate;
use secondary_startup::{SecondaryStartupSnapshot, load_secondary_startup_snapshot};
pub use startup::{resolve_default_inbox_view_mode, should_auto_open_landing_onboarding};

const AUTO_CATCHUP_INTERVAL: Duration = Duration::from_secs(20 * 60);
enum CatchupMsg {
    Progress(String),
    Finished(Box<Result<EventCatchupReport, String>>),
}
enum UniverseSyncMsg {
    Progress(UniverseSyncProgress),
    Finished(Box<Result<UniverseSyncReport, String>>),
}
/// Complete reactive store for the M3 NSH application.
#[derive(Clone, Copy)]
pub struct AppStore {
    // ── Global / Shell / Navigation ──────────────────────────────────────────
    pub lang: Signal<UiLang>,
    pub paths: Signal<WorkspacePaths>,
    pub m2: crate::stores::M2Store,
    pub backup: crate::stores::BackupStore,
    pub discovery: crate::stores::DiscoveryStore,
    pub active_tab: Signal<WorkspaceTab>,
    pub company_open: Signal<bool>,
    pub company_view_tab: Signal<CompanyViewTab>,
    pub palette_open: Signal<bool>,
    pub palette_auto_focus: Signal<bool>,
    pub palette_query: Signal<String>,
    pub palette_cursor: Signal<usize>,
    pub palette_expanded_groups: Signal<HashSet<String>>,
    pub cmd_held: Signal<bool>,
    pub sidebar_collapsed: Signal<bool>,
    pub message_box_open: Signal<bool>,
    pub settings_open: Signal<bool>,
    pub messages: Signal<Vec<StoredAppMessage>>,
    pub notice: Signal<Option<(String, bool)>>,
    pub sync_running: Signal<bool>,
    pub sync_stage: Signal<Option<String>>,
    pub sync_progress: Signal<Option<f32>>,
    pub sync_status: Signal<Option<SyncStatusFile>>,
    pub benchmark: Signal<Option<PriceSnapshot>>,
    pub benchmark_symbol: Signal<String>,
    pub startup_hydrated: Signal<bool>,
    pub onboarding_dismissed: Signal<bool>,
    pub onboarding_applying: Signal<bool>,
    pub onboarding_completed: Signal<bool>,
    pub landing_onboarding_open: Signal<bool>,
    pub landing_onboarding_step: Signal<OnboardingStep>,

    // ── Circle Overview / Baskets / Journal / Budget ─────────────────────────
    pub reports: Signal<Vec<MungerReport>>,
    pub journal: Signal<DecisionJournal>,
    pub(crate) journal_quotes: Signal<Vec<PriceSnapshot>>,
    pub budget_config: Signal<BudgetConfig>,
    pub budget_report: Signal<Option<BudgetStatusReport>>,
    pub baskets_view_mode: Signal<BasketsViewMode>,
    pub basket_filter: Signal<Option<Bucket>>,
    pub circle_filter: Signal<Option<String>>,
    pub status_filter: Signal<StatusQuickFilter>,
    pub collapsed_baskets: Signal<HashSet<Bucket>>,
    pub sort_col: Signal<SortCol>,
    pub sort_asc: Signal<bool>,
    pub baskets_cursor_index: Signal<usize>,

    // ── Company Dossier / Chart / Charlie Sandbox ────────────────────────────
    pub selected_ticker: Signal<String>,
    pub selected_dossier: Signal<Option<Dossier>>,
    pub selected_history_wk: Signal<Option<PriceHistorySnapshot>>,
    pub selected_history_1d: Signal<Option<PriceHistorySnapshot>>,
    pub chart_timeframe: Signal<ChartTimeframe>,
    pub use_ttm_basis: Signal<bool>,
    pub sandbox_multiple: Signal<Decimal>,
    pub sandbox_target_return: Signal<Decimal>,
    pub sandbox_expected_growth: Signal<Decimal>,
    pub selected_memo_raw: Signal<Option<String>>,
    pub selected_memo_parsed: Signal<Option<ParsedResearchMemo>>,
    pub selected_research_runs: Signal<Vec<ResearchRunRow>>,
    pub selected_peers: Signal<Option<PeerComparison>>,
    pub selected_similar_hits: Signal<Vec<SimilarCompanyHit>>,

    // ── Deep Research & Alan ─────────────────────────────────────────────────
    pub deep_research_running: Signal<bool>,
    pub deep_research_ticker: Signal<Option<String>>,
    pub deep_research_run_id: Signal<Option<String>>,
    pub deep_research_perspectives: Signal<Vec<DeepResearchPerspectiveUi>>,
    pub deep_research_status_note: Signal<Option<String>>,
    pub deep_research_budget_blocked: Signal<Option<String>>,
    pub deep_research_last_result: Signal<Option<DeepResearchResult>>,
    pub agent_session_ticker: Signal<Option<String>>,
    pub agent_input_draft: Signal<String>,
    pub agent_streaming: Signal<bool>,
    pub agent_streaming_text: Signal<String>,
    pub agent_status_hint: Signal<Option<String>>,
    pub agent_messages: Signal<Vec<AgentUiMessage>>,
    pub agent_tape: Signal<Vec<TuringTapeEntry>>,
    pub agent_expanded_evidence: Signal<Option<String>>,
    pub agent_expanded_tape: Signal<Option<usize>>,
    pub alan_reply_target: Signal<AlanReplyTarget>,
    pub alan_stage_mode: Signal<AlanStageMode>,
    pub alan_canvas_tab: Signal<AlanCanvasTab>,
    pub alan_scope: Signal<AlanScope>,
    pub alan_context_pinned: Signal<bool>,
    pub alan_deep_research_split_pref: Signal<bool>,
    pub alan_sidebar_auto_collapsed: Signal<bool>,
    pub alan_window_width: Signal<f32>,
    pub alan_evidence_cards: Signal<HashMap<String, Vec<InlineEvidenceCard>>>,
    pub alan_anchor_label: Signal<Option<String>>,

    // ── Soft Gate & 3-Round Feynman Coach ────────────────────────────────────
    pub pending_graduation_ticker: Signal<Option<String>>,
    pub feynman_mode_active: Signal<bool>,
    pub feynman_scope: Signal<Option<FeynmanScope>>,
    pub feynman_round: Signal<u8>,
    pub feynman_turns: Signal<Vec<FeynmanTurn>>,
    pub feynman_input: Signal<String>,
    pub feynman_draft_stance: Signal<String>,
    pub feynman_draft_metrics: Signal<Vec<String>>,
    pub feynman_busy: Signal<bool>,
    pub feynman_archive_markdown: Signal<String>,

    // ── Briefing Inbox (L1 Event-Driven + L1.5 Watchdog + Calm Briefings) ────
    pub inbox_view_mode: Signal<InboxViewMode>,
    pub inbox_view_mode_user_override: Signal<bool>,
    pub briefing_period: Signal<BriefingPeriod>,
    pub briefings: Signal<Vec<CircleBriefing>>,
    pub selected_briefing_id: Signal<Option<String>>,
    pub signal_triages: Signal<Vec<SignalTriageRecord>>,
    pub inbox_noise_expanded: Signal<bool>,
    pub proactive_running: Signal<bool>,
    pub inbox_state: Signal<InboxViewState>,
    pub inbox_summary: Signal<Option<L1Summary>>,
    pub inbox_signals: Signal<Vec<SignalInboxRow>>,
    pub inbox_selected_details: Signal<Option<UniverseDrawerDetails>>,
    pub inbox_selected_business_chunks: Signal<Vec<SignalEvidence>>,
    pub inbox_profile_fetching_ticker: Signal<Option<String>>,
    pub inbox_error: Signal<Option<String>>,
    pub inbox_catching_up: Signal<bool>,
    pub inbox_catchup_progress: Signal<Option<String>>,

    // ── Universe Radar (L0/L1 DuckDB) ────────────────────────────────────────
    pub universe_state: Signal<UniverseViewState>,
    pub universe_lake_present: Signal<bool>,
    pub universe_summary: Signal<Option<UniverseSummary>>,
    pub universe_rows: Signal<Vec<UniverseRow>>,
    pub universe_similar_hits: Signal<Vec<SimilarCompanyHit>>,
    pub universe_similar_query_ms: Signal<Option<u64>>,
    pub universe_search_running: Signal<bool>,
    pub universe_strike_zone_ciks: Signal<HashSet<String>>,
    pub universe_selected_cik: Signal<Option<String>>,
    pub universe_selected_row: Signal<Option<UniverseRow>>,
    pub universe_selected_annuals: Signal<Vec<LakeAnnualRow>>,
    pub universe_selected_peers: Signal<Option<PeerComparison>>,
    pub universe_error: Signal<Option<String>>,
    pub universe_syncing: Signal<bool>,
    pub universe_sync_progress: Signal<Option<String>>,
    pub universe_sync_progress_detail: Signal<Option<UniverseSyncProgress>>,
    pub pending_progressive_l0_after_sync: Signal<bool>,

    // ── Industry Research Studio & Themes ────────────────────────────────────
    pub themes_file: Signal<ThemesFile>,
    pub themes_syncing: Signal<bool>,
    pub themes_error: Signal<Option<String>>,
    pub industries: Signal<Vec<IndustryProfile>>,
    pub selected_industry_slug: Signal<Option<String>>,
    pub industry_status_filter: Signal<Option<IndustryStatus>>,
    pub industry_peer_rows: Signal<Vec<UniverseRow>>,
    pub industry_primer_md: Signal<Option<String>>,
    pub industry_new_topic_input: Signal<String>,
    pub industry_add_ticker_input: Signal<String>,
    pub industry_alan_input: Signal<String>,
    pub industry_human_note_draft: Signal<String>,
    pub industry_anchor_low_draft: Signal<String>,
    pub industry_anchor_high_draft: Signal<String>,
    pub industry_research_running: Signal<bool>,
    pub industry_research_slug: Signal<Option<String>>,
    pub industry_research_progress: Signal<Option<String>>,
    pub industry_live_perspectives: Signal<BTreeMap<String, String>>,
    pub industry_batch_10k_running: Signal<bool>,
    pub industry_alan_messages: Signal<Vec<AgentUiMessage>>,
    pub industry_alan_streaming: Signal<bool>,
    pub industry_streaming_text: Signal<String>,
    pub industry_alan_status_hint: Signal<Option<String>>,
    pub industry_delete_confirm_slug: Signal<Option<String>>,

    // ── Decision Journal Composer & Tabs ─────────────────────────────────────
    pub journal_view_tab: Signal<JournalViewTab>,
    pub journal_form_open: Signal<bool>,
    pub journal_draft_ticker: Signal<String>,
    pub journal_draft_action: Signal<JournalAction>,
    pub journal_draft_shares: Signal<String>,
    pub journal_draft_note: Signal<String>,
    pub journal_draft_falsification: Signal<String>,
    pub journal_form_error: Signal<Option<String>>,

    // ── Settings & Updater ───────────────────────────────────────────────────
    pub settings_tab: Signal<SettingsTab>,
    pub update_channel: Signal<ReleaseChannel>,
    pub update_notice: Signal<Option<PassiveUpdateNotice>>,
    pub update_checking: Signal<bool>,
    pub update_check_seq: Signal<u64>,
    pub update_check_channel: Signal<Option<ReleaseChannel>>,
    pub update_applying: Signal<bool>,
    pub update_progress: Signal<Option<String>>,
    pub update_progress_detail: Signal<Option<update::UpdateProgress>>,
    pub update_applied_version: Signal<Option<String>>,
    pub settings_monthly_budget_draft: Signal<String>,
    pub settings_monthly_tokens_draft: Signal<String>,
    pub alan_conn_status: Signal<Option<AlanConnectionStatus>>,
    pub alan_conn_provider: Signal<AlanConnectionProvider>,
    pub alan_conn_profile_id_draft: Signal<String>,
    pub alan_conn_model_draft: Signal<String>,
    pub alan_conn_base_url_draft: Signal<String>,
    pub alan_conn_api_key_draft: Signal<String>,
    pub alan_conn_project_id_draft: Signal<String>,
    pub alan_conn_location_draft: Signal<String>,
    pub alan_conn_saving: Signal<bool>,
    pub alan_conn_logging_in: Signal<bool>,
    pub alan_conn_testing: Signal<bool>,
    pub alan_conn_feedback: Signal<Option<(String, bool)>>,
    pub settings_mcp_target: Signal<McpClientTarget>,
    pub storage_report: Signal<Option<StorageReport>>,
    pub storage_scanning: Signal<bool>,
    pub storage_cleaning: Signal<Option<StorageCategory>>,

    // ── Internal Non-Reactive State ──────────────────────────────────────────
    alan_handle: Stored<Option<M3InterrogatorHandle>>,
    alan_ignore_reset_done: Stored<usize>,
    agent_seq: Stored<usize>,
    universe_search_seq: Stored<u64>,
    company_context_seq: Stored<u64>,
    inbox_last_auto_catchup_at: Stored<Option<Instant>>,
    message_seq: Stored<u64>,
}

pub(crate) fn journal_intent_label(l: UiLang) -> &'static str {
    l.t("决策意向（未成交）", "Decision Intent (Not Executed)")
}

// Reports drop stale prices and non-watchlist holdings. Preserve raw quotes for evaluation.
fn load_journal_snapshot(paths: &WorkspacePaths) -> Option<(DecisionJournal, Vec<PriceSnapshot>)> {
    let journal = store::load_journal(paths).ok()?;
    let quotes = journal
        .positions
        .iter()
        .filter_map(|pos| {
            let path = paths.price_path(&pos.ticker.to_ascii_uppercase());
            store::read_json::<PriceSnapshot>(&path)
                .ok()
                .filter(|q| q.symbol.eq_ignore_ascii_case(&pos.ticker))
        })
        .collect();
    Some((journal, quotes))
}

/// Fetches the `AppStore` from the current NSH component context.
pub fn use_app_store() -> Option<AppStore> {
    use_context::<AppStore>()
}

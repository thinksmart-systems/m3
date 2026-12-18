//! Startup hydration, workspace reload, and research desk context loading for `AppStore`.

use super::*;

struct PrimaryStartupSnapshot {
    repo_root: std::path::PathBuf,
    benchmark_symbol: Option<String>,
    reports_res: Result<Vec<MungerReport>, String>,
    budget_config: BudgetConfig,
    journal: Option<(DecisionJournal, Vec<PriceSnapshot>)>,
    benchmark: Option<PriceSnapshot>,
    sync_status: Option<SyncStatusFile>,
    selected_ticker: String,
    selected_dossier: Option<Dossier>,
    selected_history_wk: Option<PriceHistorySnapshot>,
    selected_history_1d: Option<PriceHistorySnapshot>,
    selected_memo_raw: Option<String>,
    selected_memo_parsed: Option<ParsedResearchMemo>,
    lake_present: bool,
    inbox_summary: Option<L1Summary>,
    inbox_signals: Vec<SignalInboxRow>,
    inbox_error: Option<String>,
    inbox_selected_id: Option<String>,
    inbox_cursor_index: usize,
    inbox_selected_details: Option<UniverseDrawerDetails>,
    inbox_selected_business_chunks: Vec<SignalEvidence>,
    budget_report: Option<BudgetStatusReport>,
    briefings: Vec<CircleBriefing>,
    signal_triages: Vec<SignalTriageRecord>,
}

/// Resolves the initial `⌘1` Inbox subview mode from persisted briefing availability.
/// Defaults to `Stream` when no briefings exist yet so fresh/quiet workspaces avoid an empty screen.
pub fn resolve_default_inbox_view_mode(has_briefings: bool) -> InboxViewMode {
    if has_briefings {
        InboxViewMode::Briefing
    } else {
        InboxViewMode::Stream
    }
}

/// Returns `true` when the first-run Landing & Setup Wizard should open automatically on launch.
pub fn should_auto_open_landing_onboarding(
    onboarding_completed: bool,
    watchlist_empty: bool,
    lake_present: bool,
) -> bool {
    !onboarding_completed && watchlist_empty && !lake_present
}

fn load_primary_startup_snapshot(
    paths: &WorkspacePaths,
    lang: UiLang,
    inbox_filter: InboxFilter,
) -> (PrimaryStartupSnapshot, Option<LakeDb>) {
    let benchmark_symbol = store::load_watchlist(paths)
        .ok()
        .map(|wl| wl.benchmark_symbol);
    let bench_sym = benchmark_symbol.as_deref().unwrap_or("^GSPC").to_owned();

    let reports_res = store::load_or_compute_reports(paths).map_err(|err| {
        format!(
            "{}: {err:#}",
            lang.t("加载计算报告失败", "Failed to load reports")
        )
    });
    let selected_ticker = reports_res
        .as_ref()
        .ok()
        .and_then(|list| list.first())
        .map(|r| r.ticker.clone())
        .unwrap_or_default();

    let budget_config = budget::load_budget_config(paths).unwrap_or_default();
    let journal = load_journal_snapshot(paths);
    let benchmark = store::load_cached_price(paths, &bench_sym);
    let sync_status = store::read_json(&paths.sync_status_path()).ok();

    let (selected_dossier, selected_history_wk, selected_history_1d, selected_memo_raw) =
        if selected_ticker.trim().is_empty() {
            (None, None, None, None)
        } else {
            let trimmed = selected_ticker.trim();
            let upper = trimmed.to_ascii_uppercase();
            (
                store::load_dossier(paths, trimmed).ok().flatten(),
                store::load_cached_price_history(paths, trimmed, "1wk"),
                store::load_cached_price_history(paths, trimmed, "1d"),
                research::load_research_memo(paths, &upper),
            )
        };
    let selected_memo_parsed = selected_memo_raw.as_deref().map(parse_research_memo);

    let mut lake_present = false;
    let (mut inbox_summary, mut inbox_signals, mut inbox_error) = (None, Vec::new(), None);
    let (mut inbox_selected_id, mut inbox_cursor_index) = (None, 0usize);
    let (mut inbox_selected_details, mut budget_report) = (None, None);
    let mut inbox_selected_business_chunks = Vec::new();
    let (mut briefings, mut signal_triages) = (Vec::new(), Vec::new());
    let mut opened_db: Option<LakeDb> = None;

    match LakeDb::open_read_only_if_exists(paths) {
        Ok(None) => {}
        Ok(Some(db)) => {
            lake_present = true;
            if let Ok(budget) = db.budget_status_report(paths) {
                budget_report = Some(budget);
            }
            match (db.l1_summary(), db.list_inbox_signals(None, None, 500)) {
                (Ok(summary), Ok(signals)) => {
                    let visible = filter_inbox_signals(&signals, inbox_filter);
                    if let Some((idx, sig)) = resolve_active_inbox_signal(&visible, None, 0) {
                        inbox_cursor_index = idx;
                        inbox_selected_id = Some(sig.signal_id.clone());
                        let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
                        if !ticker.is_empty()
                            && let Ok(Some(details)) = db.load_drawer_details_by_ticker(&ticker, 5)
                        {
                            inbox_selected_business_chunks = db
                                .load_company_business_chunks(&details.row.cik, 6)
                                .unwrap_or_default();
                            inbox_selected_details = Some(details);
                        }
                    }
                    inbox_summary = Some(summary);
                    inbox_signals = signals;
                }
                (Err(err), _) | (_, Err(err)) => {
                    inbox_error = Some(format!(
                        "{}: {err:#}",
                        lang.t("读取 L1 简报收件箱失败", "Failed to read L1 Briefing Inbox")
                    ));
                }
            }
            briefings = db.list_circle_briefings(None, 24).unwrap_or_default();
            signal_triages = db.list_signal_triages(None, None, 200).unwrap_or_default();
            opened_db = Some(db);
        }
        Err(err) => {
            lake_present = paths.lake_db_path().exists();
            inbox_error = Some(format!(
                "{}: {err:#}",
                lang.t("打开 m3.duckdb 失败", "Failed to open m3.duckdb")
            ));
        }
    }

    if !lake_present {
        let s = durable_research::load_startup_durable_snapshot(paths);
        budget_report = budget_report.or(s.budget_report);
        (briefings, signal_triages, inbox_summary, inbox_signals) = (
            s.briefings,
            s.signal_triages,
            s.inbox_summary,
            s.inbox_signals,
        );
    }

    let snap = PrimaryStartupSnapshot {
        repo_root: paths.repo_root.clone(),
        benchmark_symbol,
        reports_res,
        budget_config,
        journal,
        benchmark,
        sync_status,
        selected_ticker,
        selected_dossier,
        selected_history_wk,
        selected_history_1d,
        selected_memo_raw,
        selected_memo_parsed,
        lake_present,
        inbox_summary,
        inbox_signals,
        inbox_error,
        inbox_selected_id,
        inbox_cursor_index,
        inbox_selected_details,
        inbox_selected_business_chunks,
        budget_report,
        briefings,
        signal_triages,
    };
    (snap, opened_db)
}

impl AppStore {
    /// Resolves the workspace root and hydrates Inbox + Circle state synchronously before
    /// frame 1 renders, then loads Universe, Industry, and background checks off-thread.
    pub fn start() -> Self {
        let root = match store::resolve_repo_root() {
            Ok(p) => p,
            Err(err) => {
                log::warn!("resolve_repo_root failed, falling back to CWD: {err:#}");
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
            }
        };
        let paths = WorkspacePaths::from_root(root);
        let store = Self::new_empty(paths);
        let primary_paths = store.paths.get_untracked();
        let lang = store.lang.get_untracked();
        let inbox_filter = store.inbox_state.get_untracked().filter;
        let (primary, db_opt) = load_primary_startup_snapshot(&primary_paths, lang, inbox_filter);
        drop(db_opt);
        store.apply_primary_startup_snapshot(primary);
        store.hydrate_secondary_startup_async();
        let init_ticker = store.selected_ticker.get_untracked();
        store.m2.hydrate_startup(primary_paths, init_ticker);
        #[cfg(not(test))]
        store.start_proactive_background_loop();
        store
    }
    /// Creates a store bound to `paths` and loads synchronous disk/lake snapshots (used by tests).
    pub fn new(paths: WorkspacePaths) -> Self {
        let store = Self::new_empty(paths);
        store.reload_all();
        store
    }
    fn new_empty(paths: WorkspacePaths) -> Self {
        let (effective_ch, _) = update::effective_channel();
        let initial_lang = app_config::read_ui_language();
        #[cfg(not(test))]
        let initial_onboarding_completed = app_config::read_onboarding_completed();
        #[cfg(test)]
        let initial_onboarding_completed = false;
        let initial_budget = budget::load_budget_config(&paths).unwrap_or_default();
        let default_journal = DecisionJournal {
            schema_version: 1,
            account_note: "PAPER RESEARCH FIXTURE".into(),
            currency: "USD".into(),
            starting_cash: Decimal::from(100_000),
            cash_balance: Decimal::from(100_000),
            benchmark_symbol: "^GSPC".into(),
            benchmark_start_price: None,
            positions: Vec::new(),
            entries: Vec::new(),
        };
        Self {
            lang: signal(initial_lang),
            paths: signal_with(paths, SignalEquals::Never),
            m2: crate::stores::M2Store::new(),
            backup: crate::stores::BackupStore::new(),
            discovery: crate::stores::DiscoveryStore::new(),
            active_tab: signal(WorkspaceTab::Inbox),
            company_open: signal(false),
            company_view_tab: signal(CompanyViewTab::FinancialsMemo),
            palette_open: signal(false),
            palette_auto_focus: signal(false),
            palette_query: signal(String::new()),
            palette_cursor: signal(0),
            palette_expanded_groups: signal(HashSet::new()),
            cmd_held: signal(false),
            sidebar_collapsed: signal(false),
            message_box_open: signal(false),
            settings_open: signal(false),
            messages: signal_with(Vec::new(), SignalEquals::Never),
            notice: signal(None),
            sync_running: signal(false),
            sync_stage: signal(None),
            sync_progress: signal(None),
            sync_status: signal_with(None, SignalEquals::Never),
            benchmark: signal_with(None, SignalEquals::Never),
            benchmark_symbol: signal("^GSPC".to_owned()),
            startup_hydrated: signal(false),
            onboarding_dismissed: signal(false),
            onboarding_applying: signal(false),
            onboarding_completed: signal(initial_onboarding_completed),
            landing_onboarding_open: signal(false),
            landing_onboarding_step: signal(OnboardingStep::WelcomeConcepts),
            reports: signal_with(Vec::new(), SignalEquals::Never),
            journal: signal_with(default_journal, SignalEquals::Never),
            journal_quotes: signal_with(Vec::new(), SignalEquals::Never),
            budget_config: signal_with(initial_budget.clone(), SignalEquals::Never),
            budget_report: signal_with(None, SignalEquals::Never),
            baskets_view_mode: signal(BasketsViewMode::List),
            basket_filter: signal(None),
            circle_filter: signal(None),
            status_filter: signal(StatusQuickFilter::All),
            collapsed_baskets: signal(HashSet::from([Bucket::Out, Bucket::TooHard])),
            sort_col: signal(SortCol::Default),
            sort_asc: signal(false),
            baskets_cursor_index: signal(0),
            selected_ticker: signal(String::new()),
            selected_dossier: signal_with(None, SignalEquals::Never),
            selected_history_wk: signal_with(None, SignalEquals::Never),
            selected_history_1d: signal_with(None, SignalEquals::Never),
            chart_timeframe: signal(ChartTimeframe::FiveYearWeekly),
            use_ttm_basis: signal(true),
            sandbox_multiple: signal(Decimal::from(18)),
            sandbox_target_return: signal(Decimal::from(10)),
            sandbox_expected_growth: signal(Decimal::from(8)),
            selected_memo_raw: signal(None),
            selected_memo_parsed: signal(None),
            selected_research_runs: signal_with(Vec::new(), SignalEquals::Never),
            selected_peers: signal_with(None, SignalEquals::Never),
            selected_similar_hits: signal_with(Vec::new(), SignalEquals::Never),
            deep_research_running: signal(false),
            deep_research_ticker: signal(None),
            deep_research_run_id: signal(None),
            deep_research_perspectives: signal(default_deep_research_perspectives()),
            deep_research_status_note: signal(None),
            deep_research_budget_blocked: signal(None),
            deep_research_last_result: signal_with(None, SignalEquals::Never),
            agent_session_ticker: signal(None),
            agent_input_draft: signal(String::new()),
            agent_streaming: signal(false),
            agent_streaming_text: signal(String::new()),
            agent_status_hint: signal(None),
            agent_messages: signal(Vec::new()),
            agent_tape: signal_with(Vec::new(), SignalEquals::Never),
            agent_expanded_evidence: signal(None),
            agent_expanded_tape: signal(None),
            alan_reply_target: signal(AlanReplyTarget::Company),
            alan_stage_mode: signal(AlanStageMode::Closed),
            alan_canvas_tab: signal(AlanCanvasTab::Interrogate),
            alan_scope: signal(AlanScope::Briefing("latest".to_owned())),
            alan_context_pinned: signal(false),
            alan_deep_research_split_pref: signal(false),
            alan_sidebar_auto_collapsed: signal(false),
            alan_window_width: signal(1380.0),
            alan_evidence_cards: signal_with(HashMap::new(), SignalEquals::Never),
            alan_anchor_label: signal(None),

            pending_graduation_ticker: signal(None),
            feynman_mode_active: signal(false),
            feynman_scope: signal(None),
            feynman_round: signal(1),
            feynman_turns: signal_with(Vec::new(), SignalEquals::Never),
            feynman_input: signal(String::new()),
            feynman_draft_stance: signal(String::new()),
            feynman_draft_metrics: signal_with(Vec::new(), SignalEquals::Never),
            feynman_busy: signal(false),
            feynman_archive_markdown: signal(String::new()),

            inbox_view_mode: signal(InboxViewMode::Stream),
            inbox_view_mode_user_override: signal(false),
            briefing_period: signal(BriefingPeriod::Daily),
            briefings: signal_with(Vec::new(), SignalEquals::Never),
            selected_briefing_id: signal(None),
            signal_triages: signal_with(Vec::new(), SignalEquals::Never),
            inbox_noise_expanded: signal(false),
            proactive_running: signal(false),
            inbox_state: signal(InboxViewState::default()),
            inbox_summary: signal_with(None, SignalEquals::Never),
            inbox_signals: signal_with(Vec::new(), SignalEquals::Never),
            inbox_selected_details: signal_with(None, SignalEquals::Never),
            inbox_selected_business_chunks: signal_with(Vec::new(), SignalEquals::Never),
            inbox_profile_fetching_ticker: signal(None),
            inbox_error: signal(None),
            inbox_catching_up: signal(false),
            inbox_catchup_progress: signal(None),

            universe_state: signal(UniverseViewState::default()),
            universe_lake_present: signal(false),
            universe_summary: signal_with(None, SignalEquals::Never),
            universe_rows: signal_with(Vec::new(), SignalEquals::Never),
            universe_similar_hits: signal_with(Vec::new(), SignalEquals::Never),
            universe_similar_query_ms: signal(None),
            universe_search_running: signal(false),
            universe_strike_zone_ciks: signal(HashSet::new()),
            universe_selected_cik: signal(None),
            universe_selected_row: signal_with(None, SignalEquals::Never),
            universe_selected_annuals: signal_with(Vec::new(), SignalEquals::Never),
            universe_selected_peers: signal_with(None, SignalEquals::Never),
            universe_error: signal(None),
            universe_syncing: signal(false),
            universe_sync_progress: signal(None),
            universe_sync_progress_detail: signal_with(None, SignalEquals::Never),
            pending_progressive_l0_after_sync: signal(false),

            themes_file: signal_with(ThemesFile::default(), SignalEquals::Never),
            themes_syncing: signal(false),
            themes_error: signal(None),
            industries: signal(Vec::new()),
            selected_industry_slug: signal(None),
            industry_status_filter: signal(None),
            industry_peer_rows: signal_with(Vec::new(), SignalEquals::Never),
            industry_primer_md: signal(None),
            industry_new_topic_input: signal(String::new()),
            industry_add_ticker_input: signal(String::new()),
            industry_alan_input: signal(String::new()),
            industry_human_note_draft: signal(String::new()),
            industry_anchor_low_draft: signal(String::new()),
            industry_anchor_high_draft: signal(String::new()),
            industry_research_running: signal(false),
            industry_research_slug: signal(None),
            industry_research_progress: signal(None),
            industry_live_perspectives: signal(BTreeMap::new()),
            industry_batch_10k_running: signal(false),
            industry_alan_messages: signal(Vec::new()),
            industry_alan_streaming: signal(false),
            industry_streaming_text: signal(String::new()),
            industry_alan_status_hint: signal(None),
            industry_delete_confirm_slug: signal(None),

            journal_view_tab: signal(JournalViewTab::Ledger),
            journal_form_open: signal(false),
            journal_draft_ticker: signal(String::new()),
            journal_draft_action: signal(JournalAction::Wait),
            journal_draft_shares: signal(String::new()),
            journal_draft_note: signal(String::new()),
            journal_draft_falsification: signal(String::new()),
            journal_form_error: signal(None),

            settings_tab: signal(SettingsTab::General),
            update_channel: signal(effective_ch),
            update_notice: signal_with(None, SignalEquals::Never),
            update_checking: signal(false),
            update_check_seq: signal(0),
            update_check_channel: signal(None),
            update_applying: signal(false),
            update_progress: signal(None),
            update_progress_detail: signal_with(None, SignalEquals::Never),
            update_applied_version: signal(None),
            settings_monthly_budget_draft: signal(initial_budget.monthly_budget_usd.to_string()),
            settings_monthly_tokens_draft: signal(initial_budget.monthly_token_limit.to_string()),
            alan_conn_status: signal_with(None, SignalEquals::Never),
            alan_conn_provider: signal(AlanConnectionProvider::OpenRouter),
            alan_conn_profile_id_draft: signal(
                AlanConnectionProvider::OpenRouter
                    .default_profile_id()
                    .to_owned(),
            ),
            alan_conn_model_draft: signal(
                AlanConnectionProvider::OpenRouter
                    .default_model()
                    .to_owned(),
            ),
            alan_conn_base_url_draft: signal(String::new()),
            alan_conn_api_key_draft: signal(String::new()),
            alan_conn_project_id_draft: signal(String::new()),
            alan_conn_location_draft: signal(
                AlanConnectionProvider::OpenRouter
                    .default_location()
                    .to_owned(),
            ),
            alan_conn_saving: signal(false),
            alan_conn_logging_in: signal(false),
            alan_conn_testing: signal(false),
            alan_conn_feedback: signal(None),
            settings_mcp_target: signal(McpClientTarget::ClaudeCode),
            storage_report: signal_with(None, SignalEquals::Never),
            storage_scanning: signal(false),
            storage_cleaning: signal(None),

            alan_handle: stored(None),
            alan_ignore_reset_done: stored(0),
            agent_seq: stored(1),
            universe_search_seq: stored(0),
            company_context_seq: stored(0),
            inbox_last_auto_catchup_at: stored(None),
            message_seq: stored(0),
        }
    }

    fn apply_primary_startup_snapshot(self, snap: PrimaryStartupSnapshot) {
        if self.paths.get_untracked().repo_root != snap.repo_root {
            return;
        }
        let mut refresh_conn = false;
        batch(|| {
            if let Some(sym) = snap.benchmark_symbol {
                self.benchmark_symbol.set(sym);
            }
            match snap.reports_res {
                Ok(list) => {
                    let cur = self.selected_ticker.get_untracked();
                    let next_sel = if self.company_open.get_untracked() && !cur.trim().is_empty() {
                        cur
                    } else if list.is_empty() {
                        String::new()
                    } else if list.iter().any(|r| r.ticker.eq_ignore_ascii_case(&cur)) {
                        cur
                    } else {
                        snap.selected_ticker.clone()
                    };
                    if let Some(rep) = list.iter().find(|r| r.ticker == next_sel) {
                        self.sandbox_multiple.set(rep.assumptions.multiple_low);
                        self.sandbox_target_return
                            .set(rep.assumptions.target_return_pct);
                        self.sandbox_expected_growth
                            .set(rep.assumptions.expected_growth_pct);
                    }
                    self.reports.set(list);
                    self.selected_ticker.set(next_sel);
                }
                Err(err) => self.set_error_notice(err),
            }
            self.settings_monthly_budget_draft
                .set(snap.budget_config.monthly_budget_usd.to_string());
            self.settings_monthly_tokens_draft
                .set(snap.budget_config.monthly_token_limit.to_string());
            self.budget_config.set(snap.budget_config);
            if let Some((j, quotes)) = snap.journal {
                self.journal_quotes.set(quotes);
                self.journal.set(j);
            }
            self.benchmark.set(snap.benchmark);
            self.sync_status.set(snap.sync_status);
            if !snap.selected_ticker.is_empty()
                && self.selected_ticker.get_untracked() == snap.selected_ticker
            {
                self.selected_dossier.set(snap.selected_dossier);
                self.selected_history_wk.set(snap.selected_history_wk);
                self.selected_history_1d.set(snap.selected_history_1d);
                self.selected_memo_raw.set(snap.selected_memo_raw);
                self.selected_memo_parsed.set(snap.selected_memo_parsed);
            }
            if can_open_duckdb_read_only(
                self.universe_syncing.get_untracked(),
                self.inbox_catching_up.get_untracked(),
            ) {
                self.universe_lake_present.set(snap.lake_present);
                self.budget_report.set(snap.budget_report);
                self.inbox_summary.set(snap.inbox_summary);
                self.inbox_signals.set(snap.inbox_signals);
                self.inbox_error.set(snap.inbox_error);
                if self.inbox_state.get_untracked().filter == InboxFilter::Unread {
                    let (cursor_index, selected_signal_id) =
                        (snap.inbox_cursor_index, snap.inbox_selected_id);
                    self.inbox_state.update(move |st| {
                        st.cursor_index = cursor_index;
                        st.selected_signal_id = selected_signal_id;
                    });
                    self.inbox_selected_details.set(snap.inbox_selected_details);
                    self.inbox_selected_business_chunks
                        .set(snap.inbox_selected_business_chunks);
                } else {
                    self.sync_inbox_selection();
                }
                self.apply_proactive_snapshot(snap.briefings, snap.signal_triages);
            }
            let watchlist_empty = self.reports.with_untracked(|r| r.is_empty());
            if should_auto_open_landing_onboarding(
                self.onboarding_completed.get_untracked(),
                watchlist_empty,
                snap.lake_present,
            ) {
                self.landing_onboarding_step
                    .set(OnboardingStep::WelcomeConcepts);
                self.landing_onboarding_open.set(true);
                refresh_conn = true;
            }
            self.startup_hydrated.set(true);
        });
        if refresh_conn {
            self.refresh_alan_connection_status();
        }
    }

    fn apply_secondary_startup_snapshot(self, snap: SecondaryStartupSnapshot) {
        if self.paths.get_untracked().repo_root != snap.repo_root {
            return;
        }
        batch(|| {
            match snap.themes_res {
                Ok(themes) => {
                    self.themes_file.set(themes);
                    self.themes_error.set(None);
                }
                Err(err) => self.themes_error.set(Some(err)),
            }
            if let Some(first_ind) = snap.industries.first() {
                self.industry_human_note_draft
                    .set(first_ind.human_notes.clone());
                self.industry_anchor_low_draft.set(
                    first_ind
                        .multiple_low
                        .map(|d| d.round_dp(1).normalize().to_string())
                        .unwrap_or_default(),
                );
                self.industry_anchor_high_draft.set(
                    first_ind
                        .multiple_high
                        .map(|d| d.round_dp(1).normalize().to_string())
                        .unwrap_or_default(),
                );
            }
            self.industries.set(snap.industries);
            self.selected_industry_slug.set(snap.selected_industry_slug);
            self.industry_primer_md.set(snap.industry_primer_md);
            if can_open_duckdb_read_only(
                self.universe_syncing.get_untracked(),
                self.inbox_catching_up.get_untracked(),
            ) {
                self.universe_lake_present.set(snap.lake_present);
                self.universe_summary.set(snap.universe_summary);
                self.universe_strike_zone_ciks
                    .set(snap.universe_strike_zone_ciks);
                self.universe_error.set(snap.universe_error);
                if let Some(first_row) = snap.universe_rows.first().cloned() {
                    let first_cik = first_row.cik.clone();
                    self.universe_rows.set(snap.universe_rows);
                    self.universe_state.update(|s| s.cursor_index = 0);
                    self.universe_selected_cik.set(Some(first_cik.clone()));
                    if let Some(details) = snap.universe_selected_details
                        && details.row.cik == first_cik
                    {
                        self.apply_universe_drawer_details(details);
                    } else {
                        self.universe_selected_row.set(Some(first_row));
                    }
                } else {
                    self.universe_rows.set(Vec::new());
                }
                self.industry_peer_rows.set(snap.industry_peer_rows);
                self.apply_proactive_snapshot(snap.briefings, snap.signal_triages);
            }
            if let Some(status) = snap.alan_conn_status {
                self.apply_alan_connection_status(status);
            }
        });
        self.bootstrap_background();
    }

    fn hydrate_secondary_startup_async(self) {
        let paths = self.paths.get_untracked();
        let lang = self.lang.get_untracked();
        let uni_st = self.universe_state.get_untracked();
        let universe_filter = uni_st.to_lake_filter();
        let require_5y = uni_st.require_5y_history;

        run_blocking_result(
            move || {
                let db_opt = LakeDb::open_read_only_if_exists(&paths).ok().flatten();
                load_secondary_startup_snapshot(&paths, lang, &universe_filter, require_5y, db_opt)
            },
            move |secondary| {
                self.apply_secondary_startup_snapshot(secondary);
            },
        );
    }

    fn bootstrap_background(self) {
        if !update::passive_check::should_skip_passive_check() {
            let (cached_notice, needs_refresh) =
                update::passive_check::evaluate_local_passive_notice();
            if cached_notice.is_some() {
                self.update_notice.set(cached_notice);
            }
            if needs_refresh {
                let effective_ch = self.update_channel.get_untracked();
                let req_seq = self.update_check_seq.get_untracked();
                run_blocking_result(
                    move || {
                        update::refresh_passive_cache_once(effective_ch)
                            .ok()
                            .flatten()
                    },
                    move |notice_opt| {
                        if self.update_check_seq.get_untracked() == req_seq
                            && !self.update_checking.get_untracked()
                            && !self.update_applying.get_untracked()
                            && self.update_applied_version.get_untracked().is_none()
                            && self.update_channel.get_untracked() == effective_ch
                        {
                            self.update_notice.set(notice_opt);
                        }
                    },
                );
            }
        }

        self.maybe_start_startup_catchup();
    }

    // ── Reloaders (Disk & Read-Only DuckDB) ──────────────────────────────────

    /// Reloads all disk files and read-only DuckDB snapshots.
    pub fn reload_all(self) {
        self.reload_from_disk();
        self.reload_themes_from_disk();
        self.reload_industries_from_disk();
        self.reload_universe_from_lake();
        self.reload_inbox_from_lake();
        self.reload_proactive_from_lake_sync();
        self.reload_budget_from_lake();
        self.sync_alan_scope_to_context();
        self.startup_hydrated.set(true);
    }

    pub fn reload_from_disk(self) {
        let paths = self.paths.get_untracked();
        if let Ok(wl) = store::load_watchlist(&paths) {
            self.benchmark_symbol.set(wl.benchmark_symbol);
        }
        let l = self.lang.get_untracked();
        match store::load_or_compute_reports(&paths) {
            Ok(list) => {
                let cur = self.selected_ticker.get_untracked();
                let next_sel = if self.company_open.get_untracked() && !cur.trim().is_empty() {
                    cur
                } else if list.is_empty() {
                    String::new()
                } else if list.iter().any(|r| r.ticker.eq_ignore_ascii_case(&cur)) {
                    cur
                } else {
                    list.first().map(|r| r.ticker.clone()).unwrap_or_default()
                };
                self.reports.set(list);
                self.selected_ticker.set(next_sel);
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("加载计算报告失败", "Failed to load reports")
                ));
            }
        }
        let cfg = budget::load_budget_config(&paths).unwrap_or_default();
        self.settings_monthly_budget_draft
            .set(cfg.monthly_budget_usd.to_string());
        self.settings_monthly_tokens_draft
            .set(cfg.monthly_token_limit.to_string());
        self.budget_config.set(cfg);
        if let Some((j, quotes)) = load_journal_snapshot(&paths) {
            self.journal_quotes.set(quotes);
            self.journal.set(j);
        }
        let bench_sym = self.benchmark_symbol.get_untracked();
        self.benchmark
            .set(store::load_cached_price(&paths, &bench_sym));
        self.sync_status
            .set(store::read_json(&paths.sync_status_path()).ok());
        let ticker = self.selected_ticker.get_untracked();
        self.load_selection(&ticker);
    }

    pub fn load_selection(self, ticker: &str) {
        let trimmed = ticker.trim();
        if trimmed.is_empty() {
            batch(|| {
                self.agent_expanded_evidence.set(None);
                self.company_context_seq
                    .with(|seq| *seq = seq.wrapping_add(1));
                self.selected_ticker.set(String::new());
                self.selected_dossier.set(None);
                self.selected_history_wk.set(None);
                self.selected_history_1d.set(None);
                self.selected_memo_raw.set(None);
                self.selected_memo_parsed.set(None);
                self.selected_research_runs.set(Vec::new());
                self.selected_peers.set(None);
                self.selected_similar_hits.set(Vec::new());
                self.m2.clear_company_m2_state();
            });
            return;
        }
        let switched = !self
            .selected_ticker
            .get_untracked()
            .eq_ignore_ascii_case(trimmed);
        let paths = self.paths.get_untracked();
        let dossier = store::load_dossier(&paths, trimmed).ok().flatten();
        let hist_wk = store::load_cached_price_history(&paths, trimmed, "1wk");
        let hist_1d = store::load_cached_price_history(&paths, trimmed, "1d");
        batch(|| {
            self.agent_expanded_evidence.set(None);
            self.m2.load_company_m2_state(paths.clone(), trimmed);
            self.selected_ticker.set(trimmed.to_owned());
            self.selected_dossier.set(dossier);
            self.selected_history_wk.set(hist_wk);
            self.selected_history_1d.set(hist_1d);
            self.reports.with_untracked(|reps| {
                if let Some(rep) = reps.iter().find(|r| r.ticker == trimmed) {
                    self.sandbox_multiple.set(rep.assumptions.multiple_low);
                    self.sandbox_target_return
                        .set(rep.assumptions.target_return_pct);
                    self.sandbox_expected_growth
                        .set(rep.assumptions.expected_growth_pct);
                }
            });
            if switched {
                self.selected_research_runs.set(Vec::new());
                self.selected_peers.set(None);
                self.selected_similar_hits.set(Vec::new());
                if self.feynman_mode_active.get_untracked()
                    && matches!(
                        self.feynman_scope.get_untracked(),
                        Some(FeynmanScope::Company { ticker: ref t }) if !t.eq_ignore_ascii_case(trimmed)
                    )
                {
                    self.feynman_mode_active.set(false);
                    self.feynman_busy.set(false);
                }
            }
        });
        self.alan_handle.with(|opt| {
            if let Some(handle) = opt {
                handle.refresh_fs();
            }
        });
        if self.company_open.get_untracked() {
            self.reload_research_desk_context(trimmed);
            self.sync_alan_scope_to_context();
        }
    }

    pub fn reload_budget_from_lake(self) {
        let paths = self.paths.get_untracked();
        let cfg = budget::load_budget_config(&paths).unwrap_or_default();
        self.budget_config.set(cfg);
        if !can_open_duckdb_read_only(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
        ) {
            return;
        }
        if let Ok(report) = lake_l2::load_budget_status_report(&paths) {
            self.budget_report.set(Some(report));
        }
    }

    pub fn reload_research_desk_context(self, ticker: &str) {
        let upper = ticker.trim().to_ascii_uppercase();
        let paths = self.paths.get_untracked();
        let raw = research::load_research_memo(&paths, &upper);
        let parsed = raw.as_deref().map(parse_research_memo);
        self.selected_memo_raw.set(raw);
        self.selected_memo_parsed.set(parsed);

        let seq_id = self.company_context_seq.with(|seq| {
            *seq = seq.wrapping_add(1);
            *seq
        });
        if upper.is_empty()
            || !can_open_duckdb_read_only(
                self.universe_syncing.get_untracked(),
                self.inbox_catching_up.get_untracked(),
            )
        {
            return;
        }

        let cfg = budget::load_budget_config(&paths).unwrap_or_default();
        self.budget_config.set(cfg);

        let ticker_upper = upper.clone();
        run_blocking_result(
            move || {
                let (research_runs, peers, similar_hits, budget_report) =
                    if let Ok(Some(db)) = LakeDb::open_read_only_if_exists(&paths) {
                        (
                            db.list_research_runs(Some(&ticker_upper), 8)
                                .unwrap_or_default(),
                            db.query_peers(&ticker_upper, 6).ok(),
                            db.search_similar(
                                &ticker_upper,
                                true,
                                &SimilarSearchFilter {
                                    exclude_financials: true,
                                    limit: 5,
                                    ..Default::default()
                                },
                            )
                            .unwrap_or_default(),
                            db.budget_status_report(&paths).ok(),
                        )
                    } else {
                        let (runs, budget) =
                            durable_research::load_research_desk_fallback(&paths, &ticker_upper, 8);
                        (runs, None, Vec::new(), budget)
                    };

                (
                    ticker_upper,
                    research_runs,
                    peers,
                    similar_hits,
                    budget_report,
                )
            },
            move |(loaded_ticker, research_runs, peers, similar_hits, budget_report)| {
                let cur_seq = self.company_context_seq.with(|seq| *seq);
                if cur_seq != seq_id
                    || !self
                        .selected_ticker
                        .get_untracked()
                        .eq_ignore_ascii_case(&loaded_ticker)
                {
                    return;
                }
                self.selected_research_runs.set(research_runs);
                self.selected_peers.set(peers);
                self.selected_similar_hits.set(similar_hits);
                if let Some(report) = budget_report {
                    self.budget_report.set(Some(report));
                }
            },
        );
    }
}

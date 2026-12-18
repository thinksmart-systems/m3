use super::*;

#[test]
fn milestone_c_memo_parser_deep_research_events_budget_themes_and_palette() {
    let md = "\
# ADSK · Autodesk, Inc. — Living Research Memo

- **Run ID**: `run-42`
- **Updated Date**: 2026-11-24
- **Trigger**: `manual`
- **Model**: `connection-service-default`
- **Usage**: `1200` in / `400` out tokens · `$0.0096` USD

## Deterministic Financial Snapshot

| 指标 | 确定性数值 | 来源 |
| --- | --- | --- |
| 5Y ROIC 均值 | 28.00% | `calculator.rs` |

## 护城河 (moat)

High switching costs across AEC CAD workflows.

## 会计排雷 (accounting)

Watch SBC dilution relative to OCF.

## 隐空间同行 (latent_peers)

Closely aligned with PTC and SNPS.

## 5年逆向验尸 (premortem)

Cloud migration churn or pricing backlash.

## Evidence & Citations

1. **[ADSK]** `10-K · item_1` (2026-03-10, sim `0.95`): \"AEC design platform\" — https://www.sec.gov/adsk

## Human Notes

Keep watching SBC ratio before adding size.
";

    let parsed = parse_research_memo(md);
    assert_eq!(parsed.title, "ADSK · Autodesk, Inc. — Living Research Memo");
    assert_eq!(parsed.metadata.len(), 5);
    assert_eq!(parsed.metadata[0], ("Run ID".into(), "run-42".into()));
    assert_eq!(parsed.citations.len(), 1);
    assert!(parsed.citations[0].contains("ADSK"));
    assert_eq!(
        parsed.human_notes.as_deref(),
        Some("Keep watching SBC ratio before adding size.")
    );
    assert!(parsed.sections.iter().any(|s| s.id == "moat"));
    assert!(parsed.sections.iter().any(|s| s.id == "premortem"));

    let mut running = false;
    let mut run_id = None;
    let mut status_note = None;
    let mut budget_blocked = None;
    let mut perspectives = default_deep_research_perspectives();
    let mut last_result = None;
    let mut tape = Vec::new();

    let events = [
        DeepResearchEvent::Started {
            run_id: "run-1".into(),
            ticker: "ADSK".into(),
        },
        DeepResearchEvent::PerspectiveStarted {
            perspective: "moat".into(),
            label: "护城河".into(),
        },
        DeepResearchEvent::ToolStarted {
            perspective: "moat".into(),
            name: "m3_peer_percentiles".into(),
            title: "ADSK".into(),
        },
        DeepResearchEvent::ToolFinished {
            perspective: "moat".into(),
            name: "m3_peer_percentiles".into(),
            status: "completed".into(),
        },
        DeepResearchEvent::PerspectiveDelta {
            perspective: "moat".into(),
            chunk: "Strong moat.".into(),
        },
        DeepResearchEvent::PerspectiveFinished {
            perspective: "moat".into(),
            summary_chars: 12,
        },
        DeepResearchEvent::Completed {
            result: Box::new(DeepResearchResult {
                run_id: "run-1".into(),
                ticker: "ADSK".into(),
                trigger: "manual".into(),
                status: "completed".into(),
                model: "test-model".into(),
                memo_path: Some("workbench/memos/ADSK.md".into()),
                input_tokens: 500,
                output_tokens: 200,
                cost_usd: Decimal::new(45, 4),
                perspectives: vec![PerspectiveOutcome {
                    perspective: "moat".into(),
                    title: "护城河".into(),
                    content: "Strong moat.".into(),
                    tools_used: vec!["m3_peer_percentiles".into()],
                    input_tokens: 500,
                    output_tokens: 200,
                }],
                citations: Vec::new(),
                error: None,
                finished_at_ms: 1_795_500_000_000,
            }),
        },
    ];
    let mut last_reload = false;
    for ev in &events {
        let (reload, _) = apply_deep_research_event_compat(
            &mut running,
            &mut run_id,
            &mut status_note,
            &mut budget_blocked,
            &mut perspectives,
            &mut last_result,
            &mut tape,
            ev,
            UiLang::Zh,
        );
        last_reload = reload;
    }
    assert!(!running);
    assert!(last_reload);
    assert_eq!(perspectives[0].status, PerspectiveUiStatus::Completed);
    assert_eq!(perspectives[0].input_tokens, 500);
    assert_eq!(tape.last().unwrap().kind, TuringTapeKind::Out);

    let (blocked_reload, blocked_banner) = apply_deep_research_event_compat(
        &mut running,
        &mut run_id,
        &mut status_note,
        &mut budget_blocked,
        &mut perspectives,
        &mut last_result,
        &mut tape,
        &DeepResearchEvent::BudgetBlocked {
            run_id: "run-2".into(),
            ticker: "PTC".into(),
            reason: "月度预算已用尽".into(),
        },
        UiLang::Zh,
    );
    assert!(blocked_reload);
    assert!(blocked_banner.unwrap().1);
    assert_eq!(budget_blocked.as_deref(), Some("月度预算已用尽"));
    assert_eq!(tape.last().unwrap().kind, TuringTapeKind::Policy);

    let (default_lbl, default_col) = budget_watermark_summary_for(None, UiLang::Zh);
    assert_eq!(default_lbl, "本月 AI 预算 $0.00 / $10.00");
    assert_eq!(default_col, EMERALD_FG);

    let exhausted_report = BudgetStatusReport {
        config: BudgetConfig::default(),
        usage: MonthlyBudgetUsage {
            month_utc: "2026-11".into(),
            total_runs: 3,
            completed_runs: 3,
            blocked_runs: 0,
            failed_runs: 0,
            total_input_tokens: 100_000,
            total_output_tokens: 50_000,
            total_cost_usd: Decimal::new(1000, 2),
            weekly_auto_runs: 0,
        },
        remaining_monthly_usd: Decimal::ZERO,
        remaining_monthly_tokens: 1_850_000,
        auto_trigger_remaining_weekly: 0,
    };
    let (ex_lbl, ex_col) = budget_watermark_summary_for(Some(&exhausted_report), UiLang::Zh);
    assert_eq!(ex_lbl, "本月 AI 预算 $10.00 / $10.00");
    assert_eq!(ex_col, CORAL_FG);

    let member = ThemeClusterMember {
        ticker: "ADSK".into(),
        cik: "0000769397".into(),
        name: "Autodesk".into(),
        sic: Some(7372),
        sic_description: Some("Prepackaged Software".into()),
        roic_5y_avg_pct: Some(Decimal::from(28)),
        distance_to_strike_pct: Some(Decimal::new(-55, 1)),
        in_watchlist: true,
    };
    assert_eq!(format_theme_member_roic(&member), "ROIC 28%");
    assert_eq!(format_theme_member_distance(&member), "-5.50%");

    let c_palette = vec![
        PaletteItem {
            group: "RESEARCH".into(),
            title: "Deep Research · 4 视角并行深研 (ADSK)".into(),
            subtitle: "受预算硬门控".into(),
            shortcut: None,
            dot_color: VIOLET_FG,
            action: PaletteAction::RunDeepResearch("ADSK".into()),
        },
        PaletteItem {
            group: "BUDGET".into(),
            title: "Budget Status · 查看本月 AI 预算与配额".into(),
            subtitle: "budget.json".into(),
            shortcut: None,
            dot_color: EMERALD_FG,
            action: PaletteAction::ShowBudgetStatus,
        },
        PaletteItem {
            group: "THEMES".into(),
            title: "Sync Themes · 同步跨公司商业原型主题图谱".into(),
            subtitle: "themes.json".into(),
            shortcut: Some("s"),
            dot_color: SKY_FG,
            action: PaletteAction::SyncThemes,
        },
    ];
    assert_eq!(
        filter_palette_items(&c_palette, "deep research")[0].action,
        PaletteAction::RunDeepResearch("ADSK".into())
    );
    assert_eq!(
        filter_palette_items(&c_palette, "budget status")[0].action,
        PaletteAction::ShowBudgetStatus
    );
    assert_eq!(
        filter_palette_items(&c_palette, "sync themes")[0].action,
        PaletteAction::SyncThemes
    );
}

#[test]
fn sidebar_dock_notice_prioritizes_errors_then_active_tasks_then_info() {
    assert!(
        resolve_sidebar_dock_notice_for(
            None,
            false,
            None,
            false,
            None,
            false,
            false,
            None,
            false,
            false,
            false,
            false,
            UiLang::Zh,
        )
        .is_none()
    );

    let info = ("同步完成".to_owned(), false);
    let info_notice = resolve_sidebar_dock_notice_for(
        Some(&info),
        false,
        None,
        false,
        None,
        false,
        false,
        None,
        false,
        false,
        false,
        false,
        UiLang::Zh,
    )
    .unwrap();
    assert_eq!(info_notice.tag, "NOTICE");
    assert!(info_notice.dismissible);

    let sync_notice = resolve_sidebar_dock_notice_for(
        Some(&info),
        true,
        Some("Downloading companyfacts.zip (42%)"),
        false,
        None,
        false,
        false,
        None,
        false,
        false,
        false,
        false,
        UiLang::Zh,
    )
    .unwrap();
    assert_eq!(sync_notice.tag, "LAKE SYNC");
    assert!(!sync_notice.dismissible);
    assert!(sync_notice.message.contains("42%"));

    let checking_banner = ("正在检查 beta 通道更新…".to_owned(), false);
    let update_notice = resolve_sidebar_dock_notice_for(
        Some(&checking_banner),
        false,
        None,
        true,
        Some("catchup"),
        false,
        false,
        None,
        false,
        false,
        true,
        false,
        UiLang::Zh,
    )
    .unwrap();
    assert_eq!(update_notice.tag, "UPDATE");
    assert!(!update_notice.dismissible);
    assert_eq!(update_notice.message, "正在检查 beta 通道更新…");

    let err = ("预算门控拦截".to_owned(), true);
    let err_notice = resolve_sidebar_dock_notice_for(
        Some(&err),
        true,
        Some("progress"),
        true,
        Some("catchup"),
        true,
        true,
        Some("industry"),
        true,
        true,
        true,
        true,
        UiLang::Zh,
    )
    .unwrap();
    assert_eq!(err_notice.tag, "ERROR");
    assert_eq!(err_notice.dot_color, CORAL_FG);
    assert!(err_notice.dismissible);
}

#[test]
fn compact_sidebar_version_label_shortens_rolling_beta_without_truncating_stable() {
    assert_eq!(
        compact_sidebar_version_label("0.3.1-beta.20261124.6"),
        "v0.3.1-beta.6"
    );
    assert_eq!(compact_sidebar_version_label("0.3.0"), "v0.3.0");
}

#[test]
fn bilingual_ui_helpers_and_theme_token_invariants() {
    let en = UiLang::En;
    let notice = resolve_sidebar_dock_notice_for(
        None, false, None, false, None, false, false, None, false, false, false, false, en,
    );
    assert!(notice.is_none());

    let err_banner = ("Sync timeout".to_owned(), true);
    let err_notice = resolve_sidebar_dock_notice_for(
        Some(&err_banner),
        false,
        None,
        true,
        None,
        false,
        false,
        None,
        false,
        false,
        false,
        false,
        en,
    )
    .expect("error notice expected");
    assert_eq!(err_notice.dot_color, CORAL_FG);
    assert!(err_notice.dismissible);

    let syncing_notice = resolve_sidebar_dock_notice_for(
        None, true, None, false, None, false, false, None, false, false, false, false, en,
    )
    .expect("syncing notice expected");
    assert!(syncing_notice.message.contains("Syncing"));

    let (default_lbl, _) = budget_watermark_summary_for(None, en);
    assert_eq!(default_lbl, "AI Budget $0.00 / $10.00");

    let custom_report = BudgetStatusReport {
        config: BudgetConfig::default(),
        usage: MonthlyBudgetUsage {
            month_utc: "2026-11".into(),
            total_runs: 1,
            completed_runs: 1,
            blocked_runs: 0,
            failed_runs: 0,
            total_input_tokens: 1_000,
            total_output_tokens: 500,
            total_cost_usd: Decimal::new(250, 2),
            weekly_auto_runs: 0,
        },
        remaining_monthly_usd: Decimal::new(750, 2),
        remaining_monthly_tokens: 1_998_500,
        auto_trigger_remaining_weekly: 2,
    };
    let (used_lbl, _) = budget_watermark_summary_for(Some(&custom_report), en);
    assert_eq!(used_lbl, "AI Budget $2.50 / $10.00");

    assert_eq!(signal_kind_badge_for(SignalKind::Ripple, en).0, "Ripple");
    assert_eq!(
        signal_status_badge_for(SignalStatus::Researching, en).0,
        "Alan"
    );
    assert_eq!(Bucket::Core.short_label_for(en), "Core Strike");
    assert_eq!(StrikeZoneStatus::InStrikeZone.label_for(en), "Strike Zone");
    assert_eq!(fmt_time_cn_for(None, en), "Never");
    assert_eq!(PerspectiveUiStatus::Pending.label_for(en), "Pending");
    assert_eq!(UniversePreset::StrikeZone.label_for(en), "≤18x Discount");
    assert_eq!(UniverseSearchMode::Similar.label_for(en), "Lookalike");
    assert_eq!(
        UniverseSearchMode::Similar.label_for(UiLang::Zh),
        "相似公司"
    );

    // Theme token invariants
    assert_eq!(bucket_colors(Bucket::Core).0, EMERALD_FG);
    assert_eq!(status_colors(StrikeZoneStatus::WarningBlocked).0, CORAL_FG);
    assert_eq!(status_dot_color(StrikeZoneStatus::InStrikeZone), EMERALD_FG);
    assert_eq!(journal_action_colors(JournalAction::PaperBuy).0, EMERALD_FG);
    assert_eq!(
        industry_status_colors(IndustryStatus::InsideCircle).0,
        EMERALD_FG
    );
    assert_eq!(share_delta_color(Some(Decimal::from(-1)), -1), EMERALD_FG);
}

#[test]
fn m3_engraving_palette_and_notices_work_bilingually() {
    let root = temp_workspace("m3_engraving");
    let paths = WorkspacePaths::from_root(root.clone());

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        |store| {
            store.set_language(UiLang::En);
            let items = build_palette_items_from_store(store);
            let money_hits = filter_palette_items(&items, "money");
            assert!(
                money_hits
                    .iter()
                    .any(|it| it.action == PaletteAction::ShowM3Engraving),
                "Command palette should surface M3 · Money Making Machine on 'money' query"
            );
            let m3_hits = filter_palette_items(&items, "m3");
            assert!(
                m3_hits
                    .iter()
                    .any(|it| it.action == PaletteAction::ShowM3Engraving),
                "Command palette should surface M3 · Money Making Machine on 'm3' query"
            );

            store.show_about_notice();
            let about_en = store.notice.get_untracked().expect("about notice");
            assert!(about_en.0.contains("Money · Making · Machine"));

            execute_palette_action(store, PaletteAction::ShowM3Engraving);
            let engraving_en = store.notice.get_untracked().expect("en engraving");
            assert!(engraving_en.0.contains("M³ = Money · Making · Machine"));
            assert!(engraving_en.0.contains("fat pitches"));

            store.set_language(UiLang::Zh);
            execute_palette_action(store, PaletteAction::ShowM3Engraving);
            let engraving_zh = store.notice.get_untracked().expect("zh engraving");
            assert!(engraving_zh.0.contains("M³ = Money · Making · Machine"));
            assert!(engraving_zh.0.contains("甜区好球"));
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn settings_storage_signals_scan_and_protect_workbench() {
    let root = temp_workspace("settings_storage");
    let paths = WorkspacePaths::from_root(root.clone());
    std::fs::write(paths.watchlist_path(), br#"{"companies":[]}"#).expect("write watchlist");

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        |store| {
            use m3_core::storage::StorageCategory::{DuckDbLakehouse, PersonalWorkbench};
            let rep = m3_core::storage::scan_workspace_storage(&store.paths.get_untracked(), None);
            store.storage_report.set(Some(rep));
            let r = store.storage_report.get_untracked().expect("report");
            assert_eq!(r.categories.len(), 5);
            let wb = r
                .categories
                .iter()
                .find(|c| c.category == PersonalWorkbench);
            assert!(wb.is_some_and(|c| !c.cleanable && c.bytes > 0));
            let db = r.categories.iter().find(|c| c.category == DuckDbLakehouse);
            assert!(db.is_some_and(|c| c.cleanable));
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn update_progress_formats_stages_and_bytes_bilingually() {
    use m3_core::update::{UpdateProgress, UpdateStage};

    let dl = UpdateProgress::for_stage(
        UpdateStage::Downloading,
        5 * 1024 * 1024,
        Some(10 * 1024 * 1024),
    );
    let zh_dl = format_update_progress(&dl, UiLang::Zh);
    let en_dl = format_update_progress(&dl, UiLang::En);
    assert!(zh_dl.contains("5.0 MB / 10.0 MB (50%)"));
    assert!(en_dl.contains("5.0 MB / 10.0 MB (50%)"));

    let ver = UpdateProgress::for_stage(UpdateStage::Verifying, 0, None);
    assert!(format_update_progress(&ver, UiLang::Zh).contains("SHA-256"));
    assert!(format_update_progress(&ver, UiLang::En).contains("SHA-256"));

    let ext = UpdateProgress::for_stage(UpdateStage::Extracting, 0, None);
    assert!(format_update_progress(&ext, UiLang::Zh).contains("M3.app"));
    assert!(format_update_progress(&ext, UiLang::En).contains("M3.app"));
}

#[test]
fn onboarding_visibility_and_starter_helpers() {
    let empty_summary = UniverseSummary::default();
    let populated_summary = UniverseSummary {
        total_companies: 6120,
        ..UniverseSummary::default()
    };

    assert!(is_fresh_workspace_for_onboarding(true, None, false));
    assert!(is_fresh_workspace_for_onboarding(
        true,
        Some(&empty_summary),
        false
    ));
    assert!(!is_fresh_workspace_for_onboarding(false, None, false));
    assert!(!is_fresh_workspace_for_onboarding(
        true,
        Some(&populated_summary),
        false
    ));
    assert!(!is_fresh_workspace_for_onboarding(true, None, true));

    for lang in [UiLang::Zh, UiLang::En] {
        let line = starter_pack_summary_line(lang);
        for ticker in ["MCO", "COST", "AAPL", "KO", "VRSN", "DPZ", "AAL", "INTC"] {
            assert!(line.contains(ticker), "missing {ticker} in {line}");
        }
    }

    let root = temp_workspace("onboarding_store");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init empty workspace");

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            assert!(store.startup_hydrated.get_untracked());
            assert!(store.should_show_onboarding());

            // Session dismiss hides onboarding without modifying workspace files.
            store.dismiss_onboarding();
            assert!(!store.should_show_onboarding());

            // Resetting dismissal and populating universe_summary hides onboarding.
            store.onboarding_dismissed.set(false);
            assert!(store.should_show_onboarding());
            store.universe_summary.set(Some(populated_summary.clone()));
            assert!(!store.should_show_onboarding());

            // Clearing universe_summary shows onboarding again until starter pack loads.
            store.universe_summary.set(None);
            assert!(store.should_show_onboarding());

            let ws = store.paths.get_untracked();
            let rep = m3_core::starter::apply_starter_pack(&ws).expect("apply starter pack");
            assert_eq!(rep.added_tickers.len(), 8);
            store.reload_from_disk();

            assert!(!store.should_show_onboarding());
            assert_eq!(store.reports.with_untracked(|r| r.len()), 8);
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn settings_alan_connection_drafts_and_provider_switching() {
    use m3_core::alan_connection::{
        AlanConnectionProfileSummary, AlanConnectionProvider, AlanConnectionStatus,
    };

    let root = temp_workspace("settings_alan_conn");
    let paths = WorkspacePaths::from_root(root.clone());

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        |store| {
            // Default unconfigured state
            assert!(store.alan_conn_status.get_untracked().is_none());
            assert_eq!(
                store.alan_conn_provider.get_untracked(),
                AlanConnectionProvider::OpenRouter
            );
            assert_eq!(
                store.alan_conn_profile_id_draft.get_untracked(),
                "openrouter-main"
            );

            // Switching provider updates default profile ID and model when still on default values
            store.select_alan_conn_provider(AlanConnectionProvider::OpenAiResponses);
            assert_eq!(
                store.alan_conn_provider.get_untracked(),
                AlanConnectionProvider::OpenAiResponses
            );
            assert_eq!(
                store.alan_conn_profile_id_draft.get_untracked(),
                "openai-main"
            );
            assert_eq!(store.alan_conn_model_draft.get_untracked(), "gpt-5.4");

            // Applying loaded status populates drafts from the active default profile
            let status = AlanConnectionStatus {
                default_profile: Some("my-or".to_owned()),
                profiles: vec![
                    AlanConnectionProfileSummary {
                        id: "my-or".to_owned(),
                        provider: "openrouter".to_owned(),
                        model: Some("anthropic/claude-sonnet-4.6".to_owned()),
                        base_url: Some("https://openrouter.ai/api/v1".to_owned()),
                        project_id: None,
                        location: None,
                        has_secret: true,
                        masked_hint: Some("sk-o••••9876".to_owned()),
                        is_default: true,
                    },
                    AlanConnectionProfileSummary {
                        id: "work-oai".to_owned(),
                        provider: "openai_responses".to_owned(),
                        model: Some("gpt-5.4".to_owned()),
                        base_url: Some("https://proxy.example/v1".to_owned()),
                        project_id: None,
                        location: None,
                        has_secret: true,
                        masked_hint: Some("sk-p••••4321".to_owned()),
                        is_default: false,
                    },
                    AlanConnectionProfileSummary {
                        id: "vertex-prod".to_owned(),
                        provider: "google_gemini_generate_content".to_owned(),
                        model: Some("gemini-2.5-pro".to_owned()),
                        base_url: None,
                        project_id: Some("m3-gcp".to_owned()),
                        location: Some("us-central1".to_owned()),
                        has_secret: true,
                        masked_hint: Some("ADC · m3-gcp".to_owned()),
                        is_default: false,
                    },
                ],
            };
            store.apply_alan_connection_status(status);
            assert_eq!(
                store.alan_conn_provider.get_untracked(),
                AlanConnectionProvider::OpenRouter
            );
            assert_eq!(store.alan_conn_profile_id_draft.get_untracked(), "my-or");
            assert_eq!(
                store.alan_conn_model_draft.get_untracked(),
                "anthropic/claude-sonnet-4.6"
            );
            assert_eq!(store.alan_conn_base_url_draft.get_untracked(), "");

            // Switching to OpenAI loads the existing OpenAI profile & custom base URL
            store.select_alan_conn_provider(AlanConnectionProvider::OpenAiResponses);
            assert_eq!(store.alan_conn_profile_id_draft.get_untracked(), "work-oai");
            assert_eq!(store.alan_conn_model_draft.get_untracked(), "gpt-5.4");
            assert_eq!(
                store.alan_conn_base_url_draft.get_untracked(),
                "https://proxy.example/v1"
            );

            // Switching to Vertex AI loads project_id & location
            store.select_alan_conn_provider(AlanConnectionProvider::GoogleVertex);
            assert_eq!(
                store.alan_conn_profile_id_draft.get_untracked(),
                "vertex-prod"
            );
            assert_eq!(store.alan_conn_project_id_draft.get_untracked(), "m3-gcp");
            assert_eq!(
                store.alan_conn_location_draft.get_untracked(),
                "us-central1"
            );

            // Switching to unconfigured ChatGPT & Magpie uses clean defaults
            store
                .alan_conn_profile_id_draft
                .set("openai-main".to_owned());
            store.alan_conn_model_draft.set("gpt-5.4".to_owned());
            store.select_alan_conn_provider(AlanConnectionProvider::Chatgpt);
            assert_eq!(
                store.alan_conn_profile_id_draft.get_untracked(),
                "chatgpt-main"
            );
            assert_eq!(store.alan_conn_model_draft.get_untracked(), "gpt-5.3-codex");
            store.select_alan_conn_provider(AlanConnectionProvider::Magpie);
            assert_eq!(
                store.alan_conn_profile_id_draft.get_untracked(),
                "magpie-main"
            );
            assert_eq!(store.alan_conn_model_draft.get_untracked(), "default");
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn update_check_state_machine_handles_channel_switch_and_stale_results() {
    use m3_core::update::{PassiveUpdateNotice, ReleaseChannel, UpdateReport};

    let root = temp_workspace("update_check_state_machine");
    let paths = WorkspacePaths::from_root(root.clone());

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        |store| {
            store.update_channel.set(ReleaseChannel::Beta);
            store.update_checking.set(true);
            store.update_check_channel.set(Some(ReleaseChannel::Beta));
            store.update_check_seq.set(2);

            let stale_report = UpdateReport {
                status: "update_available".into(),
                channel: "stable".into(),
                previous_channel: Some("beta".into()),
                current_version: "0.4.2".into(),
                target_version: "0.4.2".into(),
                tag: "v0.4.2".into(),
                target: "aarch64-apple-darwin".into(),
                update_available: true,
                updated: false,
                checked_only: true,
                app_bundle_path: "/Applications/M3.app".into(),
                cli_link_path: None,
                source_label: "https://example.invalid".into(),
                asset: "m3.tar.gz".into(),
                archive_sha256: "0".repeat(64),
                binary_sha256: None,
                release_url: None,
                signed: false,
                notarized: false,
            };

            // Stale callback from seq=1 must be ignored and must not reset active seq=2 check.
            store.apply_update_check_outcome(1, ReleaseChannel::Stable, true, Ok(Ok(stale_report)));
            assert!(store.update_checking.get_untracked());
            assert_eq!(store.update_channel.get_untracked(), ReleaseChannel::Beta);
            assert!(store.update_notice.get_untracked().is_none());

            // Matching seq worker-panic outcome clears update_checking cleanly and sets error notice.
            store.apply_update_check_outcome(
                2,
                ReleaseChannel::Beta,
                true,
                Err("worker panicked: boom".to_owned()),
            );
            assert!(!store.update_checking.get_untracked());
            assert_eq!(store.update_check_channel.get_untracked(), None);
            assert!(
                store
                    .notice
                    .with_untracked(|n| n.as_ref().is_some_and(|(_, err)| *err))
            );

            // Switching channel while another check is still pending invalidates the older sequence.
            store.update_checking.set(true);
            store.update_check_channel.set(Some(ReleaseChannel::Beta));
            store.update_check_seq.set(3);
            store.update_notice.set(Some(PassiveUpdateNotice {
                latest_version: "0.4.3-beta.1".into(),
                channel: ReleaseChannel::Beta,
                tag: "beta".into(),
                is_channel_switch: false,
                release_url: None,
            }));
            store.update_channel.set(ReleaseChannel::Stable);
            store.update_check_seq.set(4);
            store.update_checking.set(false);
            store.update_check_channel.set(None);
            store.update_notice.set(None);

            // Older seq=3 response arriving later cannot bring back stale notice or change channel.
            store.apply_update_check_outcome(
                3,
                ReleaseChannel::Beta,
                false,
                Err("timed out".to_owned()),
            );
            assert!(!store.update_checking.get_untracked());
            assert_eq!(store.update_channel.get_untracked(), ReleaseChannel::Stable);
            assert!(store.update_notice.get_untracked().is_none());
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn async_bridge_tasks_survive_transient_owner_disposal() {
    use crate::stores::async_bridge::{run_blocking_or_err, run_streamed_blocking};
    use nsh_core::element::{RustCall, RustOp, ToJs};
    use nsh_core::{ApproxTextEngine, Core, Op};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    fn run_in_core(core: &mut Core<ApproxTextEngine>, call: u32, f: impl FnOnce() + 'static) {
        let slot = RefCell::new(Some(f));
        core.apply(Op::Rust(RustOp {
            call,
            run: RustCall::Op(Box::new(move |_| {
                if let Some(cb) = slot.borrow_mut().take() {
                    cb();
                }
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }))
        .unwrap();
    }

    fn pump_until(core: &mut Core<ApproxTextEngine>, flag: &AtomicBool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !flag.load(Ordering::Acquire) && Instant::now() < deadline {
            core.run_component_tasks();
            if !flag.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(
            flag.load(Ordering::Acquire),
            "timed out waiting for async_bridge callback"
        );
    }

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));

    // Scenario A: Live transient owner (e.g. a `dynamic(...)` branch) is disposed before worker finishes.
    let (gate_a_tx, gate_a_rx) = mpsc::channel::<()>();
    let done_a = Arc::new(AtomicBool::new(false));
    let done_a_cb = done_a.clone();
    let sig_a = Rc::new(RefCell::new(None::<Signal<Option<Result<i32, String>>>>));
    let sig_a_setup = sig_a.clone();
    run_in_core(&mut core, 1, move || {
        let target = signal(None);
        *sig_a_setup.borrow_mut() = Some(target);
        let (transient_owner, ()) = create_root(|| {
            run_blocking_or_err(
                move || {
                    let _ = gate_a_rx.recv();
                    42
                },
                move |res| {
                    target.set(Some(res));
                    done_a_cb.store(true, Ordering::Release);
                },
            );
        });
        transient_owner.dispose();
    });
    gate_a_tx.send(()).unwrap();
    pump_until(&mut core, &done_a);
    let outcome_a = Rc::new(RefCell::new(None));
    let outcome_a_read = outcome_a.clone();
    let target_a = sig_a.borrow().unwrap();
    run_in_core(&mut core, 2, move || {
        *outcome_a_read.borrow_mut() = target_a.get_untracked();
    });
    assert_eq!(outcome_a.borrow().as_ref(), Some(&Ok(42)));

    // Scenario B: Caller runs inside an already-disposed owner (synchronous signal flush invalidated it).
    let done_b = Arc::new(AtomicBool::new(false));
    let done_b_cb = done_b.clone();
    let sig_b = Rc::new(RefCell::new(
        None::<Signal<Option<Result<&'static str, String>>>>,
    ));
    let sig_b_setup = sig_b.clone();
    run_in_core(&mut core, 3, move || {
        let target = signal(None);
        *sig_b_setup.borrow_mut() = Some(target);
        let (disposed_owner, ()) = create_root(|| {});
        disposed_owner.dispose();
        disposed_owner.run(|| {
            run_blocking_or_err(
                || "ok",
                move |res| {
                    target.set(Some(res));
                    done_b_cb.store(true, Ordering::Release);
                },
            );
        });
    });
    pump_until(&mut core, &done_b);
    let outcome_b = Rc::new(RefCell::new(None));
    let outcome_b_read = outcome_b.clone();
    let target_b = sig_b.borrow().unwrap();
    run_in_core(&mut core, 4, move || {
        *outcome_b_read.borrow_mut() = target_b.get_untracked();
    });
    assert_eq!(outcome_b.borrow().as_ref(), Some(&Ok("ok")));

    // Scenario C: Streamed blocking task survives transient owner disposal.
    let (gate_c_tx, gate_c_rx) = mpsc::channel::<()>();
    let done_c = Arc::new(AtomicBool::new(false));
    let done_c_cb = done_c.clone();
    let sig_c = Rc::new(Cell::new(None::<(Signal<Vec<i32>>, Signal<bool>)>));
    let sig_c_setup = sig_c.clone();
    run_in_core(&mut core, 5, move || {
        let events = signal(Vec::new());
        let finished = signal(false);
        sig_c_setup.set(Some((events, finished)));
        let (transient_owner, ()) = create_root(|| {
            run_streamed_blocking(
                move |tx| {
                    let _ = gate_c_rx.recv();
                    let _ = tx.send(10);
                    let _ = tx.send(20);
                },
                move |ev| {
                    events.update(|v| v.push(ev));
                },
                move || {
                    finished.set(true);
                    done_c_cb.store(true, Ordering::Release);
                },
            );
        });
        transient_owner.dispose();
    });
    gate_c_tx.send(()).unwrap();
    pump_until(&mut core, &done_c);
    let result_c = Rc::new(RefCell::new((Vec::new(), false)));
    let result_c_read = result_c.clone();
    let (events_c, finished_c) = sig_c.get().unwrap();
    run_in_core(&mut core, 6, move || {
        *result_c_read.borrow_mut() = (events_c.get_untracked(), finished_c.get_untracked());
    });
    assert_eq!(*result_c.borrow(), (vec![10, 20], true));
}

#[test]
fn settings_tabs_labels_default_and_switching() {
    use m3_core::alan_connection::AlanConnectionStatus;

    assert_eq!(
        SettingsTab::all(),
        [SettingsTab::General, SettingsTab::Ai, SettingsTab::Data]
    );
    assert_eq!(SettingsTab::General.label_for(UiLang::Zh), "常规");
    assert_eq!(SettingsTab::General.label_for(UiLang::En), "General");
    assert_eq!(SettingsTab::Ai.label_for(UiLang::Zh), "AI");
    assert_eq!(SettingsTab::Ai.label_for(UiLang::En), "AI");
    assert_eq!(SettingsTab::Data.label_for(UiLang::Zh), "数据");
    assert_eq!(SettingsTab::Data.label_for(UiLang::En), "Data");

    let root = temp_workspace("settings_tabs");
    let paths = WorkspacePaths::from_root(root.clone());

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        |store| {
            assert_eq!(store.settings_tab.get_untracked(), SettingsTab::General);

            // Pre-populate cached signals so tab switching does not spawn background NSH tasks
            // inside `run_with_reactive_runtime` (which has no Core task executor).
            store.alan_conn_status.set(Some(AlanConnectionStatus {
                default_profile: None,
                profiles: Vec::new(),
            }));
            store.budget_report.set(Some(BudgetStatusReport {
                config: BudgetConfig::default(),
                usage: MonthlyBudgetUsage {
                    month_utc: "2026-11".into(),
                    total_runs: 0,
                    completed_runs: 0,
                    blocked_runs: 0,
                    failed_runs: 0,
                    total_input_tokens: 0,
                    total_output_tokens: 0,
                    total_cost_usd: Decimal::ZERO,
                    weekly_auto_runs: 0,
                },
                remaining_monthly_usd: Decimal::new(1000, 2),
                remaining_monthly_tokens: 2_000_000,
                auto_trigger_remaining_weekly: 3,
            }));
            store.storage_scanning.set(true);

            store.set_settings_tab(SettingsTab::Ai);
            assert_eq!(store.settings_tab.get_untracked(), SettingsTab::Ai);

            store.set_settings_tab(SettingsTab::Data);
            assert_eq!(store.settings_tab.get_untracked(), SettingsTab::Data);

            store.set_settings_tab(SettingsTab::General);
            assert_eq!(store.settings_tab.get_untracked(), SettingsTab::General);

            assert!(!store.settings_open.get_untracked());
            store.open_settings();
            assert!(store.settings_open.get_untracked());
            assert_eq!(
                store.active_tab.get_untracked(),
                WorkspaceTab::Inbox,
                "opening Settings modal must preserve the underlying workspace tab"
            );
            store.toggle_settings();
            assert!(!store.settings_open.get_untracked());
            store.open_tab(WorkspaceTab::Settings);
            assert!(store.settings_open.get_untracked());
            store.close_settings();
            assert!(!store.settings_open.get_untracked());
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn topbar_message_box_prioritizes_tasks_progress_and_dismissal() {
    use crate::format::{TopbarMessageInputs, build_topbar_messages};
    use crate::stores::{TopbarMessageAction, TopbarMessageStatus};
    use m3_core::update::PassiveUpdateNotice;

    let root = temp_workspace("topbar_message_box");
    let paths = WorkspacePaths::from_root(root.clone());

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        |store| {
            // Shell toggles start closed/expanded and toggle cleanly.
            assert!(!store.sidebar_collapsed.get_untracked());
            assert!(!store.message_box_open.get_untracked());
            store.toggle_sidebar();
            assert!(store.sidebar_collapsed.get_untracked());
            store.toggle_message_box();
            assert!(store.message_box_open.get_untracked());
            // Opening Command Palette auto-closes Message Box popover.
            store.toggle_palette();
            assert!(store.palette_open.get_untracked());
            assert!(!store.message_box_open.get_untracked());

            // Stored messages deduplicate consecutive identical messages and support dismiss/clear.
            store.clear_messages();
            store.set_info_notice("Saved config".to_owned());
            store.set_info_notice("Saved config".to_owned());
            assert_eq!(store.messages.with_untracked(|v| v.len()), 1);
            store.set_error_notice("Network timeout".to_owned());
            assert_eq!(store.messages.with_untracked(|v| v.len()), 2);

            let update_notice = PassiveUpdateNotice {
                latest_version: "0.5.0".into(),
                channel: ReleaseChannel::Beta,
                tag: "beta".into(),
                is_channel_switch: false,
                release_url: None,
            };
            let stored_msgs = store.messages.get_untracked();

            // Active update + running sync + stored notices keep strict priority ordering and progress.
            let synthesized = build_topbar_messages(&TopbarMessageInputs {
                lang: UiLang::Zh,
                update_applied_version: None,
                update_applying: true,
                update_progress: Some("正在下载 v0.5.0 (4.2 MB / 10.0 MB)"),
                update_progress_fraction: Some(0.42),
                update_checking: false,
                update_notice: Some(&update_notice),
                universe_syncing: false,
                universe_progress: None,
                universe_progress_fraction: None,
                inbox_catching_up: false,
                inbox_progress: None,
                deep_research_running: true,
                deep_research_ticker: Some("COST"),
                industry_research_running: false,
                industry_progress: None,
                syncing: true,
                sync_stage: Some("更新行情快照"),
                sync_progress: Some(0.75),
                themes_syncing: false,
                storage_scanning: false,
                messages: &stored_msgs,
            });
            assert_eq!(synthesized.len(), 5);
            assert_eq!(synthesized[0].tag, "UPDATING");
            assert_eq!(synthesized[0].status, TopbarMessageStatus::Running);
            assert_eq!(synthesized[0].progress, Some(0.42));
            assert!(!synthesized[0].dismissible);

            assert_eq!(synthesized[1].tag, "ALAN L2");
            assert!(synthesized[1].title.contains("COST"));

            assert_eq!(synthesized[2].tag, "SYNCING");
            assert_eq!(synthesized[2].progress, Some(0.75));

            assert_eq!(synthesized[3].tag, "ERROR");
            assert_eq!(synthesized[3].status, TopbarMessageStatus::Error);
            assert!(synthesized[3].dismissible);

            assert_eq!(synthesized[4].tag, "NOTICE");
            assert_eq!(synthesized[4].status, TopbarMessageStatus::Info);

            // Applied update offers RestartAfterUpdate action at the top.
            let applied = build_topbar_messages(&TopbarMessageInputs {
                lang: UiLang::En,
                update_applied_version: Some("0.5.0"),
                update_applying: false,
                update_progress: None,
                update_progress_fraction: None,
                update_checking: false,
                update_notice: None,
                universe_syncing: false,
                universe_progress: None,
                universe_progress_fraction: None,
                inbox_catching_up: false,
                inbox_progress: None,
                deep_research_running: false,
                deep_research_ticker: None,
                industry_research_running: false,
                industry_progress: None,
                syncing: false,
                sync_stage: None,
                sync_progress: None,
                themes_syncing: false,
                storage_scanning: false,
                messages: &[],
            });
            assert_eq!(applied.len(), 1);
            assert_eq!(applied[0].status, TopbarMessageStatus::ActionRequired);
            assert_eq!(
                applied[0].action,
                Some(TopbarMessageAction::RestartAfterUpdate)
            );

            // Dismissing one stored message removes only that entry; clearing removes all.
            let first_id = stored_msgs[0].id;
            store.dismiss_message(first_id);
            assert_eq!(store.messages.with_untracked(|v| v.len()), 1);
            store.clear_messages();
            assert!(store.messages.with_untracked(|v| v.is_empty()));
            assert!(store.notice.get_untracked().is_none());
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}

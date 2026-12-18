use super::*;

#[test]
fn iconmcp_svg_assets_are_valid_current_color_markup() {
    let all_icons = [
        ("ICON_SIDEBAR_LEFT", icons::ICON_SIDEBAR_LEFT),
        ("ICON_ARROW_LEFT", icons::ICON_ARROW_LEFT),
        ("ICON_SEARCH", icons::ICON_SEARCH),
        ("ICON_BELL", icons::ICON_BELL),
        ("ICON_REFRESH", icons::ICON_REFRESH),
        ("ICON_SETTINGS", icons::ICON_SETTINGS),
        ("ICON_INBOX", icons::ICON_INBOX),
        ("ICON_RADAR", icons::ICON_RADAR),
        ("ICON_LAYERS", icons::ICON_LAYERS),
        ("ICON_TARGET", icons::ICON_TARGET),
        ("ICON_JOURNAL", icons::ICON_JOURNAL),
        ("ICON_CLOSE", icons::ICON_CLOSE),
        ("ICON_ARROW_CIRCLE_UP", icons::ICON_ARROW_CIRCLE_UP),
        ("ICON_CHECK", icons::ICON_CHECK),
        ("ICON_CIRCLE_CHECK", icons::ICON_CIRCLE_CHECK),
        ("ICON_ALERT", icons::ICON_ALERT),
        ("ICON_ENTER", icons::ICON_ENTER),
        ("ICON_CHEVRON_DOWN", icons::ICON_CHEVRON_DOWN),
        ("ICON_CHEVRON_RIGHT", icons::ICON_CHEVRON_RIGHT),
    ];

    for (name, markup) in all_icons {
        assert!(markup.starts_with("<svg "), "{name} must start with <svg");
        assert!(markup.ends_with("</svg>"), "{name} must end with </svg>");
        assert!(
            markup.contains("currentColor"),
            "{name} must inherit currentColor"
        );
    }
}

#[test]
fn main_window_attributes_uses_transparent_window_for_dark_frosted_glass() {
    let attrs = main_window_attributes();
    assert_eq!(attrs.transparent, Some(true));
    assert_eq!(
        attrs.backdrop,
        Some(nsh_core::desktop::Backdrop::None),
        "window backdrop must be None so M3SmokedGlassView + deep obsidian tint shine through cleanly"
    );
    assert!(
        (8.0..=20.0).contains(&SMOKED_GLASS_BLUR_RADIUS),
        "blur radius must stay low for crystal-clear translucency"
    );
    let glass_alpha = crate::theme::BG_SHELL_GLASS & 0xFF;
    assert!(
        (0xB0..0xE8).contains(&glass_alpha),
        "BG_SHELL_GLASS alpha must stay deep obsidian yet translucent"
    );
}

#[test]
fn cmd_held_defaults_false_and_palette_groups_reset_on_close() {
    let root = temp_workspace("m3_nsh_cmd_held_and_groups");
    let paths = WorkspacePaths::from_root(root.clone());
    run_with_reactive_runtime(
        move || AppStore::new(paths),
        |store| {
            assert!(!store.cmd_held.get_untracked());
            store.cmd_held.set(true);
            assert!(store.cmd_held.get_untracked());
            store.cmd_held.set(false);
            assert!(!store.cmd_held.get_untracked());

            store.open_palette();
            assert!(store.palette_open.get_untracked());
            assert!(
                store
                    .palette_expanded_groups
                    .with_untracked(|g| g.is_empty())
            );
            store.toggle_palette_group("ACTIONS");
            assert!(
                store
                    .palette_expanded_groups
                    .with_untracked(|g| g.contains("ACTIONS"))
            );
            store.toggle_palette_group("ACTIONS");
            assert!(
                store
                    .palette_expanded_groups
                    .with_untracked(|g| !g.contains("ACTIONS"))
            );

            store.toggle_palette_group("CIRCLE");
            store.close_palette();
            assert!(!store.palette_open.get_untracked());
            assert!(
                store
                    .palette_expanded_groups
                    .with_untracked(|g| g.is_empty())
            );
        },
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn visible_palette_items_respects_silicon_group_expansion() {
    let items = vec![
        PaletteItem {
            group: "VIEW".into(),
            title: "Inbox".into(),
            subtitle: "Signals".into(),
            shortcut: Some("⌘1"),
            dot_color: EMERALD_FG,
            action: PaletteAction::SwitchTab(WorkspaceTab::Inbox),
        },
        PaletteItem {
            group: "VIEW".into(),
            title: "Circle Overview".into(),
            subtitle: "Circle triage".into(),
            shortcut: Some("⌘4"),
            dot_color: SKY_FG,
            action: PaletteAction::FocusBasket(None),
        },
        PaletteItem {
            group: "DATA".into(),
            title: "Sync".into(),
            subtitle: "Sync financials".into(),
            shortcut: Some("⌘R"),
            dot_color: SKY_FG,
            action: PaletteAction::SyncNow,
        },
        PaletteItem {
            group: "DATA".into(),
            title: "Catchup".into(),
            subtitle: "Catchup L1".into(),
            shortcut: None,
            dot_color: SKY_FG,
            action: PaletteAction::CatchupEvents,
        },
        PaletteItem {
            group: "DOSSIER".into(),
            title: "COST Costco".into(),
            subtitle: "#Retail".into(),
            shortcut: Some("↵"),
            dot_color: EMERALD_FG,
            action: PaletteAction::OpenDossier("COST".into()),
        },
        PaletteItem {
            group: "DOSSIER".into(),
            title: "ODFL Old Dominion".into(),
            subtitle: "#Freight".into(),
            shortcut: Some("↵"),
            dot_color: SKY_FG,
            action: PaletteAction::OpenDossier("ODFL".into()),
        },
    ];

    let empty_exp = std::collections::HashSet::new();
    let vis_all = visible_palette_items_for(&items, "", &empty_exp);
    assert_eq!(
        vis_all.len(),
        6,
        "All 2 Views + 2 Actions + 2 Circles show without folding"
    );
    assert_eq!(vis_all[1].action, PaletteAction::FocusBasket(None));

    let vis_query = visible_palette_items_for(&items, "catchup", &empty_exp);
    assert_eq!(vis_query.len(), 1);
    assert_eq!(vis_query[0].title, "Catchup");
}

#[test]
fn mcp_config_snippets_and_progressive_universe_format_work() {
    use crate::format::{
        McpClientTarget, TopbarMessageInputs, build_mcp_config_snippet, build_topbar_messages,
        format_universe_sync_progress,
    };
    use m3_core::universe::{UniverseSyncProgress, UniverseSyncStage};

    let ws_default = std::path::PathBuf::from("/Users/test/default");
    assert_eq!(
        build_mcp_config_snippet(McpClientTarget::ClaudeCode, &ws_default, false),
        "claude mcp add m3 -- m3 mcp"
    );
    assert_eq!(
        build_mcp_config_snippet(McpClientTarget::Codex, &ws_default, false),
        "[mcp_servers.m3]\ncommand = \"m3\"\nargs = [\"mcp\"]"
    );

    let ws_custom = std::path::PathBuf::from("/Users/test/My M3's Folder");
    let claude_custom = build_mcp_config_snippet(McpClientTarget::ClaudeCode, &ws_custom, true);
    assert!(claude_custom.contains("--workspace"));
    assert!(claude_custom.contains("My M3"));

    let codex_custom = build_mcp_config_snippet(McpClientTarget::Codex, &ws_custom, true);
    assert!(codex_custom.contains("[mcp_servers.m3]"));
    assert!(codex_custom.contains("\"--workspace\""));

    let json_custom = build_mcp_config_snippet(McpClientTarget::JsonClients, &ws_custom, true);
    let parsed: serde_json::Value = serde_json::from_str(&json_custom).unwrap();
    assert_eq!(parsed["mcpServers"]["m3"]["command"], "m3");
    assert_eq!(
        parsed["mcpServers"]["m3"]["args"],
        serde_json::json!(["mcp", "--workspace", "/Users/test/My M3's Folder"])
    );

    let dl_prog = UniverseSyncProgress {
        stage: UniverseSyncStage::DownloadSec,
        fraction: 0.30,
        message: "downloading".to_owned(),
        downloaded_bytes: Some(50 * 1024 * 1024),
        total_bytes: Some(200 * 1024 * 1024),
        parsed_companies: None,
        quotes_done: None,
        quotes_total: None,
        lake_ready: false,
    };
    let zh = format_universe_sync_progress(&dl_prog, UiLang::Zh);
    let en = format_universe_sync_progress(&dl_prog, UiLang::En);
    assert!(zh.contains("30%"));
    assert!(en.contains("30%"));

    let msgs = build_topbar_messages(&TopbarMessageInputs {
        lang: UiLang::Zh,
        update_applied_version: None,
        update_applying: false,
        update_progress: None,
        update_progress_fraction: None,
        update_checking: false,
        update_notice: None,
        universe_syncing: true,
        universe_progress: Some(&zh),
        universe_progress_fraction: Some(0.72),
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
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].tag, "LAKE SYNC");
    assert_eq!(msgs[0].progress, Some(0.72));
}

#[test]
fn bucket_display_order_and_remove_company_from_circle_work() {
    use m3_core::model::{CompanyEntry, WatchlistFile};
    use m3_core::store::save_watchlist;

    assert_eq!(
        Bucket::display_order(),
        [Bucket::Watch, Bucket::Core, Bucket::Out, Bucket::TooHard]
    );

    let root = temp_workspace("remove_circle");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");
    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "HRMY".into(),
            name: "Harmony Biosciences".into(),
            bucket: Bucket::Watch,
            source: DataSource::SecEdgar,
            cik: Some("0001802665".into()),
            currency: "USD".into(),
            circle: "Pharma".into(),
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
    save_watchlist(&paths, &wl).expect("save watchlist");
    let dossier_path = paths.dossier_path("HRMY");
    std::fs::create_dir_all(dossier_path.parent().unwrap()).unwrap();
    std::fs::write(&dossier_path, "{}").unwrap();
    let dossier_check = dossier_path.clone();

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            assert_eq!(store.reports.with_untracked(|r| r.len()), 1);
            store.open_company("HRMY", CompanyViewTab::FinancialsMemo);
            assert!(store.company_open.get_untracked());

            store.remove_company_from_circle("HRMY");
            assert!(!store.company_open.get_untracked());
            assert!(store.reports.with_untracked(|r| r.is_empty()));
            assert!(dossier_check.exists());
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn watch_to_core_soft_gate_and_confirm_direct_graduation_work() {
    use m3_core::model::{CompanyEntry, WatchlistFile};
    use m3_core::store::{apply_feynman_sign_off, load_watchlist, save_watchlist};

    let root = temp_workspace("soft_gate_core");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");
    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "HRMY".into(),
            name: "Harmony Biosciences".into(),
            bucket: Bucket::Watch,
            source: DataSource::SecEdgar,
            cik: Some("0001802665".into()),
            currency: "USD".into(),
            circle: "Pharma".into(),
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
    save_watchlist(&paths, &wl).expect("save watchlist");

    let paths_check = paths.clone();
    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            // Missing dossier / feynman_checked_at triggers Soft Gate without moving bucket.
            store.request_bucket_change("HRMY", Bucket::Core);
            assert_eq!(
                store.pending_graduation_ticker.get_untracked().as_deref(),
                Some("HRMY")
            );
            let wl_before = load_watchlist(&paths_check).expect("load watchlist");
            assert_eq!(wl_before.companies[0].bucket, Bucket::Watch);

            // Explicit human override moves directly to Core and clears modal.
            store.confirm_direct_graduation("HRMY");
            assert_eq!(store.pending_graduation_ticker.get_untracked(), None);
            let wl_after = load_watchlist(&paths_check).expect("load watchlist");
            assert_eq!(wl_after.companies[0].bucket, Bucket::Core);

            // Move back to Watch, complete Feynman sign-off, then promote directly without gate.
            store.request_bucket_change("HRMY", Bucket::Watch);
            assert_eq!(store.pending_graduation_ticker.get_untracked(), None);
            apply_feynman_sign_off(
                &paths_check,
                "HRMY",
                "Durable narcolepsy franchise".into(),
                vec!["Wakix Rx volume declines YoY".into()],
                "2026-11-26".into(),
            )
            .expect("sign off");

            store.request_bucket_change("HRMY", Bucket::Core);
            assert_eq!(store.pending_graduation_ticker.get_untracked(), None);
            let wl_final = load_watchlist(&paths_check).expect("load watchlist");
            assert_eq!(wl_final.companies[0].bucket, Bucket::Core);
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn falsification_metric_crud_persists_deduplicated_metrics() {
    use m3_core::store::load_dossier;

    let root = temp_workspace("falsification_crud");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");
    let paths_check = paths.clone();

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            store.selected_ticker.set("AAPL".to_owned());
            store.add_falsification_metric("AAPL", "Gross margin < 42% for 2 quarters");
            store.add_falsification_metric("AAPL", "Gross margin < 42% for 2 quarters");
            store.add_falsification_metric("AAPL", "SBC / OCF > 15%");

            let dos = load_dossier(&paths_check, "AAPL")
                .expect("load dossier")
                .expect("dossier created");
            assert_eq!(
                dos.human_judgment().falsification_metrics,
                vec![
                    "Gross margin < 42% for 2 quarters".to_owned(),
                    "SBC / OCF > 15%".to_owned(),
                ]
            );
            assert_eq!(
                store
                    .selected_dossier
                    .get_untracked()
                    .map(|d| d.human_judgment().falsification_metrics.clone()),
                Some(vec![
                    "Gross margin < 42% for 2 quarters".to_owned(),
                    "SBC / OCF > 15%".to_owned(),
                ])
            );

            store.remove_falsification_metric("AAPL", 0);
            let dos_after = load_dossier(&paths_check, "AAPL")
                .expect("load dossier")
                .expect("dossier exists");
            assert_eq!(
                dos_after.human_judgment().falsification_metrics,
                vec!["SBC / OCF > 15%".to_owned()]
            );
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn inbox_view_mode_and_noise_collapse_defaults_and_toggle() {
    use crate::stores::InboxViewMode;
    use crate::stores::app_store::resolve_default_inbox_view_mode;

    assert_eq!(
        resolve_default_inbox_view_mode(false),
        InboxViewMode::Stream
    );
    assert_eq!(
        resolve_default_inbox_view_mode(true),
        InboxViewMode::Briefing
    );

    let root = temp_workspace("inbox_defaults");
    let paths = WorkspacePaths::from_root(root.clone());

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            // Fresh workspace with 0 briefings opens Stream by default so Inbox is not empty.
            assert_eq!(store.inbox_view_mode.get_untracked(), InboxViewMode::Stream);
            assert!(!store.inbox_noise_expanded.get_untracked());

            store.set_inbox_view_mode(InboxViewMode::Briefing);
            assert_eq!(
                store.inbox_view_mode.get_untracked(),
                InboxViewMode::Briefing
            );

            store.toggle_inbox_noise_expanded();
            assert!(store.inbox_noise_expanded.get_untracked());
            store.toggle_inbox_noise_expanded();
            assert!(!store.inbox_noise_expanded.get_untracked());
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn landing_onboarding_auto_open_skip_and_step_navigation_work() {
    use crate::stores::OnboardingStep;
    use crate::stores::app_store::should_auto_open_landing_onboarding;

    assert!(should_auto_open_landing_onboarding(false, true, false));
    assert!(!should_auto_open_landing_onboarding(true, true, false));
    assert!(!should_auto_open_landing_onboarding(false, false, false));
    assert!(!should_auto_open_landing_onboarding(false, true, true));

    let root = temp_workspace("landing_onboarding");
    let paths = WorkspacePaths::from_root(root.clone());

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            assert!(!store.landing_onboarding_open.get_untracked());
            store.open_landing_onboarding();
            assert!(store.landing_onboarding_open.get_untracked());
            assert_eq!(
                store.landing_onboarding_step.get_untracked(),
                OnboardingStep::WelcomeConcepts
            );

            store.set_landing_onboarding_step(OnboardingStep::ConnectAlan);
            assert_eq!(
                store.landing_onboarding_step.get_untracked(),
                OnboardingStep::ConnectAlan
            );

            store.complete_landing_onboarding();
            assert!(!store.landing_onboarding_open.get_untracked());
            assert!(store.onboarding_completed.get_untracked());
            assert!(!store.should_show_onboarding());
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn save_proactive_settings_persists_to_budget_json() {
    use m3_core::budget::load_budget_config;

    let root = temp_workspace("proactive_settings");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");
    let paths_check = paths.clone();

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            store.save_proactive_settings(false, 20, 2, 12);
            let cfg = load_budget_config(&paths_check).expect("load budget.json");
            assert!(!cfg.proactive_triage_enabled);
            assert_eq!(cfg.daily_triage_quota, 20);
            assert_eq!(cfg.daily_briefing_summary_quota, 2);
            assert_eq!(cfg.background_refresh_hours, 12);
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tray_template_icon_and_quiet_status_runs_match_spec() {
    use crate::icons::ICON_TRAY_M3;
    use crate::platform_desktop::tray_status_runs;

    assert!(ICON_TRAY_M3.contains("viewBox=\"0 0 18 18\""));
    assert!(ICON_TRAY_M3.contains("fill=\"#000000\""));
    assert!(!ICON_TRAY_M3.contains("#0B0B0E"));

    assert!(tray_status_runs(0, 0).is_empty());
    assert_eq!(tray_status_runs(1, 0).len(), 1);
    assert_eq!(tray_status_runs(0, 1).len(), 1);
    assert_eq!(tray_status_runs(2, 3).len(), 3);
}

#[test]
fn strike_zone_counts_and_filters_require_core_in_bucket_only() {
    use crate::platform_desktop::count_circle_tray_badges;
    use m3_core::proactive::{SignalTriageRecord, TriageVerdict};

    let mut core_hit = make_rep("CORE1", Bucket::Core, "Tech", Some(Decimal::from(25)), None);
    core_hit.status = StrikeZoneStatus::InStrikeZone;

    let mut watch_hit = make_rep(
        "WATCH1",
        Bucket::Watch,
        "Tech",
        Some(Decimal::from(25)),
        None,
    );
    watch_hit.status = StrikeZoneStatus::InStrikeZone;

    let reports = vec![core_hit, watch_hit];

    let inbox_signals = vec![
        SignalInboxRow {
            signal_id: "sig-c".into(),
            kind: SignalKind::Strike,
            status: SignalStatus::Unread,
            primary_ticker: "CORE1".into(),
            tickers: vec!["CORE1".into()],
            title: "Strike".into(),
            summary: "Core alert".into(),
            evidence: vec![],
            score: 0.9,
            event_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        SignalInboxRow {
            signal_id: "sig-w".into(),
            kind: SignalKind::Strike,
            status: SignalStatus::Unread,
            primary_ticker: "WATCH1".into(),
            tickers: vec!["WATCH1".into()],
            title: "Watch".into(),
            summary: "Watch alert".into(),
            evidence: vec![],
            score: 0.9,
            event_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
    ];
    let triages = inbox_signals
        .iter()
        .map(|signal| SignalTriageRecord {
            signal_id: signal.signal_id.clone(),
            ticker: signal.primary_ticker.clone(),
            verdict: TriageVerdict::FalsificationAlert,
            inference: Default::default(),
            headline: signal.summary.clone(),
            rationale: "test".into(),
            matched_metrics: vec![],
            suggested_metrics: vec![],
            quotes: vec![],
            fallback_no_metrics_warning: false,
            model_used: "mock".into(),
            tokens_used: 0,
            cost_usd: Decimal::ZERO,
            created_at_ms: 1,
        })
        .collect::<Vec<_>>();

    // Tray counts falsification alerts for WATCH + IN, but Strike Zone ONLY for IN (Core).
    let (alerts, strikes) = count_circle_tray_badges(&reports, &inbox_signals, &triages);
    assert_eq!(alerts, 2);
    assert_eq!(strikes, 1);

    // Basket StrikeOnly filter matches only Core, excluding Watch even if InStrikeZone.
    let core_filtered = filter_reports_for_basket(
        &reports,
        Bucket::Core,
        None,
        StatusQuickFilter::StrikeOnly,
        SortCol::Default,
        false,
    );
    assert_eq!(core_filtered.len(), 1);
    assert_eq!(core_filtered[0].ticker, "CORE1");

    let watch_filtered = filter_reports_for_basket(
        &reports,
        Bucket::Watch,
        None,
        StatusQuickFilter::StrikeOnly,
        SortCol::Default,
        false,
    );
    assert!(watch_filtered.is_empty());
}

#[test]
fn delete_industry_removes_profile_and_clears_selection() {
    let root = temp_workspace("delete_industry_ui");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            store.open_or_create_industry_from_topic("Medical Devices");
            let slug = store
                .selected_industry_slug
                .get_untracked()
                .expect("created industry slug");
            assert_eq!(store.industries.get_untracked().len(), 1);

            store.delete_industry(&slug);
            assert!(store.industries.get_untracked().is_empty());
            assert!(store.selected_industry_slug.get_untracked().is_none());
            assert!(store.industry_delete_confirm_slug.get_untracked().is_none());
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn journal_gui_composer_validates_and_records_entries() {
    use crate::stores::JournalViewTab;

    assert_eq!(JournalViewTab::default(), JournalViewTab::Ledger);

    let root = temp_workspace("journal_gui_composer");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            store.open_journal_form(None);
            assert!(store.journal_form_open.get_untracked());

            // Missing ticker -> validation error
            store.submit_journal_entry();
            assert!(store.journal_form_error.get_untracked().is_some());

            // Missing rationale -> validation error
            store.journal_draft_ticker.set("cost".into());
            store.submit_journal_entry();
            assert!(store.journal_form_error.get_untracked().is_some());

            // PaperBuy with missing/invalid shares -> validation error
            store.journal_draft_action.set(JournalAction::PaperBuy);
            store.journal_draft_note.set("Durable club moat".into());
            store.submit_journal_entry();
            assert!(store.journal_form_error.get_untracked().is_some());

            // Valid Wait entry records into append-only journal and resets form
            store.journal_draft_action.set(JournalAction::Wait);
            store
                .journal_draft_falsification
                .set("Renewal drops below 90%".into());
            store.submit_journal_entry();

            assert!(!store.journal_form_open.get_untracked());
            assert!(store.journal_form_error.get_untracked().is_none());
            assert!(store.journal_draft_ticker.get_untracked().is_empty());
            let j = store.journal.get_untracked();
            assert_eq!(j.entries.len(), 1);
            assert_eq!(j.entries[0].ticker, "COST");
            assert_eq!(j.entries[0].action, JournalAction::Wait);
            assert_eq!(j.entries[0].rationale, "Durable club moat");
            assert_eq!(
                j.entries[0].falsification_trigger,
                "Renewal drops below 90%"
            );
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn alan_stage_mode_and_shortcut_transitions_work() {
    let root = temp_workspace("alan_stage_shortcuts");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            // Global launch default is Closed on overview tabs.
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);
            assert!(!store.alan_stage_mode.get_untracked().is_open());
            assert_eq!(
                store.alan_canvas_tab.get_untracked(),
                AlanCanvasTab::Interrogate
            );
            assert!(!store.alan_context_pinned.get_untracked());

            // ⌘L toggles Closed <-> Split.
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
            assert!(store.alan_stage_mode.get_untracked().is_open());

            // ⇧⌘L toggles Split <-> Immersive.
            store.toggle_alan_immersive();
            assert_eq!(
                store.alan_stage_mode.get_untracked(),
                AlanStageMode::Immersive
            );

            // Esc in Immersive steps down to Split without closing Company Desk.
            store.open_company("COST", CompanyViewTab::FinancialsMemo);
            store.toggle_alan_immersive();
            assert_eq!(
                store.alan_stage_mode.get_untracked(),
                AlanStageMode::Immersive
            );
            assert!(store.company_open.get_untracked());

            if store.alan_stage_mode.get_untracked() == AlanStageMode::Immersive {
                store.set_alan_stage_mode(AlanStageMode::Split);
            }
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
            assert!(store.company_open.get_untracked());

            // ⌘L from Immersive also returns to Split; ⌘L from Split closes to Closed.
            store.toggle_alan_immersive();
            assert_eq!(
                store.alan_stage_mode.get_untracked(),
                AlanStageMode::Immersive
            );
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);

            // Direct ⇧⌘L from Closed enters Immersive; close_alan_canvas returns to Closed.
            store.toggle_alan_immersive();
            assert_eq!(
                store.alan_stage_mode.get_untracked(),
                AlanStageMode::Immersive
            );
            store.close_alan_canvas();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn alan_split_preference_remembered_in_deep_research_vs_overview_tabs() {
    let root = temp_workspace("alan_split_pref");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            // Overview tabs default Closed and do not remember Split across tab switches.
            assert!(!store.is_deep_research_view());
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
            assert!(!store.alan_deep_research_split_pref.get_untracked());

            store.open_tab(WorkspaceTab::Universe);
            assert!(!store.is_deep_research_view());
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);

            // Entering Industry Studio (deep research view) starts Closed until user opens Split.
            store.open_tab(WorkspaceTab::Industry);
            assert!(store.is_deep_research_view());
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);

            // Opening Split in Industry remembers preference for Company Desk & Industry Studio.
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
            assert!(store.alan_deep_research_split_pref.get_untracked());

            // Switching to an overview tab hides Alan back to Closed.
            store.open_tab(WorkspaceTab::Baskets);
            assert!(!store.is_deep_research_view());
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);
            assert!(store.alan_deep_research_split_pref.get_untracked());

            // Entering Company Desk restores remembered Split preference.
            store.open_company("AAPL", CompanyViewTab::FinancialsMemo);
            assert!(store.is_deep_research_view());
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);

            // Closing Split in Company Desk updates preference to false.
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);
            assert!(!store.alan_deep_research_split_pref.get_untracked());

            // Keeping Split open on an overview tab and navigating into Company Desk inherits Split.
            store.close_company_overlay();
            store.open_tab(WorkspaceTab::Universe);
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
            store.open_company("AAPL", CompanyViewTab::FinancialsMemo);
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
            assert!(store.alan_deep_research_split_pref.get_untracked());
            store.toggle_alan_split();
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);
            assert!(!store.alan_deep_research_split_pref.get_untracked());

            store.close_company_overlay();
            store.open_tab(WorkspaceTab::Industry);
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn alan_pin_lock_vs_auto_follow_scope_and_anchor_handoff() {
    let root = temp_workspace("alan_pin_scope");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        move |store| {
            // Unpinned auto-follow tracks Inbox -> Universe -> Industry -> Company.
            assert_eq!(
                store.alan_scope.get_untracked(),
                AlanScope::Briefing("latest".into())
            );

            store.open_tab(WorkspaceTab::Universe);
            assert_eq!(store.alan_scope.get_untracked(), AlanScope::Portfolio);

            store.open_tab(WorkspaceTab::Industry);
            store.open_or_create_industry_from_topic("Specialty Pharma");
            let ind_slug = store
                .selected_industry_slug
                .get_untracked()
                .expect("industry slug");
            assert_eq!(
                store.alan_scope.get_untracked(),
                AlanScope::Industry(ind_slug.clone())
            );

            store.open_company("HRMY", CompanyViewTab::FinancialsMemo);
            assert_eq!(
                store.alan_scope.get_untracked(),
                AlanScope::Company("HRMY".into())
            );

            // Open with anchor sets Split, scope, anchor label, and prefilled prompt.
            store.open_alan_with_anchor(
                AlanScope::Company("HRMY".into()),
                "Red Flag · SBC",
                "Inspect HRMY SBC/OCF trend",
            );
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);
            assert_eq!(
                store.alan_anchor_label.get_untracked().as_deref(),
                Some("Red Flag · SBC")
            );
            assert_eq!(
                store.agent_input_draft.get_untracked(),
                "Inspect HRMY SBC/OCF trend"
            );

            // Pinning freezes AlanScope and keeps Split open even across overview tabs.
            store.toggle_alan_pin();
            assert!(store.alan_context_pinned.get_untracked());

            store.close_company_overlay();
            store.open_tab(WorkspaceTab::Journal);
            assert_eq!(
                store.alan_scope.get_untracked(),
                AlanScope::Company("HRMY".into())
            );
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);

            // Unpinning immediately snaps AlanScope back to active view context.
            store.toggle_alan_pin();
            assert!(!store.alan_context_pinned.get_untracked());
            assert_eq!(store.alan_scope.get_untracked(), AlanScope::Portfolio);

            // Explicit Feynman handoff for Industry switches scope and Feynman tab.
            store.open_alan_for_scope(
                AlanScope::Industry(ind_slug.clone()),
                AlanCanvasTab::Feynman,
            );
            assert_eq!(
                store.alan_scope.get_untracked(),
                AlanScope::Industry(ind_slug)
            );
            assert_eq!(
                store.alan_canvas_tab.get_untracked(),
                AlanCanvasTab::Feynman
            );
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

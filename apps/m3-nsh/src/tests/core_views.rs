use super::*;

#[test]
fn store_state_transitions_and_navigation() {
    let root = temp_workspace("store_nav");
    let paths = WorkspacePaths::from_root(root.clone());

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        |store| {
            assert_eq!(store.active_tab.get(), WorkspaceTab::Inbox);
            assert!(!store.company_open.get());

            store.open_tab(WorkspaceTab::Universe);
            assert_eq!(store.active_tab.get(), WorkspaceTab::Universe);

            store.apply_universe_preset(UniversePreset::HighRoicCompounders);
            let st = store.universe_state.get();
            assert_eq!(st.preset, UniversePreset::HighRoicCompounders);
            assert_eq!(st.min_roic_5y, Some(Decimal::from(20)));

            store.set_universe_search_mode(UniverseSearchMode::Similar);
            assert_eq!(
                store.universe_state.get().search_mode,
                UniverseSearchMode::Similar
            );

            store.open_company("AAPL", CompanyViewTab::FinancialsMemo);
            assert!(store.company_open.get());
            assert_eq!(store.selected_ticker.get(), "AAPL");
            assert_eq!(store.company_view_tab.get(), CompanyViewTab::FinancialsMemo);
            store.company_view_tab.set(CompanyViewTab::XbrlInspector);
            assert_eq!(store.company_view_tab.get(), CompanyViewTab::XbrlInspector);

            store.close_company_overlay();
            assert!(!store.company_open.get());

            assert_eq!(store.baskets_view_mode.get(), BasketsViewMode::List);
            store.toggle_baskets_view();
            assert_eq!(store.baskets_view_mode.get(), BasketsViewMode::Board);
            assert_eq!(store.active_tab.get(), WorkspaceTab::Baskets);

            store.toggle_palette();
            assert!(store.palette_open.get());
            store.close_palette();
            assert!(!store.palette_open.get());
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn formatting_and_memo_parser_helpers() {
    assert_eq!(
        fmt_money_compact(Decimal::from(2_500_000_000i64), "USD"),
        "$2.50B"
    );
    assert_eq!(
        fmt_pct_clean(Some(Decimal::new(1234, 2)), true),
        ("+12.34%".into(), 1)
    );
    assert_eq!(
        fmt_pct_clean(Some(Decimal::new(1, 3)), true),
        ("0.00%".into(), 0)
    );

    let raw = "# AAPL Living Memo\n\n- **Updated**: `2026-11-24`\n\n## Moat (moat)\nStrong ecosystem.\n\n## Human Notes\nKeep watching FCF yield.\n";
    let parsed = parse_research_memo(raw);
    assert_eq!(parsed.title, "AAPL Living Memo");
    assert_eq!(parsed.metadata.len(), 1);
    assert_eq!(
        parsed.human_notes.as_deref(),
        Some("Keep watching FCF yield.")
    );
}

#[test]
fn palette_and_inbox_filtering() {
    let items = vec![
        PaletteItem {
            group: "DOSSIER".into(),
            title: "AAPL Apple Inc. [CORE]".into(),
            subtitle: "#consumer · Strike".into(),
            shortcut: Some("↵"),
            dot_color: EMERALD_FG,
            action: PaletteAction::OpenDossier("AAPL".into()),
        },
        PaletteItem {
            group: "VIEW".into(),
            title: "Universe Radar".into(),
            subtitle: "DuckDB screening".into(),
            shortcut: Some("⌘2"),
            dot_color: EMERALD_FG,
            action: PaletteAction::SwitchTab(WorkspaceTab::Universe),
        },
    ];
    let filtered = filter_palette_items(&items, "aapl core");
    assert_eq!(filtered.len(), 1);
    assert_eq!(
        filtered[0].action,
        PaletteAction::OpenDossier("AAPL".into())
    );

    let sigs = vec![
        SignalInboxRow {
            signal_id: "s1".into(),
            kind: SignalKind::Strike,
            status: SignalStatus::Unread,
            primary_ticker: "AAPL".into(),
            tickers: vec!["AAPL".into()],
            title: "Strike".into(),
            summary: String::new(),
            evidence: Vec::new(),
            score: 1.0,
            event_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        SignalInboxRow {
            signal_id: "s2".into(),
            kind: SignalKind::Discovery,
            status: SignalStatus::Archived,
            primary_ticker: "MSFT".into(),
            tickers: vec!["MSFT".into()],
            title: "Old".into(),
            summary: String::new(),
            evidence: Vec::new(),
            score: 0.5,
            event_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
    ];
    assert_eq!(filter_inbox_signals(&sigs, InboxFilter::Unread).len(), 1);
    assert_eq!(filter_inbox_signals(&sigs, InboxFilter::Archived).len(), 1);
    assert_eq!(filter_inbox_signals(&sigs, InboxFilter::All).len(), 2);
}

#[test]
fn bilingual_application_menus_cover_all_seven_menus() {
    let root = temp_workspace("menus");
    let paths = WorkspacePaths::from_root(root.clone());

    run_with_reactive_runtime(
        move || AppStore::new(paths),
        |store| {
            let zh = build_app_menus(UiLang::Zh, ReleaseChannel::Stable, store);
            assert_eq!(zh.len(), 7);
            let en = build_app_menus(UiLang::En, ReleaseChannel::Beta, store);
            assert_eq!(en.len(), 7);
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn spike_virtual_list_6000_and_canvas_bounds_do_not_panic() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, _) = create_root(|| {
        let rows: Signal<Vec<String>> = signal((0..6000).map(|i| format!("T{i:04}")).collect());
        let selected: Signal<Option<String>> = signal(Some("T0042".to_owned()));
        let list = list(
            move || rows.with(|r| r.len()),
            move |pos: Position| {
                view()
                    .flex_row()
                    .items_center()
                    .h(px(44.0))
                    .bg(move || {
                        let idx = pos.index();
                        let sel = selected.get();
                        rows.with(|r| match r.get(idx) {
                            Some(t) if sel.as_deref() == Some(t.as_str()) => rgb(BG_SELECTED_ROW),
                            _ if idx.is_multiple_of(2) => rgb(BG_VIEWPORT),
                            _ => rgb(BG_ROW_ALT),
                        })
                    })
                    .child(text(move || {
                        rows.with(|r| r.get(pos.index()).cloned().unwrap_or_default())
                    }))
            },
        )
        .estimated_item_size(px(44.0))
        .keys(move || rows.with(|r| r.clone()));
        let _el = list.into_element();

        let bars = vec![
            OhlcBar {
                ts_ms: 1_700_000_000_000,
                open: Decimal::from(100),
                high: Decimal::from(115),
                low: Decimal::from(95),
                close: Decimal::from(110),
                volume: 1_500_000,
            },
            OhlcBar {
                ts_ms: 1_700_604_800_000,
                open: Decimal::from(110),
                high: Decimal::from(125),
                low: Decimal::from(105),
                close: Decimal::from(120),
                volume: 2_200_000,
            },
        ];
        let domain = compute_kline_domain(&bars, Some(Decimal::from(90)), Some(Decimal::from(130)));
        assert!(domain.is_some());
        let canvas_bounds = compute_kline_canvas_bounds(
            &bars,
            Some(Decimal::from(90)),
            Some(Decimal::from(130)),
            640.0,
            320.0,
        );
        assert_eq!(canvas_bounds.map(|b| b.3), Some(2));
        assert!(compute_kline_canvas_bounds(&bars, None, None, 0.0, 320.0).is_none());

        let _painter = Painter::new()
            .fill_color(rgb(BG_VIEWPORT))
            .fill_rect(0.0, 0.0, 640.0, 320.0)
            .stroke_color(rgb(EMERALD_FG))
            .begin_path()
            .move_to(0.0, 160.0)
            .line_to(640.0, 120.0)
            .stroke();
    });
    owner.dispose();
}

#[test]
fn kline_sandbox_overlay_timeframe_slicing_and_hover_mapping() {
    let rep = make_test_report(Decimal::from(5), Decimal::from(100));
    let overlay_18x = compute_kline_valuation_overlay(
        &rep,
        true,
        Decimal::from(18),
        Decimal::from(10),
        Decimal::from(8),
    );
    assert_eq!(overlay_18x.strike_price, Some(Decimal::from(90)));
    assert_eq!(overlay_18x.fv_high, Some(Decimal::from(110)));
    assert_eq!(
        overlay_18x.dist_to_strike_pct,
        Some(((Decimal::from(100) - Decimal::from(90)) / Decimal::from(90)) * Decimal::from(100))
    );

    let overlay_22x = compute_kline_valuation_overlay(
        &rep,
        true,
        Decimal::from(22),
        Decimal::from(10),
        Decimal::from(8),
    );
    assert_eq!(overlay_22x.strike_price, Some(Decimal::from(110)));
    assert_eq!(overlay_22x.fv_high, Some(Decimal::from(130)));
    assert!(
        overlay_22x
            .dist_to_strike_pct
            .is_some_and(|d| d < Decimal::ZERO)
    );

    let wk_bars: Vec<OhlcBar> = (0..220)
        .map(|i| OhlcBar {
            ts_ms: 1_700_000_000_000 + i * 604_800_000,
            open: Decimal::from(90 + (i % 15)),
            high: Decimal::from(95 + (i % 15)),
            low: Decimal::from(85 + (i % 15)),
            close: Decimal::from(92 + (i % 15)),
            volume: 1_250_000,
        })
        .collect();
    let d1_bars = wk_bars[..60].to_vec();
    let wk_snap = PriceHistorySnapshot {
        schema_version: 1,
        symbol: "TEST".into(),
        currency: "USD".into(),
        interval: "1wk".into(),
        range: "5y".into(),
        fetched_at_ms: 1_700_000_000_000,
        source_url: "https://example.com/wk".into(),
        bars: wk_bars,
    };
    let d1_snap = PriceHistorySnapshot {
        schema_version: 1,
        symbol: "TEST".into(),
        currency: "USD".into(),
        interval: "1d".into(),
        range: "1y".into(),
        fetched_at_ms: 1_700_000_000_000,
        source_url: "https://example.com/1d".into(),
        bars: d1_bars,
    };

    assert_eq!(
        select_kline_bars(
            Some(&wk_snap),
            Some(&d1_snap),
            ChartTimeframe::FiveYearWeekly
        )
        .len(),
        220
    );
    assert_eq!(
        select_kline_bars(
            Some(&wk_snap),
            Some(&d1_snap),
            ChartTimeframe::ThreeYearWeekly
        )
        .len(),
        156
    );
    assert_eq!(
        select_kline_bars(Some(&wk_snap), Some(&d1_snap), ChartTimeframe::OneYearDaily).len(),
        60
    );

    // Hover index mapping & Y-projection monotonicity
    assert_eq!(kline_hover_bar_index(-1.0, 500.0, 100), None);
    assert_eq!(kline_hover_bar_index(10.5, 500.0, 100), Some(0));
    assert_eq!(kline_hover_bar_index(495.0, 500.0, 100), Some(99));
    let y_high = kline_price_to_y(130.0, 80.0, 140.0, 228.0);
    let y_low = kline_price_to_y(90.0, 80.0, 140.0, 228.0);
    assert!(y_high < y_low);

    // Date & volume formatting
    assert_eq!(civil_ym_from_ms(1_700_000_000_000), "2023-11");
    assert_eq!(civil_ymd_from_ms(1_700_000_000_000), "2023-11-14");
    assert_eq!(fmt_volume_compact(1_550_000), "1.55M");
    assert_eq!(fmt_volume_compact(42_500), "42.5K");
}

#[test]
fn universe_scatter_coordinate_mapping_thresholds_and_hit_testing() {
    let empty_strikes = HashSet::new();
    let empty_buckets = HashMap::new();
    let unpriced = make_universe_row("0000000001", "NOPRICE", 5, Some(25), None, None, false);
    assert!(
        build_scatter_model(
            std::slice::from_ref(&unpriced),
            &empty_strikes,
            &empty_buckets,
            None,
        )
        .is_none()
    );

    let circle = make_universe_row("0000769397", "ADSK", 8, Some(32), Some(6), Some(15), true);
    let core_strike = make_universe_row(
        "0000000002",
        "COREHIT",
        6,
        Some(22),
        Some(9),
        Some(-12),
        true,
    );
    let watch_discount = make_universe_row(
        "0000000006",
        "WATCHDISC",
        6,
        Some(24),
        Some(8),
        Some(-10),
        true,
    );
    let non_circle_discount =
        make_universe_row("0000000007", "CHEAP", 6, Some(21), Some(8), Some(-8), false);
    let screened = make_universe_row("0000000003", "POOL", 5, Some(16), Some(4), Some(8), false);
    let stale_strike = make_universe_row(
        "0000000005",
        "STALE",
        6,
        Some(20),
        Some(8),
        Some(-18),
        false,
    );
    let outlier = make_universe_row(
        "0000000004",
        "HYPER",
        5,
        Some(250),
        Some(45),
        Some(5),
        false,
    );

    let fresh_strikes = HashSet::from([
        core_strike.cik.clone(),
        watch_discount.cik.clone(),
        non_circle_discount.cik.clone(),
    ]);
    let live_buckets = HashMap::from([
        ("ADSK".to_owned(), Bucket::Watch),
        ("COREHIT".to_owned(), Bucket::Core),
        ("WATCHDISC".to_owned(), Bucket::Watch),
    ]);
    let model = build_scatter_model(
        &[
            unpriced,
            outlier,
            circle,
            core_strike,
            watch_discount,
            non_circle_discount,
            stale_strike,
            screened,
        ],
        &fresh_strikes,
        &live_buckets,
        Some("0000769397"),
    )
    .expect("scatter model");

    assert_eq!(model.points.len(), 7);
    assert!(model.ref_roic_norm.is_some());
    assert!(model.ref_fcf_norm.is_some());
    assert_eq!(model.strike_count, 1);
    assert_eq!(model.watch_count, 3);
    assert_eq!(model.discount_count, 2);
    assert!(model.clipped_count >= 1);
    assert!(model.x_max <= 80.0);
    assert!(model.y_max <= 25.0);
    let core_pt = model.points.iter().find(|p| p.ticker == "COREHIT").unwrap();
    assert!(core_pt.in_strike_zone);
    assert!(!core_pt.in_watch_discount);
    let watch_pt = model
        .points
        .iter()
        .find(|p| p.ticker == "WATCHDISC")
        .unwrap();
    assert!(!watch_pt.in_strike_zone);
    assert!(watch_pt.in_watch_discount);
    let cheap_pt = model.points.iter().find(|p| p.ticker == "CHEAP").unwrap();
    assert!(!cheap_pt.in_strike_zone);
    assert!(cheap_pt.in_ref_discount);
    let stale_pt = model.points.iter().find(|p| p.ticker == "STALE").unwrap();
    assert!(!stale_pt.in_strike_zone);
    let hyper = model.points.iter().find(|p| p.ticker == "HYPER").unwrap();
    assert!(hyper.clipped);
    assert!((0.0..=1.0).contains(&hyper.x_norm));
    assert!((0.0..=1.0).contains(&hyper.y_norm));

    // 4% FCF reference line sits at y=4.0 inside [y_min, y_max].
    let expected_ref_fcf = ((4.0 - model.y_min) / (model.y_max - model.y_min)) as f32;
    assert!((model.ref_fcf_norm.unwrap_or(-1.0) - expected_ref_fcf).abs() < 1e-5);

    // Selected point must sit at the end so it paints on top and wins hit-tests.
    let last = model.points.last().expect("selected last");
    assert_eq!(last.cik, "0000769397");
    assert!(last.is_selected);

    let (sel_x, sel_y) = scatter_point_px(last.x_norm, last.y_norm, 600.0, 116.0);
    let hit = hit_test_scatter_point(&model.points, sel_x + 2.0, sel_y - 2.0, 600.0, 116.0, 14.0);
    assert_eq!(hit, Some(model.points.len() - 1));
    assert_eq!(
        hit_test_scatter_point(&model.points, -10.0, 50.0, 600.0, 116.0, 14.0),
        None
    );
}

#[test]
fn fmt_pct_clean_clamps_near_zero_and_handles_none() {
    assert_eq!(
        fmt_pct_clean(Some(Decimal::new(-2, 3)), true),
        ("0.00%".into(), 0)
    );
    assert_eq!(
        fmt_pct_clean(Some(Decimal::new(4, 3)), false),
        ("0.00%".into(), 0)
    );
    assert_eq!(
        fmt_pct_clean(Some(Decimal::new(-690, 2)), true),
        ("-6.90%".into(), -1)
    );
    assert_eq!(
        fmt_pct_clean(Some(Decimal::new(215, 2)), true),
        ("+2.15%".into(), 1)
    );
    assert_eq!(fmt_pct_clean(None, false), ("—".into(), 0));
}

#[test]
fn sort_reports_puts_none_last_in_both_directions() {
    let a = make_rep(
        "AAPL",
        Bucket::Core,
        "消费生态 / 硬件",
        Some(Decimal::from(90)),
        Some(Decimal::from(135)),
    );
    let b = make_rep("DSY.PA", Bucket::Watch, "工业软件 / CATIA", None, None);
    let c = make_rep(
        "PTC",
        Bucket::Core,
        "工业软件 / PLM",
        Some(Decimal::from(12)),
        Some(Decimal::from(80)),
    );

    let mut rows_desc = vec![&a, &b, &c];
    sort_reports(&mut rows_desc, SortCol::Roic, false);
    assert_eq!(
        rows_desc
            .iter()
            .map(|r| r.ticker.as_str())
            .collect::<Vec<_>>(),
        vec!["AAPL", "PTC", "DSY.PA"]
    );

    let mut rows_asc = vec![&b, &a, &c];
    sort_reports(&mut rows_asc, SortCol::Roic, true);
    assert_eq!(
        rows_asc
            .iter()
            .map(|r| r.ticker.as_str())
            .collect::<Vec<_>>(),
        vec!["PTC", "AAPL", "DSY.PA"]
    );

    let mut rows_margin = vec![&b, &a, &c];
    sort_reports(&mut rows_margin, SortCol::Margin, true);
    assert_eq!(
        rows_margin
            .iter()
            .map(|r| r.ticker.as_str())
            .collect::<Vec<_>>(),
        vec!["PTC", "AAPL", "DSY.PA"]
    );
}

#[test]
fn primary_circle_tag_extracts_shared_domain_and_filters_baskets() {
    let adsk = make_rep(
        "ADSK",
        Bucket::Core,
        "工业软件 / CAD",
        Some(Decimal::from(40)),
        Some(Decimal::from(30)),
    );
    let ptc = make_rep(
        "PTC",
        Bucket::Core,
        "工业软件 / PLM+CAD",
        Some(Decimal::from(12)),
        Some(Decimal::from(-5)),
    );
    let dsy = make_rep("DSY.PA", Bucket::Watch, "工业软件 / 3DX", None, None);
    let cost = make_rep(
        "COST",
        Bucket::Watch,
        "会员制零售 / 标杆",
        Some(Decimal::from(35)),
        Some(Decimal::from(90)),
    );
    let reports = vec![adsk, ptc, dsy, cost];

    let tags = collect_circle_tags(&reports);
    assert_eq!(tags[0], ("工业软件".to_owned(), 3));

    let core_ind = filter_reports_for_basket(
        &reports,
        Bucket::Core,
        Some("工业软件"),
        StatusQuickFilter::StrikeOnly,
        SortCol::Default,
        false,
    );
    assert_eq!(core_ind.len(), 1);
    assert_eq!(core_ind[0].ticker, "PTC");

    let watch_ind = filter_reports_for_basket(
        &reports,
        Bucket::Watch,
        Some("工业软件"),
        StatusQuickFilter::All,
        SortCol::Default,
        false,
    );
    assert_eq!(watch_ind.len(), 1);
    assert_eq!(watch_ind[0].ticker, "DSY.PA");
}

#[test]
fn today_pulse_highlights_core_strike_red_and_watch_counts() {
    let strike_core = make_rep(
        "ADSK",
        Bucket::Core,
        "工业软件",
        Some(Decimal::from(40)),
        Some(Decimal::from(-8)),
    );
    let mut red_core = make_rep(
        "GOOGL",
        Bucket::Core,
        "搜索",
        Some(Decimal::from(35)),
        Some(Decimal::from(40)),
    );
    red_core.status = StrikeZoneStatus::WarningBlocked;
    let watch1 = make_rep("COST", Bucket::Watch, "零售", None, None);
    let mut out_strike = make_rep("INTC", Bucket::Out, "芯片", None, Some(Decimal::from(-10)));
    out_strike.status = StrikeZoneStatus::InStrikeZone;

    let pulse = compute_today_pulse(&[strike_core, red_core, watch1, out_strike]);
    assert_eq!(pulse.strike_tickers, vec!["ADSK".to_owned()]);
    assert_eq!(pulse.red_core_tickers, vec!["GOOGL".to_owned()]);
    assert_eq!(pulse.watch_count, 1);
}

#[test]
fn compute_kline_domain_includes_strike_and_handles_empty() {
    assert!(compute_kline_domain(&[], Some(Decimal::from(100)), None).is_none());

    let bars = vec![
        OhlcBar {
            ts_ms: 1,
            open: Decimal::from(150),
            high: Decimal::from(210),
            low: Decimal::from(140),
            close: Decimal::from(195),
            volume: 5000,
        },
        OhlcBar {
            ts_ms: 2,
            open: Decimal::from(195),
            high: Decimal::from(240),
            low: Decimal::from(180),
            close: Decimal::from(220),
            volume: 8200,
        },
    ];

    let (ymin, ymax, maxv) =
        compute_kline_domain(&bars, Some(Decimal::from(120)), Some(Decimal::from(145))).unwrap();
    assert!(ymin < 120.0);
    assert!(ymax > 240.0);
    assert_eq!(maxv, 8200);

    let (ymin2, ymax2, _) = compute_kline_domain(&bars, Some(Decimal::from(30)), None).unwrap();
    assert!(ymin2 > 110.0);
    assert!(ymax2 > 240.0);
}

#[test]
fn filter_palette_matches_ticker_circle_and_commands() {
    let items = vec![
        PaletteItem {
            group: "DOSSIER".into(),
            title: "AAPL  Apple Inc. [IN]".into(),
            subtitle: "#消费生态 · 耐心等待".into(),
            shortcut: Some("↵"),
            dot_color: EMERALD_FG,
            action: PaletteAction::OpenDossier("AAPL".into()),
        },
        PaletteItem {
            group: "VIEW".into(),
            title: "XBRL 底表 · 多年原账与公式审计".into(),
            subtitle: "查看 AAPL 算术推导与 SHA-256 溯源".into(),
            shortcut: Some("i"),
            dot_color: SKY_FG,
            action: PaletteAction::ToggleInspector,
        },
        PaletteItem {
            group: "ALAN".into(),
            title: "Alan 审讯 · AAPL".into(),
            subtitle: "独立 AI 幕僚".into(),
            shortcut: None,
            dot_color: VIOLET_FG,
            action: PaletteAction::OpenAgent("AAPL".into()),
        },
    ];

    assert_eq!(filter_palette_items(&items, "").len(), 3);
    let aapl = filter_palette_items(&items, "aapl");
    assert_eq!(aapl.len(), 3);
    let xbrl = filter_palette_items(&items, "xbrl 审计");
    assert_eq!(xbrl.len(), 1);
    assert_eq!(xbrl[0].action, PaletteAction::ToggleInspector);
    assert!(filter_palette_items(&items, "nonexistent-ticker").is_empty());
}

#[test]
fn alan_interrogator_tape_and_evidence_wire_cleanly() {
    let rep = make_rep(
        "AAPL",
        Bucket::Core,
        "消费生态",
        Some(Decimal::from(150)),
        Some(Decimal::from(15)),
    );
    let reports = vec![rep];
    let dossiers = HashMap::new();
    let mut streaming = true;
    let mut status_hint = Some("正在连接…".to_string());
    let mut messages = vec![AgentUiMessage {
        id: "a1".into(),
        role: AgentMessageRole::Assistant,
        raw_text: String::new(),
        text: String::new(),
        tokens: Vec::new(),
        streaming: true,
    }];
    let mut tape = Vec::new();
    let mut seq = 2usize;

    let events = [
        InterrogatorEvent::ToolStarted {
            call_id: "c1".into(),
            name: "m3_report".into(),
            title: "AAPL".into(),
        },
        InterrogatorEvent::ToolFinished {
            call_id: "c1".into(),
            name: "m3_report".into(),
            status: "completed".into(),
            preview: "{\"ticker\":\"AAPL\"}".into(),
        },
        InterrogatorEvent::ToolStarted {
            call_id: "c2".into(),
            name: "m3_update_draft".into(),
            title: "guard".into(),
        },
        InterrogatorEvent::ToolFinished {
            call_id: "c2".into(),
            name: "m3_update_draft".into(),
            status: "error".into(),
            preview: "红线拦截：human_judgment 不可写入".into(),
        },
        InterrogatorEvent::TextDelta {
            submission_id: Some("s1".into()),
            chunk: "已核对 [report:AAPL] 与 [xbrl:AAPL]。".into(),
            is_final: false,
        },
        InterrogatorEvent::TurnDone {
            submission_id: "s1".into(),
            completed: true,
            error: None,
        },
    ];

    let mut reload = false;
    for ev in &events {
        if apply_interrogator_event(
            &mut streaming,
            &mut status_hint,
            &mut messages,
            &mut tape,
            &mut seq,
            ev,
            "AAPL",
            &reports,
            &dossiers,
            UiLang::Zh,
        ) {
            reload = true;
        }
    }

    assert!(reload);
    assert!(!streaming);
    assert_eq!(tape.len(), 3);
    assert_eq!(tape[0].kind, TuringTapeKind::Tool);
    assert_eq!(tape[0].status, "completed");
    assert_eq!(tape[1].kind, TuringTapeKind::Policy);
    assert_eq!(tape[1].status, "denied");
    assert_eq!(tape[2].kind, TuringTapeKind::Out);
    assert_eq!(messages[0].tokens.len(), 2);
    assert_eq!(messages[0].tokens[0].id, "report:AAPL");
    assert_eq!(messages[0].tokens[1].id, "xbrl:AAPL");
}

#[test]
fn universe_view_state_presets_and_toggles_build_accurate_filters() {
    let mut state = UniverseViewState::default();
    assert!(state.is_default());
    assert!(state.require_5y_history);
    let f0 = state.to_lake_filter();
    assert!(f0.exclude_financials);
    assert_eq!(f0.min_years_of_data, Some(5));
    assert_eq!(f0.sort_by, UniverseSortBy::QualityScore);
    assert!(!f0.sort_asc);
    assert!(f0.query.is_none());

    state.toggle_require_5y_history();
    assert!(!state.require_5y_history);
    assert!(!state.is_default());
    assert_eq!(state.to_lake_filter().min_years_of_data, None);

    state.query = "  software ".into();
    state.apply_preset(UniversePreset::HighRoicCompounders);
    assert!(state.require_5y_history);
    assert!(!state.is_default());
    let f1 = state.to_lake_filter();
    assert_eq!(f1.min_roic_5y, Some(Decimal::from(20)));
    assert_eq!(f1.min_years_of_data, Some(5));
    assert!(f1.positive_strict_oe_only);
    assert_eq!(f1.sort_by, UniverseSortBy::Roic5yAvg);
    assert_eq!(f1.query.as_deref(), Some("software"));

    state.apply_preset(UniversePreset::LowSbcCashCows);
    assert!(state.require_5y_history);
    let f2 = state.to_lake_filter();
    assert_eq!(f2.min_roic_5y, Some(Decimal::from(15)));
    assert_eq!(f2.max_sbc_to_ocf, Some(Decimal::from(10)));
    assert_eq!(f2.max_share_change_3y, Some(Decimal::from(2)));
    assert_eq!(f2.max_net_debt_to_oe, Some(Decimal::from(3)));
    assert_eq!(f2.min_years_of_data, Some(5));
    assert_eq!(f2.sort_by, UniverseSortBy::StrictFcfYield);

    state.apply_preset(UniversePreset::StrikeZone);
    assert!(state.require_5y_history);
    state.toggle_exclude_financials();
    let f3 = state.to_lake_filter();
    assert!(!f3.exclude_financials);
    assert_eq!(f3.min_years_of_data, Some(5));
    assert!(f3.strike_zone_only);
    assert!(f3.in_price_pool_only);
    assert_eq!(f3.sort_by, UniverseSortBy::DistanceToStrike);
    assert!(f3.sort_asc);

    state.toggle_sort(UniverseSortBy::DistanceToStrike);
    assert!(!state.sort_asc);
    state.toggle_sort(UniverseSortBy::Ticker);
    assert!(state.sort_asc);

    state.reset();
    assert!(state.is_default());
    assert!(state.exclude_financials);
    assert!(state.require_5y_history);

    let short_hist =
        make_universe_row("0000000099", "NEWIPO", 3, Some(30), Some(6), Some(5), false);
    let full_hist = make_universe_row("0000000100", "MATURE", 5, Some(30), Some(6), Some(5), false);
    let guarded = apply_ui_row_guards(vec![short_hist.clone(), full_hist.clone()], true);
    assert_eq!(guarded.len(), 1);
    assert_eq!(guarded[0].cik, "0000000100");
    assert_eq!(
        apply_ui_row_guards(vec![short_hist, full_hist], false).len(),
        2
    );
}

#[test]
fn universe_empty_lake_detection_handles_missing_and_zero_company_states() {
    assert!(is_lake_empty(false, None));
    assert!(is_lake_empty(true, None));
    assert!(is_lake_empty(true, Some(&UniverseSummary::default())));
    assert!(!is_lake_empty(
        true,
        Some(&UniverseSummary {
            total_companies: 120,
            ..UniverseSummary::default()
        })
    ));
}

#[test]
fn universe_palette_action_matches_chinese_and_english_queries() {
    let items = vec![
        PaletteItem {
            group: "VIEW".into(),
            title: "全市场雷达 · US Lakehouse L0".into(),
            subtitle: "DuckDB 全美股筛选、ROIC × FCF 散点图与一键入观察池".into(),
            shortcut: Some("⌘2"),
            dot_color: SKY_FG,
            action: PaletteAction::SwitchTab(WorkspaceTab::Universe),
        },
        PaletteItem {
            group: "DATA".into(),
            title: "同步全美股 L0 湖仓 (SEC Bulk + 价格分层)".into(),
            subtitle: "下载 companyfacts.zip".into(),
            shortcut: None,
            dot_color: SKY_FG,
            action: PaletteAction::SyncUniverseNow,
        },
    ];

    let view_hits = filter_palette_items(&items, "全市场雷达");
    assert_eq!(view_hits.len(), 1);
    assert_eq!(
        view_hits[0].action,
        PaletteAction::SwitchTab(WorkspaceTab::Universe)
    );

    let l0_hits = filter_palette_items(&items, "l0");
    assert_eq!(l0_hits.len(), 2);
}

#[test]
fn fmt_money_compact_opt_and_roic_note_render_unavailable_values_as_dash() {
    assert_eq!(fmt_money_compact_opt(None, "USD"), "—");
    assert_eq!(fmt_money_compact_opt(Some(Decimal::ZERO), "USD"), "$0");
    assert_eq!(
        fmt_money_compact_opt(Some(Decimal::from(1_500_000_000i64)), "USD"),
        "$1.50B"
    );
    assert_eq!(
        fmt_money_compact_opt(Some(Decimal::from(-25_000_000i64)), "USD"),
        "-$25.0M"
    );

    assert_eq!(
        roic_unavailable_label(Some("total_debt_unavailable")),
        "— (Debt Unavailable)"
    );
    assert_eq!(
        roic_unavailable_label(Some("cash_and_st_unavailable")),
        "— (Cash Unavailable)"
    );
    assert_eq!(
        roic_unavailable_label(Some("tax_expense_unavailable")),
        "— (Tax Unavailable)"
    );
    assert_eq!(
        roic_unavailable_label(Some("net_cash_exceeds_book_capital")),
        "Net Cash > Book Capital"
    );
    assert_eq!(roic_unavailable_label(None), "—");
}

#[test]
fn inbox_filters_navigation_and_auto_catchup_guards_work() {
    let s1 = make_inbox_signal(
        "s1",
        SignalKind::Discovery,
        SignalStatus::Unread,
        "PTC",
        0.92,
    );
    let s2 = make_inbox_signal("s2", SignalKind::Ripple, SignalStatus::Unread, "ADSK", 0.85);
    let s3 = make_inbox_signal("s3", SignalKind::Strike, SignalStatus::Watch, "CDNS", 0.80);
    let s4 = make_inbox_signal(
        "s4",
        SignalKind::RedFlag,
        SignalStatus::Unread,
        "INTC",
        0.78,
    );
    let s5 = make_inbox_signal(
        "s5",
        SignalKind::Discovery,
        SignalStatus::Archived,
        "IBM",
        0.50,
    );
    let signals = vec![s1, s2, s3, s4, s5];

    assert_eq!(count_inbox_filter(&signals, InboxFilter::Unread), 3);
    assert_eq!(count_inbox_filter(&signals, InboxFilter::All), 5);
    assert_eq!(count_inbox_filter(&signals, InboxFilter::Discovery), 1);
    assert_eq!(count_inbox_filter(&signals, InboxFilter::Ripple), 1);
    assert_eq!(
        count_inbox_filter(&signals, InboxFilter::StrikeAndRedFlag),
        2
    );
    assert_eq!(count_inbox_filter(&signals, InboxFilter::Archived), 1);

    let unread = filter_inbox_signals(&signals, InboxFilter::Unread);
    let (idx0, active0) = resolve_active_inbox_signal(&unread, None, 0).unwrap();
    assert_eq!(idx0, 0);
    assert_eq!(active0.signal_id, "s1");

    let (idx1, id1) = step_inbox_selection(&unread, Some(&active0.signal_id), idx0, 1).unwrap();
    assert_eq!(idx1, 1);
    assert_eq!(id1, "s2");

    let (idx2, id2) = step_inbox_selection(&unread, Some(&id1), idx1, 5).unwrap();
    assert_eq!(idx2, 2);
    assert_eq!(id2, "s4");

    let (idx_back, id_back) = step_inbox_selection(&unread, Some(&id2), idx2, -10).unwrap();
    assert_eq!(idx_back, 0);
    assert_eq!(id_back, "s1");

    assert_eq!(
        signal_kind_badge_for(SignalKind::Ripple, UiLang::Zh).0,
        "隐空间传导"
    );
    assert_eq!(
        signal_status_badge_for(SignalStatus::Researching, UiLang::Zh).0,
        "Alan 研判"
    );

    let state = InboxViewState::default();
    assert_eq!(state.filter, InboxFilter::Unread);

    assert!(should_skip_auto_catchup(true));
    assert!(should_skip_auto_catchup_with(true, None, true));
    assert!(should_skip_auto_catchup_with(false, None, false));
    assert!(should_skip_auto_catchup_with(false, Some("1"), true));
    assert!(should_skip_auto_catchup_with(false, Some("true"), true));
    assert!(!should_skip_auto_catchup_with(false, Some("0"), true));
    assert!(!should_skip_auto_catchup_with(false, None, true));
}

#[test]
fn universe_similar_search_state_and_palette_actions_wire_cleanly() {
    let mut state = UniverseViewState::default();
    assert_eq!(state.search_mode, UniverseSearchMode::Keyword);
    assert!(!state.similar_as_ticker);

    state.apply_preset(UniversePreset::LowSbcCashCows);
    state.start_similar_for_ticker("adsk");
    assert_eq!(state.search_mode, UniverseSearchMode::Similar);
    assert!(state.similar_as_ticker);
    assert_eq!(state.query, "ADSK");
    assert!(!state.is_default());

    let sim_filter = state.to_similar_filter();
    assert_eq!(sim_filter.min_roic_5y, Some(Decimal::from(15)));
    assert_eq!(sim_filter.max_sbc_to_ocf, Some(Decimal::from(10)));
    assert!(sim_filter.exclude_financials);
    assert!(sim_filter.positive_strict_oe_only);
    assert_eq!(sim_filter.limit, 50);

    state.set_search_mode(UniverseSearchMode::Keyword);
    assert_eq!(state.search_mode, UniverseSearchMode::Keyword);
    assert!(!state.similar_as_ticker);

    let items = vec![
        PaletteItem {
            group: "VIEW".into(),
            title: "简报收件箱 · Event-Driven Inbox".into(),
            subtitle: "新浮现、隐空间传导与击球红灯待审讯信号".into(),
            shortcut: Some("⌘1"),
            dot_color: EMERALD_FG,
            action: PaletteAction::SwitchTab(WorkspaceTab::Inbox),
        },
        PaletteItem {
            group: "DATA".into(),
            title: "追平事件流 · L1 SEC Filings / News / 语义索引".into(),
            subtitle: "0 Flagship Token".into(),
            shortcut: Some("r"),
            dot_color: EMERALD_FG,
            action: PaletteAction::CatchupEvents,
        },
        PaletteItem {
            group: "SEARCH".into(),
            title: "混合语义相似搜索 · Lookalike Discovery".into(),
            subtitle: "按商业模式描述或 Ticker 检索".into(),
            shortcut: None,
            dot_color: VIOLET_FG,
            action: PaletteAction::FocusSimilarSearch,
        },
    ];

    assert_eq!(
        filter_palette_items(&items, "inbox")[0].action,
        PaletteAction::SwitchTab(WorkspaceTab::Inbox)
    );
    assert_eq!(
        filter_palette_items(&items, "追平")[0].action,
        PaletteAction::CatchupEvents
    );
    assert_eq!(
        filter_palette_items(&items, "lookalike")[0].action,
        PaletteAction::FocusSimilarSearch
    );
}

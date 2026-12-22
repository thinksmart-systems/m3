use super::*;

// ── Top Telemetry Header & Sync Controls ─────────────────────────────────────

pub(super) fn render_universe_summary_strip(store: AppStore) -> View {
    view_header_strip()
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .min_w(px(0.0))
                .overflow_hidden()
                .child(summary_stat(
                    move || store.lang.get().t("覆盖美股", "US Universe").to_owned(),
                    move || {
                        let l = store.lang.get();
                        store.universe_summary.with(|s| {
                            let sum = s.as_ref();
                            let total = sum.map(|x| x.total_companies).unwrap_or(0);
                            let parsed = sum.map(|x| x.parsed_financial_companies).unwrap_or(0);
                            match l {
                                UiLang::Zh => format!("{total} (解析 {parsed})"),
                                UiLang::En => format!("{total} ({parsed} parsed)"),
                            }
                        })
                    },
                    move || INK_HERO,
                ))
                .child(v_divider())
                .child(summary_stat(
                    move || store.lang.get().t("质量池", "Quality").to_owned(),
                    move || {
                        store.universe_summary.with(|s| {
                            format!("{}", s.as_ref().map(|x| x.quality_pool_count).unwrap_or(0))
                        })
                    },
                    move || SKY_FG,
                ))
                .child(v_divider())
                .child(summary_stat(
                    move || store.lang.get().t("已估值", "Priced").to_owned(),
                    move || {
                        store.universe_summary.with(|s| {
                            format!("{}", s.as_ref().map(|x| x.priced_count).unwrap_or(0))
                        })
                    },
                    move || INK_PRIMARY,
                ))
                .child(v_divider())
                .child(summary_stat(
                    move || store.lang.get().t("≤18x 折价", "≤18x Ref").to_owned(),
                    move || {
                        store.universe_summary.with(|s| {
                            format!("{}", s.as_ref().map(|x| x.strike_zone_count).unwrap_or(0))
                        })
                    },
                    move || {
                        let n = store
                            .universe_summary
                            .with(|s| s.as_ref().map(|x| x.strike_zone_count).unwrap_or(0));
                        if n > 0 { GOLD_FG } else { INK_MUTED }
                    },
                ))
                .child(v_divider())
                .child(summary_stat(
                    move || store.lang.get().t("上次同步", "Last Sync").to_owned(),
                    move || {
                        let l = store.lang.get();
                        store.universe_summary.with(|s| {
                            let ts = s
                                .as_ref()
                                .and_then(|x| x.last_sec_sync_ms.or(x.last_price_sync_ms));
                            fmt_time_cn_for(ts, l)
                        })
                    },
                    move || INK_SECONDARY,
                )),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(when(
                    move || store.universe_sync_progress.with(|p| p.is_some()),
                    move || {
                        view()
                            .max_w(px(220.0))
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded_xs()
                            .bg(rgba(SKY_BG))
                            .border_1()
                            .border_color(rgba(SKY_BORDER))
                            .child(
                                text(move || {
                                    store.universe_sync_progress.get().unwrap_or_default()
                                })
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(SKY_FG))
                                .truncate()
                                .number_of_lines(1),
                            )
                    },
                ))
                .child(action_button(
                    move || store.lang.get().t("刷新", "Refresh").to_owned(),
                    false,
                    move || store.reload_universe_from_lake(),
                ))
                .child(sync_action_pill(
                    move || {
                        let l = store.lang.get();
                        if store.universe_syncing.get() {
                            l.t("同步中…", "Syncing…").to_owned()
                        } else {
                            l.t("全量 SEC", "Full SEC").to_owned()
                        }
                    },
                    false,
                    move || store.universe_syncing.get(),
                    move || store.start_universe_sync(true),
                ))
                .child(sync_action_pill(
                    move || {
                        let l = store.lang.get();
                        if store.universe_syncing.get() {
                            l.t("L0 同步中…", "Syncing L0…").to_owned()
                        } else {
                            l.t("同步 L0", "Sync L0").to_owned()
                        }
                    },
                    true,
                    move || store.universe_syncing.get(),
                    move || store.start_universe_sync(false),
                )),
        )
}

fn summary_stat(
    label: impl Fn() -> String + 'static,
    value: impl Fn() -> String + 'static,
    color: impl Fn() -> u32 + 'static,
) -> View {
    view()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(5.0))
        .child(
            text(label)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED))
                .number_of_lines(1),
        )
        .child(
            text(value)
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::BOLD)
                .text_color(move || rgb(color()))
                .tabular_nums()
                .number_of_lines(1),
        )
}

pub(super) fn sync_action_pill(
    label: impl Fn() -> String + 'static,
    primary: bool,
    disabled: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    view()
        .px(px(10.0))
        .py(px(4.0))
        .rounded_sm()
        .cursor_pointer()
        .border_1()
        .bg(move || {
            if disabled() || !primary {
                rgb(BG_WELL)
            } else {
                rgb(CTA_BG)
            }
        })
        .border_color(move || {
            if disabled() {
                rgb(BORDER_SUBTLE)
            } else if primary {
                rgb(CTA_BG)
            } else {
                rgb(BORDER_PILL)
            }
        })
        .hover(move |s| {
            if disabled() {
                s.bg(rgb(BG_WELL))
            } else if primary {
                s.bg(rgb(CTA_BG_HOVER))
            } else {
                s.bg(rgb(BG_HOVER))
            }
        })
        .on_press(move || {
            if !disabled() {
                on_press();
            }
        })
        .child(
            text(label)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    rgb(if disabled() {
                        INK_MUTED
                    } else if primary {
                        CTA_INK
                    } else {
                        INK_PRIMARY
                    })
                })
                .number_of_lines(1),
        )
}

pub(super) fn render_universe_error_banner(store: AppStore) -> View {
    view()
        .px(px(16.0))
        .py(px(8.0))
        .bg(rgba(CORAL_BG))
        .border_b_1()
        .border_color(rgba(CORAL_BORDER))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            text(move || {
                let raw = store.universe_error.get().unwrap_or_default();
                crate::format::format_data_source_error(&raw, store.lang.get())
            })
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(CORAL_FG))
            .flex_1()
            .min_w(px(0.0)),
        )
        .child(action_button(
            move || store.lang.get().t("重试", "Retry").to_owned(),
            false,
            move || store.reload_universe_from_lake(),
        ))
}

// ── Screening Presets, Boolean Filters & IME-Safe Dual-Mode Search ───────────

pub(super) fn render_universe_filter_strip(store: AppStore) -> View {
    view_filter_strip()
        .gap(px(10.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .flex_1()
                .min_w(px(0.0))
                .children(
                    UniversePreset::all()
                        .into_iter()
                        .map(|preset| preset_chip(store, preset)),
                )
                .child(v_divider())
                .child(filter_toggle_chip(
                    move || {
                        store
                            .lang
                            .get()
                            .t("剔除金融业", "Excl. Financials")
                            .to_owned()
                    },
                    move || store.universe_state.with(|s| s.exclude_financials),
                    true,
                    move || {
                        store
                            .universe_state
                            .update(|s| s.toggle_exclude_financials());
                        store.reload_universe_from_lake();
                    },
                ))
                .child(filter_toggle_chip(
                    move || store.lang.get().t("5Y+ 完整财报", "5Y+ Filings").to_owned(),
                    move || store.universe_state.with(|s| s.require_5y_history),
                    true,
                    move || {
                        store
                            .universe_state
                            .update(|s| s.toggle_require_5y_history());
                        store.reload_universe_from_lake();
                    },
                ))
                .child(filter_toggle_chip(
                    move || store.lang.get().t("仅看报价池", "Priced Only").to_owned(),
                    move || store.universe_state.with(|s| s.in_price_pool_only),
                    false,
                    move || {
                        store
                            .universe_state
                            .update(|s| s.toggle_in_price_pool_only());
                        store.reload_universe_from_lake();
                    },
                )),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(
                    seg_group()
                        .child(reactive_mode_tab(
                            store,
                            UniverseSearchMode::Keyword,
                            (SKY_FG, SKY_BG),
                        ))
                        .child(reactive_mode_tab(
                            store,
                            UniverseSearchMode::Similar,
                            (VIOLET_FG, VIOLET_BG),
                        )),
                )
                .child(render_universe_search_box(store))
                .child(when(
                    move || store.universe_state.with(|s| !s.is_default()),
                    move || {
                        view()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded_xs()
                            .bg(rgba(GOLD_BG))
                            .border_1()
                            .border_color(rgba(GOLD_BORDER))
                            .hover(|s| s.bg(rgb(BG_HOVER)))
                            .cursor_pointer()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .on_press(move || {
                                store.universe_state.update(|s| s.reset());
                                store.reload_universe_from_lake();
                            })
                            .child(icon(ICON_CLOSE, 11.0).text_color(rgb(GOLD_FG)))
                            .child(
                                text(move || store.lang.get().t("重置", "Reset").to_owned())
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(GOLD_FG))
                                    .number_of_lines(1),
                            )
                    },
                )),
        )
}

fn preset_chip(store: AppStore, preset: UniversePreset) -> View {
    let active = move || store.universe_state.with(|s| s.preset == preset);
    let preset_parts = nsh_ui_sdk::use_part::<nsh_ui_sdk::SelectParts>(
        crate::agent_bridge::ids::WORKSPACE_UNIVERSE_PRESET,
    );
    view()
        .px(px(10.0))
        .py(px(4.0))
        .rounded_xs()
        .cursor_pointer()
        .border_1()
        .bg(move || {
            if active() {
                rgba(SKY_BG)
            } else {
                rgb(BG_SURFACE)
            }
        })
        .border_color(move || {
            if active() {
                rgba(SKY_BORDER)
            } else {
                rgb(BORDER_SUBTLE)
            }
        })
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .on_press(move || {
            if let Some(ref p) = preset_parts {
                let _ = p.select(nsh_ui_sdk::AgentChoice::to_wire(&preset));
            } else {
                store.apply_universe_preset(preset);
            }
        })
        .child(
            text(move || preset.label_for(store.lang.get()).to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || rgb(if active() { SKY_FG } else { INK_SECONDARY }))
                .number_of_lines(1),
        )
}

fn filter_toggle_chip(
    label: impl Fn() -> String + 'static,
    active: impl Fn() -> bool + Copy + 'static,
    emerald_accent: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let (fg_on, bg_on, br_on) = if emerald_accent {
        (EMERALD_FG, rgba(EMERALD_BG), rgba(EMERALD_BORDER))
    } else {
        (INK_HERO, rgb(BG_HOVER), rgb(BORDER_PILL))
    };
    let mut row = view()
        .px(px(8.0))
        .py(px(4.0))
        .rounded_xs()
        .cursor_pointer()
        .border_1()
        .bg(move || if active() { bg_on } else { rgb(BG_SURFACE) })
        .border_color(move || if active() { br_on } else { rgb(BORDER_SUBTLE) })
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .on_press(on_press);
    if emerald_accent {
        row = row.child(
            view()
                .w(px(5.0))
                .h(px(5.0))
                .rounded_full()
                .bg(move || rgb(if active() { fg_on } else { INK_MUTED })),
        );
    }
    row.child(
        text(label)
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(move || rgb(if active() { fg_on } else { INK_MUTED }))
            .number_of_lines(1),
    )
}

fn reactive_mode_tab(store: AppStore, mode: UniverseSearchMode, accent: (u32, u32)) -> View {
    let active = move || store.universe_state.with(|s| s.search_mode == mode);
    view()
        .px(px(10.0))
        .py(px(4.0))
        .rounded_sm()
        .cursor_pointer()
        .bg(move || {
            if active() {
                rgba(accent.1)
            } else {
                rgba(0x00000000)
            }
        })
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .on_press(move || store.set_universe_search_mode(mode))
        .child(
            text(move || mode.label_for(store.lang.get()).to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || rgb(if active() { accent.0 } else { INK_MUTED }))
                .number_of_lines(1),
        )
}

fn render_universe_search_box(store: AppStore) -> View {
    let input_parts = nsh_ui_sdk::use_part::<nsh_ui_sdk::InputParts>(
        crate::agent_bridge::ids::WORKSPACE_UNIVERSE_QUERY,
    );
    let clear_parts = input_parts.clone();
    let input_node = styled_input(
        move || store.universe_state.with(|s| s.query.clone()),
        move || {
            let l = store.lang.get();
            match store.universe_state.with(|s| s.search_mode) {
                UniverseSearchMode::Keyword => l
                    .t(
                        "搜索 Ticker / 公司名 / SIC…",
                        "Search ticker / company / SIC…",
                    )
                    .to_owned(),
                UniverseSearchMode::Similar => l
                    .t(
                        "输入业务描述或 Ticker 找相似…",
                        "Describe business or ticker…",
                    )
                    .to_owned(),
            }
        },
        true,
    )
    .flex_1()
    .min_w(px(0.0))
    .border_none()
    .bg(rgba(0x00000000))
    .px(px(2.0))
    .py(px(2.0))
    .text_size(px(TEXT_XS));
    let input_node = if let Some(ref ip) = input_parts {
        ip.bind_text_input(input_node)
    } else {
        input_node.on_change(move |val: &str| {
            let changed = store.universe_state.with_untracked(|s| s.query != val);
            if changed {
                store.set_universe_query(val.to_owned());
            }
        })
    }
    .on_submit(move |val: &str| {
        store.set_universe_query(val.to_owned());
    });

    view()
        .w(px(270.0))
        .rounded_sm()
        .bg(rgb(BG_VIEWPORT))
        .border_1()
        .border_color(move || {
            let mode = store.universe_state.with(|s| s.search_mode);
            if mode == UniverseSearchMode::Similar {
                rgba(VIOLET_BORDER)
            } else {
                rgb(BORDER_PILL)
            }
        })
        .px(px(8.0))
        .py(px(3.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(input_node)
        .child(when(
            move || store.universe_search_running.get(),
            move || {
                view()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded_xs()
                    .bg(rgba(VIOLET_BG))
                    .child(
                        text(move || store.lang.get().t("检索中", "Busy").to_owned())
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(VIOLET_FG)),
                    )
            },
        ))
        .child(when(
            move || {
                !store.universe_search_running.get()
                    && store
                        .universe_state
                        .with(|s| s.search_mode == UniverseSearchMode::Similar)
                    && store.universe_similar_query_ms.get().is_some()
            },
            move || {
                text(move || {
                    store
                        .universe_similar_query_ms
                        .get()
                        .map(|ms| format!("{ms}ms"))
                        .unwrap_or_default()
                })
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(VIOLET_FG))
            },
        ))
        .child(when(
            move || store.universe_state.with(|s| !s.query.is_empty()),
            move || {
                let clear_btn = view()
                    .px(px(4.0))
                    .py(px(1.0))
                    .rounded_xs()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .child(icon(ICON_CLOSE, 11.0).text_color(rgb(INK_MUTED)));
                if let Some(ref ip) = clear_parts {
                    ip.bind_clear_button(clear_btn, "Clear Universe Search")
                } else {
                    clear_btn.on_press(move || store.set_universe_query(String::new()))
                }
            },
        ))
}

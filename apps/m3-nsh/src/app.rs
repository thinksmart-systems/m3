//! Root M3 shell: Antigravity-style unified topbar, Message Box, collapsible sidebar, shortcuts, and viewport.

mod message_box;
mod shortcuts;
mod statusline;
mod topbar;

use self::message_box::render_message_box_popover;
use self::shortcuts::register_keyboard_shortcuts;
use self::statusline::render_statusline;
use self::topbar::render_unified_topbar;
use crate::components::{action_button, animate_shell_spring, badge_pill, icon_button};
use crate::format::fmt_price;
use crate::icons::{ICON_ALERT, ICON_CLOSE, icon};
use crate::palette::morphing_topbar_command_box;
use crate::platform_desktop::{
    bind_live_application_menu, bind_live_system_tray, install_smoked_black_glass_backdrop,
    main_window_attributes, set_macos_dock_visible, show_company_context_menu,
};
use crate::stores::{AlanStageMode, AppStore, WorkspaceTab};
use crate::theme::*;
use crate::views::{
    agent::alan_canvas_view,
    baskets::baskets_view,
    company::company_view,
    inbox::inbox_view,
    industry::industry_view,
    journal::journal_view,
    onboarding::landing_onboarding_overlay,
    settings::{settings_modal_overlay, settings_view},
    universe::universe_view,
};
use m3_core::i18n::UiLang;
use m3_core::model::Bucket;
use nsh_core::desktop::WindowKind;
use nsh_core::element::desktop::{current_window, on_reopen, window};
use nsh_core::platform::Os;
use nsh_core::prelude::*;

fn shell_root_bg() -> Rgba {
    if os() == Os::MacOs {
        rgba(BG_SHELL_GLASS)
    } else {
        rgb(BG_SHELL)
    }
}

fn topbar_breadcrumb(store: AppStore) -> Memo<String> {
    computed(move || {
        let l = store.lang.get();
        if store.company_open.get() {
            let ticker = store.selected_ticker.get();
            if ticker.is_empty() {
                return "Research Desk".to_owned();
            }
            let mut name = store.reports.with(|reps| {
                reps.iter()
                    .find(|r| r.ticker.eq_ignore_ascii_case(&ticker))
                    .map(|r| r.name.clone())
                    .unwrap_or_default()
            });
            if name.trim().is_empty() {
                name = store
                    .selected_dossier
                    .get()
                    .filter(|d| d.ticker.eq_ignore_ascii_case(&ticker))
                    .map(|d| d.name)
                    .unwrap_or_default();
            }
            if name.trim().is_empty() {
                name = store
                    .universe_selected_row
                    .get()
                    .filter(|row| row.ticker.eq_ignore_ascii_case(&ticker))
                    .map(|row| row.name)
                    .unwrap_or_default();
            }
            if name.trim().is_empty() {
                let paths = store.paths.get_untracked();
                name = m3_core::store::read_json::<m3_core::model::MungerReport>(
                    &paths.computed_report_path(&ticker),
                )
                .map(|r| r.name)
                .unwrap_or_default();
            }
            let clean_name = name.trim();
            return if clean_name.is_empty() {
                format!("{ticker} · Research Desk")
            } else {
                format!("{ticker} · {clean_name} · Research Desk")
            };
        }
        match store.active_tab.get() {
            WorkspaceTab::Inbox => l
                .t("简报收件箱", "Briefing Inbox · Event-Driven L1")
                .to_owned(),
            WorkspaceTab::Universe => l
                .t("全市场雷达", "Universe Radar · US Lakehouse L0/L1")
                .to_owned(),
            WorkspaceTab::Industry => {
                let slug = store.selected_industry_slug.get();
                let ind = slug.as_deref().and_then(|s| {
                    store
                        .industries
                        .with(|list| list.iter().find(|p| p.slug == s).cloned())
                });
                if let Some(p) = ind {
                    format!(
                        "{} · {} ({})",
                        l.t("行业研究", "Industry Research"),
                        p.title,
                        p.status.label_for(l)
                    )
                } else {
                    l.t(
                        "行业研究工作台",
                        "Industry Research Studio · Alan Deep Research",
                    )
                    .to_owned()
                }
            }
            WorkspaceTab::Baskets => match (store.basket_filter.get(), store.circle_filter.get()) {
                (Some(b), Some(tag)) => format!(
                    "{} / {} ({}) / #{tag}",
                    l.t("能力圈总览", "Circle"),
                    b.code(),
                    b.short_label_for(l)
                ),
                (Some(b), None) => format!(
                    "{} / {} ({})",
                    l.t("能力圈总览", "Circle"),
                    b.code(),
                    b.short_label_for(l)
                ),
                (None, Some(tag)) => format!("{} / #{tag}", l.t("能力圈总览", "Circle")),
                (None, None) => l.t("能力圈总览", "Circle Overview").to_owned(),
            },
            WorkspaceTab::Journal => l.t("决策账本", "Decision Journal").to_owned(),
            WorkspaceTab::Settings => format!(
                "{} · {}",
                l.t("设置", "Settings"),
                store.settings_tab.get().label_for(l)
            ),
        }
    })
}

fn current_workspace_tab_value(store: AppStore) -> &'static str {
    if untracked(|| store.settings_open.try_get()).unwrap_or(false) {
        "settings"
    } else {
        crate::control_ipc::workspace_tab_str(
            untracked(|| store.active_tab.try_get()).unwrap_or_default(),
        )
    }
}

/// Registers shell-level `Workspace` headless Parts (`Workspace Tabs`, `Navigation Sidebar`,
/// and `Command Palette Search`).
pub fn register_shell_controls(store: AppStore) {
    use crate::agent_bridge::ids;
    use crate::control_ipc::parse_workspace_tab;
    use crate::stores::InboxFilter;
    use nsh_ui_sdk::{
        AgentChoice, AgentItem, AgentScope, DisclosurePartsConfig, InputPartsConfig,
        OffPageDescriptor, RovingOrientation, TabsPartsConfig, use_disclosure_parts,
        use_input_parts, use_tabs_parts, with_agent_scope,
    };

    with_agent_scope(AgentScope::section("Workspace"), move || {
        let _ = use_tabs_parts(
            TabsPartsConfig::new(
                ids::WORKSPACE_TABS,
                "Workspace Tabs",
                vec![
                    AgentItem::new("inbox", "Briefing Inbox"),
                    AgentItem::new("universe", "Universe Radar"),
                    AgentItem::new("industry", "Industry Research"),
                    AgentItem::new("baskets", "Circle Overview"),
                    AgentItem::new("journal", "Decision Journal"),
                    AgentItem::new("settings", "Settings"),
                ],
                move || current_workspace_tab_value(store).to_owned(),
                move |raw| {
                    let tab = parse_workspace_tab(raw)?;
                    store.open_tab(tab);
                    if try_os().is_some() {
                        animate_shell_spring();
                    }
                    Ok(())
                },
            )
            .orientation(RovingOrientation::Vertical)
            .off_page_for(
                "inbox",
                OffPageDescriptor::new("tabs")
                    .id(ids::WORKSPACE_INBOX_FILTER)
                    .label("Inbox Signal Filter")
                    .closed(true)
                    .items(InboxFilter::agent_items()),
            ),
        );

        let _ = use_disclosure_parts(DisclosurePartsConfig::new(
            ids::WORKSPACE_SIDEBAR,
            "Navigation Sidebar",
            move || !untracked(|| store.sidebar_collapsed.try_get()).unwrap_or(false),
            move |open| {
                store.alan_sidebar_auto_collapsed.set(false);
                store.sidebar_collapsed.set(!open);
                if try_os().is_some() {
                    animate_shell_spring();
                }
                Ok(())
            },
        ));

        let _ = use_input_parts(
            InputPartsConfig::new(
                ids::WORKSPACE_PALETTE_QUERY,
                "Command Palette Search",
                move || untracked(|| store.palette_query.try_get()).unwrap_or_default(),
                move |next| {
                    store.palette_query.set(next.to_owned());
                    Ok(())
                },
            )
            .state_key("query")
            .include_set_value(false),
        );
    });
}

/// Mounts the M3 reactive shell inside NSH 0.7.0's declarative `window()`, configuring desktop
/// chrome, live menus, Dock reopen behavior, translucent dark glass, and global shortcuts.
pub fn render_app_root() -> impl IntoElement {
    // Sync `surface.root` and opened windows to `NSAppearanceNameDarkAqua`.
    set_color_scheme(Appearance::Dark);
    let store = AppStore::start();
    provide_context(store);
    let layers = nsh_ui_sdk::provide_layer_stack();
    layers.register_layer(
        "m3.layer.landing_onboarding",
        store.landing_onboarding_open,
        move |_| {
            animate_shell_spring();
            store.complete_landing_onboarding();
        },
    );
    layers.register_layer("m3.layer.message_box", store.message_box_open, move |_| {
        animate_shell_spring();
        store.close_message_box();
    });
    layers.register_layer("m3.layer.palette", store.palette_open, move |_| {
        animate_shell_spring();
        store.close_palette();
    });
    let _ = crate::agent_bridge::install_live_agent_bridge(store);
    bind_live_application_menu(store);
    register_keyboard_shortcuts(store);
    crate::control_ipc::start_control_server(store);

    let main_open = signal(true);
    bind_live_system_tray(store, main_open);
    on_reopen(move || {
        set_macos_dock_visible(true);
        if !main_open.get_untracked() {
            main_open.set(true);
        }
    });

    window()
        .id("main")
        .kind(WindowKind::Normal)
        .title("M3")
        .default_size(size(px(1380.0), px(880.0)))
        .restore_bounds(true)
        .attributes(main_window_attributes())
        .open(main_open)
        .on_open_change(move |e| main_open.set(e.open))
        .content(move || {
            let main_win = current_window();
            let win_for_width = main_win.clone();
            effect(move || {
                if let Some(st) = win_for_width.state() {
                    store.sync_alan_for_window_width(st.content_bounds.size.width.0);
                }
            });
            main_win.on_focus_change(move |focused| {
                if !focused {
                    store.cmd_held.set(false);
                } else {
                    install_smoked_black_glass_backdrop();
                }
            });
            spawn(async move {
                let _ = next_frame().await;
                install_smoked_black_glass_backdrop();
            });
            crate::frame_telemetry::spawn_frame_budget_probe();
            let breadcrumb = topbar_breadcrumb(store);

            let root = view()
                .relative()
                .w_full()
                .h_full()
                .flex()
                .flex_col()
                .bg(shell_root_bg())
                .text_color(rgb(INK_PRIMARY))
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .on_key_down(move |e: &KeyEvent| {
                    if e.key.as_str() == "Meta" || e.modifiers.cmd {
                        store.cmd_held.set(true);
                    }
                })
                .on_key_up(move |e: &KeyEvent| {
                    if e.key.as_str() == "Meta" || !e.modifiers.cmd {
                        store.cmd_held.set(false);
                    }
                })
                .child(render_unified_topbar(store))
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .flex()
                        .flex_row()
                        .child(when(
                            move || {
                                !store.sidebar_collapsed.get()
                                    && store.alan_stage_mode.get() != AlanStageMode::Immersive
                            },
                            move || render_sidebar(store),
                        ))
                        .child(render_dual_canvas_stage(store)),
                )
                .child(when(
                    move || store.message_box_open.get(),
                    move || render_message_box_popover(store),
                ))
                .child(when(
                    move || store.settings_open.get(),
                    move || settings_modal_overlay(store),
                ))
                .child(when(
                    move || store.landing_onboarding_open.get(),
                    move || landing_onboarding_overlay(store),
                ))
                .child(when(
                    move || store.pending_graduation_ticker.get().is_some(),
                    move || render_graduation_soft_gate_modal(store),
                ))
                .child(morphing_topbar_command_box(store, breadcrumb))
                .child(crate::agent_presence::render_agent_presence_overlay());

            if os().is_desktop() {
                root
            } else {
                root.p_safe_area()
            }
        })
}

/// Renders the calm WATCH -> IN Feynman Graduation Soft Gate modal overlay.
fn render_graduation_soft_gate_modal(store: AppStore) -> impl IntoElement {
    overlay()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(
            view()
                .absolute()
                .inset_0()
                .bg(rgba(SCRIM_BACKDROP))
                .on_press(move || {
                    animate_shell_spring();
                    store.cancel_graduation_gate();
                }),
        )
        .child(dynamic(move || {
            let l = store.lang.get();
            let ticker = store
                .pending_graduation_ticker
                .get()
                .unwrap_or_default();
            let t_feynman = ticker.clone();
            let t_direct = ticker.clone();

            view()
                .w(px(520.0))
                .max_w(percentage(92.0))
                .rounded_xl()
                .bg(rgb(BG_VIEWPORT))
                .border_1()
                .border_color(rgba(BORDER_GLASS_STRONG))
                .shadow_xl()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    view()
                        .px(px(20.0))
                        .py(px(14.0))
                        .bg(rgb(BG_TOOLBAR))
                        .border_b_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(icon(ICON_ALERT, 16.0).text_color(rgb(GOLD_FG)))
                                .child(
                                    text(match l {
                                        UiLang::Zh => format!("毕业前置检查 · {ticker}"),
                                        UiLang::En => format!("Graduation Check · {ticker}"),
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(INK_HERO)),
                                )
                                .child(badge_pill("WATCH → IN", GOLD_FG, GOLD_BG, GOLD_BORDER)),
                        )
                        .child(icon_button(ICON_CLOSE, 14.0, move || {
                            animate_shell_spring();
                            store.cancel_graduation_gate();
                        })),
                )
                .child(
                    view()
                        .px(px(20.0))
                        .py(px(18.0))
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            text(match l {
                                UiLang::Zh => format!(
                                    "{ticker} 尚未完成 3 轮费曼答辩签字。Munger 纪律建议先通过「护城河、五年死法与可证伪指标、安全边际」三轮反刍，再移入核心击球区 (IN / CORE)。"
                                ),
                                UiLang::En => format!(
                                    "{ticker} has not completed a 3-round Feynman Defense sign-off yet. Before moving it into Core Circle (IN / CORE), a 3-round Socratic defense and testable falsification criteria are recommended."
                                ),
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .line_height(px(19.0))
                            .text_color(rgb(INK_PRIMARY)),
                        )
                        .child(
                            view()
                                .px(px(12.0))
                                .py(px(10.0))
                                .rounded_md()
                                .bg(rgb(BG_SURFACE))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .child(
                                    text(l.t(
                                        "主权说明：这是冷静的软提醒而非硬锁定，最终能力圈归属始终由你决定。",
                                        "Human Sovereignty: this is a calm soft gate, never a hard lock — your Circle tier remains solely your decision.",
                                    ))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .line_height(px(16.0))
                                    .text_color(rgb(INK_MUTED)),
                                ),
                        ),
                )
                .child(
                    view()
                        .px(px(20.0))
                        .py(px(14.0))
                        .bg(rgb(BG_TOOLBAR))
                        .border_t_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(action_button(
                            l.t("取消", "Cancel"),
                            false,
                            move || {
                                animate_shell_spring();
                                store.cancel_graduation_gate();
                            },
                        ))
                        .child(action_button(
                            l.t("已知风险，仍直接移入 IN", "Move to IN Anyway"),
                            false,
                            move || {
                                animate_shell_spring();
                                store.confirm_direct_graduation(&t_direct);
                            },
                        ))
                        .child(action_button(
                            l.t("开始 3 轮费曼答辩", "Start 3-Round Feynman Defense"),
                            true,
                            move || {
                                animate_shell_spring();
                                store.start_graduation_feynman(&t_feynman);
                            },
                        )),
                )
        }))
}

fn render_dual_canvas_stage(store: AppStore) -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .pl(move || {
            let immersive = store.alan_stage_mode.get() == AlanStageMode::Immersive;
            px(if immersive || store.sidebar_collapsed.get() {
                8.0
            } else {
                0.0
            })
        })
        .pr(px(8.0))
        .pb(px(8.0))
        .flex()
        .flex_row()
        .gap(px(8.0))
        .child(when(
            move || store.alan_stage_mode.get() != AlanStageMode::Immersive,
            move || {
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .rounded_lg()
                    .bg(rgb(BG_VIEWPORT))
                    .border_1()
                    .border_color(rgb(BORDER_VIEWPORT))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(render_main_viewport(store))
                    .child(render_statusline(store))
            },
        ))
        .child(when(
            move || store.alan_stage_mode.get() == AlanStageMode::Split,
            move || {
                view()
                    .w(px(430.0))
                    .max_w(percentage(44.0))
                    .min_w(px(340.0))
                    .flex_shrink_0()
                    .h_full()
                    .rounded_lg()
                    .bg(rgb(BG_VIEWPORT))
                    .border_1()
                    .border_color(rgba(BORDER_GLASS_STRONG))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(alan_canvas_view(store))
            },
        ))
        .child(when(
            move || store.alan_stage_mode.get() == AlanStageMode::Immersive,
            move || {
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        view()
                            .w_full()
                            .max_w(px(760.0))
                            .flex_1()
                            .min_h(px(0.0))
                            .rounded_lg()
                            .bg(rgb(BG_VIEWPORT))
                            .border_1()
                            .border_color(rgba(BORDER_GLASS_STRONG))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(alan_canvas_view(store)),
                    )
            },
        ))
}

fn render_main_viewport(store: AppStore) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex()
        .flex_col()
        .child(dynamic(move || {
            if store.company_open.get() {
                return company_view(store).into_element();
            }
            match store.active_tab.get() {
                WorkspaceTab::Inbox => inbox_view(store).into_element(),
                WorkspaceTab::Universe => universe_view(store).into_element(),
                WorkspaceTab::Industry => industry_view(store).into_element(),
                WorkspaceTab::Baskets => baskets_view(store).into_element(),
                WorkspaceTab::Journal => journal_view(store).into_element(),
                WorkspaceTab::Settings => settings_view(store).into_element(),
            }
        }))
}

fn sel_rail_bg(active: bool) -> Rgba {
    rgba(if active { RAIL_SELECTED } else { 0 })
}

fn sel_rgb(active: bool, on: u32, off: u32) -> Rgba {
    rgb(if active { on } else { off })
}

fn render_sidebar(store: AppStore) -> impl IntoElement {
    view()
        .w(px(SIDEBAR_WIDTH))
        .flex_shrink_0()
        .h_full()
        .pt(px(4.0))
        .pb(px(8.0))
        .flex()
        .flex_col()
        // 3 Primary Entries + Quieter Secondary Tools (preserving all 5 tabs & ⌘1-⌘5 shortcuts)
        .child(crate::views::discovery_panel::render_sidebar_nav_section(
            store,
        ))
        // Circle Summary Tree (CORE / WATCH / OUT / TOO HARD)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .px(px(10.0))
                .py(px(10.0))
                .child(
                    view()
                        .flex()
                        .flex_col()
                        .child(
                            view().px(px(8.0)).mb(px(6.0)).child(
                                text(move || store.lang.get().t("能力圈", "CIRCLE").to_owned())
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(INK_MUTED)),
                            ),
                        )
                        .child(dynamic(move || {
                            let l = store.lang.get();
                            let reports = store.reports.get();

                            view().flex().flex_col().gap(px(8.0)).children(
                                Bucket::display_order().into_iter().map(|b| {
                                    let members: Vec<_> =
                                        reports.iter().filter(|r| r.bucket == b).collect();
                                    let cnt = members.len();
                                    let (fg, _, _) = bucket_colors(b);
                                    let bkt_active = computed(move || {
                                        !store.company_open.get()
                                            && store.active_tab.get() == WorkspaceTab::Baskets
                                            && store.basket_filter.get() == Some(b)
                                    });

                                    view()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            view()
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .mb(px(2.0))
                                                .rounded_md()
                                                .cursor_pointer()
                                                .bg(move || sel_rail_bg(bkt_active.get()))
                                                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                                .active(|s| s.bg(rgba(RAIL_ACTIVE)))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .on_press(move || {
                                                    let next =
                                                        (!bkt_active.get_untracked()).then_some(b);
                                                    store.focus_basket(next);
                                                })
                                                .child(
                                                    view()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .child(
                                                            view()
                                                                .w(px(6.0))
                                                                .h(px(6.0))
                                                                .rounded_full()
                                                                .bg(rgb(fg)),
                                                        )
                                                        .child(
                                                            text(b.code())
                                                                .font_family(FONT_MONO_TERM)
                                                                .text_size(px(TEXT_2XS))
                                                                .font_weight(FontWeight::BOLD)
                                                                .text_color(move || {
                                                                    sel_rgb(
                                                                        bkt_active.get(),
                                                                        fg,
                                                                        INK_PRIMARY,
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            text(b.short_label_for(l))
                                                                .font_family(FONT_UI)
                                                                .text_size(px(TEXT_XS))
                                                                .text_color(move || {
                                                                    sel_rgb(
                                                                        bkt_active.get(),
                                                                        INK_HERO,
                                                                        INK_MUTED,
                                                                    )
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    text(format!("{cnt}"))
                                                        .font_family(FONT_MONO_NUM)
                                                        .text_size(px(TEXT_2XS))
                                                        .text_color(move || {
                                                            sel_rgb(
                                                                bkt_active.get(),
                                                                INK_HERO,
                                                                INK_MUTED,
                                                            )
                                                        }),
                                                ),
                                        )
                                        .children(members.into_iter().map(|rep| {
                                            let dot_col = status_dot_color(rep.status);
                                            let ticker = rep.ticker.clone();
                                            let ticker_ctx = rep.ticker.clone();
                                            let ticker_sel = rep.ticker.clone();
                                            let is_sel = computed(move || {
                                                store.company_open.get()
                                                    && store
                                                        .selected_ticker
                                                        .with(|s| s == &ticker_sel)
                                            });
                                            let price_str = fmt_price(
                                                rep.price.as_ref().map(|p| p.price),
                                                &rep.currency,
                                            );
                                            view()
                                                .pl(px(14.0))
                                                .pr(px(8.0))
                                                .py(px(4.0))
                                                .mb(px(2.0))
                                                .rounded_md()
                                                .cursor_pointer()
                                                .bg(move || sel_rail_bg(is_sel.get()))
                                                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                                .active(|s| s.bg(rgba(RAIL_ACTIVE)))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .on_press(move || {
                                                    store.open_company_contextual(&ticker);
                                                })
                                                .on_context_menu(move |e: &ContextMenuEvent| {
                                                    show_company_context_menu(
                                                        store,
                                                        ticker_ctx.clone(),
                                                        e.page_position,
                                                    );
                                                })
                                                .child(
                                                    view()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .min_w(px(0.0))
                                                        .child(
                                                            view()
                                                                .w(px(5.0))
                                                                .h(px(5.0))
                                                                .rounded_full()
                                                                .bg(rgb(dot_col)),
                                                        )
                                                        .child(
                                                            text(rep.ticker.clone())
                                                                .font_family(FONT_MONO_NUM)
                                                                .text_size(px(TEXT_SM))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(move || {
                                                                    sel_rgb(
                                                                        is_sel.get(),
                                                                        INK_HERO,
                                                                        INK_PRIMARY,
                                                                    )
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    text(price_str)
                                                        .font_family(FONT_MONO_NUM)
                                                        .text_size(px(TEXT_XS))
                                                        .text_color(move || {
                                                            sel_rgb(
                                                                is_sel.get(),
                                                                INK_SECONDARY,
                                                                INK_RAIL_PRICE,
                                                            )
                                                        }),
                                                )
                                        }))
                                }),
                            )
                        })),
                ),
        )
}

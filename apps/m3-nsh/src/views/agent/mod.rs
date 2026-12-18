//! Unified Alan Canvas (`Closed | Split | Immersive`) and reusable Company Desk helpers.

use crate::components::{
    action_button, badge_pill, card_title, obsidian_card, prose_block, section_header, seg_group,
    seg_tab, seg_tab_view, styled_input,
};
use crate::format::{
    build_alan_interrogation_prompt_for, fmt_pct_clean, fmt_price, fmt_time_cn_for,
};
use crate::icons::{
    ICON_ALAN, ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_CLOSE, ICON_EXPAND, ICON_PIN,
    ICON_SHRINK, icon,
};
use crate::platform_desktop::copy_text_with_notice;
use crate::stores::{
    AgentMessageRole, AlanCanvasTab, AlanScope, AlanStageMode, AppStore, CompanyViewTab,
    DeepResearchPerspectiveUi, FeynmanRound, FeynmanScope, InlineEvidenceCard, MemoSection,
    PerspectiveUiStatus, default_deep_research_perspectives,
};
use crate::theme::*;
use m3_core::alan_interrogator::{AcmeEvidenceKind, AcmeEvidenceToken, TuringTapeKind};
use m3_core::feynman;
use m3_core::i18n::UiLang;
use m3_core::lake_l2::ResearchRunStatus;
use m3_core::model::{Bucket, MungerReport};
use nsh_core::prelude::*;
use rust_decimal::Decimal;

/// Registers the `Alan` section controls (`Alan Stage Mode`, `Alan Canvas Tab`,
/// `Alan Context Scope`, `Pin Alan Context`, `Alan Prompt Draft`) as headless Parts.
pub fn register_alan_controls(store: AppStore) {
    use std::collections::BTreeMap;

    use crate::components::animate_shell_spring;
    use crate::control_ipc::{
        format_alan_scope, parse_alan_scope, set_alan_scope_preserving_closed,
    };
    use nsh_ui_sdk::{
        ActionOutcome, AgentItem, AgentScope, ComboboxPartsConfig, InputPartsConfig,
        SwitchPartsConfig, TabsPartsConfig, use_combobox_parts, use_input_parts, use_switch_parts,
        use_tabs_parts, with_agent_scope,
    };
    use serde_json::Value;

    let ids_stage = crate::agent_bridge::ids::ALAN_STAGE_MODE;
    let ids_canvas = crate::agent_bridge::ids::ALAN_CANVAS_TAB;
    let ids_scope = crate::agent_bridge::ids::ALAN_SCOPE;
    let ids_pin = crate::agent_bridge::ids::ALAN_PIN;
    let ids_prompt = crate::agent_bridge::ids::ALAN_PROMPT;

    with_agent_scope(AgentScope::section("Alan"), move || {
        let _ = use_tabs_parts(
            TabsPartsConfig::from_choice(
                ids_stage,
                "Alan Stage Mode",
                store.alan_stage_mode,
                move |mode| {
                    store.set_alan_stage_mode(mode);
                    if try_os().is_some() {
                        animate_shell_spring();
                    }
                    Ok(())
                },
            )
            .reveals(true)
            .extra_state_fn(move || {
                let mode = untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default();
                BTreeMap::from([("open".to_owned(), Value::Bool(mode.is_open()))])
            })
            .action("setOpen", move |args: &[Value]| {
                let Some(open) = args.first().and_then(Value::as_bool) else {
                    return ActionOutcome::Error("expected boolean for Alan open".to_owned());
                };
                let prev_mode = untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default();
                if open {
                    if !prev_mode.is_open() {
                        store.set_alan_stage_mode(AlanStageMode::Split);
                    }
                } else {
                    store.close_alan_canvas();
                }
                if try_os().is_some() {
                    animate_shell_spring();
                }
                ActionOutcome::Ok
            }),
        );

        let _ = use_tabs_parts(
            TabsPartsConfig::from_choice(
                ids_canvas,
                "Alan Canvas Tab",
                store.alan_canvas_tab,
                move |tab| {
                    store.set_alan_canvas_tab(tab);
                    if try_os().is_some() {
                        animate_shell_spring();
                    }
                    Ok(())
                },
            )
            .reveals(true),
        );

        let _ = use_combobox_parts(
            ComboboxPartsConfig::new(
                ids_scope,
                "Alan Context Scope",
                Vec::new(),
                move || {
                    let scope = untracked(|| store.alan_scope.try_get())
                        .unwrap_or_else(|| AlanScope::Briefing("latest".to_owned()));
                    Some(format_alan_scope(&scope))
                },
                move |raw| {
                    let parsed = parse_alan_scope(raw)?;
                    if untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default()
                        == AlanStageMode::Closed
                    {
                        set_alan_scope_preserving_closed(store, &parsed);
                    } else {
                        let tab = untracked(|| store.alan_canvas_tab.try_get()).unwrap_or_default();
                        store.open_alan_for_scope(parsed, tab);
                    }
                    Ok(())
                },
            )
            .closed(false)
            .items_fn(move || {
                let mut items = vec![
                    AgentItem::new("briefing:latest", "Briefing (Latest)"),
                    AgentItem::new("portfolio", "Portfolio"),
                ];
                let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                let clean_ticker = ticker.trim().to_ascii_uppercase();
                if !clean_ticker.is_empty() {
                    items.push(AgentItem::new(
                        format!("company:{clean_ticker}"),
                        format!("Company · {clean_ticker}"),
                    ));
                }
                if let Some(slug) = untracked(|| store.selected_industry_slug.try_get()).flatten()
                    && !slug.trim().is_empty()
                {
                    items.push(AgentItem::new(
                        format!("industry:{}", slug.trim()),
                        format!("Industry · {}", slug.trim()),
                    ));
                }
                items
            }),
        );

        let _ = use_switch_parts(SwitchPartsConfig::new(
            ids_pin,
            "Pin Alan Context",
            move || untracked(|| store.alan_context_pinned.try_get()).unwrap_or(false),
            move |next| {
                store.alan_context_pinned.set(next);
                Ok(())
            },
        ));

        let _ = use_input_parts(InputPartsConfig::from_signal(
            ids_prompt,
            "Alan Prompt Draft",
            store.agent_input_draft,
        ));
    });
}

pub(super) fn scope_pill_label(store: AppStore, scope: &AlanScope, lang: UiLang) -> String {
    match scope {
        AlanScope::Company(ticker) => format!("Alan · {}", ticker.trim().to_ascii_uppercase()),
        AlanScope::Industry(slug) => {
            let title = store.industries.with(|list| {
                list.iter()
                    .find(|p| p.slug == *slug)
                    .map(|p| p.title.clone())
            });
            format!("Alan · {}", title.unwrap_or_else(|| slug.clone()))
        }
        AlanScope::Briefing(_) => format!("Alan · {}", lang.t("简报", "Briefing")),
        AlanScope::Portfolio => format!("Alan · {}", lang.t("全局能力圈", "Portfolio")),
    }
}

/// Renders the unified App-Shell Alan Canvas (`Split` right card or `Immersive` 760px studio).
pub fn alan_canvas_view(store: AppStore) -> impl IntoElement {
    let tape_expanded = signal(false);

    view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .h_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(render_alan_canvas_topbar(store))
        .child(when(
            move || store.alan_canvas_tab.get() == AlanCanvasTab::Interrogate,
            move || render_alan_interrogate_pane(store, tape_expanded),
        ))
        .child(when(
            move || store.alan_canvas_tab.get() == AlanCanvasTab::Feynman,
            move || render_alan_feynman_pane(store),
        ))
}

fn render_alan_canvas_topbar(store: AppStore) -> View {
    view()
        .h(px(42.0))
        .flex_shrink_0()
        .px(px(12.0))
        .bg(rgb(BG_SURFACE))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(dynamic(move || {
            let l = store.lang.get();
            let pinned = store.alan_context_pinned.get();
            let scope = store.alan_scope.get();
            let scope_txt = scope_pill_label(store, &scope, l);

            let alan_pin =
                nsh_ui_sdk::use_part::<nsh_ui_sdk::SwitchParts>(crate::agent_bridge::ids::ALAN_PIN);
            let pin_btn = view()
                .px(px(6.0))
                .py(px(4.0))
                .rounded_sm()
                .cursor_pointer()
                .bg(if pinned {
                    rgba(GOLD_BG)
                } else {
                    rgba(0x00000000)
                })
                .border_1()
                .border_color(if pinned {
                    rgba(GOLD_BORDER)
                } else {
                    rgba(0x00000000)
                })
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .tooltip(
                    view()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded_sm()
                        .bg(rgb(0x161620))
                        .border_1()
                        .border_color(rgba(BORDER_GLASS_STRONG))
                        .child(
                            text(if pinned {
                                l.t(
                                    "已锁定上下文（点击恢复自动跟随）",
                                    "Context pinned (click to auto-follow)",
                                )
                            } else {
                                l.t(
                                    "自动跟随当前视图（点击锁定上下文）",
                                    "Auto-following view (click to pin)",
                                )
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_PRIMARY)),
                        )
                        .into_element(),
                )
                .child(icon(ICON_PIN, 13.0).text_color(rgb(if pinned {
                    GOLD_FG
                } else {
                    INK_MUTED
                })));
            let pin_btn = if let Some(ref pin_parts) = alan_pin {
                pin_parts.bind(pin_btn)
            } else {
                pin_btn.on_press(move || store.toggle_alan_pin())
            };

            view()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(pin_btn)
                .child(
                    view()
                        .min_w(px(0.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded_sm()
                        .bg(rgba(VIOLET_BG))
                        .border_1()
                        .border_color(rgba(VIOLET_BORDER))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(icon(ICON_ALAN, 11.0).text_color(rgb(VIOLET_FG)))
                        .child(
                            text(scope_txt)
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO))
                                .truncate()
                                .number_of_lines(1),
                        ),
                )
        }))
        .child(
            view()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let active_tab = store.alan_canvas_tab.get();
                    if let Some(ref canvas_tabs) = nsh_ui_sdk::use_part::<nsh_ui_sdk::TabsParts>(
                        crate::agent_bridge::ids::ALAN_CANVAS_TAB,
                    ) {
                        canvas_tabs.bind_list(seg_group()).children(
                            AlanCanvasTab::all().into_iter().map(|tab| {
                                let label = tab.label_for(l);
                                canvas_tabs.bind_trigger(
                                    seg_tab_view(
                                        label,
                                        active_tab == tab,
                                        Some((VIOLET_FG, VIOLET_BG)),
                                        false,
                                    ),
                                    nsh_ui_sdk::AgentChoice::to_wire(&tab),
                                    label,
                                )
                            }),
                        )
                    } else {
                        seg_group().children(AlanCanvasTab::all().into_iter().map(|tab| {
                            seg_tab(
                                tab.label_for(l),
                                active_tab == tab,
                                Some((VIOLET_FG, VIOLET_BG)),
                                false,
                                move || store.set_alan_canvas_tab(tab),
                            )
                        }))
                    }
                }))
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let immersive = store.alan_stage_mode.get() == AlanStageMode::Immersive;
                    view()
                        .px(px(7.0))
                        .py(px(4.0))
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .on_press(move || {
                            crate::components::animate_shell_spring();
                            store.toggle_alan_immersive();
                        })
                        .child(
                            icon(if immersive { ICON_SHRINK } else { ICON_EXPAND }, 12.0)
                                .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(
                            text(if immersive {
                                l.t("分栏", "Split")
                            } else {
                                l.t("沉浸", "Immerse")
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_SECONDARY)),
                        )
                }))
                .child(
                    view()
                        .px(px(6.0))
                        .py(px(4.0))
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(RAIL_HOVER)))
                        .on_press(move || {
                            crate::components::animate_shell_spring();
                            store.close_alan_canvas();
                        })
                        .child(icon(ICON_CLOSE, 13.0).text_color(rgb(INK_MUTED))),
                ),
        )
}

mod alan_console;
mod canvas_panes;
mod feynman_panel;
mod research_console;

pub(crate) use feynman_panel::feynman_coach_panel;
pub use research_console::agent_view;
pub(crate) use research_console::cross_company_context_strip;

use alan_console::{alan_console, dossier_staff_draft_section};
use canvas_panes::render_alan_interrogate_pane;
use feynman_panel::feynman_coach_panel_for_canvas;
use research_console::render_alan_feynman_pane;

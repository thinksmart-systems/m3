//! Settings & Guardrails view (`⌘,`) organized into General, AI, and Data tabs.

mod ai_budget;
mod alan_connection;
mod data;
mod general;

use ai_budget::{render_budget_card, render_proactive_alan_card};
pub(crate) use alan_connection::render_alan_connection_card;
use alan_connection::render_onboarding_guide_card;
use data::{render_datalake_card, render_mcp_card, render_storage_card};
pub(crate) use general::render_workspace_card;
use general::{render_language_card, render_updates_card};

use crate::components::{
    animate_shell_spring, badge_pill, concept_hint, concept_hint_static, seg_group, seg_tab,
    seg_tab_view,
};
use crate::icons::{ICON_CLOSE, ICON_SETTINGS, icon};
use crate::stores::{AppStore, SettingsTab, WorkspaceTab};
use crate::theme::*;
use crate::views::backup_restore_panel;
use m3_core::i18n::UiLang;
use m3_core::update::{self};
use nsh_core::prelude::*;

fn render_settings_tabs_control(store: AppStore) -> View {
    view().child(dynamic(move || {
        let l = store.lang.get();
        let cur = store.settings_tab.get();
        let items = [
            (SettingsTab::General, None),
            (SettingsTab::Ai, Some((VIOLET_FG, VIOLET_BG))),
            (SettingsTab::Data, Some((SKY_FG, SKY_BG))),
        ];
        if let Some(ref tabs_parts) = nsh_ui_sdk::use_part::<nsh_ui_sdk::TabsParts>(
            crate::agent_bridge::ids::PREFS_SETTINGS_TAB,
        ) {
            tabs_parts
                .bind_list(seg_group())
                .children(items.into_iter().map(|(tab, accent)| {
                    tabs_parts.bind_trigger(
                        seg_tab_view(tab.label_for(l), cur == tab, accent, false),
                        nsh_ui_sdk::AgentChoice::to_wire(&tab),
                        tab.label_for(l),
                    )
                }))
        } else {
            seg_group().children(items.into_iter().map(|(tab, accent)| {
                seg_tab(tab.label_for(l), cur == tab, accent, false, move || {
                    store.set_settings_tab(tab);
                })
            }))
        }
    }))
}

fn render_settings_tab_body(store: AppStore, ver_for_body: String) -> View {
    view().child(dynamic(move || match store.settings_tab.get() {
        SettingsTab::General => view()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(render_language_card(store))
            .child(render_workspace_card(store))
            .child(render_onboarding_guide_card(store))
            .child(render_updates_card(store, &ver_for_body)),
        SettingsTab::Ai => view()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(render_alan_connection_card(store))
            .child(render_proactive_alan_card(store))
            .child(render_mcp_card(store))
            .child(render_budget_card(store)),
        SettingsTab::Data => view()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(render_datalake_card(store))
            .child(render_storage_card(store))
            .child(backup_restore_panel::render_backup_restore_card(store)),
    }))
}

fn mount_preferences_parts(store: AppStore) {
    use nsh_ui_sdk::{
        AgentItem, AgentScope, InputPartsConfig, SelectPartsConfig, TabsPartsConfig,
        use_input_parts, use_select_parts, use_tabs_parts, with_agent_scope,
    };

    with_agent_scope(
        AgentScope::section("Preferences")
            .reveal_by(crate::agent_bridge::ids::PREFS_SETTINGS_OPEN, true),
        move || {
            let _ = use_tabs_parts(
                TabsPartsConfig::from_choice(
                    crate::agent_bridge::ids::PREFS_SETTINGS_TAB,
                    "Settings Tab",
                    store.settings_tab,
                    move |tab| {
                        store.set_settings_tab(tab);
                        Ok(())
                    },
                )
                .reveals(true),
            );
            let _ = use_select_parts(SelectPartsConfig::new(
                crate::agent_bridge::ids::PREFS_LANGUAGE,
                "UI Language",
                vec![
                    AgentItem::new("zh", "中文"),
                    AgentItem::new("en", "English"),
                ],
                move || {
                    Some(
                        match untracked(|| store.lang.try_get()).unwrap_or_default() {
                            UiLang::Zh => "zh".to_owned(),
                            UiLang::En => "en".to_owned(),
                        },
                    )
                },
                move |raw| {
                    let parsed =
                        UiLang::parse(raw).ok_or_else(|| format!("unknown UI language `{raw}`"))?;
                    store.set_language(parsed);
                    Ok(())
                },
            ));
            let _ = use_input_parts(
                InputPartsConfig::from_signal(
                    crate::agent_bridge::ids::PREFS_ALAN_API_KEY,
                    "Alan Provider API Key",
                    store.alan_conn_api_key_draft,
                )
                .secret(true),
            );
        },
    );
}

/// Registers the cold-start `Settings Modal` [`nsh_ui_sdk::DialogParts`] disclosure
/// layer paired with [`nsh_ui_sdk::use_revealed_scope_unit`] so Preferences parts mount
/// reactively on open and flush synchronously on Agent auto-reveal.
pub fn register_settings_controls(store: AppStore) {
    use crate::components::animate_shell_spring;
    use nsh_ui_sdk::{
        AgentChoice, AgentItem, DialogPartsConfig, OffPageDescriptor, use_dialog_parts,
        use_revealed_scope_unit,
    };

    let _ = use_dialog_parts(
        DialogPartsConfig::new(
            crate::agent_bridge::ids::PREFS_SETTINGS_OPEN,
            "Settings Modal",
            store.settings_open,
            move |open| {
                if open {
                    store.open_settings();
                } else {
                    if try_os().is_some() {
                        animate_shell_spring();
                    }
                    store.close_settings();
                }
            },
        )
        .component("dialog")
        .section("Preferences")
        .off_page(vec![
            OffPageDescriptor::new("tabs")
                .id(crate::agent_bridge::ids::PREFS_SETTINGS_TAB)
                .label("Settings Tab")
                .closed(true)
                .reveals(true)
                .items(SettingsTab::agent_items()),
            OffPageDescriptor::new("select")
                .id(crate::agent_bridge::ids::PREFS_LANGUAGE)
                .label("UI Language")
                .closed(true)
                .items(vec![
                    AgentItem::new("zh", "中文"),
                    AgentItem::new("en", "English"),
                ]),
            OffPageDescriptor::new("input")
                .id(crate::agent_bridge::ids::PREFS_ALAN_API_KEY)
                .label("Alan Provider API Key")
                .secret(true),
        ]),
    );

    let _ = use_revealed_scope_unit(
        move || store.settings_open.get() || store.active_tab.get() == WorkspaceTab::Settings,
        move || mount_preferences_parts(store),
    );
}

/// Renders Preferences & Guardrails (`⌘,`) as a centered Obsidian modal dialog over the workspace.
pub fn settings_modal_overlay(store: AppStore) -> impl IntoElement {
    let settings_dialog = nsh_ui_sdk::use_part::<nsh_ui_sdk::DialogParts>(
        crate::agent_bridge::ids::PREFS_SETTINGS_OPEN,
    );

    let build_commit = update::current_build_commit();
    let ver_text = if build_commit.is_empty() {
        format!("v{}", update::current_binary_version())
    } else {
        format!("v{} ({build_commit})", update::current_binary_version())
    };
    let ver_for_body = ver_text.clone();

    let close_ref = settings_dialog.as_ref().map(|_| element_ref());
    let card = view()
        .w(px(860.0))
        .max_w(percentage(92.0))
        .h(px(640.0))
        .max_h(percentage(86.0))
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
                .flex_shrink_0()
                .px(px(22.0))
                .py(px(14.0))
                .bg(rgb(BG_TOOLBAR))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(icon(ICON_SETTINGS, 16.0).text_color(rgb(INK_SECONDARY)))
                        .child(
                            text(move || store.lang.get().t("偏好设置", "Settings").to_owned())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_LG))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(badge_pill(ver_text, INK_SECONDARY, SLATE_BG, SLATE_BORDER)),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(render_settings_tabs_control(store))
                        .child({
                            let close_btn = view()
                                .w(px(28.0))
                                .h(px(26.0))
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                .active(|s| s.bg(rgba(RAIL_ACTIVE)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(ICON_CLOSE, 14.0).text_color(rgb(INK_MUTED)));
                            if let Some(ref dlg) = settings_dialog {
                                let bound = dlg.bind_close(close_btn, "Close Settings");
                                if let Some(cref) = close_ref {
                                    bound.element_ref(&cref)
                                } else {
                                    bound
                                }
                            } else {
                                close_btn.on_press(move || {
                                    animate_shell_spring();
                                    store.close_settings();
                                })
                            }
                        }),
                ),
        )
        .child(
            scroll().flex_1().min_h(px(0.0)).w_full().child(
                view()
                    .w_full()
                    .p(px(22.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .child(render_settings_tab_body(store, ver_for_body)),
            ),
        );
    let (card, backdrop) = if let Some(ref dlg) = settings_dialog {
        let (bound_card, scope) = dlg.bind_content(card);
        if let Some(cref) = close_ref {
            scope.register_focusable("settings.close", cref, false);
        }
        let scrim = dlg.bind_backdrop(view().absolute().inset_0().bg(rgba(0x00000066)));
        (bound_card, scrim)
    } else {
        (
            card,
            view()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000066))
                .on_press(move || {
                    animate_shell_spring();
                    store.close_settings();
                }),
        )
    };

    overlay()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(28.0))
        .child(backdrop)
        .child(card)
}

/// Renders Preferences & Guardrails (`⌘,`) organized into General, AI, and Data tabs.
pub fn settings_view(store: AppStore) -> impl IntoElement {
    let build_commit = update::current_build_commit();
    let ver_text = if build_commit.is_empty() {
        format!("v{}", update::current_binary_version())
    } else {
        format!("v{} ({build_commit})", update::current_binary_version())
    };
    let ver_for_body = ver_text.clone();

    scroll().flex_1().min_h(px(0.0)).w_full().child(
        view()
            .w_full()
            .px(px(24.0))
            .py(px(24.0))
            .flex()
            .flex_col()
            .items_center()
            .child(
                view()
                    .w_full()
                    .max_w(px(820.0))
                    .flex()
                    .flex_col()
                    .gap(px(20.0))
                    // Page header with category tabs
                    .child(
                        view()
                            .w_full()
                            .pb(px(14.0))
                            .border_b_1()
                            .border_color(rgb(BORDER_HAIRLINE))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .gap(px(12.0))
                            .child(
                                view()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        text(move || {
                                            store.lang.get().t("偏好设置", "Settings").to_owned()
                                        })
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_LG))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK_HERO)),
                                    )
                                    .child(badge_pill(
                                        ver_text,
                                        INK_SECONDARY,
                                        SLATE_BG,
                                        SLATE_BORDER,
                                    )),
                            )
                            .child(render_settings_tabs_control(store)),
                    )
                    // Active tab content
                    .child(render_settings_tab_body(store, ver_for_body)),
            ),
    )
}

pub(super) fn section_block(
    title: impl Fn() -> String + 'static,
    concept_tip: Option<Box<dyn Fn() -> String>>,
    live_meta: Option<Box<dyn Fn() -> String>>,
    card_body: View,
) -> View {
    let mut heading_row = view()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(title)
                .font_family(FONT_UI)
                .text_size(px(TEXT_BASE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        );
    if let Some(tip_fn) = concept_tip {
        heading_row = heading_row.child(concept_hint(tip_fn));
    }

    let mut header = view()
        .w_full()
        .px(px(4.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(heading_row);
    if let Some(meta_fn) = live_meta {
        header = header.child(
            text(meta_fn)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED)),
        );
    }

    view()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(header)
        .child(card_body.w_full().flex().flex_col())
}

pub(super) fn setting_row_reactive(
    label: impl Fn() -> String + 'static,
    has_divider: bool,
) -> View {
    let mut row = view()
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(20.0));
    if has_divider {
        row = row.border_b_1().border_color(rgb(BORDER_HAIRLINE));
    }
    row.child(
        view().flex_1().min_w(px(0.0)).child(
            text(label)
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(INK_PRIMARY)),
        ),
    )
}

pub(super) fn setting_row_static(
    label: &str,
    hint: Option<&str>,
    concept_tip: Option<&str>,
    mono_hint: bool,
    has_divider: bool,
) -> View {
    let mut title_row = view().flex().flex_row().items_center().gap(px(6.0)).child(
        text(label.to_owned())
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(INK_PRIMARY)),
    );
    if let Some(tip) = concept_tip {
        title_row = title_row.child(concept_hint_static(tip));
    }

    let mut left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(title_row);
    if let Some(h) = hint {
        let mut h_txt = text(h.to_owned())
            .font_family(if mono_hint { FONT_MONO_TERM } else { FONT_UI })
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED));
        if mono_hint {
            h_txt = h_txt.truncate().number_of_lines(1);
        }
        left = left.child(h_txt);
    }
    let mut row = view()
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(left);
    if has_divider {
        row = row.border_b_1().border_color(rgb(BORDER_HAIRLINE));
    }
    row
}

pub(super) fn action_strip() -> View {
    view()
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .bg(rgb(BG_WELL))
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
}

pub(super) fn setting_chip(
    label: &str,
    active: bool,
    mono: bool,
    accent: Option<(u32, u32, u32)>,
    on_press: impl Fn() + 'static,
) -> View {
    let family = if mono { FONT_MONO_NUM } else { FONT_UI };
    let mut el = view()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .px(px(10.0))
        .py(px(4.0))
        .rounded_sm()
        .cursor_pointer()
        .border_1()
        .on_press(on_press);

    let fg_col = if active {
        let (fg, bg, br) = accent.unwrap_or((EMERALD_FG, EMERALD_BG, EMERALD_BORDER));
        el = el.bg(rgba(bg)).border_color(rgba(br));
        fg
    } else {
        el = el
            .bg(rgb(BG_WELL))
            .border_color(rgb(BORDER_SUBTLE))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .active(|s| s.bg(rgb(BG_ACTIVE)));
        INK_SECONDARY
    };

    el.child(
        text(label.to_owned())
            .font_family(family)
            .text_size(px(TEXT_XS))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(fg_col))
            .number_of_lines(1),
    )
}

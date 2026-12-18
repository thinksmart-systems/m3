//! Unified topbar chrome: sidebar toggle, dossier back button, M³ mark, Alan toggle, sync & settings.

use super::message_box::render_topbar_message_box_button;
use crate::components::{animate_shell_spring, cmd_kbd_bottom_corner, pixel_m3_mark};
use crate::icons::{
    ICON_ALAN, ICON_ARROW_LEFT, ICON_REFRESH, ICON_SETTINGS, ICON_SIDEBAR_LEFT, icon,
};
use crate::platform_desktop::titlebar_left_inset;
use crate::stores::AppStore;
use crate::theme::*;
use nsh_core::prelude::*;
use nsh_ui_sdk::AgentViewExt as _;

pub(super) fn topbar_tooltip(tip: impl Fn() -> String + 'static) -> AnyElement {
    view()
        .px(px(8.0))
        .py(px(4.0))
        .rounded_sm()
        .bg(rgb(0x161620))
        .border_1()
        .border_color(rgba(BORDER_GLASS_STRONG))
        .child(
            text(tip)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_PRIMARY)),
        )
        .into_element()
}

fn render_sidebar_toggle_button(store: AppStore) -> View {
    let tip = store
        .lang
        .get()
        .t("切换侧边栏 (⌘B)", "Toggle Sidebar (⌘B)")
        .to_owned();
    let btn = view()
        .relative()
        .window_drag(false)
        .w(px(28.0))
        .h(px(26.0))
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(rgba(RAIL_HOVER)))
        .active(|s| s.bg(rgba(RAIL_ACTIVE)))
        .flex()
        .items_center()
        .justify_center()
        .tooltip(topbar_tooltip(move || {
            store
                .lang
                .get()
                .t("切换侧边栏 (⌘B)", "Toggle Sidebar (⌘B)")
                .to_owned()
        }))
        .child(icon(ICON_SIDEBAR_LEFT, 15.0).text_color(move || {
            rgb(if store.sidebar_collapsed.get() {
                INK_MUTED
            } else {
                INK_SECONDARY
            })
        }))
        .child(cmd_kbd_bottom_corner(store, "⌘B"));
    let btn = btn.agent_presence_target(crate::agent_bridge::ids::WORKSPACE_SIDEBAR);
    if let Some(sb) = nsh_ui_sdk::use_part::<nsh_ui_sdk::DisclosureParts>(
        crate::agent_bridge::ids::WORKSPACE_SIDEBAR,
    ) {
        sb.bind_trigger(btn, tip)
    } else {
        btn.on_press(move || {
            animate_shell_spring();
            store.toggle_sidebar();
        })
    }
}

fn active_rgba(active: bool, color: u32) -> Rgba {
    rgba(if active { color } else { 0 })
}

fn render_alan_toggle_button(store: AppStore) -> View {
    let alan_active = computed(move || store.alan_stage_mode.get().is_open());
    view()
        .agent_presence_target(crate::agent_bridge::ids::ALAN_STAGE_MODE)
        .relative()
        .window_drag(false)
        .w(px(28.0))
        .h(px(26.0))
        .rounded_md()
        .cursor_pointer()
        .bg(move || active_rgba(alan_active.get(), VIOLET_BG))
        .border_1()
        .border_color(move || active_rgba(alan_active.get(), VIOLET_BORDER))
        .hover(|s| s.bg(rgba(RAIL_HOVER)))
        .active(|s| s.bg(rgba(RAIL_ACTIVE)))
        .flex()
        .items_center()
        .justify_center()
        .tooltip(topbar_tooltip(move || {
            store
                .lang
                .get()
                .t("切换 Alan 双画布 (⌘L)", "Toggle Alan Dual Canvas (⌘L)")
                .to_owned()
        }))
        .on_press(move || {
            animate_shell_spring();
            store.toggle_alan_split();
        })
        .child(icon(ICON_ALAN, 15.0).text_color(move || {
            rgb(if alan_active.get() {
                VIOLET_FG
            } else {
                INK_SECONDARY
            })
        }))
        .child(cmd_kbd_bottom_corner(store, "⌘L"))
}

pub(super) fn render_unified_topbar(store: AppStore) -> impl IntoElement {
    let mark_clicks = stored((0u8, None::<std::time::Instant>));
    let settings_active = computed(move || store.settings_open.get());

    view()
        .h(px(TOOLBAR_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .px(px(10.0))
        .flex()
        .flex_row()
        .items_center()
        .window_drag(true)
        // Left symmetric wing: sidebar toggle, optional dossier back button, M³ mark
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .pl(move || px((titlebar_left_inset() - 10.0).max(0.0)))
                .flex()
                .flex_row()
                .items_center()
                .justify_start()
                .window_drag(true)
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .window_drag(false)
                        .child(render_sidebar_toggle_button(store))
                        .child(when(
                            move || store.company_open.get(),
                            move || {
                                view()
                                    .w(px(28.0))
                                    .h(px(26.0))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgba(RAIL_HOVER))
                                    .border_1()
                                    .border_color(rgba(BORDER_GLASS_SUBTLE))
                                    .hover(|s| s.bg(rgba(RAIL_ACTIVE)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(topbar_tooltip(move || {
                                        store.lang.get().t("返回", "Back").to_owned()
                                    }))
                                    .on_press(move || store.close_company_overlay())
                                    .child(icon(ICON_ARROW_LEFT, 14.0).text_color(rgb(INK_PRIMARY)))
                            },
                        ))
                        .child(
                            view()
                                .cursor_pointer()
                                .px(px(6.0))
                                .py(px(4.0))
                                .rounded_sm()
                                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                .on_press(move || {
                                    let now = std::time::Instant::now();
                                    let triggered = mark_clicks.with(|(count, last)| {
                                        let within = last.is_some_and(|prev| {
                                            now.duration_since(prev)
                                                <= std::time::Duration::from_millis(1400)
                                        });
                                        *count = if within { count.saturating_add(1) } else { 1 };
                                        *last = Some(now);
                                        if *count >= 3 {
                                            *count = 0;
                                            true
                                        } else {
                                            false
                                        }
                                    });
                                    if triggered {
                                        store.show_m3_engraving_notice();
                                    }
                                })
                                .child(pixel_m3_mark(1.3)),
                        ),
                ),
        )
        // Center reservation matching the dead-center floating morphing Command Box (`400px`)
        .child(view().w(px(404.0)).h_full().flex_shrink_0())
        // Right symmetric wing: compact IconMCP Message Box + Sync + Settings buttons
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .pr(px(2.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .window_drag(true)
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .window_drag(false)
                        .child(render_alan_toggle_button(store))
                        .child(render_topbar_message_box_button(store))
                        .child(
                            view()
                                .agent_presence_target(crate::agent_bridge::ids::WORKSPACE_RELOAD)
                                .relative()
                                .w(px(28.0))
                                .h(px(26.0))
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                .active(|s| s.bg(rgba(RAIL_ACTIVE)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(topbar_tooltip(move || {
                                    let l = store.lang.get();
                                    if store.sync_running.get() {
                                        store.sync_stage.get().unwrap_or_else(|| {
                                            l.t("同步中…", "Syncing…").to_owned()
                                        })
                                    } else {
                                        l.t(
                                            "同步核心池财报与价格 (⌘R)",
                                            "Sync Circle Financials & Prices (⌘R)",
                                        )
                                        .to_owned()
                                    }
                                }))
                                .on_press(move || store.start_sync())
                                .child(icon(ICON_REFRESH, 15.0).text_color(move || {
                                    rgb(if store.sync_running.get() {
                                        SKY_FG
                                    } else {
                                        INK_SECONDARY
                                    })
                                }))
                                .child(cmd_kbd_bottom_corner(store, "⌘R")),
                        )
                        .child(
                            view()
                                .agent_presence_target(
                                    crate::agent_bridge::ids::PREFS_SETTINGS_OPEN,
                                )
                                .relative()
                                .w(px(28.0))
                                .h(px(26.0))
                                .rounded_md()
                                .cursor_pointer()
                                .bg(move || active_rgba(settings_active.get(), RAIL_SELECTED))
                                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                .active(|s| s.bg(rgba(RAIL_ACTIVE)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(topbar_tooltip(move || {
                                    store.lang.get().t("设置 (⌘,)", "Settings (⌘,)").to_owned()
                                }))
                                .on_press(move || {
                                    animate_shell_spring();
                                    store.toggle_settings();
                                })
                                .child(icon(ICON_SETTINGS, 15.0).text_color(move || {
                                    rgb(if settings_active.get() {
                                        INK_HERO
                                    } else {
                                        INK_SECONDARY
                                    })
                                }))
                                .child(cmd_kbd_bottom_corner(store, "⌘,")),
                        ),
                ),
        )
}

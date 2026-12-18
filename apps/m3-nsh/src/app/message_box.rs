//! Topbar Message Box button and activity popover.

use super::topbar::topbar_tooltip;
use crate::components::{animate_shell_spring, progress_bar};
use crate::format::{TopbarMessageInputs, build_topbar_messages, compact_sidebar_version_label};
use crate::icons::{
    ICON_ALERT, ICON_ARROW_CIRCLE_UP, ICON_BELL, ICON_CIRCLE_CHECK, ICON_CLOSE, ICON_REFRESH, icon,
};
use crate::platform_desktop::restart_after_update;
use crate::stores::{AppStore, TopbarMessage, TopbarMessageAction, TopbarMessageStatus};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::update;
use nsh_core::prelude::*;

fn collect_topbar_messages(store: AppStore) -> Vec<TopbarMessage> {
    let applied = store.update_applied_version.get();
    let upd_prog = store.update_progress.get();
    let upd_detail = store.update_progress_detail.get();
    let upd_notice = store.update_notice.get();
    let u_prog = store.universe_sync_progress.get();
    let u_detail = store.universe_sync_progress_detail.get();
    let i_prog = store.inbox_catchup_progress.get();
    let dr_ticker = store.deep_research_ticker.get();
    let ind_prog = store.industry_research_progress.get();
    let sync_stage = store.sync_stage.get();
    let messages = store.messages.get();
    build_topbar_messages(&TopbarMessageInputs {
        lang: store.lang.get(),
        update_applied_version: applied.as_deref(),
        update_applying: store.update_applying.get(),
        update_progress: upd_prog.as_deref(),
        update_progress_fraction: upd_detail.as_ref().map(|d| d.fraction),
        update_checking: store.update_checking.get(),
        update_notice: upd_notice.as_ref(),
        universe_syncing: store.universe_syncing.get(),
        universe_progress: u_prog.as_deref(),
        universe_progress_fraction: u_detail.as_ref().map(|d| d.fraction),
        inbox_catching_up: store.inbox_catching_up.get(),
        inbox_progress: i_prog.as_deref(),
        deep_research_running: store.deep_research_running.get(),
        deep_research_ticker: dr_ticker.as_deref(),
        industry_research_running: store.industry_research_running.get(),
        industry_progress: ind_prog.as_deref(),
        syncing: store.sync_running.get(),
        sync_stage: sync_stage.as_deref(),
        sync_progress: store.sync_progress.get(),
        themes_syncing: store.themes_syncing.get(),
        storage_scanning: store.storage_scanning.get(),
        messages: &messages,
    })
}

fn execute_topbar_message_action(store: AppStore, action: TopbarMessageAction) {
    store.close_message_box();
    match action {
        TopbarMessageAction::ApplyUpdate => store.start_update_apply(),
        TopbarMessageAction::RestartAfterUpdate => restart_after_update(store),
        TopbarMessageAction::CheckUpdate => store.start_update_check(true),
        TopbarMessageAction::OpenSettings => store.open_settings(),
    }
}

fn topbar_action_label(action: TopbarMessageAction, l: UiLang) -> &'static str {
    match action {
        TopbarMessageAction::ApplyUpdate => l.t("安装更新", "Install"),
        TopbarMessageAction::RestartAfterUpdate => l.t("重启生效", "Restart"),
        TopbarMessageAction::CheckUpdate => l.t("检查更新", "Check"),
        TopbarMessageAction::OpenSettings => l.t("前往设置", "Settings"),
    }
}

pub(super) fn render_topbar_message_box_button(store: AppStore) -> View {
    view().child(dynamic(move || {
        let l = store.lang.get();
        let open = store.message_box_open.get();
        let msgs = collect_topbar_messages(store);
        let head = msgs.first();
        let dot_color = head.map(|m| m.dot_color);
        let progress = head.and_then(|m| m.progress).map(|p| p.clamp(0.05, 1.0));
        let tip_text = match head {
            Some(m) => {
                if let Some(p) = m.progress {
                    format!(
                        "{} ({}%)",
                        m.title,
                        (p.clamp(0.0, 1.0) * 100.0).round() as u32
                    )
                } else {
                    m.title.clone()
                }
            }
            None => l
                .t("消息箱 · 暂无新消息", "Messages · No activity")
                .to_owned(),
        };

        let mut btn = view()
            .relative()
            .w(px(28.0))
            .h(px(26.0))
            .rounded_md()
            .cursor_pointer()
            .overflow_hidden()
            .bg(if open {
                rgba(RAIL_SELECTED)
            } else {
                rgba(0x00000000)
            })
            .hover(|s| s.bg(rgba(RAIL_HOVER)))
            .active(|s| s.bg(rgba(RAIL_ACTIVE)))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(topbar_tooltip(move || tip_text.clone()))
            .on_press(move || {
                animate_shell_spring();
                store.toggle_message_box();
            })
            .child(
                icon(ICON_BELL, 15.0).text_color(rgb(if open || head.is_some() {
                    INK_HERO
                } else {
                    INK_SECONDARY
                })),
            );

        if let Some(col) = dot_color {
            btn = btn.child(
                view()
                    .absolute()
                    .top(px(4.0))
                    .right(px(4.0))
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded_full()
                    .bg(rgb(col)),
            );
        }

        if let (Some(f), Some(col)) = (progress, dot_color) {
            let mut bar = view()
                .absolute()
                .bottom(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(2.0))
                .bg(rgba(0xFFFFFF18))
                .flex()
                .flex_row()
                .child(view().w(px(0.0)).flex_grow(f).h_full().bg(rgb(col)));
            if f < 1.0 {
                bar = bar.child(view().w(px(0.0)).flex_grow(1.0 - f).h_full());
            }
            btn = btn.child(bar);
        }

        btn
    }))
}

fn message_status_icon(status: TopbarMessageStatus) -> &'static str {
    match status {
        TopbarMessageStatus::Running => ICON_REFRESH,
        TopbarMessageStatus::ActionRequired => ICON_ARROW_CIRCLE_UP,
        TopbarMessageStatus::Success => ICON_CIRCLE_CHECK,
        TopbarMessageStatus::Error => ICON_ALERT,
        TopbarMessageStatus::Info => ICON_BELL,
    }
}

pub(super) fn render_message_box_popover(store: AppStore) -> impl IntoElement {
    overlay()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_end()
        .pt(px(48.0))
        .pr(px(12.0))
        .child(
            view()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000028))
                .on_press(move || {
                    animate_shell_spring();
                    store.close_message_box();
                }),
        )
        .child(
            view()
                .w(px(396.0))
                .max_h(px(460.0))
                .rounded_xl()
                .bg(rgba(BG_COMMAND_CARD))
                .border_1()
                .border_color(rgba(BORDER_GLASS_STRONG))
                .shadow_xl()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let msgs = collect_topbar_messages(store);
                    let has_dismissible = msgs.iter().any(|m| m.dismissible);
                    let checking = store.update_checking.get();
                    let applying = store.update_applying.get();

                    let mut right_actions =
                        view().flex().flex_row().items_center().gap(px(6.0)).child(
                            view()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgb(BG_WELL))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .on_press(move || {
                                    if !checking && !applying {
                                        store.start_update_check(true);
                                    }
                                })
                                .child(
                                    text(if checking {
                                        l.t("检查中…", "Checking…").to_owned()
                                    } else {
                                        l.t("检查更新", "Check Updates").to_owned()
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_SECONDARY)),
                                ),
                        );
                    if has_dismissible {
                        right_actions = right_actions.child(
                            view()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgb(BG_WELL))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .on_press(move || store.clear_messages())
                                .child(
                                    text(l.t("清空", "Clear").to_owned())
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_MUTED)),
                                ),
                        );
                    }

                    let mut panel = view().w_full().flex().flex_col().child(
                        view()
                            .px(px(14.0))
                            .py(px(10.0))
                            .border_b_1()
                            .border_color(rgb(BORDER_HAIRLINE))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                view()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(icon(ICON_BELL, 14.0).text_color(rgb(INK_SECONDARY)))
                                    .child(
                                        text(
                                            l.t("消息与后台任务", "Messages & Activity").to_owned(),
                                        )
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_SM))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK_HERO)),
                                    ),
                            )
                            .child(right_actions),
                    );

                    if msgs.is_empty() {
                        let ver = compact_sidebar_version_label(update::current_binary_version());
                        let ch = store.update_channel.get().as_str().to_owned();
                        panel = panel.child(
                            view()
                                .px(px(16.0))
                                .py(px(26.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(l.t("暂无活动消息", "No active messages").to_owned())
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_SM))
                                        .text_color(rgb(INK_SECONDARY)),
                                )
                                .child(
                                    text(format!("{ver} · {ch}"))
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_MUTED)),
                                ),
                        );
                    } else {
                        panel = panel.child(
                            scroll().w_full().max_h(px(390.0)).child(
                                view()
                                    .w_full()
                                    .p(px(10.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .children(msgs.into_iter().map(|m| {
                                        let mut top_row = view()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                view()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        icon(message_status_icon(m.status), 13.0)
                                                            .text_color(rgb(m.dot_color)),
                                                    )
                                                    .child(
                                                        text(m.tag)
                                                            .font_family(FONT_MONO_TERM)
                                                            .text_size(px(TEXT_2XS))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(rgb(m.dot_color)),
                                                    ),
                                            );

                                        let mut right_meta =
                                            view().flex().flex_row().items_center().gap(px(6.0));
                                        if let Some(frac) = m.progress {
                                            right_meta = right_meta.child(
                                                text(format!(
                                                    "{}%",
                                                    (frac.clamp(0.0, 1.0) * 100.0).round() as u32
                                                ))
                                                .font_family(FONT_MONO_NUM)
                                                .text_size(px(TEXT_2XS))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(m.dot_color)),
                                            );
                                        }
                                        if let Some(action) = m.action {
                                            let lbl = topbar_action_label(action, l);
                                            right_meta = right_meta.child(
                                                view()
                                                    .px(px(7.0))
                                                    .py(px(2.0))
                                                    .rounded_xs()
                                                    .cursor_pointer()
                                                    .bg(rgb(BG_WELL))
                                                    .border_1()
                                                    .border_color(rgba(m.border_color))
                                                    .hover(|s| s.bg(rgb(BG_HOVER)))
                                                    .on_press(move || {
                                                        execute_topbar_message_action(store, action)
                                                    })
                                                    .child(
                                                        text(lbl)
                                                            .font_family(FONT_UI)
                                                            .text_size(px(TEXT_2XS))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(rgb(INK_HERO)),
                                                    ),
                                            );
                                        }
                                        if let Some(msg_id) = m.id.filter(|_| m.dismissible) {
                                            right_meta = right_meta.child(
                                                view()
                                                    .p(px(3.0))
                                                    .rounded_xs()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                                    .on_press(move || store.dismiss_message(msg_id))
                                                    .child(
                                                        icon(ICON_CLOSE, 12.0)
                                                            .text_color(rgb(INK_MUTED)),
                                                    ),
                                            );
                                        }
                                        top_row = top_row.child(right_meta);

                                        let mut card = view()
                                            .w_full()
                                            .rounded_md()
                                            .bg(rgb(BG_SURFACE))
                                            .border_1()
                                            .border_color(rgba(m.border_color))
                                            .p(px(10.0))
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.0))
                                            .child(top_row)
                                            .child(
                                                text(m.title)
                                                    .font_family(FONT_UI)
                                                    .text_size(px(TEXT_XS))
                                                    .line_height(px(16.0))
                                                    .text_color(rgb(INK_PRIMARY)),
                                            );
                                        if let Some(detail) = m.detail {
                                            card = card.child(
                                                text(detail)
                                                    .font_family(FONT_UI)
                                                    .text_size(px(TEXT_2XS))
                                                    .text_color(rgb(INK_MUTED)),
                                            );
                                        }
                                        if let Some(frac) = m.progress {
                                            card = card.child(progress_bar(frac, m.dot_color));
                                        }
                                        card
                                    })),
                            ),
                        );
                    }
                    panel
                })),
        )
}

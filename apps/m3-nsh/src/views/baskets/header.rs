//! Circle Overview header pulse strip and bucket/status filter bar.

use super::bucket_wire_str;
use crate::components::{
    cmd_kbd_corner, seg_group, seg_tab, v_divider, view_filter_strip, view_header_strip,
};
use crate::format::compute_today_pulse;
use crate::icons::{ICON_CLOSE, icon};
use crate::stores::{AppStore, BasketsViewMode, CompanyViewTab, StatusQuickFilter};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::model::Bucket;
use nsh_core::prelude::*;

pub(super) fn render_pulse_strip(store: AppStore) -> View {
    view_header_strip()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let reports = store.reports.get();
                    let pulse = compute_today_pulse(&reports);
                    let pulse_quiet = pulse.strike_tickers.is_empty()
                        && pulse.red_core_tickers.is_empty()
                        && pulse.watch_count == 0;

                    let mut row = view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .min_w(px(0.0))
                        .child(
                            text(l.t("今日信号", "TODAY'S PULSE"))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        )
                        .child(v_divider());

                    if reports.is_empty() {
                        row = row.child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(view().w(px(5.0)).h(px(5.0)).rounded_full().bg(rgb(INK_MUTED)))
                                .child(
                                    text(
                                        l.t(
                                            "能力圈为空 · 从全市场雷达或收件箱挑选首批标的",
                                            "Circle is empty · pick holdings from Universe Radar or Inbox",
                                        )
                                        .to_owned(),
                                    )
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_SECONDARY)),
                                ),
                        );
                    } else if pulse_quiet {
                        row = row.child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    view()
                                        .w(px(5.0))
                                        .h(px(5.0))
                                        .rounded_full()
                                        .bg(rgb(EMERALD_FG)),
                                )
                                .child(
                                    text(
                                        l.t(
                                            "今日无球可挥 · 耐心等待",
                                            "No fat pitch today · wait patiently",
                                        )
                                        .to_owned(),
                                    )
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_SECONDARY)),
                                ),
                        );
                    } else {
                        if let Some(first_strike) = pulse.strike_tickers.first().cloned() {
                            let list_txt = pulse.strike_tickers.join(", ");
                            row = row.child(
                                view()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded_xs()
                                    .bg(rgba(EMERALD_BG))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(BG_HOVER)))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .on_press(move || {
                                        store.open_company(
                                            &first_strike,
                                            CompanyViewTab::FinancialsMemo,
                                        );
                                    })
                                    .child(
                                        view()
                                            .w(px(5.0))
                                            .h(px(5.0))
                                            .rounded_full()
                                            .bg(rgb(EMERALD_FG)),
                                    )
                                    .child(
                                        text(format!("{}: {list_txt}", l.t("击球区", "Strike")))
                                            .font_family(FONT_UI)
                                            .text_size(px(TEXT_XS))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(EMERALD_FG)),
                                    ),
                            );
                        } else {
                            row = row.child(
                                text(l.t("0 击球", "0 Strike"))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            );
                        }

                        row = row.child(
                            text("·")
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_MUTED)),
                        );

                        if let Some(first_red) = pulse.red_core_tickers.first().cloned() {
                            let list_txt = pulse.red_core_tickers.join(", ");
                            row = row.child(
                                view()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded_xs()
                                    .bg(rgba(CORAL_BG))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(BG_HOVER)))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .on_press(move || {
                                        store.open_company(
                                            &first_red,
                                            CompanyViewTab::FinancialsMemo,
                                        );
                                    })
                                    .child(
                                        view()
                                            .w(px(5.0))
                                            .h(px(5.0))
                                            .rounded_full()
                                            .bg(rgb(CORAL_FG)),
                                    )
                                    .child(
                                        text(format!(
                                            "{}: {list_txt}",
                                            l.t("红灯复核", "Red Review")
                                        ))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(CORAL_FG)),
                                    ),
                            );
                        } else {
                            row = row.child(
                                text(l.t("核心池无红灯", "0 Core Warnings"))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            );
                        }

                        row = row.child(
                            text("·")
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_MUTED)),
                        );

                        if pulse.watch_count > 0 {
                            let cnt = pulse.watch_count;
                            row = row.child(
                                view()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded_xs()
                                    .bg(rgba(SKY_BG))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(BG_HOVER)))
                                    .on_press(move || store.focus_basket(Some(Bucket::Watch)))
                                    .child(
                                        text(match l {
                                            UiLang::Zh => format!("○ 待分拣 {cnt} 家"),
                                            UiLang::En => format!("○ {cnt} to triage"),
                                        })
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(SKY_FG)),
                                    ),
                            );
                        } else {
                            row = row.child(
                                text(l.t("待审讯已清空", "Watch cleared"))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            );
                        }
                    }

                    row
                })),
        )
        .child(dynamic(move || {
            let l = store.lang.get();
            let mode = store.baskets_view_mode.get();
            seg_group()
                .relative()
                .child(seg_tab(
                    l.t("列表", "List"),
                    mode == BasketsViewMode::List,
                    None,
                    false,
                    move || {
                        store.baskets_view_mode.set(BasketsViewMode::List);
                        store.baskets_cursor_index.set(0);
                    },
                ))
                .child(seg_tab(
                    l.t("看板", "Board"),
                    mode == BasketsViewMode::Board,
                    None,
                    false,
                    move || {
                        store.baskets_view_mode.set(BasketsViewMode::Board);
                        store.baskets_cursor_index.set(0);
                    },
                ))
                .child(cmd_kbd_corner(store, "v"))
        }))
}

pub(super) fn render_filter_bar(store: AppStore) -> View {
    view_filter_strip()
        .child(dynamic(move || {
            let l = store.lang.get();
            let reports = store.reports.get();
            let basket_filter = store.basket_filter.get();
            let total_cnt = reports.len();
            let all_active = basket_filter.is_none();

            let basket_parts = nsh_ui_sdk::use_part::<nsh_ui_sdk::SelectParts>(
                crate::agent_bridge::ids::WORKSPACE_BASKET_FILTER,
            );
            let mut all_btn = view()
                .px(px(8.0))
                .py(px(2.0))
                .rounded_xs()
                .border_1()
                .border_color(if all_active {
                    rgb(BORDER_PILL)
                } else {
                    rgba(0x00000000)
                })
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                .child(
                    text(l.t("全部", "All"))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(if all_active { INK_HERO } else { INK_MUTED })),
                )
                .child(
                    text(format!("{total_cnt}"))
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(if all_active { INK_PRIMARY } else { INK_MUTED }))
                        .tabular_nums(),
                );
            if all_active {
                all_btn = all_btn.bg(rgb(BG_HOVER));
            }
            let all_btn = if let Some(ref bf) = basket_parts {
                bf.bind_option(all_btn, "all", "All Buckets")
            } else {
                all_btn.on_press(move || store.focus_basket(None))
            };

            let strip_row = view().flex().flex_row().items_center().gap(px(6.0));
            let strip_row = if let Some(ref bf) = basket_parts {
                bf.bind_group(strip_row)
            } else {
                strip_row
            };

            strip_row
                .child(all_btn)
                .children(Bucket::display_order().into_iter().map(|b| {
                    let (fg, bg, br) = bucket_colors(b);
                    let active = basket_filter == Some(b);
                    let cnt = reports.iter().filter(|r| r.bucket == b).count();
                    let tier_label = match b {
                        Bucket::Core => "IN · CORE",
                        Bucket::Watch => "WATCH",
                        Bucket::Out => "OUT",
                        Bucket::TooHard => "TOO HARD",
                    };
                    let mut btn = view()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_xs()
                        .border_1()
                        .border_color(if active { rgba(br) } else { rgba(0x00000000) })
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .hover(|s| s.bg(rgba(RAIL_HOVER)))
                        .child(view().w(px(5.0)).h(px(5.0)).rounded_full().bg(rgb(fg)))
                        .child(
                            text(tier_label)
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(if active { fg } else { INK_SECONDARY })),
                        )
                        .child(
                            text(format!("{cnt}"))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(if active { INK_HERO } else { INK_MUTED }))
                                .tabular_nums(),
                        );
                    if active {
                        btn = btn.bg(rgba(bg));
                    }
                    if let Some(ref bf) = basket_parts {
                        let next_key = if active { "all" } else { bucket_wire_str(b) };
                        bf.bind_option(btn, next_key, tier_label)
                    } else {
                        btn.on_press(move || {
                            if active {
                                store.focus_basket(None);
                            } else {
                                store.focus_basket(Some(b));
                            }
                        })
                    }
                }))
        }))
        .child(dynamic(move || {
            let l = store.lang.get();
            let status_filter = store.status_filter.get();
            let has_any = store.basket_filter.get().is_some()
                || store.circle_filter.get().is_some()
                || status_filter != StatusQuickFilter::All;

            let mut right = view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .children(
                    [StatusQuickFilter::StrikeOnly, StatusQuickFilter::WarnedOnly]
                        .into_iter()
                        .map(|sf| {
                            let active = status_filter == sf;
                            let mut btn = view()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_xs()
                                .border_1()
                                .border_color(if active {
                                    rgb(BORDER_PILL)
                                } else {
                                    rgba(0x00000000)
                                })
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                .on_press(move || store.toggle_status_filter(sf))
                                .child(
                                    text(sf.label_for(l))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(if active { INK_HERO } else { INK_MUTED })),
                                );
                            if active {
                                btn = btn.bg(rgb(BG_HOVER));
                            }
                            btn
                        }),
                );

            if has_any {
                right = right.child(
                    view()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_xs()
                        .bg(rgba(GOLD_BG))
                        .border_1()
                        .border_color(rgba(GOLD_BORDER))
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .on_press(move || {
                            store.basket_filter.set(None);
                            store.circle_filter.set(None);
                            store.status_filter.set(StatusQuickFilter::All);
                            store.baskets_cursor_index.set(0);
                        })
                        .child(icon(ICON_CLOSE, 11.0).text_color(rgb(GOLD_FG)))
                        .child(
                            text(l.t("重置", "Reset"))
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(GOLD_FG)),
                        ),
                );
            }

            right
        }))
}

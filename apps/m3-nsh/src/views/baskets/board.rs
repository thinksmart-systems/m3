//! Circle Overview 4-column Kanban board view (`WATCH / CORE / OUT / TOO HARD`).

use super::{cursor_rgb, quick_move_strip};
use crate::components::{badge_pill, circle_tag_button};
use crate::format::{filter_reports_for_basket, fmt_pct_clean, fmt_price, primary_val};
use crate::platform_desktop::show_company_context_menu;
use crate::stores::{AppStore, CompanyViewTab};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::model::{Bucket, MungerReport, primary_circle_tag};
use nsh_core::prelude::*;

pub(super) fn render_baskets_board(store: AppStore, reports: &[MungerReport], l: UiLang) -> View {
    let board_order = [Bucket::Watch, Bucket::Core, Bucket::Out, Bucket::TooHard];
    let basket_filter = store.basket_filter.get();
    let circle_filter = store.circle_filter.get();
    let status_filter = store.status_filter.get();
    let sort_col = store.sort_col.get();
    let sort_asc = store.sort_asc.get();
    let mut linear_idx: usize = 0;

    view()
        .px(px(20.0))
        .pt(px(12.0))
        .pb(px(20.0))
        .flex()
        .flex_row()
        .gap(px(12.0))
        .children(board_order.into_iter().map(|bucket| {
            let (fg, bg, br) = bucket_colors(bucket);
            let is_focused = basket_filter == Some(bucket);
            let rows = filter_reports_for_basket(
                reports,
                bucket,
                circle_filter.as_deref(),
                status_filter,
                sort_col,
                sort_asc,
            );
            let cnt = rows.len();

            let mut body = view().p(px(10.0)).flex().flex_col().gap(px(8.0));
            if rows.is_empty() {
                body = body.child(
                    view()
                        .p(px(12.0))
                        .rounded_md()
                        .bg(rgb(BG_VIEWPORT))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .child(
                            text(l.t("暂无标的", "Empty").to_owned())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                );
            } else {
                for rep in rows {
                    let global_idx = linear_idx;
                    linear_idx += 1;
                    let val = primary_val(rep, true);
                    let (s_fg, s_bg, s_br) = status_colors(rep.status);
                    let price_txt = fmt_price(rep.price.as_ref().map(|p| p.price), &rep.currency);
                    let dist_txt =
                        fmt_pct_clean(val.and_then(|v| v.distance_to_strike_pct), true).0;
                    let roic_txt = fmt_pct_clean(rep.roic_5y_avg_pct, false).0;
                    let tag = primary_circle_tag(&rep.circle);
                    let tag_active = circle_filter.as_deref() == Some(tag.as_str());
                    let tag_click = tag.clone();
                    let ticker_open = rep.ticker.clone();
                    let ticker_ctx = rep.ticker.clone();

                    let mid = match bucket {
                        Bucket::Core | Bucket::Watch => view()
                            .mt(px(8.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                view().flex_1().min_w(px(0.0)).child(
                                    text(format!(
                                        "{} {dist_txt} · ROIC {roic_txt}",
                                        l.t("边际", "Diff")
                                    ))
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED))
                                    .truncate()
                                    .number_of_lines(1),
                                ),
                            )
                            .child(badge_pill(
                                rep.status.label_for(l).to_owned(),
                                s_fg,
                                s_bg,
                                s_br,
                            )),
                        Bucket::Out | Bucket::TooHard => view().mt(px(8.0)).child(
                            text(rep.too_hard_reason.clone().unwrap_or_else(|| {
                                l.t("已拒绝或能力圈外", "Rejected or Too Hard").to_owned()
                            }))
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .line_height(px(16.0))
                            .text_color(rgb(INK_MUTED)),
                        ),
                    };

                    let card_top = view()
                        .cursor_pointer()
                        .on_press(move || {
                            store.baskets_cursor_index.set(global_idx);
                            store.open_company(&ticker_open, CompanyViewTab::FinancialsMemo);
                        })
                        .on_context_menu(move |e: &ContextMenuEvent| {
                            show_company_context_menu(store, ticker_ctx.clone(), e.page_position);
                        })
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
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
                                                .bg(rgb(status_dot_color(rep.status))),
                                        )
                                        .child(
                                            text(rep.ticker.clone())
                                                .font_family(FONT_MONO_NUM)
                                                .text_size(px(TEXT_SM))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(INK_HERO)),
                                        ),
                                )
                                .child(
                                    text(price_txt)
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_SM))
                                        .text_color(rgb(INK_PRIMARY)),
                                ),
                        )
                        .child(
                            view().mt(px(2.0)).child(
                                text(rep.name.clone())
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_SM))
                                    .text_color(rgb(INK_SECONDARY))
                                    .truncate()
                                    .number_of_lines(1),
                            ),
                        )
                        .child(mid);

                    let card_footer = view()
                        .mt(px(8.0))
                        .pt(px(6.0))
                        .border_t_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(circle_tag_button(tag, tag_active, false, None, move || {
                            store.toggle_circle_filter(&tag_click)
                        }))
                        .child(quick_move_strip(store, &rep.ticker, rep.bucket));

                    body = body.child(
                        view()
                            .p(px(10.0))
                            .rounded_md()
                            .bg(move || cursor_rgb(store, global_idx, BG_SELECTED_ROW, BG_SURFACE))
                            .border_1()
                            .border_color(move || {
                                cursor_rgb(store, global_idx, INK_HERO, BORDER_SUBTLE)
                            })
                            .hover(|s| s.bg(rgb(BG_HOVER)))
                            .flex()
                            .flex_col()
                            .child(card_top)
                            .child(card_footer),
                    );
                }
            }

            view()
                .flex_1()
                .min_w(px(0.0))
                .rounded_lg()
                .bg(rgb(BG_ROW_ALT))
                .border_1()
                .border_color(rgba(if is_focused {
                    br
                } else {
                    (BORDER_SUBTLE << 8) | 0xFF
                }))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    view()
                        .px(px(12.0))
                        .py(px(10.0))
                        .bg(rgba(if is_focused { bg } else { 0x161620FF }))
                        .border_b_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(fg)))
                                .child(
                                    text(bucket.code())
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_SM))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(fg)),
                                )
                                .child(
                                    text(bucket.short_label_for(l))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_SM))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK_HERO)),
                                ),
                        )
                        .child(
                            text(format!("{cnt}"))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_SM))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_PRIMARY)),
                        ),
                )
                .child(body)
        }))
}

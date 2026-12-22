//! Circle Overview list view: collapsible bucket tables, Core/Watch metric rows, and Out/TooHard rows.

use super::{cursor_rgb, quick_move_strip};
use crate::components::{badge_pill, circle_tag_button, mono_right, obsidian_card};
use crate::format::{
    filter_reports_for_basket, fmt_money_compact_opt, fmt_pct_clean, fmt_price, primary_val,
};
use crate::icons::{ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, icon};
use crate::platform_desktop::show_company_context_menu;
use crate::stores::{AppStore, CompanyViewTab, SortCol};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::model::{
    Bucket, MungerReport, StrikeZoneStatus, primary_circle_tag, secondary_circle_detail,
};
use nsh_core::prelude::*;
use rust_decimal::Decimal;

pub(super) fn render_baskets_list(
    store: AppStore,
    reports: &[MungerReport],
    has_any_filter: bool,
    l: UiLang,
) -> View {
    let basket_filter = store.basket_filter.get();
    let collapsed_set = store.collapsed_baskets.get();
    let circle_filter = store.circle_filter.get();
    let status_filter = store.status_filter.get();
    let sort_col = store.sort_col.get();
    let sort_asc = store.sort_asc.get();

    let order: Vec<Bucket> = match basket_filter {
        Some(b) => vec![b],
        None => Bucket::display_order().to_vec(),
    };

    let nd_label = l.t("净债/OE", "NetDebt/OE");
    let status_label = l.t("状态", "Status");
    let headers: &[(&str, f32, bool, Option<SortCol>)] = &[
        (
            l.t("标的 / 能力圈", "Holding / Circle"),
            0.0,
            false,
            Some(SortCol::Ticker),
        ),
        (l.t("现价", "Price"), 82.0, true, Some(SortCol::Price)),
        (l.t("击球价", "Strike"), 82.0, true, None),
        (
            l.t("距击球价", "vs Strike"),
            82.0,
            true,
            Some(SortCol::Margin),
        ),
        ("5Y ROIC", 76.0, true, Some(SortCol::Roic)),
        (
            l.t("严苛 FCF%", "Strict FCF%"),
            80.0,
            true,
            Some(SortCol::FcfYield),
        ),
        (
            l.t("3Y 股本Δ", "3Y ShareΔ"),
            76.0,
            true,
            Some(SortCol::ShareDelta),
        ),
        (nd_label, 74.0, true, Some(SortCol::NetDebt)),
        (status_label, 96.0, false, None),
        (l.t("分桶", "Move"), 162.0, false, None),
    ];

    let mut linear_idx: usize = 0;
    let mut cards = view()
        .px(px(20.0))
        .pt(px(12.0))
        .pb(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0));

    for bucket in order {
        let (fg, _, _) = bucket_colors(bucket);
        let is_collapsed = basket_filter.is_none() && collapsed_set.contains(&bucket);
        let rows = filter_reports_for_basket(
            reports,
            bucket,
            circle_filter.as_deref(),
            status_filter,
            sort_col,
            sort_asc,
        );
        let row_cnt = rows.len();
        let collapsed_preview = if is_collapsed && !rows.is_empty() {
            Some(
                rows.iter()
                    .map(|r| r.ticker.as_str())
                    .collect::<Vec<_>>()
                    .join(" · "),
            )
        } else {
            None
        };

        let mut hdr_left = view().flex().flex_row().items_center().gap(px(10.0));
        if basket_filter.is_none() {
            hdr_left = hdr_left.child(
                icon(
                    if is_collapsed {
                        ICON_CHEVRON_RIGHT
                    } else {
                        ICON_CHEVRON_DOWN
                    },
                    12.0,
                )
                .text_color(rgb(INK_MUTED)),
            );
        }
        hdr_left = hdr_left
            .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(fg)))
            .child(
                view()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap(px(10.0))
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
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                    )
                    .child(
                        text(format!("{row_cnt}"))
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(INK_MUTED))
                            .tabular_nums(),
                    ),
            );

        let mut hdr = view()
            .px(px(16.0))
            .py(px(10.0))
            .bg(rgb(BG_WELL))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .on_press(move || {
                if store.basket_filter.get_untracked().is_none() {
                    store.toggle_basket_collapsed(bucket);
                }
            })
            .child(hdr_left);
        if !is_collapsed {
            hdr = hdr.border_b_1().border_color(rgb(BORDER_HAIRLINE));
        }
        if let Some(prev) = collapsed_preview {
            hdr = hdr.child(
                text(prev)
                    .font_family(FONT_MONO_NUM)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED))
                    .truncate()
                    .number_of_lines(1),
            );
        }

        let mut block = obsidian_card().child(hdr);

        if !is_collapsed {
            if rows.is_empty() {
                let empty_msg = if has_any_filter {
                    match l {
                        UiLang::Zh => format!(
                            "当前筛选下 [{} · {}] 暂无匹配标的。",
                            bucket.code(),
                            bucket.short_label_for(l)
                        ),
                        UiLang::En => format!(
                            "No matching holdings in [{} · {}] for active filters.",
                            bucket.code(),
                            bucket.short_label_for(l)
                        ),
                    }
                } else {
                    match l {
                        UiLang::Zh => format!(
                            "当前 [{} · {}] 暂无标的。",
                            bucket.code(),
                            bucket.short_label_for(l)
                        ),
                        UiLang::En => format!(
                            "No holdings in [{} · {}] yet.",
                            bucket.code(),
                            bucket.short_label_for(l)
                        ),
                    }
                };
                block = block.child(
                    view().px(px(16.0)).py(px(14.0)).child(
                        text(empty_msg)
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(INK_MUTED)),
                    ),
                );
            } else if matches!(bucket, Bucket::Core | Bucket::Watch) {
                let hdr_row = view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px(px(16.0))
                    .py(px(8.0))
                    .bg(rgb(BG_ROW_ALT))
                    .border_b_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .children(headers.iter().map(|(label, w, right, sort_opt)| {
                        let is_sorted = sort_opt.is_some_and(|c| c == sort_col);
                        let arrow = if is_sorted {
                            if sort_asc { " ↑" } else { " ↓" }
                        } else {
                            ""
                        };
                        let mut cell = view()
                            .px(px(if *right { 6.0 } else { 4.0 }))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0));
                        if *right {
                            cell = cell.justify_end();
                        }
                        if *w > 0.0 {
                            cell = cell.w(px(*w)).flex_shrink_0();
                        } else {
                            cell = cell.flex_1().min_w(px(0.0));
                        }
                        if let Some(col) = *sort_opt {
                            cell = cell
                                .cursor_pointer()
                                .on_press(move || store.toggle_sort(col));
                        }
                        cell = cell.child(
                            text(label.to_owned())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(if is_sorted { INK_PRIMARY } else { INK_MUTED }))
                                .number_of_lines(1),
                        );
                        if !arrow.is_empty() {
                            cell = cell.child(
                                text(arrow)
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_HERO)),
                            );
                        }
                        cell
                    }));
                block = block.child(hdr_row);

                for (local_idx, rep) in rows.into_iter().enumerate() {
                    let global_idx = linear_idx;
                    linear_idx += 1;
                    block = block.child(render_core_watch_row(
                        store,
                        rep,
                        local_idx,
                        global_idx,
                        circle_filter.as_deref(),
                        l,
                    ));
                }
            } else {
                for (local_idx, rep) in rows.into_iter().enumerate() {
                    let global_idx = linear_idx;
                    linear_idx += 1;
                    block = block.child(render_specimen_row(
                        store,
                        rep,
                        local_idx,
                        global_idx,
                        circle_filter.as_deref(),
                        l,
                    ));
                }
            }
        }

        cards = cards.child(block);
    }

    cards
}

fn render_core_watch_row(
    store: AppStore,
    rep: &MungerReport,
    local_idx: usize,
    global_idx: usize,
    circle_filter: Option<&str>,
    l: UiLang,
) -> View {
    let val = primary_val(rep, true);
    let (s_fg, s_bg, s_br) = status_colors(rep.status);
    let dist_opt = val.and_then(|v| v.distance_to_strike_pct);
    let (dist_str, _) = fmt_pct_clean(dist_opt, true);
    let dist_col = match dist_opt {
        Some(d) if d <= Decimal::ZERO && rep.bucket == Bucket::Core => EMERALD_FG,
        Some(d) if d <= Decimal::ZERO && rep.bucket == Bucket::Watch => GOLD_FG,
        Some(_) => INK_SECONDARY,
        None => INK_MUTED,
    };
    let (roic_str, _) = fmt_pct_clean(rep.roic_5y_avg_pct, false);
    let roic_col = match rep.roic_5y_avg_pct {
        Some(v) if v >= Decimal::from(15) => INK_PRIMARY,
        Some(_) => GOLD_FG,
        None => INK_MUTED,
    };
    let yield_opt = val.and_then(|v| v.strict_fcf_yield_mcap_pct);
    let (yield_str, yield_pol) = fmt_pct_clean(yield_opt, false);
    let yield_col = match yield_opt {
        Some(_) if yield_pol < 0 => CORAL_FG,
        Some(_) => INK_PRIMARY,
        None => INK_MUTED,
    };
    let (share_str, share_pol) = fmt_pct_clean(rep.share_change_3y_pct, true);
    let share_col = share_delta_color(rep.share_change_3y_pct, share_pol);
    let nd_oe = rep
        .net_debt_to_owner_earnings
        .map(|v| format!("{v:.2}x"))
        .unwrap_or_else(|| "—".into());
    let nd_col = if rep.net_debt_to_owner_earnings.is_some() {
        INK_SECONDARY
    } else {
        INK_MUTED
    };
    let base_bg = if local_idx.is_multiple_of(2) {
        BG_VIEWPORT
    } else {
        BG_ROW_ALT
    };

    let ticker_open = rep.ticker.clone();
    let ticker_ctx = rep.ticker.clone();
    let tag = primary_circle_tag(&rep.circle);
    let tag_active = circle_filter == Some(tag.as_str());
    let tag_click = tag.clone();
    let sub_detail = secondary_circle_detail(&rep.circle);

    let mut tag_row = view()
        .mt(px(4.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(circle_tag_button(tag, tag_active, false, None, move || {
            store.toggle_circle_filter(&tag_click);
        }));
    if let Some(det) = sub_detail {
        tag_row = tag_row.child(
            text(det)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED))
                .truncate()
                .number_of_lines(1),
        );
    }

    let clickable_metrics = view()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_row()
        .items_center()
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
                .flex_1()
                .min_w(px(0.0))
                .px(px(4.0))
                .flex()
                .flex_col()
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(rep.ticker.clone())
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_SM))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(
                            text(rep.name.clone())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_SM))
                                .text_color(rgb(INK_PRIMARY))
                                .truncate()
                                .number_of_lines(1),
                        ),
                )
                .child(tag_row),
        )
        .child(mono_right(
            fmt_price(rep.price.as_ref().map(|p| p.price), &rep.currency),
            82.0,
            INK_HERO,
        ))
        .child(mono_right(
            fmt_price(val.and_then(|v| v.strike_price), &rep.currency),
            82.0,
            if val.and_then(|v| v.strike_price).is_some() {
                INK_SECONDARY
            } else {
                INK_MUTED
            },
        ))
        .child(mono_right(dist_str, 82.0, dist_col))
        .child(mono_right(roic_str, 76.0, roic_col))
        .child(mono_right(yield_str, 80.0, yield_col))
        .child(mono_right(share_str, 76.0, share_col))
        .child(mono_right(nd_oe, 74.0, nd_col))
        .child(
            view()
                .w(px(96.0))
                .flex_shrink_0()
                .px(px(6.0))
                .flex()
                .flex_row()
                .items_center()
                .child({
                    let is_watch_disc =
                        rep.bucket == Bucket::Watch && rep.status == StrikeZoneStatus::InStrikeZone;
                    if is_watch_disc {
                        badge_pill(
                            l.t("观察池折价", "Watch Disc.").to_owned(),
                            GOLD_FG,
                            GOLD_BG,
                            GOLD_BORDER,
                        )
                    } else {
                        badge_pill(rep.status.label_for(l).to_owned(), s_fg, s_bg, s_br)
                    }
                }),
        );

    view()
        .flex()
        .flex_row()
        .items_center()
        .px(px(16.0))
        .py(px(10.0))
        .bg(move || cursor_rgb(store, global_idx, BG_SELECTED_ROW, base_bg))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .child(clickable_metrics)
        .child(quick_move_strip(store, &rep.ticker, rep.bucket))
}

fn render_specimen_row(
    store: AppStore,
    rep: &MungerReport,
    local_idx: usize,
    global_idx: usize,
    circle_filter: Option<&str>,
    l: UiLang,
) -> View {
    let base_bg = if local_idx.is_multiple_of(2) {
        BG_VIEWPORT
    } else {
        BG_ROW_ALT
    };
    let ticker_open = rep.ticker.clone();
    let ticker_ctx = rep.ticker.clone();
    let tag = primary_circle_tag(&rep.circle);
    let tag_active = circle_filter == Some(tag.as_str());
    let tag_click = tag.clone();
    let latest_row = rep.ttm_row.as_ref().or_else(|| rep.annual_rows.last());
    let price_txt = fmt_price(rep.price.as_ref().map(|p| p.price), &rep.currency);
    let oe_txt = fmt_money_compact_opt(
        latest_row.and_then(|r| r.strict_owner_earnings),
        &rep.currency,
    );

    view()
        .px(px(16.0))
        .py(px(12.0))
        .bg(move || cursor_rgb(store, global_idx, BG_SELECTED_ROW, base_bg))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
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
                                .items_baseline()
                                .gap(px(8.0))
                                .min_w(px(0.0))
                                .child(
                                    text(rep.ticker.clone())
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_BASE))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(INK_HERO)),
                                )
                                .child(
                                    text(rep.name.clone())
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_SM))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK_PRIMARY))
                                        .truncate()
                                        .number_of_lines(1),
                                ),
                        )
                        .child(circle_tag_button(tag, tag_active, false, None, move || {
                            store.toggle_circle_filter(&tag_click)
                        })),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            text(format!(
                                "{} {price_txt} · {} {oe_txt}",
                                l.t("现价", "Price"),
                                l.t("严苛 OE", "Strict OE"),
                            ))
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(INK_SECONDARY))
                            .tabular_nums(),
                        )
                        .child(quick_move_strip(store, &rep.ticker, rep.bucket)),
                ),
        )
        .child(
            text(rep.too_hard_reason.clone().unwrap_or_else(|| {
                l.t("已拒绝或能力圈外。", "Rejected or Too Hard.")
                    .to_owned()
            }))
            .font_family(FONT_UI)
            .text_size(px(TEXT_BASE))
            .line_height(px(20.0))
            .text_color(rgb(INK_SECONDARY)),
        )
}

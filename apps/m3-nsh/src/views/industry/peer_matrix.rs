//! L0 Peer Matrix card and 10-K batch fetch controls.

use crate::components::{badge_pill, obsidian_card};
use crate::format::{fmt_pct_clean, fmt_price};
use crate::stores::AppStore;
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::industry::{self, IndustryProfile};
use m3_core::lake::UniverseRow;
use m3_core::model::Bucket;
use nsh_core::prelude::*;
use rust_decimal::Decimal;
use std::collections::BTreeMap;

// ── L0 Peer Matrix & 10-K Batch Fetch ────────────────────────────────────────

pub(super) fn render_peer_matrix_card(store: AppStore, profile: &IndustryProfile) -> View {
    let multiple_low = profile.multiple_low;
    let slug = profile.slug.clone();
    let anchor_mult_lbl = multiple_low
        .map(|m| format!("{}x", m.round_dp(1).normalize()))
        .unwrap_or_else(|| "18x".to_owned());

    obsidian_card()
        .w_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(move || {
                                store
                                    .lang
                                    .get()
                                    .t(
                                        "代表公司 L0 确定性财务矩阵",
                                        "Representative Peer L0 Financial Matrix",
                                    )
                                    .to_owned()
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_MD))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                        )
                        .child(badge_pill("0 LLM", EMERALD_FG, EMERALD_BG, EMERALD_BORDER)),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_shrink_0()
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgba(SKY_BG))
                                .border_1()
                                .border_color(rgba(SKY_BORDER))
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .on_press(move || store.start_industry_batch_10k_fetch())
                                .child(
                                    text(move || {
                                        let l = store.lang.get();
                                        if store.industry_batch_10k_running.get() {
                                            l.t("拉取 10-K 中…", "Fetching 10-Ks…").to_owned()
                                        } else {
                                            l.t("拉取同行 10-K", "Fetch Peer 10-Ks").to_owned()
                                        }
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(SKY_FG)),
                                ),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgba(VIOLET_BG))
                                .border_1()
                                .border_color(rgba(VIOLET_BORDER))
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .on_press(move || store.start_industry_deep_research())
                                .child(
                                    text(move || {
                                        let l = store.lang.get();
                                        let running = store.industry_research_running.get()
                                            && store.industry_research_slug.get().as_deref()
                                                == Some(slug.as_str());
                                        if running {
                                            l.t("4 视角运行中…", "4-Lens Running…").to_owned()
                                        } else {
                                            l.t("生成 / 刷新行业 4 视角深研", "Generate / Refresh 4-Lens")
                                                .to_owned()
                                        }
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(VIOLET_FG)),
                                ),
                        ),
                ),
        )
        .child(dynamic(move || {
            let l = store.lang.get();
            let rows = store.industry_peer_rows.get();
            let buckets_by_ticker: BTreeMap<String, Bucket> = store.reports.with(|reps| {
                reps.iter()
                    .map(|r| (r.ticker.to_ascii_uppercase(), r.bucket))
                    .collect()
            });

            if rows.is_empty() {
                return view()
                    .w_full()
                    .p(px(12.0))
                    .rounded_sm()
                    .bg(rgb(BG_WELL))
                    .border_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .child(
                        text(
                            l.t(
                                "暂无 DuckDB L0 同行财务快照（请添加美股代码或先同步全美股 L0 湖仓）。",
                                "No DuckDB L0 financial snapshot yet (add US tickers or sync US L0 lakehouse).",
                            )
                            .to_owned(),
                        )
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED)),
                    )
                    .into_element();
            }

            view()
                .w_full()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(render_peer_matrix_header(l, &anchor_mult_lbl))
                .children(rows.into_iter().enumerate().map(|(idx, row)| {
                    let bucket_opt = buckets_by_ticker
                        .get(&row.ticker.to_ascii_uppercase())
                        .copied()
                        .or(row.bucket_opt);
                    render_peer_matrix_row(store, idx, row, multiple_low, bucket_opt, l)
                }))
                .into_element()
        }))
}

fn render_peer_matrix_header(l: UiLang, anchor_mult_lbl: &str) -> View {
    let hdr_cell = |txt: &str, width: f32, right: bool| {
        let mut cell = view().w(px(width)).flex_shrink_0().flex().flex_row();
        if right {
            cell = cell.justify_end();
        }
        cell.child(
            text(txt.to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_2XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_MUTED))
                .number_of_lines(1),
        )
    };

    view()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .bg(rgb(BG_WELL))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            view()
                .flex_1()
                .min_w(px(120.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(hdr_cell("Ticker", 64.0, false))
                .child(
                    view().flex_1().min_w(px(0.0)).child(
                        text(l.t("公司", "Company").to_owned())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_2XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_MUTED)),
                    ),
                )
                .child(hdr_cell(l.t("现价", "Price"), 66.0, true))
                .child(hdr_cell("5Y ROIC", 62.0, true))
                .child(hdr_cell(l.t("5Y毛利", "5Y GM"), 58.0, true))
                .child(hdr_cell(l.t("杠杆", "NetDebt"), 58.0, true))
                .child(hdr_cell("FCF%", 58.0, true))
                .child(hdr_cell(
                    &format!("{} ({anchor_mult_lbl})", l.t("击球差", "Strike")),
                    108.0,
                    true,
                )),
        )
        .child(hdr_cell(l.t("能力圈", "Circle"), 86.0, true))
}

fn render_peer_matrix_row(
    store: AppStore,
    idx: usize,
    row: UniverseRow,
    multiple_low: Option<Decimal>,
    bucket_opt: Option<Bucket>,
    l: UiLang,
) -> View {
    let (adj_strike, dist_pct) = industry::compute_industry_strike_price(&row, multiple_low);
    let ticker_open = row.ticker.clone();
    let ticker_lbl = row.ticker.clone();
    let name_lbl = row.name.clone();
    let price_txt = fmt_price(row.latest_price, "USD");
    let roic_txt = fmt_pct_clean(row.roic_5y_avg_pct, false).0;
    let margin_txt = fmt_pct_clean(row.gross_margin_5y_avg_pct, false).0;
    let lev_txt = row
        .net_debt_to_oe
        .map(|d| format!("{:.1}x", d.round_dp(1)))
        .unwrap_or_else(|| "—".to_owned());
    let fcf_txt = fmt_pct_clean(row.strict_fcf_yield_pct, false).0;

    let (strike_txt, strike_col) = match (adj_strike, dist_pct) {
        (Some(s), Some(d)) => {
            let (d_str, _) = fmt_pct_clean(Some(d), true);
            let col = if d <= Decimal::ZERO {
                EMERALD_FG
            } else if d <= Decimal::from(15) {
                GOLD_FG
            } else {
                SKY_FG
            };
            (format!("${:.2} ({d_str})", s), col)
        }
        (Some(s), None) => (format!("${:.2}", s), SKY_FG),
        (None, _) => ("—".to_owned(), INK_MUTED),
    };

    let num_cell = |txt: String, width: f32, col: u32| {
        view()
            .w(px(width))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .justify_end()
            .child(
                text(txt)
                    .font_family(FONT_MONO_NUM)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(col))
                    .number_of_lines(1),
            )
    };

    let row_bg = if idx.is_multiple_of(2) {
        BG_SURFACE
    } else {
        BG_ROW_ALT
    };

    let circle_cell = match bucket_opt {
        Some(bucket) => {
            let (fg, bg, br) = bucket_colors(bucket);
            let ticker_open_badge = row.ticker.clone();
            view()
                .w(px(86.0))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .justify_end()
                .child(
                    view()
                        .cursor_pointer()
                        .on_press(move || store.open_company_contextual(&ticker_open_badge))
                        .child(badge_pill(bucket.code(), fg, bg, br)),
                )
        }
        None => {
            let row_watch = row.clone();
            view()
                .w(px(86.0))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .justify_end()
                .child(
                    view()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded_xs()
                        .cursor_pointer()
                        .bg(rgba(EMERALD_BG))
                        .border_1()
                        .border_color(rgba(EMERALD_BORDER))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .on_press(move || store.add_universe_company_to_watch(&row_watch))
                        .child(
                            text(l.t("+观察池", "+WATCH").to_owned())
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(EMERALD_FG)),
                        ),
                )
        }
    };

    view()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .bg(rgb(row_bg))
        .border_t_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            view()
                .flex_1()
                .min_w(px(120.0))
                .cursor_pointer()
                .hover(|s| s.opacity(0.88))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .on_press(move || store.open_company_contextual(&ticker_open))
                .child(
                    view().w(px(64.0)).flex_shrink_0().child(
                        text(ticker_lbl)
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(INK_HERO))
                            .number_of_lines(1),
                    ),
                )
                .child(
                    view().flex_1().min_w(px(0.0)).child(
                        text(name_lbl)
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_SECONDARY))
                            .truncate()
                            .number_of_lines(1),
                    ),
                )
                .child(num_cell(price_txt, 66.0, INK_HERO))
                .child(num_cell(roic_txt, 62.0, EMERALD_FG))
                .child(num_cell(margin_txt, 58.0, INK_PRIMARY))
                .child(num_cell(lev_txt, 58.0, INK_SECONDARY))
                .child(num_cell(fcf_txt, 58.0, INK_PRIMARY))
                .child(num_cell(strike_txt, 108.0, strike_col)),
        )
        .child(circle_cell)
}

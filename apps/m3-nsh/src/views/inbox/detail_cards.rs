//! Triage, business profile, financial snapshot, and evidence cards for the L1 Inbox view.

use super::format_sic_line;
use super::stream::{render_triage_quotes_list, triage_inference, triage_verdict_badge};
use crate::components::{
    action_button, animate_shell_spring, badge_pill, obsidian_card, section_header,
};
use crate::format::{fmt_money_compact, fmt_money_compact_opt, fmt_pct_clean, fmt_price};
use crate::platform_desktop::{copy_text_with_notice, open_external_url};
use crate::stores::{AlanScope, AppStore, CompanyViewTab, SignalTriageRecord, TriageVerdict};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::lake::UniverseDrawerDetails;
use m3_core::lake_l1::{SignalEvidence, SignalInboxRow, SignalStatus};
use m3_core::model::WarningSeverity;
use nsh_core::prelude::*;
use rust_decimal::Decimal;

pub(super) fn render_stream_triage_card(
    store: AppStore,
    sig: &SignalInboxRow,
    tr: &SignalTriageRecord,
    l: UiLang,
) -> View {
    let is_alert = tr.verdict == TriageVerdict::FalsificationAlert;
    let (v_lbl, v_fg, v_bg, v_br) = triage_verdict_badge(tr.verdict, l);
    let tk_research = sig.primary_ticker.clone();
    let tk_alan = sig.primary_ticker.clone();
    let tr_headline_alan = tr.headline.clone();
    let tr_seed_alan = match l {
        UiLang::Zh => format!(
            "针对 {} 的 Alan 巡检信号「{}」：{}。请结合一手原文检验其对投资核心假设的影响。",
            sig.primary_ticker, tr.headline, tr.rationale
        ),
        UiLang::En => format!(
            "Review {} Watchdog signal '{}': {}. Check primary filings for impact on thesis.",
            sig.primary_ticker, tr.headline, tr.rationale
        ),
    };

    let mut card = obsidian_card()
        .p(px(18.0))
        .border_color(if is_alert {
            rgba(CORAL_BORDER)
        } else {
            rgb(BORDER_SUBTLE)
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge_pill(v_lbl, v_fg, v_bg, v_br))
                        .child(
                            text(l.t("Alan L1.5 能力圈巡检", "Alan L1.5 Watchdog"))
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_SM))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO)),
                        ),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(action_button(
                            l.t("问 Alan ↗", "Ask Alan ↗"),
                            false,
                            move || {
                                animate_shell_spring();
                                store.open_alan_with_anchor(
                                    AlanScope::Company(tk_alan.clone()),
                                    &tr_headline_alan,
                                    &tr_seed_alan,
                                );
                            },
                        ))
                        .child(action_button(
                            l.t("派 Alan 4 视角深研", "Dispatch Alan 4-Lens Research"),
                            is_alert,
                            move || {
                                store.open_company(&tk_research, CompanyViewTab::FinancialsMemo);
                                store.start_deep_research(&tk_research, None, "stream_watchdog");
                            },
                        )),
                ),
        )
        .child(
            text(tr.headline.clone())
                .font_family(FONT_UI)
                .text_size(px(TEXT_BASE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        )
        .child(
            text(triage_inference(l, &tr.rationale))
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .line_height(px(20.0))
                .text_color(rgb(INK_PRIMARY)),
        );

    if tr.fallback_no_metrics_warning {
        card = card.child(
            view()
                .px(px(10.0))
                .py(px(6.0))
                .rounded_sm()
                .bg(rgba(GOLD_BG))
                .border_1()
                .border_color(rgba(GOLD_BORDER))
                .child(
                    text(l.t(
                        "⚠ 尚未设置个人事前证伪指标，本次已回退至事前验尸与确定性红灯检查。",
                        "⚠ No falsification_metrics set — evaluated against pre-mortem & deterministic warnings.",
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(GOLD_FG)),
                ),
        );
    }

    if !tr.quotes.is_empty() {
        card = card.child(render_triage_quotes_list(&tr.quotes, l));
    }

    if !tr.suggested_metrics.is_empty() {
        card = card.child(
            view()
                .p(px(10.0))
                .rounded_sm()
                .bg(rgba(VIOLET_BG))
                .border_1()
                .border_color(rgba(VIOLET_BORDER))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(l.t(
                        "Alan 建议的事前证伪指标：",
                        "Suggested Falsification Metrics:",
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(VIOLET_FG)),
                )
                .children(tr.suggested_metrics.iter().map(|m| {
                    let m_adopt = m.clone();
                    let tk_adopt = sig.primary_ticker.clone();
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            view().flex_1().min_w(px(0.0)).child(
                                text(format!("+ {m}"))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_PRIMARY)),
                            ),
                        )
                        .child(action_button(
                            l.t("采纳证伪指标", "Adopt Metric"),
                            false,
                            move || {
                                store.selected_ticker.set(tk_adopt.clone());
                                store.adopt_suggested_falsification_metric(&m_adopt);
                            },
                        ))
                })),
        );
    }

    card
}

pub(super) fn render_inbox_business_profile_card(
    store: AppStore,
    sig: &SignalInboxRow,
    details_opt: Option<&UniverseDrawerDetails>,
    l: UiLang,
) -> View {
    let ticker_upper = sig.primary_ticker.trim().to_ascii_uppercase();
    let chunks = store.inbox_selected_business_chunks.get();
    let narrative_chunks: Vec<&SignalEvidence> = chunks
        .iter()
        .filter(|c| {
            c.ticker.eq_ignore_ascii_case(&ticker_upper)
                && !c.section.eq_ignore_ascii_case("company_profile")
        })
        .collect();

    let item1_chunks: Vec<&&SignalEvidence> = narrative_chunks
        .iter()
        .filter(|c| c.section == "item_1")
        .take(2)
        .collect();
    let risk_chunk = narrative_chunks
        .iter()
        .find(|c| c.section == "item_1a" || c.section == "item_7")
        .copied();

    let cik_opt = details_opt.map(|d| d.row.cik.clone());
    let sic_line = details_opt.map(|d| format_sic_line(&d.row, l));
    let fetching_ticker = store.inbox_profile_fetching_ticker.get();
    let is_fetching = fetching_ticker
        .as_deref()
        .is_some_and(|t| t.eq_ignore_ascii_case(&ticker_upper));
    let id_alan = sig.signal_id.clone();

    let filing_tag = narrative_chunks
        .first()
        .and_then(|c| c.filing_date.as_deref())
        .map(|d| format!("SEC 10-K · {d}"))
        .unwrap_or_else(|| l.t("公司业务与行业档案", "BUSINESS & SECTOR").to_owned());

    let mut card = obsidian_card()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(section_header(
            l.t("公司业务简介", "Business Profile · 10-K Item 1"),
            filing_tag,
        ));

    if let Some(sic) = sic_line {
        card = card.child(
            text(sic)
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_SECONDARY)),
        );
    }

    if !item1_chunks.is_empty() || risk_chunk.is_some() {
        for ch in item1_chunks {
            card = card.child(
                view()
                    .p(px(12.0))
                    .rounded_md()
                    .bg(rgb(BG_VIEWPORT))
                    .border_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(ch.title.clone())
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(SKY_FG)),
                    )
                    .child(
                        text(ch.quote.clone())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .line_height(px(20.0))
                            .text_color(rgb(INK_PRIMARY)),
                    ),
            );
        }
        if let Some(rc) = risk_chunk {
            card = card.child(
                view()
                    .p(px(12.0))
                    .rounded_md()
                    .bg(rgb(BG_SHELL))
                    .border_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(rc.title.clone())
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(GOLD_FG)),
                    )
                    .child(
                        text(rc.quote.clone())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .line_height(px(19.0))
                            .text_color(rgb(INK_SECONDARY)),
                    ),
            );
        }
        return card;
    }

    let mut cta_row = view()
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0));
    if let Some(cik_val) = cik_opt {
        let tk_fetch = ticker_upper.clone();
        cta_row = cta_row.child(
            view()
                .px(px(12.0))
                .py(px(6.0))
                .rounded_sm()
                .cursor_pointer()
                .bg(rgba(SKY_BG))
                .border_1()
                .border_color(rgba(SKY_BORDER))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .on_press(move || store.trigger_profile_fetch(&tk_fetch, &cik_val))
                .child(
                    text(
                        if is_fetching {
                            l.t("正在拉取 10-K 业务原文…", "Fetching 10-K Profile…")
                        } else {
                            l.t("拉取 10-K 业务简介 (0 LLM)", "Fetch 10-K Profile (0 LLM)")
                        }
                        .to_owned(),
                    )
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(SKY_FG)),
                ),
        );
    }
    let tk_alan_profile = ticker_upper.clone();
    let seed_alan_profile = match l {
        UiLang::Zh => format!(
            "请快速梳理 {} 的主营业务模式、护城河与核心风险要点。",
            ticker_upper
        ),
        UiLang::En => format!(
            "Summarize {}'s core business model, moat, and primary filing risks.",
            ticker_upper
        ),
    };
    cta_row = cta_row
        .child(
            view()
                .px(px(12.0))
                .py(px(6.0))
                .rounded_sm()
                .cursor_pointer()
                .bg(rgba(VIOLET_BG))
                .border_1()
                .border_color(rgba(VIOLET_BORDER))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .on_press(move || {
                    animate_shell_spring();
                    store.open_alan_with_anchor(
                        AlanScope::Company(tk_alan_profile.clone()),
                        l.t("10-K 业务梳理", "10-K Business Profile"),
                        &seed_alan_profile,
                    );
                })
                .child(
                    text(l.t("打开 Alan 讨论 ↗", "Ask Alan ↗").to_owned())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(VIOLET_FG)),
                ),
        )
        .child(
            view()
                .px(px(12.0))
                .py(px(6.0))
                .rounded_sm()
                .cursor_pointer()
                .bg(rgb(BG_WELL))
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .on_press(move || {
                    store.triage_inbox_signal(&id_alan, SignalStatus::Researching, false, true);
                })
                .child(
                    text(
                        l.t("派 Alan 4 视角深研", "Dispatch 4-Lens Research")
                            .to_owned(),
                    )
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(INK_PRIMARY)),
                ),
        );

    card.child(
        text(
            l.t(
                "本地仅缓存了代码与行业元数据，尚未下载最新 SEC 10-K 业务原文。可一键零 LLM 拉取 10-K Item 1 业务说明与核心风险，或直接派 Alan 快速梳理。",
                "Only registration metadata is indexed locally; latest 10-K Item 1 business text has not been fetched yet. Pull 10-K sections below (0 LLM tokens) or ask Alan.",
            )
            .to_owned(),
        )
        .font_family(FONT_UI)
        .text_size(px(TEXT_SM))
        .line_height(px(19.0))
        .text_color(rgb(INK_MUTED)),
    )
    .child(cta_row)
}

pub(super) fn render_inbox_financial_snapshot_card(
    store: AppStore,
    details: &UniverseDrawerDetails,
    in_watchlist: bool,
    l: UiLang,
) -> View {
    let row = &details.row;
    let roic_txt = row
        .roic_5y_avg_pct
        .map(|v| format!("{:.1}%", v.round_dp(1)))
        .unwrap_or_else(|| "—".into());
    let gm_txt = row
        .gross_margin_5y_avg_pct
        .map(|v| format!("{:.1}%", v.round_dp(1)))
        .unwrap_or_else(|| "—".into());
    let (fcf_txt, fcf_pol) = fmt_pct_clean(row.strict_fcf_yield_pct, false);
    let (sbc_txt, _) = fmt_pct_clean(row.sbc_to_ocf_pct, false);
    let (share_txt, share_pol) = fmt_pct_clean(row.share_change_3y_pct, true);
    let nd_txt = row
        .net_debt_to_oe
        .map(|v| format!("{v:.2}x"))
        .unwrap_or_else(|| "—".into());

    let kpi_tile = |label: &str, val: String, val_col: u32| -> View {
        view()
            .flex_1()
            .min_w(px(0.0))
            .p(px(10.0))
            .rounded_md()
            .bg(rgb(BG_VIEWPORT))
            .border_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                text(label.to_owned())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_MUTED)),
            )
            .child(
                text(val)
                    .font_family(FONT_MONO_NUM)
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(val_col))
                    .truncate()
                    .number_of_lines(1),
            )
    };

    let mut card = obsidian_card()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(section_header(
            l.t(
                "确定性 5Y 财务快照 & 同业对照",
                "Deterministic 5Y Financials & Peers",
            ),
            "DUCKDB L0 · 0 LLM TOKEN".to_owned(),
        ));

    if !in_watchlist {
        card = card.child(
            view()
                .px(px(12.0))
                .py(px(6.0))
                .rounded_sm()
                .bg(rgb(BG_SHELL))
                .border_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .child(
                    text(
                        l.t(
                            "未入能力圈 · 仅展示历史确定性财务与同业分位；认可行业与商业模式后再入观察池并设定个人击球倍数。",
                            "Outside Circle · showing historical deterministic metrics and peers only; add to Watch and set personal multiples after understanding the business.",
                        )
                        .to_owned(),
                    )
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED)),
                ),
        );
    }

    card = card
        .child(
            view()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(kpi_tile(
                    l.t("最新股价", "Price"),
                    fmt_price(row.latest_price, "USD"),
                    INK_HERO,
                ))
                .child(kpi_tile("5Y ROIC", roic_txt, EMERALD_FG))
                .child(kpi_tile(
                    l.t("严苛 FCF%", "Strict FCF%"),
                    fcf_txt,
                    if fcf_pol < 0 { CORAL_FG } else { INK_PRIMARY },
                ))
                .child(kpi_tile(
                    l.t("5Y 毛利率", "5Y Gross Margin"),
                    gm_txt,
                    INK_PRIMARY,
                )),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(kpi_tile("SBC / OCF", sbc_txt, INK_SECONDARY))
                .child(kpi_tile(
                    l.t("3Y 股本变化", "3Y Shrs Δ"),
                    share_txt,
                    share_delta_color(row.share_change_3y_pct, share_pol),
                ))
                .child(kpi_tile(
                    l.t("净负债 / OE", "Net Debt / OE"),
                    nd_txt,
                    INK_SECONDARY,
                ))
                .child(kpi_tile(
                    l.t("质量综合分", "Quality Score"),
                    format!("{:.1}", row.quality_score),
                    SKY_FG,
                )),
        );

    if in_watchlist && (row.strike_price.is_some() || row.distance_to_strike_pct.is_some()) {
        let (dist_txt, _) = fmt_pct_clean(row.distance_to_strike_pct, true);
        let dist_col = if row
            .distance_to_strike_pct
            .is_some_and(|d| d <= Decimal::ZERO)
        {
            EMERALD_FG
        } else {
            GOLD_FG
        };
        card = card.child(
            view()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(kpi_tile(
                    l.t("个人击球价", "Strike Price"),
                    fmt_price(row.strike_price, "USD"),
                    INK_HERO,
                ))
                .child(kpi_tile(
                    l.t("距击球价", "Dist. to Strike"),
                    dist_txt,
                    dist_col,
                )),
        );
    }

    if !details.annuals.is_empty() {
        let recent: Vec<_> = details.annuals.iter().rev().take(5).collect();
        let recent_len = recent.len();
        let mut tbl = view()
            .rounded_md()
            .bg(rgb(BG_VIEWPORT))
            .border_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .px(px(12.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .child(
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .child(
                        view().w(px(82.0)).flex_shrink_0().child(
                            text(l.t("财年", "FY"))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                    )
                    .child(
                        view().flex_1().flex().flex_row().justify_end().child(
                            text(l.t("营收", "Revenue"))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                    )
                    .child(
                        view().w(px(64.0)).flex().flex_row().justify_end().child(
                            text(l.t("毛利%", "GM%"))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                    )
                    .child(
                        view().w(px(64.0)).flex().flex_row().justify_end().child(
                            text("ROIC")
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                    )
                    .child(
                        view().flex_1().flex().flex_row().justify_end().child(
                            text(l.t("严苛OE", "Strict OE"))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                    ),
            );
        for (idx, a) in recent.into_iter().enumerate() {
            let gm = a
                .gross_margin_pct
                .map(|v| format!("{:.1}%", v.round_dp(1)))
                .unwrap_or_else(|| "—".into());
            let roic = a
                .roic_pct
                .map(|v| format!("{:.1}%", v.round_dp(1)))
                .unwrap_or_else(|| "—".into());
            let oe_col = match a.strict_owner_earnings {
                Some(v) if v > Decimal::ZERO => EMERALD_FG,
                Some(_) => CORAL_FG,
                None => INK_MUTED,
            };
            let mut tr = view()
                .flex()
                .flex_row()
                .items_center()
                .py(px(4.0))
                .child(
                    view().w(px(82.0)).flex_shrink_0().child(
                        text(a.period_end.clone())
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_SECONDARY)),
                    ),
                )
                .child(
                    view().flex_1().flex().flex_row().justify_end().child(
                        text(fmt_money_compact(a.revenue, "USD"))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_PRIMARY)),
                    ),
                )
                .child(
                    view().w(px(64.0)).flex().flex_row().justify_end().child(
                        text(gm)
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_PRIMARY)),
                    ),
                )
                .child(
                    view().w(px(64.0)).flex().flex_row().justify_end().child(
                        text(roic)
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(EMERALD_FG)),
                    ),
                )
                .child(
                    view().flex_1().flex().flex_row().justify_end().child(
                        text(fmt_money_compact_opt(a.strict_owner_earnings, "USD"))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(oe_col)),
                    ),
                );
            if idx + 1 < recent_len {
                tr = tr.border_b_1().border_color(rgb(BORDER_HAIRLINE));
            }
            tbl = tbl.child(tr);
        }
        card = card.child(tbl);
    }

    if let Some(peers) = details.peers.as_ref().filter(|p| p.peer_count > 1) {
        let roic_p = peers
            .roic_percentile
            .map(|p| format!("P{p:.0}"))
            .unwrap_or_else(|| "—".into());
        let gm_p = peers
            .gross_margin_percentile
            .map(|p| format!("P{p:.0}"))
            .unwrap_or_else(|| "—".into());
        let fcf_p = peers
            .strict_fcf_yield_percentile
            .map(|p| format!("P{p:.0}"))
            .unwrap_or_else(|| "—".into());

        let mut peer_bar = view()
            .pt(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(8.0))
            .child(
                text(match l {
                    UiLang::Zh => format!(
                        "{} · {} 家同业分位: ROIC {roic_p} · 毛利 {gm_p} · FCF {fcf_p}",
                        peers.sic_group, peers.peer_count
                    ),
                    UiLang::En => format!(
                        "{} · {} peers: ROIC {roic_p} · GM {gm_p} · FCF {fcf_p}",
                        peers.sic_group, peers.peer_count
                    ),
                })
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_XS))
                .text_color(rgb(SKY_FG)),
            );

        if !peers.top_peers.is_empty() {
            peer_bar = peer_bar.child(
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(peers.top_peers.iter().take(4).map(|p| {
                        let jump = p.ticker.clone();
                        view()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded_xs()
                            .bg(rgb(BG_WELL))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .hover(|s| s.bg(rgb(BG_HOVER)))
                            .cursor_pointer()
                            .on_press(move || store.open_inbox_signal_target(&jump))
                            .child(
                                text(p.ticker.clone())
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_SECONDARY)),
                            )
                    })),
            );
        }
        card = card.child(peer_bar);
    }

    let warnings = row.parsed_warnings();
    if !warnings.is_empty() {
        card = card.child(view().flex().flex_row().flex_wrap().gap(px(6.0)).children(
            warnings.into_iter().map(|w| {
                let (fg, bg, br) = match w.severity {
                    WarningSeverity::Red => (CORAL_FG, CORAL_BG, CORAL_BORDER),
                    WarningSeverity::Amber => (GOLD_FG, GOLD_BG, GOLD_BORDER),
                    WarningSeverity::Info => (SLATE_FG, SLATE_BG, SLATE_BORDER),
                };
                badge_pill(w.title, fg, bg, br)
            }),
        ));
    }

    card
}

pub(super) fn render_evidence_card(store: AppStore, ev: &SignalEvidence, l: UiLang) -> View {
    let copy_url = ev.source_url.clone();
    let open_url_str = ev.source_url.clone();
    let copy_label = format!("{} {}", ev.ticker, ev.doc_type);
    let date_str = ev.filing_date.as_deref().unwrap_or("—");
    let has_url = !ev.source_url.trim().is_empty();
    let tk_alan = ev.ticker.clone();
    let anchor_title = if ev.title.trim().is_empty() {
        format!("{} {}", ev.doc_type, ev.section)
    } else {
        ev.title.clone()
    };
    let ev_seed = match l {
        UiLang::Zh => format!(
            "针对 {} {} ({}) 原文摘录「{}」，请核查其前后文并评估投资含义。",
            ev.ticker, ev.doc_type, ev.section, ev.quote
        ),
        UiLang::En => format!(
            "Review this {} {} ({}) excerpt and its context: {}",
            ev.ticker, ev.doc_type, ev.section, ev.quote
        ),
    };

    let mut right_meta = view()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            text(format!(
                "{} {:.0}%",
                l.t("相似度", "Sim"),
                ev.similarity * 100.0
            ))
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(EMERALD_FG)),
        )
        .child(
            view()
                .px(px(8.0))
                .py(px(2.0))
                .rounded_xs()
                .bg(rgba(VIOLET_BG))
                .border_1()
                .border_color(rgba(VIOLET_BORDER))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .cursor_pointer()
                .on_press(move || {
                    animate_shell_spring();
                    store.open_alan_with_anchor(
                        AlanScope::Company(tk_alan.clone()),
                        &anchor_title,
                        &ev_seed,
                    );
                })
                .child(
                    text(l.t("问 Alan ↗", "Ask Alan ↗"))
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(VIOLET_FG)),
                ),
        );

    if has_url {
        right_meta = right_meta
            .child(
                view()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded_xs()
                    .bg(rgb(BG_WELL))
                    .border_1()
                    .border_color(rgb(BORDER_PILL))
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .cursor_pointer()
                    .on_press(move || {
                        copy_text_with_notice(store, copy_url.clone(), &copy_label);
                    })
                    .child(
                        text(l.t("复制 URL", "Copy URL"))
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(INK_SECONDARY)),
                    ),
            )
            .child(
                view()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded_xs()
                    .bg(rgba(SKY_BG))
                    .border_1()
                    .border_color(rgba(SKY_BORDER))
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .cursor_pointer()
                    .on_press(move || open_external_url(&open_url_str))
                    .child(
                        text(l.t("打开原文 ↗", "Open SEC ↗"))
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(SKY_FG)),
                    ),
            );
    }

    let mut card = obsidian_card()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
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
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(badge_pill(ev.doc_type.clone(), SKY_FG, SKY_BG, SKY_BORDER))
                        .child(
                            view()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded_xs()
                                .bg(rgb(BG_WELL))
                                .child(
                                    text(ev.section.clone())
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_2XS))
                                        .text_color(rgb(INK_SECONDARY)),
                                ),
                        )
                        .child(
                            text(format!("{} · {}", ev.ticker, date_str))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                )
                .child(right_meta),
        );

    if !ev.title.trim().is_empty() {
        card = card.child(
            text(ev.title.clone())
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        );
    }

    card = card.child(
        view()
            .px(px(14.0))
            .py(px(10.0))
            .rounded_md()
            .bg(rgb(BG_SHELL))
            .border_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .child(
                text(ev.quote.clone())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_SM))
                    .line_height(px(19.0))
                    .text_color(rgb(INK_PRIMARY)),
            ),
    );

    if has_url {
        card = card.child(
            text(ev.source_url.clone())
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(INK_MUTED))
                .truncate()
                .number_of_lines(1),
        );
    }

    card
}

//! Briefing mode and reading pane for the L1 Inbox view.

use super::stream::{render_triage_quotes_list, triage_inference, triage_verdict_badge};
use crate::components::{
    action_button, animate_shell_spring, badge_pill, obsidian_card, section_header, seg_group,
    seg_tab,
};
use crate::format::{fmt_pct_clean, fmt_price, fmt_time_cn_for};
use crate::platform_desktop::open_external_url;
use crate::stores::{
    AlanScope, AppStore, BriefingPeriod, CircleBriefing, CompanyViewTab, InboxViewMode,
    TriageVerdict,
};
use crate::theme::*;
use crate::views::onboarding::onboarding_card;
use m3_core::i18n::UiLang;
use m3_core::model::Bucket;
use nsh_core::prelude::*;
use rust_decimal::Decimal;

pub(super) fn render_briefing_view(store: AppStore, l: UiLang) -> View {
    let show_onboarding = store.should_show_onboarding();
    let period = store.briefing_period.get();
    let briefings = store.briefings.get();
    let proactive_running = store.proactive_running.get();
    let selected_id = store.selected_briefing_id.get();

    let period_briefings: Vec<&CircleBriefing> =
        briefings.iter().filter(|b| b.period == period).collect();
    let active_briefing: Option<&CircleBriefing> = selected_id
        .as_deref()
        .and_then(|id| {
            period_briefings
                .iter()
                .find(|b| b.briefing_id == id)
                .copied()
        })
        .or_else(|| period_briefings.first().copied())
        .or_else(|| {
            selected_id
                .as_deref()
                .and_then(|id| briefings.iter().find(|b| b.briefing_id == id))
        })
        .or_else(|| briefings.first());

    let left_controls = view()
        .p(px(14.0))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .bg(rgb(BG_SURFACE))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(l.t("简报周期", "Cadence"))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_SECONDARY)),
                )
                .child(
                    seg_group()
                        .child(seg_tab(
                            l.t("日简报", "Daily"),
                            period == BriefingPeriod::Daily,
                            Some((EMERALD_FG, EMERALD_BG)),
                            false,
                            move || store.set_briefing_period(BriefingPeriod::Daily),
                        ))
                        .child(seg_tab(
                            l.t("周简报", "Weekly"),
                            period == BriefingPeriod::Weekly,
                            Some((SKY_FG, SKY_BG)),
                            false,
                            move || store.set_briefing_period(BriefingPeriod::Weekly),
                        )),
                ),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(action_button(
                    if proactive_running {
                        l.t("生成中…", "Generating…")
                    } else {
                        l.t("立即生成简报", "Generate Briefing")
                    },
                    true,
                    move || store.generate_briefing_now(period, true),
                ))
                .child(action_button(
                    if proactive_running {
                        l.t("巡检中…", "Checking…")
                    } else {
                        l.t("巡检能力圈", "Catch Up Circle")
                    },
                    false,
                    move || store.run_proactive_catchup(),
                )),
        );

    let timeline_list = if period_briefings.is_empty() {
        view().p(px(16.0)).child(
            text(l.t(
                "当前周期暂无历史简报。点击上方「立即生成简报」生成当前能力圈简报（静默期 0 LLM Token）。",
                "No saved briefings for this period yet. Click Generate Briefing above (0 LLM tokens in quiet periods).",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .line_height(px(18.0))
            .text_color(rgb(INK_MUTED)),
        )
    } else {
        let active_bid = active_briefing.map(|b| b.briefing_id.as_str());
        view()
            .flex()
            .flex_col()
            .children(period_briefings.into_iter().enumerate().map(|(idx, b)| {
                let is_selected = active_bid == Some(b.briefing_id.as_str());
                let bid = b.briefing_id.clone();
                let has_alerts = b
                    .watchdog_hits
                    .iter()
                    .any(|h| h.verdict == TriageVerdict::FalsificationAlert);
                let dot_col = if has_alerts {
                    CORAL_FG
                } else if b.pending_verification_count > 0 {
                    GOLD_FG
                } else if b.is_quiet {
                    INK_MUTED
                } else {
                    EMERALD_FG
                };
                let mut row = view()
                    .px(px(14.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .on_press(move || store.select_briefing(&bid));
                if is_selected {
                    row = row.bg(rgb(BG_SELECTED_ROW));
                } else {
                    row = row
                        .bg(rgb(if idx % 2 == 1 {
                            BG_ROW_ALT
                        } else {
                            BG_VIEWPORT
                        }))
                        .hover(|s| s.bg(rgb(BG_HOVER)));
                }
                row.child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(dot_col)))
                                .child(
                                    text(b.period_key.clone())
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_XS))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(INK_HERO)),
                                ),
                        )
                        .child(
                            text(fmt_time_cn_for(Some(b.generated_at_ms), l))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                )
                .child(
                    text(b.headline.clone())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_SM))
                        .font_weight(if is_selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if is_selected { INK_HERO } else { INK_PRIMARY }))
                        .truncate()
                        .number_of_lines(2),
                )
                .child(
                    text(format!(
                        "{} {} · {} {} · {} {}",
                        b.strike_radar.len(),
                        l.t("击球", "strike"),
                        b.filing_deltas.len(),
                        l.t("财报", "filings"),
                        b.watchdog_hits.len(),
                        l.t("巡检", "hits"),
                    ))
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_MUTED)),
                )
            }))
    };

    let detail_content = match active_briefing {
        Some(b) => render_briefing_reading_pane(store, b, l),
        None => obsidian_card()
            .p(px(28.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        text(l.t(
                            "尚无历史能力圈简报",
                            "No Saved Circle Briefings Yet",
                        ))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_MD))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                    )
                    .child(badge_pill(
                        l.t("静默 0 LLM Token", "0 LLM Tokens When Quiet"),
                        EMERALD_FG,
                        EMERALD_BG,
                        EMERALD_BORDER,
                    )),
            )
            .child(
                text(l.t(
                    "当你还没有生成日/周简报时，收件箱默认会直接展示「事件流」以便浏览信号。你也可以点击下方按钮立即汇编一次能力圈简报（静默期 0 Token，绝不废话）。",
                    "When no briefings are saved yet, Inbox opens the Stream view by default. You can generate a Circle Briefing anytime below (0 LLM tokens during quiet periods).",
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_BASE))
                .line_height(px(21.0))
                .text_color(rgb(INK_SECONDARY)),
            )
            .child(
                view()
                    .pt(px(4.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(action_button(
                        l.t("立即生成今日简报", "Generate Today's Briefing"),
                        true,
                        move || store.generate_briefing_now(period, true),
                    ))
                    .child(action_button(
                        l.t("切换到事件流", "Switch to Event Stream"),
                        false,
                        move || store.set_inbox_view_mode(InboxViewMode::Stream),
                    )),
            ),
    };

    let split = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex()
        .flex_row()
        .overflow_hidden()
        .child(
            view()
                .w(px(360.0))
                .flex_shrink_0()
                .h_full()
                .border_r_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .bg(rgb(BG_VIEWPORT))
                .flex()
                .flex_col()
                .child(left_controls)
                .child(scroll().flex_1().min_h(px(0.0)).child(timeline_list)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex()
                .flex_col()
                .child(
                    scroll()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(view().p(px(20.0)).child(detail_content)),
                ),
        );

    if show_onboarding {
        view()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                view()
                    .px(px(20.0))
                    .pt(px(14.0))
                    .pb(px(10.0))
                    .border_b_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .child(onboarding_card(store)),
            )
            .child(split)
    } else {
        split
    }
}

fn render_briefing_reading_pane(store: AppStore, b: &CircleBriefing, l: UiLang) -> View {
    let period_badge = match b.period {
        BriefingPeriod::Daily => (
            l.t("日简报", "DAILY"),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        ),
        BriefingPeriod::Weekly => (l.t("周简报", "WEEKLY"), SKY_FG, SKY_BG, SKY_BORDER),
    };
    let tok_label = if b.summary_tokens_used == 0 {
        "0 LLM Token".to_owned()
    } else {
        format!("{} tokens", b.summary_tokens_used)
    };

    let pending = b.pending_verification_count > 0;
    let exec_card = if b.is_quiet
        || b.executive_summary
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
    {
        obsidian_card()
            .p(px(20.0))
            .border_color(rgba(if pending { GOLD_BORDER } else { EMERALD_BORDER }))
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
                            .gap(px(8.0))
                            .child(badge_pill(
                                period_badge.0,
                                period_badge.1,
                                period_badge.2,
                                period_badge.3,
                            ))
                            .child(badge_pill(
                                b.period_key.clone(),
                                INK_SECONDARY,
                                SLATE_BG,
                                SLATE_BORDER,
                            )),
                    )
                    .child(badge_pill(
                        tok_label,
                        EMERALD_FG,
                        EMERALD_BG,
                        EMERALD_BORDER,
                    )),
            )
            .child(
                text(b.headline.clone())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_LG))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if pending { GOLD_FG } else { INK_HERO })),
            )
    } else {
        obsidian_card()
            .p(px(20.0))
            .border_color(rgba(VIOLET_BORDER))
            .flex()
            .flex_col()
            .gap(px(10.0))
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
                            .gap(px(8.0))
                            .child(badge_pill(
                                period_badge.0,
                                period_badge.1,
                                period_badge.2,
                                period_badge.3,
                            ))
                            .child(badge_pill(
                                b.period_key.clone(),
                                INK_SECONDARY,
                                SLATE_BG,
                                SLATE_BORDER,
                            ))
                            .child(badge_pill(
                                l.t("Alan 执行摘要", "Alan Executive Summary"),
                                VIOLET_FG,
                                VIOLET_BG,
                                VIOLET_BORDER,
                            )),
                    )
                    .child(
                        text(format!(
                            "{} · {tok_label}",
                            fmt_time_cn_for(Some(b.generated_at_ms), l)
                        ))
                        .font_family(FONT_MONO_NUM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED)),
                    ),
            )
            .child(
                text(b.headline.clone())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_LG))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_HERO)),
            )
            .child(
                text(b.executive_summary.clone().unwrap_or_default())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_BASE))
                    .line_height(px(22.0))
                    .text_color(rgb(INK_PRIMARY)),
            )
    };

    // ① Strike Radar (WATCH + IN in Strike Zone or <=15% above Strike)
    let mut strike_card = obsidian_card()
        .p(px(18.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_header(
            l.t("① 击球雷达", "① Strike Radar (WATCH + IN)"),
            format!(
                "{} {}",
                b.strike_radar.len(),
                l.t("家候选（击球区或 <=15%）", "within <=15% of Strike")
            ),
        ));
    if b.strike_radar.is_empty() {
        strike_card = strike_card.child(
            text(l.t(
                "当前 WATCH + IN 能力圈中暂无处于击球区或距击球 <= 15% 的标的。",
                "No WATCH + IN Circle holdings are currently in or within 15% of Strike Zone.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .text_color(rgb(INK_MUTED)),
        );
    } else {
        for item in &b.strike_radar {
            let tk = item.ticker.clone();
            let (dist_str, _) = fmt_pct_clean(item.distance_to_strike_pct, true);
            let is_core_strike = item.in_strike_zone && item.bucket == Bucket::Core;
            let is_watch_disc = item.bucket == Bucket::Watch
                && item
                    .distance_to_strike_pct
                    .is_some_and(|d| d <= Decimal::ZERO);
            let dist_col = if is_core_strike { EMERALD_FG } else { GOLD_FG };
            let (bfg, bbg, bbr) = bucket_colors(item.bucket);
            strike_card = strike_card.child(
                view()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded_sm()
                    .bg(rgb(BG_VIEWPORT))
                    .border_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .cursor_pointer()
                    .on_press(move || store.open_company(&tk, CompanyViewTab::FinancialsMemo))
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
                            .child(badge_pill(item.bucket.code(), bfg, bbg, bbr))
                            .child(
                                text(item.ticker.clone())
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_SM))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(INK_HERO)),
                            )
                            .child(
                                text(item.name.clone())
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_SM))
                                    .text_color(rgb(INK_SECONDARY)),
                            ),
                    )
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                text(format!(
                                    "{} / {} {}",
                                    fmt_price(item.latest_price, &item.currency),
                                    l.t("击球", "Strike"),
                                    fmt_price(item.strike_price, &item.currency),
                                ))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_PRIMARY)),
                            )
                            .child(badge_pill(
                                if is_watch_disc {
                                    format!("{} {dist_str}", l.t("观察池折价", "Watch Disc."))
                                } else {
                                    dist_str
                                },
                                dist_col,
                                if is_core_strike { EMERALD_BG } else { GOLD_BG },
                                if is_core_strike {
                                    EMERALD_BORDER
                                } else {
                                    GOLD_BORDER
                                },
                            )),
                    ),
            );
        }
    }

    // ② Filing & Red-Flag Deltas
    let mut filing_card = obsidian_card()
        .p(px(18.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_header(
            l.t("② 财报与排雷异动", "② Filing & Red-Flag Deltas"),
            format!("{} {}", b.filing_deltas.len(), l.t("条异动", "deltas")),
        ));
    if b.filing_deltas.is_empty() {
        filing_card = filing_card.child(
            text(l.t(
                "本周期能力圈内无新增 SEC 财报或确定性红灯异动。",
                "No new SEC filing or deterministic red-flag deltas in your Circle.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .text_color(rgb(INK_MUTED)),
        );
    } else {
        for delta in &b.filing_deltas {
            let tk = delta.ticker.clone();
            let url_open = delta.url.clone();
            let has_url = !delta.url.trim().is_empty();
            let mut row = view()
                .p(px(12.0))
                .rounded_sm()
                .bg(rgb(BG_VIEWPORT))
                .border_1()
                .border_color(if delta.is_red_flag {
                    rgba(CORAL_BORDER)
                } else {
                    rgb(BORDER_HAIRLINE)
                })
                .flex()
                .flex_col()
                .gap(px(6.0))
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
                                .gap(px(8.0))
                                .cursor_pointer()
                                .on_press(move || {
                                    store.open_company(&tk, CompanyViewTab::FinancialsMemo);
                                })
                                .child(
                                    text(delta.ticker.clone())
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_SM))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(INK_HERO)),
                                )
                                .child(badge_pill(
                                    delta.event_type.clone(),
                                    SKY_FG,
                                    SKY_BG,
                                    SKY_BORDER,
                                ))
                                .child(if delta.is_red_flag {
                                    badge_pill(
                                        l.t("红灯警示", "Red Flag"),
                                        CORAL_FG,
                                        CORAL_BG,
                                        CORAL_BORDER,
                                    )
                                } else {
                                    view()
                                }),
                        )
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    text(delta.filing_date.clone().unwrap_or_else(|| {
                                        fmt_time_cn_for(Some(delta.occurred_at_ms), l)
                                    }))
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                                )
                                .child(if has_url {
                                    action_button(
                                        l.t("打开原文 ↗", "Open SEC ↗"),
                                        false,
                                        move || open_external_url(&url_open),
                                    )
                                } else {
                                    view()
                                }),
                        ),
                )
                .child(
                    text(delta.title.clone())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_PRIMARY)),
                );
            if !delta.summary.trim().is_empty() {
                row = row.child(
                    text(delta.summary.clone())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .line_height(px(18.0))
                        .text_color(rgb(INK_SECONDARY)),
                );
            }
            filing_card = filing_card.child(row);
        }
    }

    // ③ Watchdog Hits (FalsificationAlert surfaced at top in coral + one-click Deep Research)
    let mut sorted_hits: Vec<_> = b.watchdog_hits.iter().collect();
    sorted_hits.sort_by_key(|h| std::cmp::Reverse(h.verdict.priority()));

    let mut watchdog_card = obsidian_card()
        .p(px(18.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_header(
            l.t(
                "③ 证伪警报与 Alan 巡检",
                "③ Falsification Alerts & Alan Watchdog Hits",
            ),
            format!("{} {}", sorted_hits.len(), l.t("条命中", "hits")),
        ));

    if pending {
        let label = l.t("待核查", "Pending verification");
        let count = b.pending_verification_count;
        watchdog_card =
            watchdog_card.child(text(format!("{label} ({count})")).text_color(rgb(GOLD_FG)));
    }
    if sorted_hits.is_empty() && !pending {
        watchdog_card = watchdog_card.child(
            text(l.t(
                "本周期 Alan L1.5 巡检未发现证伪警报或实质异动（常规低噪信号已保留在「事件流」折叠区）。",
                "No Falsification Alerts or Material hits from Alan L1.5 Watchdog (routine noise remains collapsed in Stream).",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .text_color(rgb(INK_MUTED)),
        );
    } else {
        for hit in sorted_hits {
            let is_alert = hit.verdict == TriageVerdict::FalsificationAlert;
            let (v_lbl, v_fg, v_bg, v_br) = triage_verdict_badge(hit.verdict, l);
            let tk_open = hit.ticker.clone();
            let tk_research = hit.ticker.clone();
            let tk_alan = hit.ticker.clone();
            let hit_title_alan = hit.headline.clone();
            let hit_seed_alan = match l {
                UiLang::Zh => format!(
                    "请核查 {} 巡检命中「{}」：{}。对照一手 10-K / 财务事实判断是否触发事前证伪条件。",
                    hit.ticker, hit.headline, hit.rationale
                ),
                UiLang::En => format!(
                    "Review {} watchdog hit '{}': {}. Verify against primary 10-K filings and pre-falsification metrics.",
                    hit.ticker, hit.headline, hit.rationale
                ),
            };

            let mut hit_box = view()
                .p(px(14.0))
                .rounded_md()
                .bg(if is_alert {
                    rgba(CORAL_BG)
                } else {
                    rgb(BG_VIEWPORT)
                })
                .border_1()
                .border_color(if is_alert {
                    rgba(CORAL_BORDER)
                } else {
                    rgb(BORDER_SUBTLE)
                })
                .flex()
                .flex_col()
                .gap(px(8.0))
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
                                    text(hit.ticker.clone())
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_MD))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(INK_HERO))
                                        .cursor_pointer()
                                        .on_press(move || {
                                            store.open_company(
                                                &tk_open,
                                                CompanyViewTab::FinancialsMemo,
                                            );
                                        }),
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
                                            &hit_title_alan,
                                            &hit_seed_alan,
                                        );
                                    },
                                ))
                                .child(action_button(
                                    l.t("派 Alan 4 视角深研", "Dispatch Alan 4-Lens Research"),
                                    is_alert,
                                    move || {
                                        store.open_company(
                                            &tk_research,
                                            CompanyViewTab::FinancialsMemo,
                                        );
                                        store.start_deep_research(
                                            &tk_research,
                                            None,
                                            "briefing_watchdog",
                                        );
                                    },
                                )),
                        ),
                )
                .child(
                    text(hit.headline.clone())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_BASE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                )
                .child(
                    text(triage_inference(l, &hit.rationale))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_SM))
                        .line_height(px(19.0))
                        .text_color(rgb(INK_PRIMARY)),
                );

            if hit.fallback_no_metrics_warning {
                hit_box = hit_box.child(
                    view()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded_sm()
                        .bg(rgba(GOLD_BG))
                        .border_1()
                        .border_color(rgba(GOLD_BORDER))
                        .child(
                            text(l.t(
                                "⚠ 该标的尚未设置个人事前证伪指标，本次已回退至事前验尸与确定性红灯检查；建议前往公司档案补充 falsification_metrics。",
                                "⚠ No human falsification_metrics set yet — evaluated against pre-mortem & deterministic warnings. Add metrics in Company Desk.",
                            ))
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(GOLD_FG)),
                        ),
                );
            }

            if !hit.quotes.is_empty() {
                hit_box = hit_box.child(render_triage_quotes_list(&hit.quotes, l));
            }

            watchdog_card = watchdog_card.child(hit_box);
        }
    }

    view()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(exec_card)
        .child(strike_card)
        .child(filing_card)
        .child(watchdog_card)
}

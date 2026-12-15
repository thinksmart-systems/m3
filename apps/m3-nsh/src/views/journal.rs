//! Theme Archetype Clusters & Append-Only Decision Journal view (`⌘5`).

use crate::components::{
    action_button, badge_pill, cmd_kbd_corner, concept_hint_static, mono_left, mono_right,
    obsidian_card, seg_group, seg_tab, styled_input, v_divider, view_header_strip,
};
use crate::format::{
    fmt_pct_clean, fmt_price, fmt_time_cn_for, format_theme_member_distance,
    format_theme_member_roic,
};
use crate::stores::{AppStore, JournalViewTab, app_store::journal_intent_label};
use crate::theme::*;
use m3_core::budget::ThemeCluster;
use m3_core::i18n::UiLang;
use m3_core::journal_valuation::{
    HoldingValuation, PortfolioValuation, PortfolioValuationStatus, evaluate_portfolio,
};
use m3_core::model::{DecisionJournal, JournalAction, MungerReport, PriceSnapshot};
use m3_core::store::now_ms;
use nsh_core::prelude::*;
use rust_decimal::Decimal;

/// Renders Decision Ledger (primary) and Archetype Themes sub-tabs (`⌘5`).
pub fn journal_view(store: AppStore) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(render_journal_header_strip(store))
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(dynamic(move || match store.journal_view_tab.get() {
                    JournalViewTab::Ledger => render_journal_section(store).into_element(),
                    JournalViewTab::Themes => render_themes_section(store).into_element(),
                })),
        )
}

fn render_journal_header_strip(store: AppStore) -> View {
    view_header_strip()
        .child(dynamic(move || {
            let l = store.lang.get();
            let active = store.journal_view_tab.get();
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(seg_group().children(JournalViewTab::all().into_iter().map(|tab| {
                    seg_tab(
                        tab.label_for(l),
                        active == tab,
                        Some((GOLD_FG, GOLD_BG)),
                        false,
                        move || store.journal_view_tab.set(tab),
                    )
                })))
                .child(concept_hint_static(match active {
                    JournalViewTab::Ledger => l.t(
                        "决策意向只增不改，不会改变模拟现金或持仓。",
                        "Saving an intent leaves paper cash and holdings unchanged.",
                    ),
                    JournalViewTab::Themes => l.t(
                        "基于 SIC 与财报聚类生成的商业原型，可直接升级为行业研究。",
                        "Business archetypes clustered from SIC and 10-K filings; promote any to an Industry Study.",
                    ),
                }))
        }))
        .child(dynamic(move || {
            let l = store.lang.get();
            match store.journal_view_tab.get() {
                JournalViewTab::Ledger => {
                    let count = store.journal.with(|j| j.entries.len());
                    let form_open = store.journal_form_open.get();

                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(stat_inline(
                            l.t("未成交意向", "Unexecuted intents"),
                            count.to_string(),
                            INK_HERO,
                        ))
                        .child(action_button(
                            if form_open {
                                l.t("收起表单", "Close Form").to_owned()
                            } else {
                                l.t("+ 记录意向", "+ Record Intent").to_owned()
                            },
                            !form_open,
                            move || {
                                if form_open {
                                    store.close_journal_form();
                                } else {
                                    store.open_journal_form(None);
                                }
                            },
                        ))
                }
                JournalViewTab::Themes => {
                    let tf = store.themes_file.get();
                    let syncing = store.themes_syncing.get();
                    let updated_label = if tf.updated_at_ms > 0 {
                        fmt_time_cn_for(Some(tf.updated_at_ms), l)
                    } else {
                        l.t("未同步", "Unsynced").to_owned()
                    };

                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(stat_inline(
                            l.t("原型簇", "Clusters"),
                            format!("{}", tf.clusters.len()),
                            INK_HERO,
                        ))
                        .child(v_divider())
                        .child(stat_inline(
                            l.t("索引公司", "Indexed"),
                            format!("{}", tf.total_indexed_companies),
                            SKY_FG,
                        ))
                        .child(v_divider())
                        .child(stat_inline(
                            l.t("更新时间", "Updated"),
                            updated_label,
                            INK_SECONDARY,
                        ))
                        .child(
                            view()
                                .relative()
                                .child(action_button(
                                    if syncing {
                                        l.t("同步中…", "Syncing…").to_owned()
                                    } else {
                                        l.t("同步主题图谱", "Sync Themes").to_owned()
                                    },
                                    !syncing,
                                    move || store.start_themes_sync(),
                                ))
                                .child(cmd_kbd_corner(store, "s")),
                        )
                }
            }
        }))
}

fn render_themes_section(store: AppStore) -> View {
    view()
        .w_full()
        .flex()
        .flex_col()
        .child(dynamic(move || {
            let l = store.lang.get();
            let tf = store.themes_file.get();
            let reports = store.reports.get();
            let err_opt = store.themes_error.get();

            let mut body = view()
                .px(px(18.0))
                .pt(px(16.0))
                .pb(px(8.0))
                .flex()
                .flex_col()
                .gap(px(12.0));

            if let Some(err) = err_opt {
                body = body.child(
                    view()
                        .px(px(16.0))
                        .py(px(10.0))
                        .rounded_md()
                        .bg(rgba(CORAL_BG))
                        .border_1()
                        .border_color(rgba(CORAL_BORDER))
                        .child(
                            text(err)
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(CORAL_FG)),
                        ),
                );
            }

            if tf.clusters.is_empty() {
                let syncing = store.themes_syncing.get();
                body = body.child(
                    obsidian_card()
                        .p(px(20.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(16.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    text(
                                        l.t(
                                            "尚未生成商业原型主题簇",
                                            "No cross-company archetype clusters yet",
                                        )
                                        .to_owned(),
                                    )
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_BASE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(INK_HERO)),
                                )
                                .child(
                                    text(
                                        l.t(
                                            "点击右侧「立即同步主题图谱」，自动将全美股同类护城河与商业模式公司聚成主题，方便一键升级为行业研究。",
                                            "Click Sync Themes to cluster US companies with similar business models from the local lakehouse.",
                                        )
                                        .to_owned(),
                                    )
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                                ),
                        )
                        .child(action_button(
                            if syncing {
                                l.t("同步中…", "Syncing…").to_owned()
                            } else {
                                l.t("立即同步主题图谱", "Sync Themes Now").to_owned()
                            },
                            !syncing,
                            move || store.start_themes_sync(),
                        )),
                );
            } else {
                body = body.children(
                    tf.clusters
                        .iter()
                        .map(|cluster| render_theme_cluster_card(store, cluster, &reports, l)),
                );
            }

            body
        }))
}

fn render_theme_cluster_card(
    store: AppStore,
    cluster: &ThemeCluster,
    reports: &[MungerReport],
    l: UiLang,
) -> View {
    let median_roic = cluster
        .median_roic_5y_pct
        .map(|r| format!("{} {r:.1}%", l.t("中位 ROIC", "Med ROIC")))
        .unwrap_or_else(|| format!("{} —", l.t("中位 ROIC", "Med ROIC")));
    let sic_txt = if cluster.sic_codes.is_empty() {
        "SIC —".to_owned()
    } else {
        let codes: Vec<String> = cluster
            .sic_codes
            .iter()
            .take(4)
            .map(|c| c.to_string())
            .collect();
        format!("SIC {}", codes.join(","))
    };

    let mut title_row = view()
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            text(cluster.title.clone())
                .font_family(FONT_UI)
                .text_size(px(TEXT_BASE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        )
        .child(badge_pill(
            cluster.archetype.clone(),
            VIOLET_FG,
            VIOLET_BG,
            VIOLET_BORDER,
        ));
    if cluster.strike_zone_count > 0 {
        title_row = title_row.child(badge_pill(
            format!(
                "{} {}",
                cluster.strike_zone_count,
                l.t("家击球区", "in strike")
            ),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        ));
    }

    let cluster_for_promote = cluster.clone();
    let header_right = view()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(
            text(format!(
                "{} {} · {median_roic} · sim {:.2} · {sic_txt}",
                cluster.members.len(),
                l.t("家", "cos"),
                cluster.avg_similarity
            ))
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_SECONDARY)),
        )
        .child(
            view()
                .px(px(8.0))
                .py(px(3.0))
                .rounded_xs()
                .bg(rgba(SKY_BG))
                .border_1()
                .border_color(rgba(SKY_BORDER))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .cursor_pointer()
                .on_press(move || {
                    store.open_or_create_industry_from_theme(&cluster_for_promote);
                })
                .child(
                    text(l.t("转行业研究", "Study Industry"))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_2XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(SKY_FG)),
                ),
        );

    let mut card = obsidian_card()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(title_row)
                .child(header_right),
        );

    if !cluster.summary.trim().is_empty() {
        card = card.child(
            text(cluster.summary.clone())
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .line_height(px(19.0))
                .text_color(rgb(INK_SECONDARY)),
        );
    }

    if !cluster.keywords.is_empty() {
        card = card.child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(4.0))
                .children(cluster.keywords.iter().take(6).map(|kw| {
                    view()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded_xs()
                        .bg(rgb(BG_WELL))
                        .child(
                            text(format!("#{kw}"))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        )
                })),
        );
    }

    if !cluster.user_notes.trim().is_empty() {
        card = card.child(
            view()
                .px(px(12.0))
                .py(px(8.0))
                .rounded_sm()
                .bg(rgba(GOLD_BG))
                .border_1()
                .border_color(rgba(GOLD_BORDER))
                .child(
                    text(format!(
                        "{}: {}",
                        l.t("人类批注 (user_notes)", "Human Notes (user_notes)"),
                        cluster.user_notes
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .line_height(px(18.0))
                    .text_color(rgb(GOLD_FG)),
                ),
        );
    }

    card.child(
        view()
            .pt(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(6.0))
            .children(cluster.members.iter().map(|member| {
                let ticker = member.ticker.clone();
                let in_watch = member.in_watchlist
                    || reports
                        .iter()
                        .any(|r| r.ticker.eq_ignore_ascii_case(&member.ticker));
                let in_strike = member
                    .distance_to_strike_pct
                    .is_some_and(|d| d <= Decimal::ZERO);
                let dot_col = if in_strike {
                    EMERALD_FG
                } else if in_watch {
                    SKY_FG
                } else {
                    INK_MUTED
                };
                let mut pill = view()
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded_sm()
                    .bg(rgb(BG_WELL))
                    .border_1()
                    .border_color(rgb(if in_watch {
                        BORDER_STRONG
                    } else {
                        BORDER_SUBTLE
                    }))
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .active(|s| s.bg(rgb(BG_ACTIVE)))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .on_press(move || store.open_theme_member(&ticker))
                    .child(view().w(px(5.0)).h(px(5.0)).rounded_full().bg(rgb(dot_col)))
                    .child(
                        text(member.ticker.clone())
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(INK_HERO)),
                    )
                    .child(
                        text(format_theme_member_roic(member))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(INK_SECONDARY)),
                    );
                if member.distance_to_strike_pct.is_some() {
                    pill = pill.child(
                        text(format_theme_member_distance(member))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(if in_strike { EMERALD_FG } else { INK_MUTED })),
                    );
                }
                pill
            })),
    )
}

fn journal_action_display(action: JournalAction, lang: UiLang) -> &'static str {
    match (action, lang) {
        (JournalAction::Wait, UiLang::Zh) => "继续等待",
        (JournalAction::Wait, UiLang::En) => "WAIT",
        (JournalAction::PaperBuy, UiLang::Zh) => "模拟买入",
        (JournalAction::PaperBuy, UiLang::En) => "PAPER BUY",
        (JournalAction::PaperSell, UiLang::Zh) => "模拟卖出",
        (JournalAction::PaperSell, UiLang::En) => "PAPER SELL",
        (JournalAction::Out, UiLang::Zh) => "看懂否决",
        (JournalAction::Out, UiLang::En) => "OUT",
        (JournalAction::TooHard, UiLang::Zh) => "能力圈外",
        (JournalAction::TooHard, UiLang::En) => "TOO HARD",
    }
}

fn render_journal_section(store: AppStore) -> View {
    view().w_full().flex().flex_col().child(dynamic(move || {
        let l = store.lang.get();
        let journal = store.journal.get();
        let as_of = now_ms();
        let valuation = store.journal_quotes
            .with(|quotes| evaluate_portfolio(&journal, quotes, as_of));
        let benchmark = store.benchmark.get().filter(|b| {
            b.symbol.eq_ignore_ascii_case(&journal.benchmark_symbol)
                && m3_core::market::validate_quote_session(b, as_of).is_ok()
        });
        let form_open = store.journal_form_open.get();
        let mut cash = fmt_price(Some(journal.cash_balance), &journal.currency);
        let (nav, portfolio_return, port_col) = match &valuation.status {
            PortfolioValuationStatus::Complete { net_worth, total_return_pct, cash_pct, .. } => {
                if let Some(pct) = cash_pct {
                    cash.push_str(&format!(" ({:.1}%)", pct.round_dp(1)));
                }
                let (ret, pol) = fmt_pct_clean(total_return_pct.map(|v| v.round_dp(2)), true);
                (fmt_price(Some(net_worth.round_dp(2)), &journal.currency), ret, return_color(pol))
            }
            PortfolioValuationStatus::Incomplete { .. } => (
                l.t("估值不完整", "Incomplete").to_owned(),
                l.t("不可用", "Unavailable").to_owned(),
                GOLD_FG,
            ),
        };
        let bench_ret_pct = compute_benchmark_return_pct(&journal, benchmark.as_ref());

        let bench_now = benchmark
            .as_ref()
            .map(|b| format!("{:.2}", b.price))
            .unwrap_or_else(|| "—".into());
        let bench_start = journal
            .benchmark_start_price
            .map(|p| format!("{p:.2}"))
            .unwrap_or_else(|| "—".to_owned());

        let (bench_ret_txt, bench_pol) = fmt_pct_clean(bench_ret_pct.map(|v| v.round_dp(2)), true);

        let header = view()
            .px(px(18.0))
            .py(px(10.0))
            .bg(rgb(BG_SURFACE))
            .border_b_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(16.0))
            .child(
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(badge_pill(
                        journal.account_note.clone(),
                        EMERALD_FG,
                        EMERALD_BG,
                        EMERALD_BORDER,
                    ))
                    .child(concept_hint_static(l.t(
                        "每笔重大决策前先立字据：冻结当时价格、FCF% 与证伪红线，拒绝事后合理化。",
                        "Freeze price, FCF%, thesis, and kill criteria before acting to prevent hindsight bias.",
                    ))),
            )
            .child(
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(14.0))
                    .child(stat_inline(
                        l.t("模拟现金", "Paper Cash"),
                        cash,
                        EMERALD_FG,
                    ))
                    .child(v_divider())
                    .child(stat_inline(
                        l.t("总净值 / 起点", "NAV / Start"),
                        format!("{nav} / {}", fmt_price(Some(journal.starting_cash), &journal.currency)),
                        port_col,
                    ))
                    .child(v_divider())
                    .child(stat_inline(
                        l.t("组合总收益率", "Total return"),
                        portfolio_return,
                        port_col,
                    ))
                    .child(v_divider())
                    .child(stat_inline(
                        "S&P 500",
                        format!(
                            "{bench_now} ({} {bench_start} · {bench_ret_txt})",
                            l.t("起点", "Base")
                        ),
                        return_color(bench_pol),
                    )),
            );

        let positions_card = render_positions_card(store, &journal, &valuation, l);
        let entries_card = render_entries_card(store, &journal, l);

        let mut content = view()
            .px(px(18.0))
            .py(px(18.0))
            .flex()
            .flex_col()
            .gap(px(16.0));
        if form_open {
            content = content.child(render_journal_composer_card(store, &store.reports.get(), l));
        } else if journal.entries.is_empty() {
            content = content.child(render_journal_guide_card(store, l));
        }
        content = content.child(positions_card).child(entries_card);

        view().flex().flex_col().child(header).child(content)
    }))
}

fn render_journal_guide_card(store: AppStore, l: UiLang) -> View {
    let step_box = |tag: &'static str, title: &'static str, desc: &'static str, col: u32| {
        view()
            .flex_1()
            .min_w(px(0.0))
            .p(px(12.0))
            .rounded_md()
            .bg(rgb(BG_VIEWPORT))
            .border_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                text(tag)
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_2XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(col)),
            )
            .child(
                text(title)
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_HERO)),
            )
            .child(
                text(desc)
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .line_height(px(17.0))
                    .text_color(rgb(INK_SECONDARY)),
            )
    };

    obsidian_card()
        .p(px(18.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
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
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(l.t("决策账本怎么用？", "How to Use the Decision Ledger"))
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_MD))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(
                            text(l.t(
                                "这不是实盘券商账户，而是防止自己“涨了说早看好、跌了找借口”的事前决策记录本。",
                                "Not a live brokerage—a pre-committed decision ledger that guards against hindsight bias.",
                            ))
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(INK_SECONDARY)),
                        ),
                )
                .child(action_button(
                    l.t("+ 记录第一笔决策", "+ Record First Decision").to_owned(),
                    true,
                    move || store.open_journal_form(None),
                )),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .gap(px(10.0))
                .child(step_box(
                    "STEP 1",
                    l.t("事前冻结当下依据", "Freeze Thesis Upfront"),
                    l.t(
                        "无论是决定继续等待、模拟买入，还是否决淘汰，下单/拍板前先把判断理由和「证伪红线」写下来，系统自动锁死当时股价和 FCF%。",
                        "Before acting—Wait, Paper Buy/Sell, Out, or Too Hard—record your thesis and kill criteria. Price and FCF% snapshot automatically.",
                    ),
                    GOLD_FG,
                ))
                .child(step_box(
                    "STEP 2",
                    l.t("核对模拟持仓", "Check Paper Holdings"),
                    l.t(
                        "买卖意向不会成交。持仓缺少有效报价时，组合净值与总收益率暂不可用。",
                        "Buy and sell intents leave balances unchanged. NAV and return require a current quote for every holding.",
                    ),
                    EMERALD_FG,
                ))
                .child(step_box(
                    "STEP 3",
                    l.t("只增不改，客观复盘", "Append-Only Post-Mortem"),
                    l.t(
                        "所有记录提交后不可篡改或删除，哪怕当年看走眼也要留档。半年或一年后回头对照，快速看出哪类判断最稳。",
                        "Entries cannot be edited or deleted after saving—giving you an honest track record to review months or years later.",
                    ),
                    SKY_FG,
                )),
        )
}

fn render_journal_composer_card(store: AppStore, reports: &[MungerReport], l: UiLang) -> View {
    let cur_action = store.journal_draft_action.get();
    let needs_shares = matches!(
        cur_action,
        JournalAction::PaperBuy | JournalAction::PaperSell
    );
    let err_opt = store.journal_form_error.get();
    let actions = [
        JournalAction::Wait,
        JournalAction::PaperBuy,
        JournalAction::PaperSell,
        JournalAction::Out,
        JournalAction::TooHard,
    ];
    let quick_tickers: Vec<String> = reports.iter().take(8).map(|r| r.ticker.clone()).collect();

    let mut card = obsidian_card()
        .p(px(18.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(journal_intent_label(l))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_MD))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                )
                .child(
                    text(l.t(
                        "仅保存理由与可用的参考数据，不改变现金或持仓。",
                        "Saves your rationale and available reference data. Cash and holdings stay unchanged.",
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED)),
                ),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .children(actions.into_iter().map(|act| {
                    let active = cur_action == act;
                    let (fg, bg, br) = journal_action_colors(act);
                    view()
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(if active { rgba(bg) } else { rgb(BG_WELL) })
                        .border_1()
                        .border_color(if active { rgba(br) } else { rgb(BORDER_SUBTLE) })
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .on_press(move || {
                            store.journal_draft_action.set(act);
                            store.journal_form_error.set(None);
                        })
                        .child(
                            text(journal_action_display(act, l))
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(rgb(if active { fg } else { INK_SECONDARY })),
                        )
                })),
        )
        .child({
            let mut row = view()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    styled_input(
                        move || store.journal_draft_ticker.get(),
                        move || l.t("标的代码（如 COST / AAPL）", "Ticker (e.g. COST / AAPL)").to_owned(),
                        true,
                    )
                    .w(px(190.0))
                    .on_change(move |val: &str| {
                        store.journal_draft_ticker.set(val.to_owned());
                        store.journal_form_error.set(None);
                    }),
                );
            if needs_shares {
                row = row.child(
                    styled_input(
                        move || store.journal_draft_shares.get(),
                        move || l.t("意向股数", "Intended shares").to_owned(),
                        true,
                    )
                    .w(px(140.0))
                    .on_change(move |val: &str| {
                        store.journal_draft_shares.set(val.to_owned());
                        store.journal_form_error.set(None);
                    }),
                );
            }
            if !quick_tickers.is_empty() {
                row = row.children(quick_tickers.into_iter().map(|tk| {
                    let tk_click = tk.clone();
                    view()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded_xs()
                        .cursor_pointer()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .on_press(move || {
                            store.journal_draft_ticker.set(tk_click.clone());
                            store.journal_form_error.set(None);
                        })
                        .child(
                            text(tk)
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_SECONDARY)),
                        )
                }));
            }
            row
        })
        .child(
            styled_input(
                move || store.journal_draft_note.get(),
                move || {
                    l.t(
                        "判断依据（必填）：护城河、估值安全边际，以及为什么现在做这个决定？",
                        "Rationale (required): moat, margin of safety, and why this decision now?",
                    )
                    .to_owned()
                },
                false,
            )
            .w_full()
            .on_change(move |val: &str| {
                store.journal_draft_note.set(val.to_owned());
                store.journal_form_error.set(None);
            }),
        )
        .child(
            styled_input(
                move || store.journal_draft_falsification.get(),
                move || {
                    l.t(
                        "事前证伪条件（选填）：未来出现什么事实说明这次判断错了？",
                        "Pre-falsification trigger (optional): what future fact proves this thesis wrong?",
                    )
                    .to_owned()
                },
                false,
            )
            .w_full()
            .on_change(move |val: &str| store.journal_draft_falsification.set(val.to_owned())),
        );

    if let Some(err) = err_opt {
        card = card.child(
            view()
                .px(px(12.0))
                .py(px(8.0))
                .rounded_sm()
                .bg(rgba(CORAL_BG))
                .border_1()
                .border_color(rgba(CORAL_BORDER))
                .child(
                    text(err)
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(CORAL_FG)),
                ),
        );
    }

    card.child(
        view()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(action_button(
                l.t("保存决策意向", "Save Intent").to_owned(),
                true,
                move || store.submit_journal_entry(),
            ))
            .child(action_button(
                l.t("取消", "Cancel").to_owned(),
                false,
                move || store.close_journal_form(),
            )),
    )
}

fn render_positions_card(
    store: AppStore,
    journal: &DecisionJournal,
    valuation: &PortfolioValuation,
    l: UiLang,
) -> View {
    let (label, value) = match &valuation.status {
        PortfolioValuationStatus::Complete { holdings_value, .. } => {
            (l.t("持仓市值", "Market value"), holdings_value)
        }
        PortfolioValuationStatus::Incomplete {
            known_priced_holdings_value,
            ..
        } => (
            l.t("仅有效报价持仓小计", "Priced holdings only"),
            known_priced_holdings_value,
        ),
    };
    let mut card = obsidian_card().child(
        view()
            .px(px(16.0))
            .py(px(10.0))
            .bg(rgb(BG_WELL))
            .border_b_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                text(l.t("已成交模拟持仓", "Executed Paper Holdings"))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_HERO)),
            )
            .child(
                text(format!(
                    "{label}  {}",
                    fmt_price(Some(value.round_dp(2)), &journal.currency)
                ))
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_SECONDARY)),
            ),
    );

    if journal.positions.is_empty() {
        return card.child(
            view()
                .px(px(16.0))
                .py(px(14.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    text(
                        l.t(
                            "暂无模拟持仓。记录买卖意向不会成交。",
                            "No paper holdings. Recording a buy or sell intent creates no fill.",
                        )
                        .to_owned(),
                    )
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(INK_SECONDARY)),
                )
                .child(badge_pill(
                    fmt_price(Some(journal.cash_balance), &journal.currency),
                    EMERALD_FG,
                    EMERALD_BG,
                    EMERALD_BORDER,
                )),
        );
    }

    let pos_cols: &[(&str, f32, bool)] = &[
        (l.t("标的", "Ticker"), 92.0, false),
        (l.t("股数", "Shares"), 92.0, true),
        (l.t("成本均价", "Avg Cost"), 100.0, true),
        (l.t("最新价", "Mark"), 100.0, true),
        (l.t("当前市值", "Market Val"), 120.0, true),
        (l.t("未实现盈亏", "Unrealized P&L"), 140.0, true),
        (l.t("建仓日期", "Opened"), 0.0, false),
    ];

    card = card.child(
        view()
            .flex()
            .flex_row()
            .px(px(12.0))
            .py(px(8.0))
            .bg(rgb(BG_ROW_ALT))
            .border_b_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .children(pos_cols.iter().map(|(lbl, w, right)| {
                let mut cell = view().px(px(4.0)).flex().flex_row().items_center();
                if *right {
                    cell = cell.justify_end();
                }
                if *w > 0.0 {
                    cell = cell.w(px(*w)).flex_shrink_0();
                } else {
                    cell = cell.flex_1().min_w(px(0.0));
                }
                cell.child(
                    text(lbl.to_owned())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_MUTED)),
                )
            })),
    );

    let rows = journal.positions.iter().zip(&valuation.holdings);
    card.children(rows.enumerate().map(|(idx, (pos, holding))| {
        let (mark, market_value, pnl_str, pnl_col) = match holding {
            HoldingValuation::Priced {
                mark,
                market_value,
                unrealized_pnl,
                unrealized_pct,
            } => {
                let unrealized_pnl = unrealized_pnl.round_dp(2);
                let pnl = match unrealized_pct.map(|p| p.round_dp(2)) {
                    Some(pct) => format!("{unrealized_pnl:+.2} ({pct:+.2}%)"),
                    None => format!("{unrealized_pnl:+.2}"),
                };
                (
                    fmt_price(Some(*mark), &journal.currency),
                    Some(market_value.round_dp(2)),
                    pnl,
                    return_color(unrealized_pnl.cmp(&Decimal::ZERO) as i8),
                )
            }
            HoldingValuation::Missing => (
                l.t("缺报价", "Missing").to_owned(),
                None,
                "—".into(),
                INK_MUTED,
            ),
            HoldingValuation::Stale => (
                l.t("报价过期", "Stale").to_owned(),
                None,
                "—".into(),
                INK_MUTED,
            ),
        };
        let tk = pos.ticker.clone();

        view()
            .flex()
            .flex_row()
            .items_center()
            .px(px(12.0))
            .py(px(10.0))
            .bg(rgb(if idx.is_multiple_of(2) {
                BG_SURFACE
            } else {
                BG_ROW_ALT
            }))
            .border_b_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .child(
                view()
                    .w(px(92.0))
                    .flex_shrink_0()
                    .px(px(4.0))
                    .cursor_pointer()
                    .on_press(move || store.open_inbox_signal_target(&tk))
                    .child(
                        text(pos.ticker.clone())
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(SKY_FG)),
                    ),
            )
            .child(mono_right(
                format!("{}", pos.shares.normalize()),
                92.0,
                INK_PRIMARY,
            ))
            .child(mono_right(
                fmt_price(Some(pos.avg_cost), &journal.currency),
                100.0,
                INK_SECONDARY,
            ))
            .child(mono_right(
                mark,
                100.0,
                if market_value.is_some() {
                    INK_HERO
                } else {
                    GOLD_FG
                },
            ))
            .child(mono_right(
                fmt_price(market_value, &journal.currency),
                120.0,
                INK_PRIMARY,
            ))
            .child(mono_right(pnl_str, 140.0, pnl_col))
            .child(
                view().flex_1().min_w(px(0.0)).px(px(6.0)).child(
                    text(pos.opened_at.clone())
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED)),
                ),
            )
    }))
}

fn render_entries_card(store: AppStore, journal: &DecisionJournal, l: UiLang) -> View {
    let cols: &[(&str, f32, bool)] = &[
        (l.t("日期", "Date"), 98.0, false),
        (l.t("标的", "Ticker"), 84.0, false),
        (l.t("意向", "Intent"), 112.0, false),
        (l.t("参考价", "Ref. price"), 92.0, true),
        (l.t("严苛 FCF%", "Strict FCF%"), 88.0, true),
        ("S&P 500", 88.0, true),
        (
            l.t("判断依据与事前证伪条件", "Rationale & Pre-Falsification"),
            0.0,
            false,
        ),
    ];

    let mut card = obsidian_card()
        .child(
            view()
                .px(px(16.0))
                .py(px(12.0))
                .bg(rgb(BG_WELL))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(journal_intent_label(l))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_BASE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                )
                .child(action_button(
                    l.t("+ 记录意向", "+ Record Intent").to_owned(),
                    false,
                    move || store.open_journal_form(None),
                )),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .px(px(12.0))
                .py(px(8.0))
                .bg(rgb(BG_ROW_ALT))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .children(cols.iter().map(|(lbl, w, right)| {
                    let mut cell = view().px(px(4.0)).flex().flex_row().items_center();
                    if *right {
                        cell = cell.justify_end();
                    }
                    if *w > 0.0 {
                        cell = cell.w(px(*w)).flex_shrink_0();
                    } else {
                        cell = cell.flex_1().min_w(px(0.0));
                    }
                    cell.child(
                        text(lbl.to_owned())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_MUTED)),
                    )
                })),
        );

    if journal.entries.is_empty() {
        return card.child(
            view().px(px(16.0)).py(px(16.0)).child(
                text(
                    l.t(
                        "决策账本尚无记录。点击上方「+ 记录意向」，把判断依据和事前证伪条件固定下来。",
                        "No append-only entries yet. Click '+ Record Intent' above to lock your thesis and kill criteria.",
                    )
                    .to_owned(),
                )
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .text_color(rgb(INK_MUTED)),
            ),
        );
    }

    card = card.children(journal.entries.iter().rev().enumerate().map(|(i, e)| {
        let (fy_str, _) = fmt_pct_clean(e.strict_fcf_yield_pct, false);
        let (a_fg, a_bg, a_br) = journal_action_colors(e.action);
        let tk = e.ticker.clone();

        view()
            .flex()
            .flex_row()
            .px(px(12.0))
            .py(px(12.0))
            .bg(rgb(if i.is_multiple_of(2) {
                BG_SURFACE
            } else {
                BG_ROW_ALT
            }))
            .border_b_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .child(mono_left(e.recorded_at.clone(), 98.0, INK_SECONDARY))
            .child(
                view()
                    .w(px(84.0))
                    .flex_shrink_0()
                    .px(px(4.0))
                    .cursor_pointer()
                    .on_press(move || store.open_inbox_signal_target(&tk))
                    .child(
                        text(e.ticker.clone())
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(INK_HERO)),
                    ),
            )
            .child(
                view()
                    .w(px(112.0))
                    .flex_shrink_0()
                    .px(px(4.0))
                    .flex()
                    .flex_col()
                    .items_start()
                    .child(badge_pill(
                        journal_action_display(e.action, l),
                        a_fg,
                        a_bg,
                        a_br,
                    ))
                    .child(
                        text(match e.shares {
                            Some(shares) => format!(
                                "{} · {}",
                                l.t("未成交", "Not Executed"),
                                shares.normalize()
                            ),
                            None => l.t("未成交", "Not Executed").to_owned(),
                        })
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(INK_MUTED)),
                    ),
            )
            .child(mono_right(
                e.price
                    .map(|p| format!("{p:.2}"))
                    .unwrap_or_else(|| "—".into()),
                92.0,
                if e.price.is_some() {
                    INK_SECONDARY
                } else {
                    INK_MUTED
                },
            ))
            .child(mono_right(
                fy_str,
                88.0,
                if e.strict_fcf_yield_pct.is_some() {
                    INK_SECONDARY
                } else {
                    INK_MUTED
                },
            ))
            .child(mono_right(
                e.benchmark_price
                    .map(|p| format!("{p:.2}"))
                    .unwrap_or_else(|| "—".into()),
                88.0,
                INK_MUTED,
            ))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .px(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(e.rationale.clone())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_BASE))
                            .line_height(px(20.0))
                            .text_color(rgb(INK_PRIMARY)),
                    )
                    .child(
                        text(format!(
                            "{}: {}",
                            l.t("证伪条件", "Falsification Trigger"),
                            e.falsification_trigger
                        ))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED)),
                    ),
            )
    }));

    card
}

fn stat_inline(label: &str, value: String, color: u32) -> View {
    view()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(6.0))
        .child(
            text(label.to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED)),
        )
        .child(
            text(value)
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color)),
        )
}

fn return_color(polarity: i8) -> u32 {
    match polarity {
        1 => EMERALD_FG,
        -1 => CORAL_FG,
        _ => INK_SECONDARY,
    }
}

fn compute_benchmark_return_pct(
    journal: &DecisionJournal,
    benchmark: Option<&PriceSnapshot>,
) -> Option<Decimal> {
    let start = journal.benchmark_start_price?;
    let now = benchmark?.price;
    if start <= Decimal::ZERO {
        return None;
    }
    Some(((now - start) / start) * Decimal::from(100))
}

#[cfg(test)]
mod tests;

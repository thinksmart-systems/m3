//! Bottom viewport statusline: contextual key hints, S&P benchmark, sync time, L0 count, AI budget, version.

use crate::format::{budget_watermark_summary_for, compact_sidebar_version_label, fmt_time_cn_for};
use crate::stores::{AppStore, WorkspaceTab};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::update;
use nsh_core::prelude::*;

pub(super) fn render_statusline(store: AppStore) -> impl IntoElement {
    let status_meta = computed(move || {
        let l = store.lang.get();
        if store.palette_open.get() {
            return (
                SKY_FG,
                l.t(
                    "↑/↓ 或 ^J/^K 选择 · ↵ 执行 · esc 关闭命令面板",
                    "↑/↓ or ^J/^K select · ↵ run · esc close palette",
                ),
                "PALETTE",
            );
        }
        if store.company_open.get() {
            let alan_open = store.alan_stage_mode.get().is_open();
            return (
                if alan_open { VIOLET_FG } else { EMERALD_FG },
                l.t(
                    "1 财报与活研报 · 2 XBRL · ⌘L Alan · t TTM/FY · j/k 换股 · esc 返回",
                    "1 Financials & Memo · 2 XBRL · ⌘L Alan · t TTM/FY · j/k switch · esc back",
                ),
                if alan_open {
                    "ALAN · SPLIT"
                } else {
                    "ZERO-LLM · PAPER ONLY"
                },
            );
        }
        match store.active_tab.get() {
            WorkspaceTab::Inbox => (
                EMERALD_FG,
                l.t(
                    "j/k 移动 · ↵ 打开 · w 观察 · x TooHard · e 归档 · u 未读 · d Alan · r 追平 · ⌘K 命令",
                    "j/k move · ↵ open · w watch · x too hard · e archive · u unread · d Alan · r catch-up · ⌘K commands",
                ),
                "L0/L1 · 0 FLAGSHIP TOKEN",
            ),
            WorkspaceTab::Universe => (
                SKY_FG,
                l.t(
                    "/ 搜索 · j/k 选择 · ↵ 打开已入池研报 · r 刷新 · ⌘K 命令 · esc 返回",
                    "/ search · j/k select · ↵ open dossier · r refresh · ⌘K palette · esc back",
                ),
                "DUCKDB L0/L1 · ZERO-LLM",
            ),
            WorkspaceTab::Industry => (
                VIOLET_FG,
                l.t(
                    "新建行业 / 选中代表公司 / Alan 4 视角深研 + Web 检索 + 费曼通关进能力圈 · s 同步 SIC 聚类 · ⌘K 命令",
                    "New Study / Bound Peers / Alan 4-Lens + Web Search + Feynman Graduation · s sync SIC clusters · ⌘K commands",
                ),
                "ALAN · PAPER ONLY",
            ),
            WorkspaceTab::Baskets => (
                EMERALD_FG,
                l.t(
                    "v 列表/看板 · 1-4 切分组 · 0 全部 · j/k 移动 · ↵ 打开 · ⌘K 命令",
                    "v list/board · 1-4 tier · 0 all · j/k move · ↵ open · ⌘K commands",
                ),
                "ZERO-LLM · PAPER ONLY",
            ),
            WorkspaceTab::Journal => (
                GOLD_FG,
                l.t(
                    "/ 或 ⌘K 命令面板 · esc 返回总览",
                    "/ or ⌘K palette · esc back to Circle",
                ),
                "ZERO-LLM · PAPER ONLY",
            ),
            WorkspaceTab::Settings => (
                SKY_FG,
                l.t("⌘K 命令面板 · esc 返回", "⌘K palette · esc back"),
                "ZERO-LLM · PAPER ONLY",
            ),
        }
    });

    view()
        .h(px(STATUSLINE_HEIGHT))
        .flex_shrink_0()
        .px(px(16.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(rgb(BG_STATUSLINE))
        .border_t_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .gap(px(14.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .w(px(5.0))
                        .h(px(5.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(move || rgb(status_meta.get().0)),
                )
                .child(
                    text(move || status_meta.get().1.to_owned())
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED))
                        .truncate()
                        .number_of_lines(1),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    text(move || {
                        let price = store
                            .benchmark
                            .get()
                            .map(|b| format!("{:.2}", b.price))
                            .unwrap_or_else(|| "—".to_owned());
                        format!("S&P {price}")
                    })
                    .font_family(FONT_MONO_NUM)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_SECONDARY)),
                )
                .child(
                    text(move || {
                        let l = store.lang.get();
                        match store.sync_status.get() {
                            Some(s) => fmt_time_cn_for(Some(s.synced_at_ms), l),
                            None => l.t("未同步", "Unsynced").to_owned(),
                        }
                    })
                    .font_family(FONT_MONO_NUM)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_MUTED)),
                )
                .child(
                    text(move || {
                        let l = store.lang.get();
                        let total = store
                            .universe_summary
                            .get()
                            .map(|s| s.total_companies)
                            .unwrap_or(0);
                        if total > 0 {
                            match l {
                                UiLang::Zh => format!("L0 {total} 家"),
                                UiLang::En => format!("L0 {total}"),
                            }
                        } else {
                            l.t("L0 未同步", "L0 —").to_owned()
                        }
                    })
                    .font_family(FONT_MONO_NUM)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_SECONDARY)),
                )
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let budget_rep = store.budget_report.get();
                    let (budget_text, budget_col) =
                        budget_watermark_summary_for(budget_rep.as_ref(), l);
                    let budget_compact = budget_text
                        .strip_prefix("本月 AI 预算 ")
                        .or_else(|| budget_text.strip_prefix("AI Budget "))
                        .unwrap_or(&budget_text)
                        .to_owned();
                    view()
                        .cursor_pointer()
                        .on_press(move || store.show_budget_status_notice())
                        .child(
                            text(budget_compact)
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(budget_col)),
                        )
                }))
                .child(
                    text(move || {
                        let ver = compact_sidebar_version_label(update::current_binary_version());
                        let ch = store.update_channel.get().as_str();
                        format!("{ver} {ch}")
                    })
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_MUTED)),
                )
                .child(
                    text(move || status_meta.get().2.to_owned())
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(INK_MUTED)),
                ),
        )
}

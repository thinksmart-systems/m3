//! Event-Driven L1 Briefing Inbox view (`⌘1`).

mod briefing;
mod detail_cards;
mod stream;

use briefing::render_briefing_view;
use stream::render_stream_view;

use crate::components::{
    action_button, cmd_kbd_corner, kbd, obsidian_card, section_header, seg_group, seg_tab,
    v_divider, view_filter_strip, view_header_strip,
};
use crate::format::{budget_watermark_summary_for, count_inbox_filter, fmt_time_cn_for};
use crate::platform_desktop::copy_text_with_notice;
use crate::stores::{AppStore, InboxFilter, InboxViewMode};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::lake::UniverseRow;
use nsh_core::prelude::*;
use nsh_ui_sdk::AgentChoice;

/// Renders the Event-Driven L1 Briefing Inbox (`⌘1`).
pub fn inbox_view(store: AppStore) -> impl IntoElement {
    use nsh_ui_sdk::{AgentScope, TabsPartsConfig, use_tabs_parts, with_agent_scope};
    let filter_tabs = with_agent_scope(
        AgentScope::section("Workspace")
            .reveal_by(crate::agent_bridge::ids::WORKSPACE_TABS, "inbox"),
        move || {
            use_tabs_parts(TabsPartsConfig::new(
                crate::agent_bridge::ids::WORKSPACE_INBOX_FILTER,
                "Inbox Signal Filter",
                InboxFilter::agent_items(),
                move || {
                    untracked(|| store.inbox_state.try_get())
                        .map(|s| s.filter.to_wire().to_owned())
                        .unwrap_or_else(|| "unread".to_owned())
                },
                move |raw| {
                    let filter = InboxFilter::from_wire(raw)
                        .ok_or_else(|| format!("unknown inbox filter `{raw}`"))?;
                    store.set_inbox_filter(filter);
                    Ok(())
                },
            ))
        },
    );
    let active_filter = computed(move || store.inbox_state.with(|st| st.filter));
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(render_inbox_kpi_ribbon(store))
        .child(when(
            move || store.inbox_view_mode.get() == InboxViewMode::Stream,
            move || render_inbox_filter_bar(store, filter_tabs.clone(), active_filter),
        ))
        .child(when(
            move || store.inbox_error.with(|e| e.is_some()),
            move || {
                view()
                    .px(px(20.0))
                    .py(px(8.0))
                    .bg(rgba(CORAL_BG))
                    .border_b_1()
                    .border_color(rgba(CORAL_BORDER))
                    .child(
                        text(move || store.inbox_error.get().unwrap_or_default())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .text_color(rgb(CORAL_FG)),
                    )
            },
        ))
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(dynamic(move || render_inbox_body(store, active_filter))),
        )
}

fn render_inbox_kpi_ribbon(store: AppStore) -> View {
    view_header_strip()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let u_sum = store.universe_summary.get().unwrap_or_default();
                    let l1_sum = store.inbox_summary.get().unwrap_or_default();
                    let last_catchup = fmt_time_cn_for(l1_sum.last_catchup_ms, l);
                    let budget_rep = store.budget_report.get();
                    let (budget_txt, budget_col) =
                        budget_watermark_summary_for(budget_rep.as_ref(), l);

                    let universe_val = match l {
                        UiLang::Zh => format!("{} 家", u_sum.total_companies),
                        UiLang::En => format!("{}", u_sum.total_companies),
                    };
                    let sem_val = match l {
                        UiLang::Zh => format!(
                            "{} 片段 / {} 公司",
                            l1_sum.doc_chunks_count, l1_sum.indexed_companies_count
                        ),
                        UiLang::En => format!(
                            "{} chunks / {} cos",
                            l1_sum.doc_chunks_count, l1_sum.indexed_companies_count
                        ),
                    };
                    let unread_col = if l1_sum.unread_signals > 0 {
                        EMERALD_FG
                    } else {
                        INK_MUTED
                    };

                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(kpi_stat_inline(
                            l.t("全美股池", "US Universe"),
                            universe_val,
                            INK_HERO,
                        ))
                        .child(v_divider())
                        .child(kpi_stat_inline(
                            l.t("上次追平", "Last Catch-Up"),
                            last_catchup,
                            INK_SECONDARY,
                        ))
                        .child(v_divider())
                        .child(kpi_stat_inline(
                            l.t("语义索引", "Semantic Index"),
                            sem_val,
                            SKY_FG,
                        ))
                        .child(v_divider())
                        .child(kpi_stat_inline(
                            l.t("未读信号", "Unread"),
                            format!("{}", l1_sum.unread_signals),
                            unread_col,
                        ))
                        .child(v_divider())
                        .child(
                            text(budget_txt)
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(budget_col))
                                .number_of_lines(1),
                        )
                })),
        )
        .child(
            view()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(when(
                    move || store.inbox_catching_up.get() || store.proactive_running.get(),
                    move || {
                        text(move || {
                            store.inbox_catchup_progress.get().unwrap_or_else(|| {
                                store
                                    .lang
                                    .get()
                                    .t("Alan 巡检中…", "Proactive Alan…")
                                    .to_owned()
                            })
                        })
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(SKY_FG))
                        .truncate()
                        .number_of_lines(1)
                    },
                ))
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let mode = store.inbox_view_mode.get();
                    seg_group()
                        .child(seg_tab(
                            InboxViewMode::Briefing.label_for(l),
                            mode == InboxViewMode::Briefing,
                            Some((EMERALD_FG, EMERALD_BG)),
                            false,
                            move || store.set_inbox_view_mode(InboxViewMode::Briefing),
                        ))
                        .child(seg_tab(
                            InboxViewMode::Stream.label_for(l),
                            mode == InboxViewMode::Stream,
                            None,
                            false,
                            move || store.set_inbox_view_mode(InboxViewMode::Stream),
                        ))
                }))
                .child(action_button(
                    move || {
                        let l = store.lang.get();
                        if store.inbox_catching_up.get() {
                            l.t("追平中…", "Catching Up…").to_owned()
                        } else {
                            l.t("追平事件流", "Catch Up L1").to_owned()
                        }
                    },
                    true,
                    move || store.start_l1_catchup(false),
                )),
        )
}

fn kpi_stat_inline(label: &str, value: String, color: u32) -> View {
    view()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(6.0))
        .child(
            text(label.to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED))
                .number_of_lines(1),
        )
        .child(
            text(value)
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .number_of_lines(1),
        )
}

fn render_inbox_filter_bar(
    store: AppStore,
    filter_tabs: nsh_ui_sdk::TabsParts,
    active_filter_memo: Memo<InboxFilter>,
) -> View {
    view_filter_strip()
        .child(dynamic(move || {
            let l = store.lang.get();
            let active_filter = active_filter_memo.get();
            let signals = store.inbox_signals.get();

            filter_tabs
                .bind_list(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0)),
                )
                .children(InboxFilter::all().into_iter().map(|f| {
                    let active = active_filter == f;
                    let count = count_inbox_filter(&signals, f);
                    let display_lbl = f.label_for(l);
                    let label = if count > 0 || matches!(f, InboxFilter::Unread | InboxFilter::All)
                    {
                        format!("{display_lbl} {count}")
                    } else {
                        display_lbl.to_owned()
                    };
                    let mut btn = view()
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded_xs()
                        .cursor_pointer()
                        .border_1()
                        .child(
                            text(label)
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(rgb(if active { EMERALD_FG } else { INK_SECONDARY }))
                                .number_of_lines(1),
                        );
                    if active {
                        btn = btn.bg(rgba(EMERALD_BG)).border_color(rgba(EMERALD_BORDER));
                    } else {
                        btn = btn
                            .bg(rgb(BG_SURFACE))
                            .border_color(rgb(BORDER_SUBTLE))
                            .hover(|s| s.bg(rgb(BG_HOVER)));
                    }
                    filter_tabs.bind_trigger(btn, f.to_wire(), display_lbl)
                }))
        }))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pointer_events(PointerEvents::None)
                .opacity(move || {
                    if store.cmd_held.get() {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                })
                .child(kbd("j/k"))
                .child(kbd(move || store.lang.get().t("w 观察", "w Watch")))
                .child(kbd("x TooHard"))
                .child(kbd(move || store.lang.get().t("e 归档", "e Archive")))
                .child(kbd("d Alan"))
                .child(kbd(move || store.lang.get().t("r 追平", "r Catch-Up"))),
        )
}

fn render_inbox_body(store: AppStore, active_filter: Memo<InboxFilter>) -> View {
    let l = store.lang.get();
    let sub = match store.inbox_view_mode.get() {
        InboxViewMode::Briefing => render_briefing_view(store, l),
        InboxViewMode::Stream => render_stream_view(store, active_filter, l),
    };
    crate::views::today_review_panel::today_shared_top_shell(store, sub)
}

pub(super) fn inbox_action_button(
    store: AppStore,
    label: &'static str,
    key_hint: &'static str,
    primary: bool,
    colors: (u32, u32, u32),
    on_press: impl Fn() + 'static,
) -> View {
    let (fg, bg, border) = colors;
    let mut el = view()
        .relative()
        .px(px(10.0))
        .py(px(6.0))
        .rounded_sm()
        .cursor_pointer()
        .border_1()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .on_press(on_press);
    if primary {
        el = el
            .bg(rgb(bg))
            .border_color(rgb(border))
            .hover(|s| s.bg(rgb(CTA_BG_HOVER)))
            .active(|s| s.bg(rgb(CTA_BG_ACTIVE)));
    } else {
        el = el
            .bg(rgba(bg))
            .border_color(rgba(border))
            .hover(|s| s.bg(rgb(BG_HOVER)))
            .active(|s| s.bg(rgb(BG_ACTIVE)));
    }
    el.child(
        text(label)
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(fg))
            .number_of_lines(1),
    )
    .child(cmd_kbd_corner(store, key_hint))
}

pub(super) fn render_inbox_empty_lake_state(store: AppStore, l: UiLang) -> View {
    let cli = "m3 events catchup --bootstrap";
    obsidian_card()
        .p(px(24.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(section_header(
            l.t(
                "L1 事件流与简报收件箱尚未初始化",
                "L1 Event Stream & Briefing Inbox Not Initialized",
            ),
            "MILESTONE B · ZERO-FLAGSHIP-LLM".to_owned(),
        ))
        .child(
            text(
                l.t(
                    "先同步全美股 L0 湖仓，或点击「立即追平事件流」拉取 SEC EDGAR submissions / 8-K / 10-K 与公开新闻片段，自动生成「量化候选」「隐空间传导」「击球与红灯」待审讯简报。",
                    "Sync the US L0 lakehouse or click Catch Up Now to ingest SEC EDGAR submissions / 8-K / 10-K and public news snippets into Quant Screen, Ripple, Strike & Red-Flag briefings.",
                )
                .to_owned(),
            )
            .font_family(FONT_UI)
            .text_size(px(TEXT_BASE))
            .line_height(px(22.0))
            .text_color(rgb(INK_SECONDARY)),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(12.0))
                .child(action_button(
                    l.t("立即追平事件流", "Catch Up Now"),
                    true,
                    move || store.start_l1_catchup(true),
                ))
                .child(
                    view()
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded_md()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_PILL))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .cursor_pointer()
                        .on_press(move || {
                            copy_text_with_notice(store, cli.to_owned(), "events catchup");
                        })
                        .child(
                            text(cli)
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_SM))
                                .text_color(rgb(INK_PRIMARY)),
                        ),
                ),
        )
}

pub(super) fn render_inbox_empty_filter_state(
    store: AppStore,
    filter: InboxFilter,
    l: UiLang,
) -> View {
    view()
        .p(px(24.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            text(match l {
                UiLang::Zh => format!("「{}」下暂无信号", filter.label_for(l)),
                UiLang::En => format!("No signals under \"{}\"", filter.label_for(l)),
            })
            .font_family(FONT_UI)
            .text_size(px(TEXT_MD))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(INK_HERO)),
        )
        .child(
            text(
                l.t(
                    "可点击右上角「追平事件流」拉取最新 SEC 公告与候选新闻，或切换至「全部」查看历史已分拣简报。",
                    "Click Catch Up above to fetch new SEC filings and candidate news, or switch to All to inspect triaged briefings.",
                )
                .to_owned(),
            )
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .line_height(px(18.0))
            .text_color(rgb(INK_MUTED)),
        )
        .child(
            view().flex().flex_row().gap(px(8.0)).child(action_button(
                l.t("查看全部信号", "View All Signals"),
                false,
                move || store.set_inbox_filter(InboxFilter::All),
            )),
        )
}

pub(super) fn render_inbox_no_selection(l: UiLang) -> View {
    obsidian_card().p(px(24.0)).child(
        text(
            l.t(
                "在左侧列表选择一条信号，或按 r 追平 L1 事件流。",
                "Select a signal on the left, or press r to catch up L1 events.",
            )
            .to_owned(),
        )
        .font_family(FONT_UI)
        .text_size(px(TEXT_SM))
        .text_color(rgb(INK_MUTED)),
    )
}

pub(super) fn format_sic_line(row: &UniverseRow, lang: UiLang) -> String {
    match (
        row.sic,
        row.sic_description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        (Some(sic), Some(desc)) => format!("{} · SIC {sic} ({desc})", row.exchange),
        (Some(sic), None) => format!("{} · SIC {sic}", row.exchange),
        (None, Some(desc)) => format!(
            "{} · {desc} ({})",
            row.exchange,
            lang.t("未分类SIC", "Unclassified SIC")
        ),
        (None, None) => format!(
            "{} · {}",
            row.exchange,
            lang.t("未分类SIC", "Unclassified SIC")
        ),
    }
}

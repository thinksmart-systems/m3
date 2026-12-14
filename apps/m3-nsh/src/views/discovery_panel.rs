//! P1 First-Run Discovery panel rendered inside Today (`WorkspaceTab::Inbox`).
//!
//! Surfaces zero-LLM, strictly read-only business discovery candidates, explicit scan state
//! (`Scanning` / `Offline` / `Ready` / `EmptyNoMatches`), verifiable screening question,
//! expensive-business warnings, and cheap-but-incomplete `data_gaps` without ever mutating
//! personal `watchlist.json`, `dossiers/`, or `journal.json`.

use crate::components::{action_button, badge_pill, obsidian_card};
use crate::stores::{AppStore, CompanyViewTab, WorkspaceTab};
use crate::theme::*;
use m3_core::discovery::{
    DiscoveryCandidate, DiscoveryFeed, DiscoveryScanState, IncompleteCandidateNote,
};
use m3_core::i18n::UiLang;
use nsh_core::prelude::*;

/// Wraps the empty-inbox filter state with the P1 discovery panel so synced empty-watchlist
/// workspaces immediately surface verified discovery candidates.
pub fn discovery_with_empty_filter(store: AppStore, empty_filter_state: View) -> View {
    view()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(discovery_panel(store))
        .child(empty_filter_state)
}

/// Renders the P1 First-Run Discovery card inside Today (`inbox.rs`).
pub fn discovery_panel(store: AppStore) -> View {
    let l = store.lang.get();
    let feed = store.m2.discovery_feed.get();
    let loading = store.m2.discovery_loading.get();
    let err = store.m2.discovery_error.get();
    let demo_on = store.m2.discovery_demo_mode.get();

    let mut card = obsidian_card().p(px(16.0)).flex().flex_col().gap(px(12.0));

    // Header row: title + state badge + contextual actions (Universe search, Demo toggle, Refresh)
    let state_badge = match feed.as_ref().map(|f| &f.state) {
        Some(DiscoveryScanState::Ready) => badge_pill(
            l.t("已核验候选", "Verified Candidates"),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        ),
        Some(DiscoveryScanState::Scanning {
            scanned_companies,
            total_companies,
        }) => {
            let label = match total_companies {
                Some(total) => format!(
                    "{} ({scanned_companies}/{total})",
                    l.t("扫描中", "Scanning")
                ),
                None => l.t("尚未扫完", "Scanning").to_owned(),
            };
            badge_pill(label, SKY_FG, SKY_BG, SKY_BORDER)
        }
        Some(DiscoveryScanState::Offline { .. }) => {
            badge_pill(l.t("离线", "Offline"), CORAL_FG, CORAL_BG, CORAL_BORDER)
        }
        Some(DiscoveryScanState::EmptyNoMatches { .. }) => badge_pill(
            l.t("已查无匹配", "No Matches"),
            GOLD_FG,
            GOLD_BG,
            GOLD_BORDER,
        ),
        None if loading => badge_pill(l.t("加载中…", "Loading…"), SKY_FG, SKY_BG, SKY_BORDER),
        None => badge_pill(
            l.t("零模型初筛", "Zero-LLM Discovery"),
            INK_SECONDARY,
            BG_WELL,
            BORDER_SUBTLE,
        ),
    };

    card = card.child(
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
                    .child(
                        text(l.t("新发现 · 零模型财报初筛", "Discovery · Zero-LLM First-Run"))
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                    )
                    .child(state_badge),
            )
            .child(
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(action_button(
                        if demo_on {
                            l.t("退出只读示例", "Exit Demo")
                        } else {
                            l.t("只读示例", "Demo Fixture")
                        },
                        false,
                        move || {
                            let paths = store.paths.get_untracked();
                            let cur = store.m2.discovery_demo_mode.get_untracked();
                            store.m2.set_discovery_demo(paths, !cur);
                        },
                    ))
                    .child(action_button(
                        l.t("搜索全库", "Search Universe"),
                        false,
                        move || store.open_tab(WorkspaceTab::Universe),
                    ))
                    .child(action_button(l.t("刷新", "Refresh"), false, move || {
                        let paths = store.paths.get_untracked();
                        let u_sync = store.universe_syncing.get_untracked();
                        let l1_sync = store.inbox_catching_up.get_untracked();
                        store
                            .m2
                            .refresh_discovery_guarded(paths, u_sync, l1_sync, None);
                    })),
            ),
    );

    if let Some(error_msg) = err {
        card = card.child(
            text(error_msg)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(CORAL_FG)),
        );
    }

    let Some(feed) = feed else {
        card = card.child(
            text(l.t(
                "只读扫描本地已核验财报；阅读、忽略或查看示例均不会改变你的个人观察名单。",
                "Read-only scan over verified filings; browsing, ignoring, or demo never mutates your watchlist.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
        return card;
    };

    card = render_feed_body(card, store, &feed, l);
    card
}

fn render_feed_body(mut card: View, store: AppStore, feed: &DiscoveryFeed, l: UiLang) -> View {
    // Verifiable screening question + coverage note
    card = card.child(
        view()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                text(feed.screen_question.clone())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(INK_PRIMARY)),
            )
            .child(
                text(format!(
                    "{}: {} | {}: {} | {}",
                    l.t("已解析财报", "Parsed"),
                    feed.coverage_summary.parsed_financial_companies,
                    l.t("含行情", "Priced"),
                    feed.coverage_summary.priced_companies,
                    if feed.demo_mode {
                        l.t("隔离示例（不写入个人名单）", "Isolated Demo (Read-Only)")
                    } else {
                        l.t(
                            "只读视图（不写入个人名单）",
                            "Read-Only (No Watchlist Mutation)",
                        )
                    }
                ))
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED)),
            ),
    );

    for gap in &feed.coverage_summary.coverage_gaps {
        card = card.child(
            text(format!("• {gap}"))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(GOLD_FG)),
        );
    }

    if feed.candidates.is_empty() {
        let empty_copy = match &feed.state {
            DiscoveryScanState::Offline { reason } => format!(
                "{}: {reason}",
                l.t("当前离线，未能拉取新资料", "Offline — cannot reach remote data")
            ),
            DiscoveryScanState::Scanning { .. } => l
                .t(
                    "资料仍在扫描中，可直接点击上方「搜索全库」或「只读示例」体验。",
                    "Scan in progress — you can still search Universe or inspect the read-only Demo Fixture.",
                )
                .to_owned(),
            DiscoveryScanState::EmptyNoMatches { scanned_companies } => format!(
                "{} ({scanned_companies})",
                l.t(
                    "已核验当前范围，暂无满足质量与完整性标准的候选公司。",
                    "Scan complete — zero issuers currently satisfy both quality and completeness bars.",
                )
            ),
            DiscoveryScanState::Ready => String::new(),
        };
        if !empty_copy.is_empty() {
            card = card.child(
                text(empty_copy)
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED)),
            );
        }
    } else {
        for cand in &feed.candidates {
            card = card.child(render_candidate_row(store, cand, feed.demo_mode, l));
        }
    }

    if !feed.incomplete_skipped.is_empty() {
        card = card.child(
            text(l.t(
                "以下公司因关键财报资料不全未自动晋级（即使价格看似便宜）：",
                "Held back due to incomplete financial evidence (even when seemingly cheap):",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(INK_SECONDARY)),
        );
        for note in &feed.incomplete_skipped {
            card = card.child(render_incomplete_row(note));
        }
    }

    card
}

fn render_candidate_row(
    store: AppStore,
    cand: &DiscoveryCandidate,
    demo_mode: bool,
    l: UiLang,
) -> View {
    let ticker_open = cand.ticker.clone();
    let ticker_ignore = cand.ticker.clone();

    let mut row = view()
        .p(px(12.0))
        .rounded_md()
        .bg(rgb(BG_WELL))
        .border_1()
        .border_color(rgb(BORDER_HAIRLINE))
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
                        .child(
                            text(format!("{} · {}", cand.ticker, cand.company_name))
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_SM))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(if cand.is_expensive {
                            badge_pill(
                                l.t("好生意·当前偏贵", "Quality · Expensive"),
                                GOLD_FG,
                                GOLD_BG,
                                GOLD_BORDER,
                            )
                        } else {
                            badge_pill(
                                l.t("值得读懂", "Worth Reading"),
                                EMERALD_FG,
                                EMERALD_BG,
                                EMERALD_BORDER,
                            )
                        }),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_button(
                            l.t("查看公司", "Open"),
                            false,
                            move || {
                                if !demo_mode {
                                    store
                                        .open_company(&ticker_open, CompanyViewTab::FinancialsMemo);
                                }
                            },
                        ))
                        .child(action_button(l.t("忽略", "Dismiss"), false, move || {
                            let paths = store.paths.get_untracked();
                            let u_sync = store.universe_syncing.get_untracked();
                            let l1_sync = store.inbox_catching_up.get_untracked();
                            store.m2.exclude_discovery_ticker_guarded(
                                paths,
                                &ticker_ignore,
                                u_sync,
                                l1_sync,
                            );
                        })),
                ),
        )
        .child(
            text(format!(
                "{} {}",
                l.t("为什么值得读：", "Why read:"),
                cand.why_worth_reading
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_PRIMARY)),
        )
        .child(
            text(format!(
                "{} {}",
                l.t("最强疑点：", "Strongest doubt:"),
                cand.strongest_doubt
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(GOLD_FG)),
        )
        .child(
            text(format!(
                "{} {}",
                l.t("下一份材料：", "Next material:"),
                cand.next_material
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        )
        .child(
            text(cand.valuation_note.clone())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_SECONDARY)),
        );

    if let Some(ref filing_end) = cand.evidence_provenance.latest_filing_end {
        row = row.child(
            text(format!(
                "CIK {} · {} · {}y",
                cand.evidence_provenance.cik, filing_end, cand.evidence_provenance.years_of_data
            ))
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
    }

    row
}

fn render_incomplete_row(note: &IncompleteCandidateNote) -> View {
    let mut row = view()
        .p(px(10.0))
        .rounded_md()
        .bg(rgb(BG_WELL))
        .border_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            text(format!("{} · {}", note.ticker, note.company_name))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_PRIMARY)),
        );

    if let Some(ref cheap_note) = note.cheap_signal_note {
        row = row.child(
            text(cheap_note.clone())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(GOLD_FG)),
        );
    }
    for gap in note.data_gaps.iter().take(3) {
        row = row.child(
            text(format!("• {gap}"))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED)),
        );
    }
    row
}

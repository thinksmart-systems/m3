//! P4 "Today" daily review queue panel rendered inside Today (`WorkspaceTab::Inbox`).
//!
//! Renders `m3_core::today_review::TodayReviewQueue` calmly in Zh/En:
//! - Honest quiet-state banner (`AllQuietVerified` vs `CoverageIncomplete` vs `HasPendingItems`),
//! - Strictly priority-ordered review cards (`OperatingChange` before `PlanDueOrPriceReached`,
//!   with paused-plan warning),
//! - Direct owner resolution actions (`Maintain`, `Revise`, `Reject`, `WaitNextFiling`) persisted
//!   off-thread to protected `workbench/today_reviews.json`.

use crate::components::{action_button, badge_pill, obsidian_card};
use crate::stores::{AppStore, CompanyViewTab};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::today_review::{
    ConditionCheckOutcome, ReviewCategory, ReviewResolution, TodayQuietState, TodayReviewItem,
    TodayReviewQueue,
};
use nsh_core::prelude::*;

/// Mounts the P4 Today review panel at the shared top of the Today view above the Briefing /
/// Events sub-view switch so every user sees pending review decisions first regardless of sub-tab.
pub fn today_shared_top_shell(store: AppStore, subview: View) -> View {
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .flex_col()
        .child(
            view()
                .flex_shrink_0()
                .max_h(px(320.0))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_col()
                .child(
                    scroll().min_h(px(0.0)).child(
                        view()
                            .px(px(18.0))
                            .pt(px(12.0))
                            .pb(px(8.0))
                            .child(today_review_panel(store)),
                    ),
                ),
        )
        .child(subview)
}

/// Stacks P1 discovery above the empty-inbox filter state (P4 review is mounted at the shared
/// Today top shell).
pub fn today_with_discovery_and_empty_filter(store: AppStore, empty_filter_state: View) -> View {
    view()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(crate::views::discovery_panel::discovery_panel(store))
        .child(empty_filter_state)
}

/// Renders the P4 "Today" daily review queue card inside Today (`inbox.rs`).
pub fn today_review_panel(store: AppStore) -> View {
    let l = store.lang.get();
    let queue = store.m2.today_review.get();
    let loading = store.m2.today_review_loading.get();
    let err = store.m2.today_review_error.get();

    let mut card = obsidian_card().p(px(16.0)).flex().flex_col().gap(px(12.0));

    let state_badge = match queue.as_ref().map(|q| &q.quiet_state) {
        Some(TodayQuietState::AllQuietVerified { .. }) => badge_pill(
            l.t("已核验平静", "All Quiet Verified"),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        ),
        Some(TodayQuietState::CoverageIncomplete { .. }) => badge_pill(
            l.t("资料未追平", "Coverage Incomplete"),
            GOLD_FG,
            GOLD_BG,
            GOLD_BORDER,
        ),
        Some(TodayQuietState::HasPendingItems { pending_count }) => badge_pill(
            format!("{} {pending_count}", l.t("待复查", "Pending")),
            CORAL_FG,
            CORAL_BG,
            CORAL_BORDER,
        ),
        None if loading => badge_pill(l.t("复查中…", "Checking…"), SKY_FG, SKY_BG, SKY_BORDER),
        None => badge_pill(
            l.t("日常复查", "Daily Review"),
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
                        text(l.t("今天 · 日常复查队列", "Today · Daily Review Queue"))
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                    )
                    .child(state_badge),
            )
            .child(action_button(l.t("刷新", "Refresh"), false, move || {
                let paths = store.paths.get_untracked();
                let u_sync = store.universe_syncing.get_untracked();
                let l1_sync = store.inbox_catching_up.get_untracked();
                store
                    .m2
                    .refresh_today_review_guarded(paths, u_sync, l1_sync);
            })),
    );

    if let Some(error_msg) = err {
        card = card.child(
            text(error_msg)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(CORAL_FG)),
        );
    }

    let Some(queue) = queue else {
        card = card.child(
            text(l.t(
                "按「经营变化 → 资料缺口 → 计划到期/触达愿付价 → 未完成疑点 → 新发现」顺序展示；资料未追平时不会宣称平静。",
                "Ordered strictly: Operating Change → Data Gap → Plan Due / Price Reached → Open Question → Discovery. Never claims All Quiet when sources are incomplete.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
        return card;
    };

    render_queue_body(card, store, &queue, l)
}

fn render_queue_body(mut card: View, store: AppStore, queue: &TodayReviewQueue, l: UiLang) -> View {
    // Honest quiet-state banner
    card = card.child(render_quiet_banner(&queue.quiet_state, l));

    // Active A5 revision banner (never resolves until real confirmed edit lands)
    if let Some(pending) = store.m2.pending_today_revision.get() {
        let open_ticker = pending.ticker.clone();
        card = card.child(
            view()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(rgb(SKY_BG))
                .border_1()
                .border_color(rgb(SKY_BORDER))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(format!(
                        "{}: {}（{}）",
                        l.t("修订进行中", "Revision in progress"),
                        pending.ticker,
                        l.t(
                            "仅在完成新的签字确认或保存新版估价后才会结清，保存草稿或取消将保持待复查",
                            "Clears only after a new confirmed judgment or valuation plan; drafts or cancel keep it pending"
                        )
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(SKY_FG)),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(action_button(
                            l.t("前往编辑", "Open Editor"),
                            false,
                            move || {
                                store.open_company(&open_ticker, CompanyViewTab::FinancialsMemo);
                            },
                        ))
                        .child(action_button(
                            l.t("取消修订", "Cancel"),
                            false,
                            move || {
                                store.m2.cancel_today_revision();
                            },
                        )),
                ),
        );
    }

    // Priority-ordered pending review cards
    for item in &queue.pending_items {
        card = card.child(render_review_item_card(store, item, l));
    }

    // Compact audit footer for resolved items
    if !queue.resolved_items.is_empty() {
        card = card.child(
            text(format!(
                "{}: {} {}",
                l.t("已留痕处理", "Resolved & Logged"),
                queue.resolved_items.len(),
                l.t(
                    "条（持久保存在 workbench/today_reviews.json）",
                    "items (persisted in workbench/today_reviews.json)"
                )
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
    }

    card
}

fn render_quiet_banner(state: &TodayQuietState, l: UiLang) -> View {
    match state {
        TodayQuietState::AllQuietVerified {
            checked_sources, ..
        } => {
            let sources = checked_sources.join(", ");
            view()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(rgb(EMERALD_BG))
                .border_1()
                .border_color(rgb(EMERALD_BORDER))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(l.t("暂无需要你决定的变化", "All Quiet — No Decisions Needed"))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(EMERALD_FG)),
                )
                .child(
                    text(format!(
                        "{}: {sources}",
                        l.t("已核验来源", "Verified sources")
                    ))
                    .font_family(FONT_MONO_NUM)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_SECONDARY)),
                )
        }
        TodayQuietState::CoverageIncomplete {
            missing_or_stale_sources,
        } => {
            let mut box_view = view()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(rgb(GOLD_BG))
                .border_1()
                .border_color(rgb(GOLD_BORDER))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(l.t(
                        "资料尚未追平，暂不能宣称平静（以下来源缺失或过期）：",
                        "Coverage incomplete — cannot claim All Quiet (missing or stale sources):",
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(GOLD_FG)),
                );
            for src in missing_or_stale_sources {
                box_view = box_view.child(
                    text(format!("• {src}"))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_PRIMARY)),
                );
            }
            box_view
        }
        TodayQuietState::HasPendingItems { pending_count } => view()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(rgb(BG_WELL))
            .border_1()
            .border_color(rgb(BORDER_SUBTLE))
            .child(
                text(format!(
                    "{}: {pending_count} {}",
                    l.t("今日待复查事项", "Pending Today"),
                    l.t(
                        "条（经营变化始终排在价格提醒之前）",
                        "items (operating changes always precede price triggers)"
                    )
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(INK_PRIMARY)),
            ),
    }
}

fn category_badge(category: ReviewCategory, l: UiLang) -> View {
    match category {
        ReviewCategory::OperatingChange => badge_pill(
            l.t("经营变化（优先）", "Operating Change"),
            CORAL_FG,
            CORAL_BG,
            CORAL_BORDER,
        ),
        ReviewCategory::DataGapOrStale => badge_pill(
            l.t("资料缺口 / 待核查", "Data Gap / Stale"),
            GOLD_FG,
            GOLD_BG,
            GOLD_BORDER,
        ),
        ReviewCategory::PlanDueOrPriceReached => badge_pill(
            l.t("计划到期 / 触达愿付价", "Plan Due / Price"),
            SKY_FG,
            SKY_BG,
            SKY_BORDER,
        ),
        ReviewCategory::OpenResearchQuestion => badge_pill(
            l.t("未完成疑点", "Open Question"),
            GOLD_FG,
            GOLD_BG,
            GOLD_BORDER,
        ),
        ReviewCategory::NewDiscovery => badge_pill(
            l.t("新发现", "New Discovery"),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        ),
    }
}

fn render_review_item_card(store: AppStore, item: &TodayReviewItem, l: UiLang) -> View {
    let is_compare_open =
        store.m2.today_compare_item_key.get().as_deref() == Some(item.item_key.as_str());
    let is_focused =
        store.m2.today_compare_focused_key.get().as_deref() == Some(item.item_key.as_str());
    let border_col = if is_focused || is_compare_open {
        SKY_BORDER
    } else {
        match item.category {
            ReviewCategory::OperatingChange => CORAL_BORDER,
            ReviewCategory::DataGapOrStale => GOLD_BORDER,
            _ => BORDER_SUBTLE,
        }
    };

    let mut row = view()
        .p(px(12.0))
        .rounded(px(8.0))
        .bg(rgb(BG_SURFACE))
        .border_1()
        .border_color(rgb(border_col))
        .flex()
        .flex_col()
        .gap(px(6.0));

    // Top metadata line: category badge + ticker + optional paused-plan warning
    let mut header = view()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(category_badge(item.category, l))
        .child(
            text(item.ticker.clone())
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        );

    if item.plan_paused_for_review {
        header = header.child(badge_pill(
            l.t("旧计划已暂停新增模拟投入", "Plan Paused for Review"),
            CORAL_FG,
            CORAL_BG,
            CORAL_BORDER,
        ));
    }

    row = row.child(header).child(
        text(item.headline.clone())
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(INK_HERO)),
    );

    if let Some(ref prior) = item.prior_assumption
        && !prior.trim().is_empty()
    {
        row = row.child(
            text(format!("{}: {prior}", l.t("原假设", "Prior assumption")))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_SECONDARY)),
        );
    }

    if let Some(ref ev) = item.new_evidence
        && !ev.trim().is_empty()
    {
        row = row.child(
            text(format!("{}: {ev}", l.t("新证据", "New evidence")))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_PRIMARY)),
        );
    }

    if let Some(ref pvw) = item.price_vs_willing {
        row = row.child(
            text(format!(
                "{}: {} vs {}: {} ({})",
                l.t("现价", "Price"),
                pvw.current_price.normalize(),
                l.t("本人愿付价", "Willing"),
                pvw.willing_price.normalize(),
                pvw.trigger_state
            ))
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .text_color(rgb(SKY_FG)),
        );
    }

    if let ConditionCheckOutcome::NeedsVerification { ref missing_items } = item.condition_outcome
        && !missing_items.is_empty()
    {
        row = row.child(
            text(format!(
                "{}: {}",
                l.t("待核查项", "Needs verification"),
                missing_items.join("; ")
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(GOLD_FG)),
        );
    }

    // Owner resolution buttons (Compare Evidence + Maintain / Revise / Reject / WaitNextFiling)
    let item_for_compare = item.clone();
    let item_for_revise = item.clone();
    let key_m = item.item_key.clone();
    let tick_m = item.ticker.clone();
    let key_x = item.item_key.clone();
    let tick_x = item.ticker.clone();
    let key_w = item.item_key.clone();
    let tick_w = item.ticker.clone();
    let wait_reason = l
        .t(
            "等待下一份财报或补充披露后再复查",
            "Wait for next filing or supplemental disclosure",
        )
        .to_owned();

    row = row.child(
        view()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .pt(px(4.0))
            .child(action_button(
                if is_compare_open {
                    l.t("收起核对", "Hide Compare")
                } else {
                    l.t("核对依据", "Compare Evidence")
                },
                is_compare_open,
                move || {
                    if is_compare_open {
                        store.m2.close_today_comparison();
                    } else {
                        let paths = store.paths.get_untracked();
                        store
                            .m2
                            .open_today_comparison(paths, item_for_compare.clone());
                    }
                },
            ))
            .child(action_button(l.t("维持", "Maintain"), false, move || {
                dispatch_resolution(store, &key_m, &tick_m, ReviewResolution::Maintain, "");
            }))
            .child(action_button(l.t("修订", "Revise"), false, move || {
                store.m2.start_today_revision(&item_for_revise);
                store.open_company(&item_for_revise.ticker, CompanyViewTab::FinancialsMemo);
            }))
            .child(action_button(l.t("否决", "Reject"), false, move || {
                dispatch_resolution(store, &key_x, &tick_x, ReviewResolution::Reject, "");
            }))
            .child(action_button(
                l.t("等下次披露", "Wait Next Filing"),
                false,
                move || {
                    dispatch_resolution(
                        store,
                        &key_w,
                        &tick_w,
                        ReviewResolution::WaitNextFiling {
                            reason: wait_reason.clone(),
                        },
                        &wait_reason,
                    );
                },
            )),
    );

    if is_compare_open {
        row =
            row.child(crate::views::today_review_compare_view::render_comparison_drawer(store, l));
    }

    row
}

pub(crate) fn complete_revision_on_confirm(
    store: AppStore,
    saved_root: &std::path::Path,
    ws_epoch: u64,
    res: &Result<m3_core::understanding::CompanyUnderstandingRecord, String>,
) {
    if let Ok(updated) = res {
        let _ = store.m2.complete_revision_from_record(
            store.paths.get_untracked(),
            saved_root,
            ws_epoch,
            updated,
            store.universe_syncing,
            store.inbox_catching_up,
        );
    }
}

pub(crate) fn complete_revision_on_valuation_save(
    store: AppStore,
    saved_root: &std::path::Path,
    ws_epoch: u64,
    ticker: &str,
    saved: &m3_core::valuation_plan::ValuationPlanVersion,
) {
    let live_paths = store.paths.get_untracked();
    if live_paths.repo_root != saved_root || store.m2.current_workspace_epoch() != ws_epoch {
        return;
    }
    let reason = if saved.waiting_plan.waiting_reason.trim().is_empty() {
        format!("Saved revised valuation plan v{}", saved.version)
    } else {
        saved.waiting_plan.waiting_reason.trim().to_owned()
    };
    let _ = store.m2.complete_pending_revision_after_valuation_save(
        live_paths,
        ticker,
        saved.version,
        &reason,
        store.universe_syncing,
        store.inbox_catching_up,
    );
}

fn dispatch_resolution(
    store: AppStore,
    item_key: &str,
    ticker: &str,
    resolution: ReviewResolution,
    note: &str,
) {
    let paths = store.paths.get_untracked();
    store.m2.resolve_today_item(
        paths,
        item_key.to_owned(),
        ticker.to_owned(),
        resolution,
        note.to_owned(),
        store.universe_syncing,
        store.inbox_catching_up,
    );
}

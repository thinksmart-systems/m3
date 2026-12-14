//! P2 Versioned Owner Understanding & Human Sign-Off card inside Company (`company.rs`).
//!
//! Displays the active company's independent `UnderstandingLevel` and `OwnershipWillingness`,
//! `is_owner_eligible` status, six-question business notes, `resume_next_question`, and
//! immutable version/draft history counts — strictly bound to the selected ticker.

use crate::components::{action_button, badge_pill, obsidian_card};
use crate::stores::{AppStore, WorkspaceTab};
use crate::theme::*;
use crate::views::valuation_panel::valuation_panel;
use m3_core::i18n::UiLang;
use m3_core::understanding::{
    self, CompanyUnderstandingRecord, OwnershipWillingness, UnderstandingLevel,
};
use nsh_core::prelude::*;
use rust_decimal::Decimal;

/// Wraps `empty_company_state` with scrollable P2+P3 panels when a non-watchlist ticker is
/// open (e.g. opened from P1 Discovery before adding to the personal watchlist).
pub fn m2_empty_company_fallback(store: AppStore, empty_state: View) -> AnyElement {
    if store.selected_ticker.get().trim().is_empty() {
        return empty_state.into_element();
    }
    scroll()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(m2_company_stack(store, None, empty_state))
        .into_element()
}

/// Combined M2 P2 (Owner Understanding) + P3 (Valuation Scenarios & Waiting Plan) cards
/// stacked above the Company Financials & Memo body.
pub fn m2_company_stack(store: AppStore, current_price: Option<Decimal>, body: View) -> View {
    view()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .px(px(20.0))
                .pt(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(understanding_panel(store))
                .child(valuation_panel(store, current_price)),
        )
        .child(body)
}

/// Renders the P2 Owner Understanding & Human Sign-Off card for the active company.
pub fn understanding_panel(store: AppStore) -> View {
    let l = store.lang.get();
    let ticker = store.selected_ticker.get().trim().to_ascii_uppercase();
    let loaded_ticker = store.m2.understanding_ticker.get();
    let record = if loaded_ticker.as_deref() == Some(ticker.as_str()) {
        store.m2.understanding_record.get()
    } else {
        None
    };
    let loading = store.m2.understanding_loading.get();
    let err = store.m2.understanding_error.get();

    let mut card = obsidian_card().p(px(16.0)).flex().flex_col().gap(px(10.0));

    let eligible = record
        .as_ref()
        .is_some_and(understanding::is_owner_eligible);
    let status_badge = if loading {
        badge_pill(l.t("加载中…", "Loading…"), SKY_FG, SKY_BG, SKY_BORDER)
    } else if eligible {
        badge_pill(
            l.t("本人已确认·可长期拥有", "Owner Confirmed · Eligible"),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        )
    } else if let Some(ref rec) = record {
        match rec.history.last() {
            Some(latest)
                if latest.understanding == UnderstandingLevel::Understood
                    && latest.willing_to_own == OwnershipWillingness::No =>
            {
                badge_pill(
                    l.t("已看懂·不愿拥有", "Understood · Not Willing"),
                    GOLD_FG,
                    GOLD_BG,
                    GOLD_BORDER,
                )
            }
            Some(latest) => badge_pill(
                format!("v{} · {}", latest.version, latest.status),
                INK_SECONDARY,
                BG_WELL,
                BORDER_SUBTLE,
            ),
            None => badge_pill(
                l.t("未确认草稿", "Unconfirmed Draft"),
                GOLD_FG,
                GOLD_BG,
                GOLD_BORDER,
            ),
        }
    } else {
        badge_pill(
            l.t("尚未记录理解", "Not Recorded"),
            INK_MUTED,
            BG_WELL,
            BORDER_SUBTLE,
        )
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
                        text(l.t(
                            "P2 本人理解与签字确认",
                            "P2 Owner Understanding & Human Sign-Off",
                        ))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                    )
                    .child(status_badge),
            )
            .child(action_button(
                l.t("比较行业", "Compare Industry"),
                false,
                move || store.open_tab(WorkspaceTab::Industry),
            )),
    );

    if let Some(error_msg) = err {
        card = card.child(
            text(error_msg)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(CORAL_FG)),
        );
    }

    let Some(rec) = record else {
        card = card.child(
            text(l.t(
                "尚未保存版本化理解记录。可用 `m3 understanding draft` 记录六问笔记，并由本人在交互终端确认；未经本人确认不具备投资资格。",
                "No versioned understanding record yet. Record six-question notes via `m3 understanding draft` and confirm directly; unconfirmed drafts never confer eligibility.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
        return card;
    };

    card = render_understanding_body(card, &rec, l);
    card
}

fn render_understanding_body(mut card: View, rec: &CompanyUnderstandingRecord, l: UiLang) -> View {
    let confirmed_ver_label = rec
        .history
        .last()
        .map(|v| format!("v{} ({})", v.version, v.status))
        .unwrap_or_else(|| l.t("无已确认版本", "None").to_owned());
    card = card.child(
        text(format!(
            "{}: {} · {}: {} · {}: {}",
            l.t("最新判断版本", "Latest Judgment"),
            confirmed_ver_label,
            l.t("历史版本", "History"),
            rec.history.len(),
            l.t("草稿归档", "Archived Drafts"),
            rec.draft_history.len(),
        ))
        .font_family(FONT_MONO_NUM)
        .text_size(px(TEXT_XS))
        .text_color(rgb(INK_MUTED)),
    );

    if let Some(next_q) = understanding::resume_next_question(rec) {
        card = card.child(
            text(format!(
                "{} {next_q}",
                l.t("上次未解疑点：", "Next question:")
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(GOLD_FG)),
        );
    }

    // 1. Confirmed / historical judgment section (strictly labeled by its own version & origin).
    if let Some(ver) = rec.history.last() {
        card = card.child(render_version_block(
            ver,
            &format!(
                "{} v{} · {} · {}",
                l.t("已记录判断", "Recorded Judgment"),
                ver.version,
                ver.status,
                ver.origin
            ),
            l,
        ));
    }

    // 2. Active unconfirmed draft section (strictly separated from confirmed judgment).
    if let Some(ref draft) = rec.active_draft {
        card = card.child(render_version_block(
            draft,
            &format!(
                "{} v{} · {} · {}",
                l.t(
                    "未确认草稿（不含旧签字效力）",
                    "Unconfirmed Draft (No Prior Sign-Off)"
                ),
                draft.version,
                draft.origin,
                l.t("待本人确认", "Pending Human Sign-Off"),
            ),
            l,
        ));
    }

    card
}

fn render_version_block(
    ver: &m3_core::understanding::UnderstandingVersion,
    heading: &str,
    l: UiLang,
) -> View {
    let mut block = view()
        .p(px(10.0))
        .rounded_md()
        .bg(rgb(BG_WELL))
        .border_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            text(heading.to_owned())
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        );

    for (zh, en, val) in [
        (
            "怎么赚钱：",
            "How it makes money:",
            ver.notes.how_it_makes_money.as_str(),
        ),
        (
            "客户为何留下：",
            "Why customers stay:",
            ver.notes.why_customers_stay.as_str(),
        ),
        (
            "对手为何难替代：",
            "Why competitors can't replace:",
            ver.notes.why_competitors_cant_replace.as_str(),
        ),
        (
            "钱最后去哪了：",
            "Where cash goes:",
            ver.notes.where_cash_goes.as_str(),
        ),
        (
            "管理层可信度：",
            "Management trust:",
            ver.notes.management_trust.as_str(),
        ),
    ] {
        if !val.is_empty() {
            block = block.child(
                text(format!("{} {val}", l.t(zh, en)))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_PRIMARY)),
            );
        }
    }
    if let Some(ref missing) = ver.notes.missing_knowledge {
        block = block.child(
            text(format!(
                "{} {missing}",
                l.t("尚缺知识/证据：", "Missing knowledge:")
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(GOLD_FG)),
        );
    }
    if let Some(ref reason) = ver.notes.rejection_reason {
        block = block.child(
            text(format!(
                "{} {reason}",
                l.t("否决/撤回理由：", "Rejection/revoke reason:")
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(CORAL_FG)),
        );
    }
    if !ver.notes.falsification_facts.is_empty() {
        block = block.child(
            text(format!(
                "{} {}",
                l.t("证伪条件：", "Falsification facts:"),
                ver.notes.falsification_facts.join(" / ")
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_SECONDARY)),
        );
    }
    if let Some(ref next_q) = ver.notes.next_question {
        block = block.child(
            text(format!("{} {next_q}", l.t("下一问：", "Next question:")))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(GOLD_FG)),
        );
    }
    if let Some(ref review_at) = ver.notes.review_at_hint {
        block = block.child(
            text(format!("{} {review_at}", l.t("复查时点：", "Review at:")))
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED)),
        );
    }

    block
}

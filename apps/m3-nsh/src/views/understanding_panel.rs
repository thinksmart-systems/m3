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
    card = card.child(
        text(format!(
            "v{} · {}: {} · {}: {}",
            rec.current_version,
            l.t("确认历史", "History"),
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

    let display_ver = rec.active_draft.as_ref().or_else(|| rec.history.last());
    if let Some(ver) = display_ver {
        if !ver.notes.how_it_makes_money.is_empty() {
            card = card.child(
                text(format!(
                    "{} {}",
                    l.t("怎么赚钱：", "How it makes money:"),
                    ver.notes.how_it_makes_money
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_PRIMARY)),
            );
        }
        if !ver.notes.why_customers_stay.is_empty() {
            card = card.child(
                text(format!(
                    "{} {}",
                    l.t("客户为何留下：", "Why customers stay:"),
                    ver.notes.why_customers_stay
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_PRIMARY)),
            );
        }
        if let Some(ref reason) = ver.notes.rejection_reason {
            card = card.child(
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
            card = card.child(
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
    }

    card
}

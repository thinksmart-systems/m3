//! P3 Deterministic Valuation Scenarios & Owner Waiting Plan card inside Company (`company.rs`).
//!
//! Strictly separates calculated scenario reference prices (`Computed` vs explicit `MissingInput`)
//! from owner-supplied `willing_price`, `alert_price`, and `waiting_reason`, and displays
//! `evaluate_plan_trigger` without ever auto-filling `willing_price` from calculated scenarios.

use crate::components::{badge_pill, obsidian_card};
use crate::stores::AppStore;
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::store::now_ms;
use m3_core::valuation_plan::{self, CompanyValuationHistory, ScenarioCalculation, WaitingTrigger};
use nsh_core::prelude::*;
use rust_decimal::Decimal;

/// Renders the P3 Valuation Scenarios & Owner Waiting Plan card for the active company.
pub fn valuation_panel(store: AppStore, current_price: Option<Decimal>) -> View {
    let l = store.lang.get();
    let ticker = store.selected_ticker.get().trim().to_ascii_uppercase();
    let loaded_ticker = store.m2.valuation_ticker.get();
    let history = if loaded_ticker.as_deref() == Some(ticker.as_str()) {
        store.m2.valuation_history.get()
    } else {
        None
    };
    let loading = store.m2.valuation_loading.get();
    let err = store.m2.valuation_error.get();

    let mut card = obsidian_card().p(px(16.0)).flex().flex_col().gap(px(10.0));

    let trigger_badge = if loading {
        badge_pill(l.t("加载中…", "Loading…"), SKY_FG, SKY_BG, SKY_BORDER)
    } else if let Some(latest) = history.as_ref().and_then(|h| h.versions.last()) {
        let now = now_ms();
        // Evaluate quote-independent plan states first so paused/expired/no-willing-price
        // plans are always surfaced accurately even when market quotes are unavailable.
        if latest.waiting_plan.willing_price.is_none() {
            badge_pill(
                l.t("只研究·未设愿付价", "Research Only · No Willing Price"),
                INK_SECONDARY,
                BG_WELL,
                BORDER_SUBTLE,
            )
        } else if latest.waiting_plan.needs_review {
            badge_pill(
                l.t("待复查·已暂停", "Paused · Needs Review"),
                CORAL_FG,
                CORAL_BG,
                CORAL_BORDER,
            )
        } else if latest
            .waiting_plan
            .expires_at_ms
            .is_some_and(|exp| now >= exp)
        {
            badge_pill(l.t("计划已过期", "Expired"), GOLD_FG, GOLD_BG, GOLD_BORDER)
        } else {
            match current_price
                .and_then(|p| valuation_plan::evaluate_plan_trigger(latest, p, now).ok())
            {
                Some(WaitingTrigger::Triggered { .. }) => badge_pill(
                    l.t("触及愿付价", "Willing Price Reached"),
                    EMERALD_FG,
                    EMERALD_BG,
                    EMERALD_BORDER,
                ),
                Some(WaitingTrigger::Waiting { .. }) => {
                    badge_pill(l.t("耐心等待中", "Waiting"), SKY_FG, SKY_BG, SKY_BORDER)
                }
                _ => badge_pill(
                    l.t("已设愿付价·待行情", "Willing Price Set · Awaiting Quote"),
                    SKY_FG,
                    SKY_BG,
                    SKY_BORDER,
                ),
            }
        }
    } else {
        badge_pill(
            l.t("暂未估价", "No Plan Yet"),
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
                text(l.t(
                    "P3 估价情形与本人愿付价",
                    "P3 Valuation Scenarios & Owner Willing Price",
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
            )
            .child(trigger_badge),
    );

    if let Some(error_msg) = err {
        card = card.child(
            text(error_msg)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(CORAL_FG)),
        );
    }

    let Some(hist) = history else {
        card = card.child(
            text(l.t(
                "尚未保存版本化估价与等候计划。允许只研究、暂不估价；可用 `m3 valuation save` 记录保守/一般情形与本人愿付价。",
                "No versioned valuation plan yet. Researching without valuation is valid; use `m3 valuation save` to record scenarios and your own willing price.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
        return card;
    };

    card = render_valuation_body(card, &hist, l);
    card
}

fn render_valuation_body(mut card: View, hist: &CompanyValuationHistory, l: UiLang) -> View {
    let Some(latest) = hist.versions.last() else {
        return card;
    };

    let willing_copy = match latest.waiting_plan.willing_price {
        Some(p) => format!("${}", p.normalize()),
        None => l
            .t("未填写（不触发计划）", "Not set (never auto-filled)")
            .to_owned(),
    };
    let alert_copy = match latest.waiting_plan.alert_price {
        Some(p) => format!("${}", p.normalize()),
        None => l.t("未设置", "None").to_owned(),
    };

    card = card.child(
        text(format!(
            "v{} ({} {}) · {}: {} · {}: {}",
            latest.version,
            hist.versions.len(),
            l.t("版历史", "versions"),
            l.t("本人愿付价", "Willing price"),
            willing_copy,
            l.t("提醒价", "Alert"),
            alert_copy,
        ))
        .font_family(FONT_MONO_NUM)
        .text_size(px(TEXT_XS))
        .text_color(rgb(INK_PRIMARY)),
    );

    if !latest.waiting_plan.waiting_reason.trim().is_empty() {
        card = card.child(
            text(format!(
                "{} {}",
                l.t("等待理由：", "Waiting reason:"),
                latest.waiting_plan.waiting_reason
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
    }

    for sc in &latest.scenarios {
        let line = match &sc.calculation {
            ScenarioCalculation::Computed { reference_price } => format!(
                "• {}: ${} × {} = ${} ({})",
                sc.input.label,
                sc.input
                    .per_share_owner_earnings
                    .map(|v| v.normalize().to_string())
                    .unwrap_or_default(),
                sc.input
                    .multiple
                    .map(|v| v.normalize().to_string())
                    .unwrap_or_default(),
                reference_price.normalize(),
                sc.input.assumptions_source
            ),
            ScenarioCalculation::MissingInput { missing_fields } => format!(
                "• {}: {} ({})",
                sc.input.label,
                l.t("缺关键数字，未填零", "Missing input (never zero-filled)"),
                missing_fields.join(", ")
            ),
        };
        card = card.child(
            text(line)
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_SECONDARY)),
        );
    }

    card
}

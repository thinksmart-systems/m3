//! Company Dossier overlay (`1 Financials & Memo`, `2 XBRL Ledger`).

use super::agent::cross_company_context_strip;
use super::chart::chart_placeholder;
use crate::components::{
    action_button, animate_shell_spring, badge_pill, card_title, concept_hint_static, icon_button,
    icon_label_button, inspector_kv, kv_line, mono_right, obsidian_card, prop_section, prose_block,
    ratio_bar, roic_sparkline_for, section_header, seg_group, seg_tab, seg_tab_view,
    stepper_inline, styled_input, v_divider,
};
use crate::format::{
    civil_ym_from_ms, currency_prefix, fmt_money_compact, fmt_money_compact_opt, fmt_pct_clean,
    fmt_price, fmt_shares_compact, primary_row, primary_val,
};
use crate::icons::{ICON_ARROW_LEFT, ICON_CHEVRON_LEFT, ICON_CHEVRON_RIGHT, ICON_CLOSE, icon};
use crate::platform_desktop::{copy_text_with_notice, open_external_url};
use crate::stores::{
    AlanCanvasTab, AlanScope, AppStore, ChartTimeframe, CompanyViewTab, DeepResearchPerspectiveUi,
    MemoSection, PerspectiveUiStatus, WorkspaceTab, default_deep_research_perspectives,
};
use crate::theme::*;
use m3_core::calculator;
use m3_core::edgar;
use m3_core::i18n::UiLang;
use m3_core::model::{
    AnnualMetricRow, Bucket, MungerReport, ValuationSnapshot, WarningFlag, WarningSeverity,
    primary_circle_tag, secondary_circle_detail,
};
use nsh_core::prelude::*;
use rust_decimal::Decimal;

/// Registers the `Company` section controls (`Company View Tabs`, `Active Company Ticker`,
/// and `Use TTM Valuation Basis`) as composable headless Parts on the active owner.
pub fn register_company_controls(store: AppStore) {
    use nsh_ui_sdk::{
        ActionOutcome, AgentItem, AgentScope, ComboboxPartsConfig, SwitchPartsConfig,
        TabsPartsConfig, use_combobox_parts, use_switch_parts, use_tabs_parts, with_agent_scope,
    };
    use serde_json::Value;
    use std::collections::BTreeMap;
    let ids_tabs = crate::agent_bridge::ids::COMPANY_TABS;
    let ids_ticker = crate::agent_bridge::ids::COMPANY_TICKER;
    let ids_basis = crate::agent_bridge::ids::COMPANY_BASIS;
    with_agent_scope(AgentScope::section("Company"), move || {
        let _ = use_tabs_parts(
            TabsPartsConfig::from_choice(
                ids_tabs,
                "Company View Tabs",
                store.company_view_tab,
                move |tab| {
                    store.company_view_tab.set(tab);
                    if try_os().is_some() {
                        animate_shell_spring();
                    }
                    Ok(())
                },
            )
            .reveals(true)
            .extra_state_fn(move || {
                let open = untracked(|| store.company_open.try_get()).unwrap_or(false);
                let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                BTreeMap::from([
                    ("open".to_owned(), Value::Bool(open)),
                    ("ticker".to_owned(), Value::String(ticker)),
                ])
            })
            .action("setOpen", move |args: &[Value]| {
                let Some(open) = args.first().and_then(Value::as_bool) else {
                    return ActionOutcome::Error("expected boolean for company open".to_owned());
                };
                if open {
                    let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    if ticker.trim().is_empty() {
                        store.company_open.set(true);
                    } else {
                        let tab =
                            untracked(|| store.company_view_tab.try_get()).unwrap_or_default();
                        store.open_company(&ticker, tab);
                    }
                } else {
                    store.close_company_overlay();
                }
                if try_os().is_some() {
                    animate_shell_spring();
                }
                ActionOutcome::Ok
            }),
        );
        let _ = use_combobox_parts(
            ComboboxPartsConfig::new(
                ids_ticker,
                "Active Company Ticker",
                Vec::new(),
                move || Some(untracked(|| store.selected_ticker.try_get()).unwrap_or_default()),
                move |raw| {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        store.close_company_overlay();
                    } else {
                        let tab =
                            untracked(|| store.company_view_tab.try_get()).unwrap_or_default();
                        store.open_company(&trimmed.to_ascii_uppercase(), tab);
                    }
                    if try_os().is_some() {
                        animate_shell_spring();
                    }
                    Ok(())
                },
            )
            .closed(false)
            .items_fn(move || {
                untracked(|| {
                    store.reports.with_untracked(|reps| {
                        reps.iter()
                            .map(|r| {
                                AgentItem::new(
                                    r.ticker.clone(),
                                    format!("{} · {}", r.ticker, r.name),
                                )
                            })
                            .collect()
                    })
                })
            })
            .open_fn(move || untracked(|| store.company_open.try_get()).unwrap_or(false))
            .on_open_change(move |open| {
                if open {
                    store.company_open.set(true);
                } else {
                    store.close_company_overlay();
                }
                Ok(())
            }),
        );

        let _ = use_switch_parts(SwitchPartsConfig::new(
            ids_basis,
            "Use TTM Valuation Basis",
            move || untracked(|| store.use_ttm_basis.try_get()).unwrap_or(false),
            move |next| {
                if untracked(|| store.use_ttm_basis.try_get()).unwrap_or(false) != next {
                    store.toggle_basis();
                }
                Ok(())
            },
        ));
    });
}

pub(crate) fn roic_unavailable_label(roic_note: Option<&str>) -> String {
    match roic_note {
        Some("net_cash_exceeds_book_capital") => "Net Cash > Book Capital".into(),
        Some("total_debt_unavailable") => "— (Debt Unavailable)".into(),
        Some("cash_and_st_unavailable") => "— (Cash Unavailable)".into(),
        Some("tax_expense_unavailable") => "— (Tax Unavailable)".into(),
        Some(note) => format!("— ({note})"),
        None => "—".into(),
    }
}

fn active_report(store: AppStore) -> Option<MungerReport> {
    let ticker = store.selected_ticker.get();
    store
        .reports
        .with(|reps| reps.iter().find(|r| r.ticker == ticker).cloned())
}

fn parse_sic_from_circle(circle: &str) -> Option<u32> {
    let marker = "SIC ";
    let idx = circle.find(marker)?;
    let rest = &circle[idx + marker.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

fn sync_decimal_input_effect(sig: Signal<Decimal>, text_sig: Signal<String>) {
    effect(move || {
        let val = sig.get().normalize();
        let parsed = text_sig
            .get_untracked()
            .trim()
            .parse::<Decimal>()
            .ok()
            .map(|d| d.normalize());
        if parsed != Some(val) {
            text_sig.set(val.to_string());
        }
    });
}

/// Renders the Company Dossier / Research Desk overlay.
pub fn company_view(store: AppStore) -> impl IntoElement {
    let dec_sig = |s: Signal<Decimal>| signal(s.get_untracked().normalize().to_string());
    let (mult_text, ret_text, gro_text) = (
        dec_sig(store.sandbox_multiple),
        dec_sig(store.sandbox_target_return),
        dec_sig(store.sandbox_expected_growth),
    );
    let metric_draft = signal(String::new());
    sync_decimal_input_effect(store.sandbox_multiple, mult_text);
    sync_decimal_input_effect(store.sandbox_target_return, ret_text);
    sync_decimal_input_effect(store.sandbox_expected_growth, gro_text);

    let active_rep = computed(move || active_report(store));
    let has_rep = computed(move || active_rep.with(|r| r.is_some()));

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(rich_top_bar(store))
        .child(dynamic(move || {
            if !has_rep.get() {
                let empty = empty_company_state(store, store.lang.get())
                    .child(super::disagreement_panel::disagreement_panel(store));
                return crate::views::understanding_panel::m2_empty_company_fallback(store, empty);
            }
            let body_pane = scroll()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .child(dynamic(move || {
                    let Some(rep) = active_rep.get() else {
                        return view().into_element();
                    };
                    match store.company_view_tab.get() {
                        CompanyViewTab::FinancialsMemo | CompanyViewTab::DeepResearchAlan => {
                            let body = financials_memo_body(
                                store,
                                &rep,
                                mult_text,
                                ret_text,
                                gro_text,
                                metric_draft,
                            );
                            crate::views::understanding_panel::m2_company_stack(
                                store,
                                rep.price.as_ref().map(|p| p.price),
                                body,
                            )
                            .into_element()
                        }
                        CompanyViewTab::XbrlInspector => {
                            xbrl_inspector_body(store, &rep).into_element()
                        }
                    }
                }));
            view()
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_row()
                .overflow_hidden()
                .child(body_pane)
                .child(properties_rail(store))
                .into_element()
        }))
}

mod financials;
mod header;
mod inspector;
mod judgment;
mod kline;
mod memo;

use header::{empty_company_state, rich_top_bar};
use inspector::{properties_rail, xbrl_inspector_body};
use memo::financials_memo_body;

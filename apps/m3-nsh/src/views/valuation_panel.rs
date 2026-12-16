//! P3 Deterministic Valuation Scenarios & Owner Waiting Plan card inside Company (`company.rs`).
//!
//! Strictly separates calculated scenario reference prices (`Computed` vs explicit `MissingInput`)
//! from owner-supplied `willing_price`, `alert_price`, and `waiting_reason`, and provides an inline
//! collapsible editor that appends immutable versions without ever auto-filling `willing_price`
//! from calculated scenario outputs.

use crate::components::{action_button, badge_pill, obsidian_card, styled_input};
use crate::stores::async_bridge::run_blocking_result;
use crate::stores::{AppStore, M2Store};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::model::parse_decimal_token;
use m3_core::store::now_ms;
use m3_core::understanding::{self, CompanyUnderstandingRecord};
use m3_core::valuation_plan::{
    self, CompanyValuationHistory, EvaluatedPlanStatus, OwnerWaitingPlan, SaveValuationPlanRequest,
    ScenarioCalculation, ValuationScenarioInput, ValuationScenarioResult, WaitingTrigger,
};
use nsh_core::prelude::*;
use rust_decimal::Decimal;

/// Local reactive state for the inline P3 Valuation Scenarios & Owner Waiting Plan editor.
///
/// Strictly bound to `bound_ticker` and automatically reset whenever `selected_ticker` changes.
/// `willing_price` is strictly owner-supplied and is NEVER auto-filled from scenario calculations.
#[derive(Clone, Copy)]
pub(crate) struct ValuationEditorState {
    pub(crate) open: Signal<bool>,
    pub(crate) bound_ticker: Signal<String>,
    pub(crate) expected_version: Signal<u64>,
    pub(crate) cons_oe: Signal<String>,
    pub(crate) cons_mult: Signal<String>,
    pub(crate) cons_source: Signal<String>,
    pub(crate) base_oe: Signal<String>,
    pub(crate) base_mult: Signal<String>,
    pub(crate) base_source: Signal<String>,
    pub(crate) willing_price: Signal<String>,
    pub(crate) alert_price: Signal<String>,
    pub(crate) waiting_reason: Signal<String>,
    pub(crate) preserved_expires_at_ms: Signal<Option<u64>>,
    pub(crate) preserved_needs_review: Signal<bool>,
    pub(crate) clear_pause_confirmed: Signal<bool>,
    pub(crate) preserved_cons_capex_note: Signal<Option<String>>,
    pub(crate) preserved_base_capex_note: Signal<Option<String>>,
    preserved_extra_scenarios: Signal<Vec<ValuationScenarioInput>>,
    pub(crate) submitting: Signal<bool>,
    form_error: Signal<Option<String>>,
}

impl ValuationEditorState {
    pub(crate) fn new(initial_ticker: &str) -> Self {
        Self {
            open: signal(false),
            bound_ticker: signal(initial_ticker.trim().to_ascii_uppercase()),
            expected_version: signal(0),
            cons_oe: signal(String::new()),
            cons_mult: signal(String::new()),
            cons_source: signal(String::new()),
            base_oe: signal(String::new()),
            base_mult: signal(String::new()),
            base_source: signal(String::new()),
            willing_price: signal(String::new()),
            alert_price: signal(String::new()),
            waiting_reason: signal(String::new()),
            preserved_expires_at_ms: signal(None),
            preserved_needs_review: signal(false),
            clear_pause_confirmed: signal(false),
            preserved_cons_capex_note: signal(None),
            preserved_base_capex_note: signal(None),
            preserved_extra_scenarios: signal_with(Vec::new(), SignalEquals::Never),
            submitting: signal(false),
            form_error: signal(None),
        }
    }

    /// Resets all local editor signals whenever the active company ticker changes.
    fn sync_ticker_if_changed(self, ticker: &str) {
        let canonical = ticker.trim().to_ascii_uppercase();
        if self.bound_ticker.get_untracked() != canonical {
            self.bound_ticker.set(canonical);
            self.expected_version.set(0);
            self.reset_fields();
        }
    }

    fn reset_fields(self) {
        self.open.set(false);
        self.cons_oe.set(String::new());
        self.cons_mult.set(String::new());
        self.cons_source.set(String::new());
        self.base_oe.set(String::new());
        self.base_mult.set(String::new());
        self.base_source.set(String::new());
        self.willing_price.set(String::new());
        self.alert_price.set(String::new());
        self.waiting_reason.set(String::new());
        self.preserved_expires_at_ms.set(None);
        self.preserved_needs_review.set(false);
        self.clear_pause_confirmed.set(false);
        self.preserved_cons_capex_note.set(None);
        self.preserved_base_capex_note.set(None);
        self.preserved_extra_scenarios.set(Vec::new());
        self.submitting.set(false);
        self.form_error.set(None);
    }

    /// Seeds inputs from the latest persisted version for `ticker`.
    ///
    /// Invariant: `willing_price` is seeded ONLY from `latest.waiting_plan.willing_price` and
    /// is NEVER populated from any scenario `reference_price`.
    pub(crate) fn seed_from_history(self, ticker: &str, history: Option<&CompanyValuationHistory>) {
        let canonical = ticker.trim().to_ascii_uppercase();
        self.bound_ticker.set(canonical);
        self.expected_version
            .set(history.map_or(0, |h| h.current_version));
        self.form_error.set(None);

        let Some(latest) = history.and_then(|h| h.versions.last()) else {
            self.cons_oe.set(String::new());
            self.cons_mult.set(String::new());
            self.cons_source.set(String::new());
            self.base_oe.set(String::new());
            self.base_mult.set(String::new());
            self.base_source.set(String::new());
            self.willing_price.set(String::new());
            self.alert_price.set(String::new());
            self.waiting_reason.set(String::new());
            self.preserved_expires_at_ms.set(None);
            self.preserved_needs_review.set(false);
            self.clear_pause_confirmed.set(false);
            self.preserved_cons_capex_note.set(None);
            self.preserved_base_capex_note.set(None);
            self.preserved_extra_scenarios.set(Vec::new());
            return;
        };

        let cons = latest
            .scenarios
            .iter()
            .find(|s| s.input.label.eq_ignore_ascii_case("conservative"));
        let base = latest
            .scenarios
            .iter()
            .find(|s| s.input.label.eq_ignore_ascii_case("base"));

        if let Some(c) = cons {
            self.cons_oe.set(
                c.input
                    .per_share_owner_earnings
                    .map(|d| d.normalize().to_string())
                    .unwrap_or_default(),
            );
            self.cons_mult.set(
                c.input
                    .multiple
                    .map(|d| d.normalize().to_string())
                    .unwrap_or_default(),
            );
            self.cons_source.set(c.input.assumptions_source.clone());
            self.preserved_cons_capex_note
                .set(c.input.maintenance_capex_note.clone());
        } else {
            self.cons_oe.set(String::new());
            self.cons_mult.set(String::new());
            self.cons_source.set(String::new());
            self.preserved_cons_capex_note.set(None);
        }

        if let Some(b) = base {
            self.base_oe.set(
                b.input
                    .per_share_owner_earnings
                    .map(|d| d.normalize().to_string())
                    .unwrap_or_default(),
            );
            self.base_mult.set(
                b.input
                    .multiple
                    .map(|d| d.normalize().to_string())
                    .unwrap_or_default(),
            );
            self.base_source.set(b.input.assumptions_source.clone());
            self.preserved_base_capex_note
                .set(b.input.maintenance_capex_note.clone());
        } else {
            self.base_oe.set(String::new());
            self.base_mult.set(String::new());
            self.base_source.set(String::new());
            self.preserved_base_capex_note.set(None);
        }

        let extras: Vec<ValuationScenarioInput> = latest
            .scenarios
            .iter()
            .filter(|s| {
                !s.input.label.eq_ignore_ascii_case("conservative")
                    && !s.input.label.eq_ignore_ascii_case("base")
            })
            .map(|s| s.input.clone())
            .collect();
        self.preserved_extra_scenarios.set(extras);

        self.willing_price.set(
            latest
                .waiting_plan
                .willing_price
                .map(|d| d.normalize().to_string())
                .unwrap_or_default(),
        );
        self.alert_price.set(
            latest
                .waiting_plan
                .alert_price
                .map(|d| d.normalize().to_string())
                .unwrap_or_default(),
        );
        self.waiting_reason
            .set(latest.waiting_plan.waiting_reason.clone());
        self.preserved_expires_at_ms
            .set(latest.waiting_plan.expires_at_ms);
        self.preserved_needs_review
            .set(latest.waiting_plan.needs_review);
        self.clear_pause_confirmed.set(false);
    }

    fn verify_bound_ticker(self, active_ticker: &str) -> Result<String, String> {
        let canonical = active_ticker.trim().to_ascii_uppercase();
        if canonical.is_empty() {
            return Err("No active company selected".to_owned());
        }
        let bound = self.bound_ticker.get_untracked();
        if bound != canonical {
            return Err(format!(
                "Valuation editor ticker mismatch (bound {bound}, active {canonical}); reopen editor for {canonical}"
            ));
        }
        Ok(canonical)
    }

    fn build_save_request(
        self,
        active_ticker: &str,
        linked_judgment_version: Option<u64>,
    ) -> Result<SaveValuationPlanRequest, String> {
        let ticker = self.verify_bound_ticker(active_ticker)?;

        let mut scenarios = Vec::new();
        if let Some(mut cons_input) = parse_optional_scenario_input(
            "conservative",
            &self.cons_oe.get_untracked(),
            &self.cons_mult.get_untracked(),
            &self.cons_source.get_untracked(),
        )? {
            cons_input.maintenance_capex_note = self.preserved_cons_capex_note.get_untracked();
            scenarios.push(cons_input);
        }
        if let Some(mut base_input) = parse_optional_scenario_input(
            "base",
            &self.base_oe.get_untracked(),
            &self.base_mult.get_untracked(),
            &self.base_source.get_untracked(),
        )? {
            base_input.maintenance_capex_note = self.preserved_base_capex_note.get_untracked();
            scenarios.push(base_input);
        }
        scenarios.extend(self.preserved_extra_scenarios.get_untracked());

        // Owner willing_price is parsed STRICTLY from the dedicated owner input; never auto-filled.
        let willing_price =
            parse_optional_positive_decimal(&self.willing_price.get_untracked(), "willing_price")?;
        let alert_price =
            parse_optional_positive_decimal(&self.alert_price.get_untracked(), "alert_price")?;
        let waiting_reason = self.waiting_reason.get_untracked().trim().to_owned();

        if scenarios.is_empty()
            && willing_price.is_none()
            && alert_price.is_none()
            && waiting_reason.is_empty()
        {
            return Err(
                "Enter at least one scenario, owner willing price, alert price, or waiting reason"
                    .to_owned(),
            );
        }

        Ok(SaveValuationPlanRequest {
            ticker,
            expected_version: self.expected_version.get_untracked(),
            scenarios,
            waiting_plan: OwnerWaitingPlan {
                willing_price,
                alert_price,
                waiting_reason,
                expires_at_ms: self.preserved_expires_at_ms.get_untracked(),
                linked_judgment_version,
                evidence_snapshot_id: None,
                needs_review: self.preserved_needs_review.get_untracked()
                    && !self.clear_pause_confirmed.get_untracked(),
            },
            formula_description: None,
        })
    }
}

/// Parses an optional strictly positive `Decimal` from user input without ever defaulting to zero.
fn parse_optional_positive_decimal(raw: &str, field: &str) -> Result<Option<Decimal>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = parse_decimal_token(trimmed)
        .map_err(|e| format!("invalid decimal for `{field}` (`{trimmed}`): {e}"))?;
    if val <= Decimal::ZERO {
        return Err(format!("`{field}` must be positive (got {val})"));
    }
    Ok(Some(val.normalize()))
}

fn parse_optional_scenario_input(
    label: &str,
    oe_raw: &str,
    mult_raw: &str,
    source_raw: &str,
) -> Result<Option<ValuationScenarioInput>, String> {
    let any_input =
        !oe_raw.trim().is_empty() || !mult_raw.trim().is_empty() || !source_raw.trim().is_empty();
    if !any_input {
        return Ok(None);
    }
    let per_share_owner_earnings =
        parse_optional_positive_decimal(oe_raw, &format!("{label}.per_share_owner_earnings"))?;
    let multiple = parse_optional_positive_decimal(mult_raw, &format!("{label}.multiple"))?;
    let source = source_raw.trim();
    let assumptions_source = if source.is_empty() {
        "owner_input".to_owned()
    } else {
        source.to_owned()
    };
    Ok(Some(ValuationScenarioInput {
        label: label.to_owned(),
        per_share_owner_earnings,
        multiple,
        assumptions_source,
        maintenance_capex_note: None,
    }))
}

/// Live deterministic `Decimal` preview for a scenario row (explicitly surfaces `MissingInput`
/// rather than zero-filling).
fn preview_scenario(
    label: &str,
    oe_raw: &str,
    mult_raw: &str,
    source_raw: &str,
) -> Result<Option<ValuationScenarioResult>, String> {
    let Some(input) = parse_optional_scenario_input(label, oe_raw, mult_raw, source_raw)? else {
        return Ok(None);
    };
    valuation_plan::evaluate_scenario(&input)
        .map(Some)
        .map_err(|e| format!("{e:#}"))
}

/// Returns the latest judgment version ONLY when the company's understanding record is
/// owner-eligible (`Confirmed` + `HumanDirect` + `Understood` + `Yes`). Ineligible judgments
/// (e.g., `NotYet` or `Understood + No`) return `None` so research-only valuation saves remain
/// unlinked and valid.
fn eligible_linked_judgment_version(record: Option<&CompanyUnderstandingRecord>) -> Option<u64> {
    let rec = record.filter(|r| understanding::is_owner_eligible(r))?;
    rec.history.last().map(|v| v.version)
}

pub(crate) fn submit_valuation_plan(store: AppStore, editor: ValuationEditorState) {
    if editor.submitting.get_untracked() {
        return;
    }
    let active_ticker = store
        .selected_ticker
        .get_untracked()
        .trim()
        .to_ascii_uppercase();
    let linked_judgment_version = if store.m2.understanding_ticker.get_untracked().as_deref()
        == Some(active_ticker.as_str())
    {
        eligible_linked_judgment_version(store.m2.understanding_record.get_untracked().as_ref())
    } else {
        None
    };

    let req = match editor.build_save_request(&active_ticker, linked_judgment_version) {
        Ok(r) => r,
        Err(err) => {
            editor.form_error.set(Some(err.clone()));
            store.set_error_notice(err);
            return;
        }
    };

    editor.submitting.set(true);
    editor.form_error.set(None);
    let paths = store.paths.get_untracked();
    let saved_root = paths.repo_root.clone();
    let ws_epoch = store.m2.current_workspace_epoch();
    let paths_reload = paths.clone();
    let ticker_reload = active_ticker.clone();
    let l = store.lang.get_untracked();

    run_blocking_result(
        move || valuation_plan::save_valuation_plan(&paths, &req).map_err(|e| format!("{e:#}")),
        move |res| {
            // Guard against both workspace switches and disposed editor signals so a stale
            // write completion never panics or reloads old-workspace data into a new workspace.
            let same_workspace =
                untracked(|| store.paths.try_get()).is_some_and(|p| p.repo_root == saved_root);
            let still_bound = same_workspace
                && untracked(|| editor.bound_ticker.try_get()).as_deref()
                    == Some(ticker_reload.as_str());
            if still_bound {
                editor.submitting.set(false);
            }
            match res {
                Ok(saved) => {
                    crate::views::today_review_panel::complete_revision_on_valuation_save(
                        store,
                        &saved_root,
                        ws_epoch,
                        &ticker_reload,
                        &saved,
                    );
                    if still_bound {
                        editor.form_error.set(None);
                        editor.open.set(false);
                    }
                    if same_workspace
                        && untracked(|| store.selected_ticker.try_get())
                            .unwrap_or_default()
                            .trim()
                            .eq_ignore_ascii_case(&ticker_reload)
                    {
                        store
                            .m2
                            .load_company_m2_state(paths_reload.clone(), &ticker_reload);
                        store.m2.refresh_today_review_guarded(
                            paths_reload,
                            store.universe_syncing.get_untracked(),
                            store.inbox_catching_up.get_untracked(),
                        );
                    }
                    store.set_info_notice(match l {
                        UiLang::Zh => format!(
                            "已保存 {} 估价与等候计划新版本 v{}（旧版本完整保留）",
                            ticker_reload, saved.version
                        ),
                        UiLang::En => format!(
                            "Saved {} valuation & waiting plan v{} (prior versions preserved)",
                            ticker_reload, saved.version
                        ),
                    });
                }
                Err(err) => {
                    if still_bound {
                        editor.form_error.set(Some(err.clone()));
                    }
                    store.set_error_notice(err);
                }
            }
        },
    );
}

/// Renders the P3 Valuation Scenarios & Owner Waiting Plan card for the active company.
// The report's bare price lacks session provenance. Use the ticker-bound M2 quote instead.
pub fn valuation_panel(store: AppStore, _current_price: Option<Decimal>) -> View {
    let initial_ticker = store
        .selected_ticker
        .get_untracked()
        .trim()
        .to_ascii_uppercase();
    let editor = ValuationEditorState::new(&initial_ticker);

    effect(move || {
        let active = store.selected_ticker.get().trim().to_ascii_uppercase();
        editor.sync_ticker_if_changed(&active);
    });

    obsidian_card()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(dynamic(move || {
            render_valuation_summary(store, editor).into_element()
        }))
        .child(dynamic(move || {
            if editor.open.get() {
                render_valuation_editor(store, editor).into_element()
            } else {
                view().into_element()
            }
        }))
}

fn company_plan_status(
    m2: M2Store,
    history: &CompanyValuationHistory,
) -> Result<EvaluatedPlanStatus, String> {
    let latest = history.versions.last().ok_or("Empty valuation history")?;
    let record = m2.understanding_record.get();
    let quote = m2.valuation_quote.get();
    valuation_plan::evaluate_plan_status(
        latest,
        record
            .as_ref()
            .filter(|r| r.ticker.eq_ignore_ascii_case(&history.ticker)),
        &quote,
        now_ms(),
    )
    .map_err(|e| e.to_string())
}

fn render_valuation_summary(store: AppStore, editor: ValuationEditorState) -> View {
    let l = store.lang.get();
    let ticker = store.selected_ticker.get().trim().to_ascii_uppercase();
    let loaded_ticker = store.m2.valuation_ticker.get();
    let history = if loaded_ticker.as_deref() == Some(ticker.as_str()) {
        store.m2.valuation_history.get()
    } else {
        None
    };
    let loading = store.m2.valuation_loading.get() || store.m2.understanding_loading.get();
    let mut err = store.m2.valuation_error.get();
    let is_open = editor.open.get();
    let mut box_view = view().flex().flex_col().gap(px(10.0));
    let status = match history
        .as_ref()
        .filter(|_| !loading)
        .map(|history| company_plan_status(store.m2, history))
        .transpose()
    {
        Ok(status) => status,
        Err(e) => {
            err = Some(e);
            None
        }
    };
    let trigger_badge = if loading {
        badge_pill(l.t("加载中…", "Loading…"), SKY_FG, SKY_BG, SKY_BORDER)
    } else if let Some(status) = &status {
        let (label, fg, bg, border) = match status.trigger {
            WaitingTrigger::NoWillingPrice => (
                l.t("只研究·未设愿付价", "Research Only"),
                INK_SECONDARY,
                BG_WELL,
                BORDER_SUBTLE,
            ),
            WaitingTrigger::MissingQuote => (
                l.t("等待有效报价", "Awaiting Quote"),
                SKY_FG,
                SKY_BG,
                SKY_BORDER,
            ),
            WaitingTrigger::PausedNeedsReview { .. } => (
                l.t("待复查·已暂停", "Paused · Needs Review"),
                CORAL_FG,
                CORAL_BG,
                CORAL_BORDER,
            ),
            WaitingTrigger::Expired { .. } => {
                (l.t("计划已过期", "Expired"), GOLD_FG, GOLD_BG, GOLD_BORDER)
            }
            WaitingTrigger::Triggered { .. } => (
                l.t("触及愿付价", "Willing Price Reached"),
                EMERALD_FG,
                EMERALD_BG,
                EMERALD_BORDER,
            ),
            WaitingTrigger::AlertReached { .. } => (
                l.t("提醒已到", "Alert Price Reached"),
                GOLD_FG,
                GOLD_BG,
                GOLD_BORDER,
            ),
            WaitingTrigger::Waiting { .. } => {
                (l.t("耐心等待中", "Waiting"), SKY_FG, SKY_BG, SKY_BORDER)
            }
        };
        badge_pill(label, fg, bg, border)
    } else if err.is_some() {
        badge_pill(
            l.t("无法核验", "Unavailable"),
            CORAL_FG,
            CORAL_BG,
            CORAL_BORDER,
        )
    } else {
        badge_pill(
            l.t("暂未估价", "No Plan Yet"),
            INK_MUTED,
            BG_WELL,
            BORDER_SUBTLE,
        )
    };

    let ticker_for_toggle = ticker.clone();
    let hist_for_toggle = history.clone();

    box_view = box_view.child(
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
                            "P3 估价情形与本人愿付价",
                            "P3 Valuation Scenarios & Owner Willing Price",
                        ))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                    )
                    .child(trigger_badge),
            )
            .child(action_button(
                if is_open {
                    l.t("收起估价编辑", "Close Editor")
                } else {
                    l.t("编辑估价与计划", "Edit Valuation Plan")
                },
                !is_open,
                move || {
                    if editor.open.get_untracked() {
                        editor.open.set(false);
                    } else if !loading {
                        editor.seed_from_history(&ticker_for_toggle, hist_for_toggle.as_ref());
                        editor.open.set(true);
                    }
                },
            )),
    );

    if let Some(status) = status {
        box_view = box_view.child(render_plan_status(&status, l));
    }
    if let Some(error_msg) = err {
        box_view = box_view.child(
            text(error_msg)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(CORAL_FG)),
        );
    }

    let Some(hist) = history else {
        box_view = box_view.child(
            text(l.t(
                "尚未保存版本化估价与等候计划。允许只研究、暂不估价；点击上方「编辑估价与计划」记录保守/一般情形与本人愿付价。",
                "No versioned valuation plan yet. Researching without valuation is valid; click Edit Valuation Plan above to record scenarios and your own willing price.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
        return box_view;
    };

    let body = render_valuation_body(box_view, &hist, l);
    crate::views::valuation_diff_view::append_valuation_revision_diff(body, &hist, l)
}

fn render_plan_status(status: &EvaluatedPlanStatus, l: UiLang) -> View {
    let eligibility = if status.investment_eligible {
        badge_pill(
            l.t("具备模拟投入资格", "Paper eligible"),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        )
    } else {
        badge_pill(
            l.t("无模拟投入资格", "Paper ineligible"),
            INK_SECONDARY,
            BG_WELL,
            BORDER_SUBTLE,
        )
    };
    let freshness = match status.quote_fresh {
        Some(true) => l.t("报价有效", "Fresh quote"),
        Some(false) => l.t("报价过期或无效", "Stale or invalid quote"),
        None => l.t("无报价", "No quote"),
    };
    let price = status
        .quote_price
        .map_or_else(|| "—".to_owned(), |p| format!("${}", p.normalize()));
    let timestamp = crate::format::fmt_time_cn_for(status.quote_timestamp_ms, l);
    let linked = status
        .linked_judgment_version
        .map_or_else(|| "—".to_owned(), |v| format!("v{v}"));
    view()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(eligibility)
                .child(
                    text(status.validity_reason.message(l))
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_PRIMARY)),
                ),
        )
        .child(
            text(format!(
                "{freshness} · {price} · {timestamp} (UTC+8) · {} {linked}",
                l.t("关联判断", "Linked judgment")
            ))
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_SECONDARY)),
        )
}

fn render_scenario_editor_row(
    store: AppStore,
    zh_title: &'static str,
    en_title: &'static str,
    label: &'static str,
    oe_sig: Signal<String>,
    mult_sig: Signal<String>,
    source_sig: Signal<String>,
) -> View {
    view()
        .p(px(10.0))
        .rounded_md()
        .bg(rgb(BG_SURFACE))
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
                    text(move || store.lang.get().t(zh_title, en_title).to_owned())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                )
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let oe = oe_sig.get();
                    let mult = mult_sig.get();
                    let src = source_sig.get();
                    match preview_scenario(label, &oe, &mult, &src) {
                        Ok(Some(res)) => match res.calculation {
                            ScenarioCalculation::Computed { reference_price } => text(format!(
                                "{}: ${}",
                                l.t("参考价 (Decimal)", "Ref (Decimal)"),
                                reference_price.normalize()
                            ))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(EMERALD_FG))
                            .into_element(),
                            ScenarioCalculation::MissingInput { missing_fields } => text(format!(
                                "{}: {}",
                                l.t("缺关键数字，未填零", "Missing input (not zero-filled)"),
                                missing_fields.join(", ")
                            ))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(GOLD_FG))
                            .into_element(),
                        },
                        Ok(None) => text(l.t("留空（不记录此情形）", "Blank (skipped)"))
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_MUTED))
                            .into_element(),
                        Err(err) => text(err)
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(CORAL_FG))
                            .into_element(),
                    }
                })),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(
                    styled_input(
                        move || oe_sig.get(),
                        move || {
                            store
                                .lang
                                .get()
                                .t(
                                    "每股股东盈余 (例如 8.50)",
                                    "Owner Earnings / sh (e.g. 8.50)",
                                )
                                .to_owned()
                        },
                        true,
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .on_change(move |val: &str| oe_sig.set(val.to_owned())),
                )
                .child(
                    styled_input(
                        move || mult_sig.get(),
                        move || {
                            store
                                .lang
                                .get()
                                .t("合理倍数 (例如 15)", "Multiple (e.g. 15)")
                                .to_owned()
                        },
                        true,
                    )
                    .w(px(140.0))
                    .on_change(move |val: &str| mult_sig.set(val.to_owned())),
                ),
        )
        .child(
            styled_input(
                move || source_sig.get(),
                move || {
                    store
                        .lang
                        .get()
                        .t(
                            "假设来源（例如：10-K FY2025 严苛股东盈余 + 维护性 CapEx）",
                            "Assumptions source (e.g. 10-K FY2025 owner earnings)",
                        )
                        .to_owned()
                },
                false,
            )
            .w_full()
            .on_change(move |val: &str| source_sig.set(val.to_owned())),
        )
}

fn render_valuation_editor(store: AppStore, editor: ValuationEditorState) -> View {
    view()
        .p(px(12.0))
        .rounded_md()
        .bg(rgb(BG_WELL))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(text(move || {
            let l = store.lang.get();
            let ticker = editor.bound_ticker.get();
            match l {
                UiLang::Zh => format!(
                    "编辑 {} 估价情形与等候计划（纯 Decimal 确定性计算；本人愿付价绝不自动代填）",
                    ticker
                ),
                UiLang::En => format!(
                    "Edit {} valuation scenarios & waiting plan (pure Decimal; willing price is never auto-filled)",
                    ticker
                ),
            }
        })
        .font_family(FONT_UI)
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(INK_HERO)))
        .child(render_scenario_editor_row(
            store,
            "保守情形 (Conservative)",
            "Conservative Scenario",
            "conservative",
            editor.cons_oe,
            editor.cons_mult,
            editor.cons_source,
        ))
        .child(render_scenario_editor_row(
            store,
            "一般情形 (Base)",
            "Base Scenario",
            "base",
            editor.base_oe,
            editor.base_mult,
            editor.base_source,
        ))
        // Strictly separated Owner Willing Price & Waiting Plan block
        .child(
            view()
                .p(px(10.0))
                .rounded_md()
                .bg(rgb(BG_SURFACE))
                .border_1()
                .border_color(rgba(SKY_BORDER))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    text(move || {
                        store
                            .lang
                            .get()
                            .t(
                                "本人愿付价与等候计划（与上方参考价严格分离，留空表示暂只研究、不触发）",
                                "Owner Willing Price & Waiting Plan (strictly separate from reference scenarios; blank = research only)",
                            )
                            .to_owned()
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(SKY_FG)),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            styled_input(
                                move || editor.willing_price.get(),
                                move || {
                                    store
                                        .lang
                                        .get()
                                        .t(
                                            "本人愿付价 USD（可选，绝不自动填入）",
                                            "Owner willing price USD (optional, never auto-filled)",
                                        )
                                        .to_owned()
                                },
                                true,
                            )
                            .flex_1()
                            .min_w(px(0.0))
                            .on_change(move |val: &str| editor.willing_price.set(val.to_owned())),
                        )
                        .child(
                            styled_input(
                                move || editor.alert_price.get(),
                                move || {
                                    store
                                        .lang
                                        .get()
                                        .t("提醒价 USD（可选）", "Alert price USD (optional)")
                                        .to_owned()
                                },
                                true,
                            )
                            .w(px(180.0))
                            .on_change(move |val: &str| editor.alert_price.set(val.to_owned())),
                        ),
                )
                .child(
                    styled_input(
                        move || editor.waiting_reason.get(),
                        move || {
                            store
                                .lang
                                .get()
                                .t(
                                    "等待理由 / 暂不估价说明（可选）…",
                                    "Waiting reason / deferral note (optional)…",
                                )
                                .to_owned()
                        },
                        false,
                    )
                    .w_full()
                    .on_change(move |val: &str| editor.waiting_reason.set(val.to_owned())),
                ),
        )
        // Explicit owner re-confirmation control when the loaded plan is currently paused (`needs_review`).
        .child(dynamic(move || {
            if !editor.preserved_needs_review.get() {
                return view().into_element();
            }
            let l = store.lang.get();
            let clearing = editor.clear_pause_confirmed.get();
            view()
                .p(px(10.0))
                .rounded_md()
                .bg(rgba(if clearing { EMERALD_BG } else { CORAL_BG }))
                .border_1()
                .border_color(rgba(if clearing { EMERALD_BORDER } else { CORAL_BORDER }))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(if clearing {
                        l.t(
                            "保存新版本时将解除「待复查暂停」并重新生效。",
                            "Saving this version will clear the review pause and re-activate the plan.",
                        )
                    } else {
                        l.t(
                            "当前计划因理解或经营变化处于暂停状态；普通编辑默认保持暂停，需本人显式复查解除。",
                            "Plan is paused for review. Ordinary edits keep it paused until you explicitly confirm re-activation.",
                        )
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(if clearing { EMERALD_FG } else { CORAL_FG })),
                )
                .child(action_button(
                    if clearing {
                        l.t("恢复保持暂停", "Keep Paused")
                    } else {
                        l.t("已复查假设·保存时解除暂停", "Reviewed · Clear Pause on Save")
                    },
                    !clearing,
                    move || {
                        editor
                            .clear_pause_confirmed
                            .set(!editor.clear_pause_confirmed.get_untracked());
                    },
                ))
                .into_element()
        }))
        // Inline validation / version-conflict error banner
        .child(dynamic(move || {
            if let Some(err) = editor.form_error.get() {
                text(err)
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(CORAL_FG))
                    .into_element()
            } else {
                view().into_element()
            }
        }))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(action_button(
                    move || {
                        let l = store.lang.get();
                        if editor.submitting.get() {
                            l.t("保存中…", "Saving…").to_owned()
                        } else {
                            l.t("保存估价版本", "Save New Version").to_owned()
                        }
                    },
                    true,
                    move || submit_valuation_plan(store, editor),
                ))
                .child(action_button(
                    move || store.lang.get().t("取消", "Cancel").to_owned(),
                    false,
                    move || {
                        editor.open.set(false);
                        editor.form_error.set(None);
                    },
                )),
        )
}

fn render_valuation_body(mut card: View, hist: &CompanyValuationHistory, l: UiLang) -> View {
    let Some(latest) = hist.versions.last() else {
        return card;
    };

    let willing_copy = match latest.waiting_plan.willing_price {
        Some(p) => format!("${}", p.normalize()),
        None => l.t("未填写", "Not set (never auto-filled)").to_owned(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use m3_core::store::WorkspacePaths;
    use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
    use nsh_core::{ApproxTextEngine, Core, Op};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_workspace(name: &str) -> (PathBuf, WorkspacePaths) {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3_nsh_p3_editor_{name}_{}_{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("workbench")).expect("create workbench");
        let paths = WorkspacePaths::from_root(root.clone());
        (root, paths)
    }

    fn run_in_core(f: impl FnOnce() + 'static) {
        let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
        let slot = RefCell::new(Some(f));
        core.apply(Op::Rust(RustOp {
            call: 1,
            run: RustCall::Op(Box::new(move |_| {
                if let Some(cb) = slot.borrow_mut().take() {
                    create_root(cb);
                }
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }))
        .expect("apply test op");
    }

    #[test]
    fn valuation_preview_parses_decimal_and_rejects_missing_or_invalid_without_zero_fill() {
        // Valid positive Decimal computation
        let computed = preview_scenario("conservative", "8.50", "15", "10-K FY2025")
            .expect("valid scenario")
            .expect("present scenario");
        assert_eq!(
            computed.calculation,
            ScenarioCalculation::Computed {
                reference_price: Decimal::new(1275, 1),
            }
        );

        // Missing multiple yields MissingInput, never zero-filled
        let missing = preview_scenario("base", "10.0", "", "10-K FY2025")
            .expect("missing input scenario")
            .expect("present scenario");
        assert_eq!(
            missing.calculation,
            ScenarioCalculation::MissingInput {
                missing_fields: vec!["multiple".to_owned()],
            }
        );

        // Non-positive or non-numeric inputs are rejected
        assert!(preview_scenario("conservative", "0", "15", "bad").is_err());
        assert!(preview_scenario("conservative", "-5", "15", "bad").is_err());
        assert!(preview_scenario("conservative", "abc", "15", "bad").is_err());
    }

    #[test]
    fn valuation_editor_never_autofills_willing_price_and_preserves_immutable_versions() {
        let (root, paths) = temp_workspace("immutable_versions");
        let paths_clone = paths.clone();

        run_in_core(move || {
            let editor = ValuationEditorState::new("AAPL");
            editor.cons_oe.set("6.00".to_owned());
            editor.cons_mult.set("15".to_owned());
            editor.cons_source.set("10-K FY2025".to_owned());
            editor.base_oe.set("7.00".to_owned());
            editor.base_mult.set("20".to_owned());
            editor.base_source.set("10-K FY2025 base".to_owned());
            // Deliberately leave willing_price blank!
            editor
                .waiting_reason
                .set("Wait for better margin of safety".to_owned());

            let req_v1 = editor.build_save_request("AAPL", None).expect("build v1");
            assert_eq!(req_v1.expected_version, 0);
            assert_eq!(req_v1.waiting_plan.willing_price, None);
            assert_eq!(req_v1.waiting_plan.linked_judgment_version, None);
            let v1 = valuation_plan::save_valuation_plan(&paths_clone, &req_v1).expect("save v1");
            assert_eq!(v1.version, 1);
            assert_eq!(v1.waiting_plan.willing_price, None);

            // Stale snapshotted expected_version (0) is rejected as version conflict!
            let stale_req = editor
                .build_save_request("AAPL", None)
                .expect("build stale req");
            assert!(valuation_plan::save_valuation_plan(&paths_clone, &stale_req).is_err());

            // Re-seeding from persisted v1 updates expected_version=1 and MUST STILL leave
            // willing_price empty (never auto-filled from $90 conservative or $140 base!).
            let hist_v1 = valuation_plan::load_valuation_history(&paths_clone, "AAPL")
                .expect("load v1")
                .expect("hist exists");
            editor.seed_from_history("AAPL", Some(&hist_v1));
            assert_eq!(editor.expected_version.get_untracked(), 1);
            assert!(editor.willing_price.get_untracked().is_empty());

            // Appending v2 with explicit owner willing price preserves v1 verbatim.
            editor.willing_price.set("85".to_owned());
            editor.alert_price.set("95".to_owned());
            let req_v2 = editor.build_save_request("AAPL", None).expect("build v2");
            assert_eq!(req_v2.expected_version, 1);
            let v2 = valuation_plan::save_valuation_plan(&paths_clone, &req_v2).expect("save v2");
            assert_eq!(v2.version, 2);
            assert_eq!(v2.waiting_plan.willing_price, Some(Decimal::from(85)));
            assert_eq!(v2.waiting_plan.alert_price, Some(Decimal::from(95)));

            let hist_v2 = valuation_plan::load_valuation_history(&paths_clone, "AAPL")
                .expect("load v2")
                .expect("hist exists");
            assert_eq!(hist_v2.versions.len(), 2);
            assert_eq!(hist_v2.versions[0].waiting_plan.willing_price, None);
            assert_eq!(
                hist_v2.versions[1].waiting_plan.willing_price,
                Some(Decimal::from(85))
            );
        });

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn valuation_editor_resets_and_blocks_cross_ticker_writes() {
        run_in_core(move || {
            let editor = ValuationEditorState::new("COST");
            editor.open.set(true);
            editor.willing_price.set("600".to_owned());
            editor.cons_oe.set("18".to_owned());

            // Cross-ticker request is rejected.
            assert!(editor.build_save_request("MSFT", None).is_err());

            // Switching ticker resets all local signals and collapses editor.
            editor.sync_ticker_if_changed("MSFT");
            assert_eq!(editor.bound_ticker.get_untracked(), "MSFT");
            assert_eq!(editor.expected_version.get_untracked(), 0);
            assert!(!editor.open.get_untracked());
            assert!(editor.willing_price.get_untracked().is_empty());
            assert!(editor.cons_oe.get_untracked().is_empty());
            assert_eq!(editor.preserved_expires_at_ms.get_untracked(), None);
            assert!(!editor.preserved_needs_review.get_untracked());
        });
    }

    #[test]
    fn valuation_editor_preserves_paused_and_expiration_guards_across_edits() {
        let (root, paths) = temp_workspace("preserve_guards");
        let paths_clone = paths.clone();

        run_in_core(move || {
            let v1_req = SaveValuationPlanRequest {
                ticker: "MSFT".to_owned(),
                expected_version: 0,
                scenarios: vec![
                    ValuationScenarioInput {
                        label: "conservative".to_owned(),
                        per_share_owner_earnings: Some(Decimal::from(12)),
                        multiple: Some(Decimal::from(20)),
                        assumptions_source: "10-K".to_owned(),
                        maintenance_capex_note: Some("Excludes AI datacenter expansion".to_owned()),
                    },
                    ValuationScenarioInput {
                        label: "stress".to_owned(),
                        per_share_owner_earnings: Some(Decimal::from(9)),
                        multiple: Some(Decimal::from(14)),
                        assumptions_source: "Downside stress test".to_owned(),
                        maintenance_capex_note: Some("Recession CapEx floor".to_owned()),
                    },
                ],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(220)),
                    alert_price: None,
                    waiting_reason: "Original thesis".to_owned(),
                    expires_at_ms: Some(1_900_000_000_000),
                    linked_judgment_version: None,
                    evidence_snapshot_id: None,
                    needs_review: true,
                },
                formula_description: None,
            };
            valuation_plan::save_valuation_plan(&paths_clone, &v1_req).expect("save v1");
            let hist_v1 = valuation_plan::load_valuation_history(&paths_clone, "MSFT")
                .expect("load v1")
                .expect("hist exists");

            // Open editor for MSFT, update only waiting_reason, and save v2.
            let editor = ValuationEditorState::new("MSFT");
            editor.seed_from_history("MSFT", Some(&hist_v1));
            editor
                .waiting_reason
                .set("Added note while still pending operating review".to_owned());
            let v2_req = editor
                .build_save_request("MSFT", None)
                .expect("build v2 req");
            let v2 = valuation_plan::save_valuation_plan(&paths_clone, &v2_req).expect("save v2");
            assert_eq!(v2.version, 2);
            assert!(v2.waiting_plan.needs_review);
            assert_eq!(v2.waiting_plan.expires_at_ms, Some(1_900_000_000_000));
            assert_eq!(v2.scenarios.len(), 2);
            assert_eq!(
                v2.scenarios[0].input.maintenance_capex_note.as_deref(),
                Some("Excludes AI datacenter expansion")
            );
            assert_eq!(v2.scenarios[1].input.label, "stress");
            assert_eq!(
                v2.scenarios[1].input.maintenance_capex_note.as_deref(),
                Some("Recession CapEx floor")
            );

            // Explicit owner re-confirmation clears `needs_review` on v3!
            let hist_v2 = valuation_plan::load_valuation_history(&paths_clone, "MSFT")
                .expect("load v2")
                .expect("hist v2 exists");
            editor.seed_from_history("MSFT", Some(&hist_v2));
            assert!(!editor.clear_pause_confirmed.get_untracked());
            editor.clear_pause_confirmed.set(true);
            let v3_req = editor
                .build_save_request("MSFT", None)
                .expect("build v3 req");
            let v3 = valuation_plan::save_valuation_plan(&paths_clone, &v3_req).expect("save v3");
            assert_eq!(v3.version, 3);
            assert!(!v3.waiting_plan.needs_review);
        });

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn desktop_only_auto_links_owner_eligible_judgments() {
        use m3_core::understanding::{
            ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
            UnderstandingLevel,
        };
        let (root, paths) = temp_workspace("eligible_auto_link");

        // Confirmed Understood + No is NOT owner-eligible -> returns None (allows research-only save).
        let rec_no = understanding::confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::No,
                notes: SixQuestionNotes::default(),
                change_summary: "not willing".to_owned(),
                evidence_snapshot_id: None,
            },
        )
        .expect("confirm no");
        assert_eq!(eligible_linked_judgment_version(Some(&rec_no)), None);

        // Confirmed Understood + Yes IS owner-eligible -> auto-links v2.
        let rec_yes = understanding::confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 1,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes::default(),
                change_summary: "eligible".to_owned(),
                evidence_snapshot_id: None,
            },
        )
        .expect("confirm yes");
        assert_eq!(eligible_linked_judgment_version(Some(&rec_yes)), Some(2));

        run_in_core(move || {
            let m2 = M2Store::new();
            m2.understanding_record.set(Some(rec_yes));
            let editor = ValuationEditorState::new("COST");
            editor.alert_price.set("42".into());
            let save = || {
                let req = editor.build_save_request("COST", Some(2)).expect("request");
                valuation_plan::save_valuation_plan(&paths, &req).expect("save");
                valuation_plan::load_valuation_history(&paths, "COST")
                    .expect("load")
                    .expect("history")
            };
            let v1 = save();
            let missing = company_plan_status(m2, &v1).expect("missing");
            assert_eq!(missing.trigger, WaitingTrigger::MissingQuote);
            m2.valuation_quote
                .set(valuation_plan::PlanQuote::Current(Decimal::from(39)));
            let reminder = company_plan_status(m2, &v1).expect("reminder");
            assert!(matches!(
                reminder.trigger,
                WaitingTrigger::AlertReached { .. }
            ));
            assert!(!reminder.investment_eligible);
            editor.seed_from_history("COST", Some(&v1));
            editor.willing_price.set("40".into());
            let v2 = save();
            let hit = company_plan_status(m2, &v2).expect("hit");
            assert_eq!(hit.plan_version, 2);
            assert!(hit.investment_eligible);
            let revoked = understanding::revoke_understanding(
                &paths,
                "COST",
                2,
                JudgmentOrigin::HumanDirect,
                "review",
            )
            .expect("revoke");
            m2.understanding_record.set(Some(revoked));
            // Even a still-loaded v2 must stop qualifying before the pause version reloads.
            let paused = company_plan_status(m2, &v2).expect("paused");
            assert!(matches!(
                paused.trigger,
                WaitingTrigger::PausedNeedsReview { .. }
            ));
            assert!(!paused.investment_eligible);
        });

        let _ = std::fs::remove_dir_all(&root);
    }
}

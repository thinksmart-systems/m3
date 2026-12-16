//! P2 Versioned Owner Understanding & Human Sign-Off card inside Company (`company.rs`).
//!
//! Displays the active company's independent `UnderstandingLevel` and `OwnershipWillingness`,
//! `is_owner_eligible` status, six-question business notes, `resume_next_question`, and
//! immutable version/draft history counts — plus an inline collapsible Draft / Confirm / Revoke
//! editor strictly bound to the active company ticker and snapshotted `expected_version`.

use crate::components::{
    action_button, badge_pill, obsidian_card, seg_group, seg_tab, styled_input,
};
use crate::stores::async_bridge::run_blocking_result;
use crate::stores::{AppStore, WorkspaceTab};
use crate::theme::*;
use crate::views::understanding_evidence_view as ev_view;
use crate::views::valuation_panel::valuation_panel;
use m3_core::i18n::UiLang;
use m3_core::understanding::{
    self, CompanyUnderstandingRecord, ConfirmUnderstandingRequest, DraftUnderstandingRequest,
    JudgmentOrigin, JudgmentStatus, OwnershipWillingness, SixQuestionNotes, UnderstandingLevel,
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

/// Local reactive state for the inline P2 Understanding Draft / Confirm / Revoke editor.
///
/// Strictly bound to `(bound_ticker, expected_version)` and automatically reset whenever
/// `selected_ticker` changes so switching companies never leaks Company A's draft into Company B.
#[derive(Clone, Copy)]
pub(crate) struct UnderstandingEditorState {
    pub(crate) open: Signal<bool>,
    pub(crate) bound_ticker: Signal<String>,
    pub(crate) expected_version: Signal<u64>,
    pub(crate) understanding: Signal<UnderstandingLevel>,
    pub(crate) willing_to_own: Signal<OwnershipWillingness>,
    pub(crate) how_it_makes_money: Signal<String>,
    pub(crate) why_customers_stay: Signal<String>,
    pub(crate) why_competitors_cant_replace: Signal<String>,
    pub(crate) where_cash_goes: Signal<String>,
    pub(crate) management_trust: Signal<String>,
    pub(crate) falsification_facts: Signal<String>,
    pub(crate) missing_knowledge: Signal<String>,
    pub(crate) rejection_reason: Signal<String>,
    pub(crate) next_question: Signal<String>,
    pub(crate) review_at_hint: Signal<String>,
    pub(crate) confirm_armed: Signal<bool>,
    pub(crate) revoke_armed: Signal<bool>,
    pub(crate) revoke_reason: Signal<String>,
    pub(crate) submitting: Signal<bool>,
    pub(crate) form_error: Signal<Option<String>>,
}

impl UnderstandingEditorState {
    pub(crate) fn new(initial_ticker: &str) -> Self {
        Self {
            open: signal(false),
            bound_ticker: signal(initial_ticker.trim().to_ascii_uppercase()),
            expected_version: signal(0),
            understanding: signal(UnderstandingLevel::Unknown),
            willing_to_own: signal(OwnershipWillingness::Undecided),
            how_it_makes_money: signal(String::new()),
            why_customers_stay: signal(String::new()),
            why_competitors_cant_replace: signal(String::new()),
            where_cash_goes: signal(String::new()),
            management_trust: signal(String::new()),
            falsification_facts: signal(String::new()),
            missing_knowledge: signal(String::new()),
            rejection_reason: signal(String::new()),
            next_question: signal(String::new()),
            review_at_hint: signal(String::new()),
            confirm_armed: signal(false),
            revoke_armed: signal(false),
            revoke_reason: signal(String::new()),
            submitting: signal(false),
            form_error: signal(None),
        }
    }

    fn clear_text_fields(self) {
        self.understanding.set(UnderstandingLevel::Unknown);
        self.willing_to_own.set(OwnershipWillingness::Undecided);
        for sig in [
            self.how_it_makes_money,
            self.why_customers_stay,
            self.why_competitors_cant_replace,
            self.where_cash_goes,
            self.management_trust,
            self.falsification_facts,
            self.missing_knowledge,
            self.rejection_reason,
            self.next_question,
            self.review_at_hint,
            self.revoke_reason,
        ] {
            sig.set(String::new());
        }
    }

    /// Resets all local editor signals whenever the active ticker changes.
    fn sync_ticker_if_changed(self, ticker: &str) {
        let canonical = ticker.trim().to_ascii_uppercase();
        if self.bound_ticker.get_untracked() != canonical {
            self.bound_ticker.set(canonical);
            self.expected_version.set(0);
            self.open.set(false);
            self.confirm_armed.set(false);
            self.revoke_armed.set(false);
            self.submitting.set(false);
            self.form_error.set(None);
            self.clear_text_fields();
        }
    }

    /// Seeds the editor from the active company's latest draft (if present) or latest recorded
    /// judgment version, binding explicitly to `(ticker, current_version)`.
    fn seed_from_record(self, ticker: &str, record: Option<&CompanyUnderstandingRecord>) {
        self.bound_ticker.set(ticker.trim().to_ascii_uppercase());
        self.expected_version
            .set(record.map_or(0, |r| r.current_version));
        self.confirm_armed.set(false);
        self.revoke_armed.set(false);
        self.form_error.set(None);
        self.clear_text_fields();

        if let Some(ver) =
            record.and_then(|rec| rec.active_draft.as_ref().or_else(|| rec.history.last()))
        {
            self.understanding.set(ver.understanding);
            self.willing_to_own.set(ver.willing_to_own);
            self.how_it_makes_money
                .set(ver.notes.how_it_makes_money.clone());
            self.why_customers_stay
                .set(ver.notes.why_customers_stay.clone());
            self.why_competitors_cant_replace
                .set(ver.notes.why_competitors_cant_replace.clone());
            self.where_cash_goes.set(ver.notes.where_cash_goes.clone());
            self.management_trust
                .set(ver.notes.management_trust.clone());
            self.falsification_facts
                .set(ver.notes.falsification_facts.join(" / "));
            self.missing_knowledge
                .set(ver.notes.missing_knowledge.clone().unwrap_or_default());
            self.rejection_reason
                .set(ver.notes.rejection_reason.clone().unwrap_or_default());
            self.next_question
                .set(ver.notes.next_question.clone().unwrap_or_default());
            self.review_at_hint
                .set(ver.notes.review_at_hint.clone().unwrap_or_default());
        }
    }

    fn build_notes(self) -> SixQuestionNotes {
        SixQuestionNotes {
            how_it_makes_money: self.how_it_makes_money.get_untracked().trim().to_owned(),
            why_customers_stay: self.why_customers_stay.get_untracked().trim().to_owned(),
            why_competitors_cant_replace: self
                .why_competitors_cant_replace
                .get_untracked()
                .trim()
                .to_owned(),
            where_cash_goes: self.where_cash_goes.get_untracked().trim().to_owned(),
            management_trust: self.management_trust.get_untracked().trim().to_owned(),
            falsification_facts: parse_falsification_facts(
                &self.falsification_facts.get_untracked(),
            ),
            missing_knowledge: optional_trimmed(&self.missing_knowledge.get_untracked()),
            rejection_reason: optional_trimmed(&self.rejection_reason.get_untracked()),
            next_question: optional_trimmed(&self.next_question.get_untracked()),
            review_at_hint: optional_trimmed(&self.review_at_hint.get_untracked()),
        }
    }

    fn verify_bound_ticker(self, active_ticker: &str) -> Result<String, String> {
        let canonical = active_ticker.trim().to_ascii_uppercase();
        if canonical.is_empty() {
            return Err("No active company selected".to_owned());
        }
        let bound = self.bound_ticker.get_untracked();
        if bound != canonical {
            return Err(format!(
                "Editor ticker mismatch (bound {bound}, active {canonical}); reopen editor for {canonical}"
            ));
        }
        Ok(canonical)
    }

    fn build_draft_request(self, active_ticker: &str) -> Result<DraftUnderstandingRequest, String> {
        let ticker = self.verify_bound_ticker(active_ticker)?;
        Ok(DraftUnderstandingRequest {
            ticker,
            expected_version: self.expected_version.get_untracked(),
            origin: JudgmentOrigin::HumanDirect,
            understanding: self.understanding.get_untracked(),
            willing_to_own: self.willing_to_own.get_untracked(),
            notes: self.build_notes(),
            change_summary: String::new(),
        })
    }

    fn build_confirm_request(
        self,
        active_ticker: &str,
    ) -> Result<ConfirmUnderstandingRequest, String> {
        let ticker = self.verify_bound_ticker(active_ticker)?;
        if !self.confirm_armed.get_untracked() {
            return Err(
                "Human sign-off requires explicit two-step confirmation before submitting"
                    .to_owned(),
            );
        }
        Ok(ConfirmUnderstandingRequest {
            ticker,
            expected_version: self.expected_version.get_untracked(),
            origin: JudgmentOrigin::HumanDirect,
            understanding: self.understanding.get_untracked(),
            willing_to_own: self.willing_to_own.get_untracked(),
            notes: self.build_notes(),
            change_summary: String::new(),
            evidence_snapshot_id: None,
        })
    }

    fn build_revoke_params(self, active_ticker: &str) -> Result<(String, u64, String), String> {
        let ticker = self.verify_bound_ticker(active_ticker)?;
        let reason = self.revoke_reason.get_untracked().trim().to_owned();
        if reason.is_empty() {
            return Err("Revoking confirmation requires an explicit reason".to_owned());
        }
        Ok((ticker, self.expected_version.get_untracked(), reason))
    }
}

fn optional_trimmed(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn parse_falsification_facts(raw: &str) -> Vec<String> {
    raw.split(['\n', ';', '；'])
        .flat_map(|chunk| chunk.split(" / "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn finish_understanding_write(
    store: AppStore,
    editor: UnderstandingEditorState,
    saved_root: &std::path::Path,
    ticker_reload: &str,
    res: Result<CompanyUnderstandingRecord, String>,
    success_msg: impl FnOnce(&CompanyUnderstandingRecord) -> String,
) {
    // Guard against both workspace switches and disposed editor signals so a stale write
    // completion never panics or reloads old-workspace data into a newly active workspace.
    let current_paths = untracked(|| store.paths.try_get()).filter(|p| p.repo_root == saved_root);
    let still_bound = current_paths.is_some()
        && untracked(|| editor.bound_ticker.try_get()).as_deref() == Some(ticker_reload);
    if still_bound {
        editor.submitting.set(false);
        editor.confirm_armed.set(false);
        editor.revoke_armed.set(false);
    }
    match res {
        Ok(updated) => {
            if still_bound {
                editor.form_error.set(None);
                editor.revoke_reason.set(String::new());
                editor.open.set(false);
            }
            if let Some(paths) = current_paths
                && untracked(|| store.selected_ticker.try_get())
                    .is_some_and(|ticker| ticker.trim().eq_ignore_ascii_case(ticker_reload))
            {
                store.m2.load_company_m2_state(paths.clone(), ticker_reload);
                store.m2.refresh_today_review_guarded(
                    paths,
                    store.universe_syncing.get_untracked(),
                    store.inbox_catching_up.get_untracked(),
                );
            }
            store.set_info_notice(success_msg(&updated));
        }
        Err(err) => {
            if still_bound {
                editor.form_error.set(Some(err.clone()));
            }
            store.set_error_notice(err);
        }
    }
}

fn submit_understanding_draft(store: AppStore, editor: UnderstandingEditorState) {
    if editor.submitting.get_untracked() {
        return;
    }
    let active_ticker = store
        .selected_ticker
        .get_untracked()
        .trim()
        .to_ascii_uppercase();
    let req = match editor.build_draft_request(&active_ticker) {
        Ok(r) => r,
        Err(err) => {
            editor.form_error.set(Some(err.clone()));
            store.set_error_notice(err);
            return;
        }
    };
    editor.submitting.set(true);
    editor.form_error.set(None);
    editor.confirm_armed.set(false);
    let paths = store.paths.get_untracked();
    let saved_root = paths.repo_root.clone();
    let l = store.lang.get_untracked();
    run_blocking_result(
        move || {
            understanding::save_understanding_draft_replacing(&paths, &req)
                .map_err(|e| format!("{e:#}"))
        },
        move |res| {
            finish_understanding_write(
                store,
                editor,
                &saved_root,
                &active_ticker,
                res,
                |updated| match l {
                    UiLang::Zh => format!(
                        "已保存 {} 未确认草稿 v{}（需本人确认才具备投资资格）",
                        updated.ticker, updated.current_version
                    ),
                    UiLang::En => format!(
                        "Saved {} unconfirmed draft v{} (requires human sign-off for eligibility)",
                        updated.ticker, updated.current_version
                    ),
                },
            );
        },
    );
}

pub(crate) fn submit_understanding_confirm(store: AppStore, editor: UnderstandingEditorState) {
    if editor.submitting.get_untracked() {
        return;
    }
    let active_ticker = store
        .selected_ticker
        .get_untracked()
        .trim()
        .to_ascii_uppercase();
    let req = match editor.build_confirm_request(&active_ticker) {
        Ok(r) => r,
        Err(err) => {
            editor.form_error.set(Some(err.clone()));
            store.set_error_notice(err);
            return;
        }
    };
    editor.submitting.set(true);
    editor.form_error.set(None);
    let (paths, ws_epoch, l) = (
        store.paths.get_untracked(),
        store.m2.current_workspace_epoch(),
        store.lang.get_untracked(),
    );
    let saved_root = paths.repo_root.clone();
    let viewed = ev_view::viewed_excerpts_for_signoff(store, &req.ticker);
    run_blocking_result(
        move || ev_view::confirm_with_viewed_excerpts(&paths, &req, &viewed),
        move |res| {
            crate::views::today_review_panel::complete_revision_on_confirm(
                store,
                &saved_root,
                ws_epoch,
                &res,
            );
            finish_understanding_write(
                store,
                editor,
                &saved_root,
                &active_ticker,
                res,
                |u| match l {
                    UiLang::Zh => format!(
                        "已由本人签字确认 {} 理解版本 v{}",
                        u.ticker, u.current_version
                    ),
                    UiLang::En => format!(
                        "Human sign-off recorded for {} understanding v{}",
                        u.ticker, u.current_version
                    ),
                },
            );
        },
    );
}

pub(crate) fn submit_understanding_revoke(store: AppStore, editor: UnderstandingEditorState) {
    if editor.submitting.get_untracked() {
        return;
    }
    let active_ticker = store
        .selected_ticker
        .get_untracked()
        .trim()
        .to_ascii_uppercase();
    let (ticker, expected, reason) = match editor.build_revoke_params(&active_ticker) {
        Ok(p) => p,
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
    let ticker_reload = ticker.clone();
    let l = store.lang.get_untracked();
    run_blocking_result(
        move || {
            understanding::revoke_understanding(
                &paths,
                &ticker,
                expected,
                JudgmentOrigin::HumanDirect,
                &reason,
            )
            .map_err(|e| format!("{e:#}"))
        },
        move |res| {
            finish_understanding_write(
                store,
                editor,
                &saved_root,
                &ticker_reload,
                res,
                |updated| match l {
                    UiLang::Zh => format!(
                        "已撤回 {} 理解确认（v{}，历史完整保留）",
                        updated.ticker, updated.current_version
                    ),
                    UiLang::En => format!(
                        "Revoked {} understanding sign-off (v{}, history preserved)",
                        updated.ticker, updated.current_version
                    ),
                },
            );
        },
    );
}

/// Renders the P2 Owner Understanding & Human Sign-Off card for the active company.
pub fn understanding_panel(store: AppStore) -> View {
    let initial_ticker = store
        .selected_ticker
        .get_untracked()
        .trim()
        .to_ascii_uppercase();
    let editor = UnderstandingEditorState::new(&initial_ticker);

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
            render_understanding_summary(store, editor).into_element()
        }))
        .child(dynamic(move || {
            if editor.open.get() {
                render_understanding_editor(store, editor).into_element()
            } else {
                view().into_element()
            }
        }))
}

fn render_understanding_summary(store: AppStore, editor: UnderstandingEditorState) -> View {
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
    let is_open = editor.open.get();

    let mut box_view = view().flex().flex_col().gap(px(10.0));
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

    let ticker_for_toggle = ticker.clone();
    let rec_for_toggle = record.clone();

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
            .child(
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(action_button(
                        if is_open {
                            l.t("收起编辑", "Close Editor")
                        } else {
                            l.t("记录 / 确认理解", "Edit / Confirm")
                        },
                        !is_open,
                        move || {
                            if editor.open.get_untracked() {
                                editor.open.set(false);
                                editor.confirm_armed.set(false);
                                editor.revoke_armed.set(false);
                            } else if !loading {
                                editor
                                    .seed_from_record(&ticker_for_toggle, rec_for_toggle.as_ref());
                                editor.open.set(true);
                            }
                        },
                    ))
                    .child(action_button(
                        l.t("比较行业", "Compare Industry"),
                        false,
                        move || store.open_tab(WorkspaceTab::Industry),
                    )),
            ),
    );

    if let Some(error_msg) = err {
        box_view = box_view.child(
            text(error_msg)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(CORAL_FG)),
        );
    }

    let Some(rec) = record else {
        return box_view.child(
            text(l.t(
                "尚未保存版本化理解记录。点击上方「记录 / 确认理解」保存六问草稿或由本人签字确认；未经本人确认不具备投资资格。",
                "No versioned understanding record yet. Click Edit / Confirm above to record six-question notes or sign off directly; unconfirmed drafts never confer eligibility.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
    };

    render_understanding_body(box_view, &rec, l)
}

fn render_understanding_editor(store: AppStore, editor: UnderstandingEditorState) -> View {
    let fields: [(&str, &str, &str, &str, Signal<String>); 10] = [
        (
            "1. 怎么赚钱",
            "1. How it makes money",
            "用大白话写清核心产品、定价与收入驱动…",
            "Plain-language revenue & pricing model…",
            editor.how_it_makes_money,
        ),
        (
            "2. 客户为何留下",
            "2. Why customers stay",
            "转换成本、习惯、生态或合同黏性…",
            "Switching costs, habit, or workflow lock-in…",
            editor.why_customers_stay,
        ),
        (
            "3. 对手为何难替代",
            "3. Why competitors can't replace",
            "护城河来源与反例检验…",
            "Durable moat & counter-examples…",
            editor.why_competitors_cant_replace,
        ),
        (
            "4. 钱最后去哪了",
            "4. Where cash goes",
            "再投资、资本开支、SBC、回购与分红…",
            "Reinvestment, CapEx, SBC, buybacks, dividends…",
            editor.where_cash_goes,
        ),
        (
            "5. 管理层可信度",
            "5. Management trust",
            "历史资本配置与诚实度证据…",
            "Capital allocation track record & candor…",
            editor.management_trust,
        ),
        (
            "6. 证伪条件（用 / 或 ; 分隔）",
            "6. Falsification facts (separate with / or ;)",
            "例如：毛利率连续两季低于 60% / 核心客户流失",
            "e.g. Gross margin < 60% for 2Q / Core churn spikes",
            editor.falsification_facts,
        ),
        (
            "上次未解疑点 / 下一问",
            "Next open question",
            "下次复查最先核验的一个问题…",
            "Next question to verify on follow-up…",
            editor.next_question,
        ),
        (
            "尚缺知识/证据（可选）",
            "Missing knowledge (optional)",
            "还没看懂或缺少的一手资料…",
            "What primary evidence is still missing…",
            editor.missing_knowledge,
        ),
        (
            "否决/不愿拥有理由（可选）",
            "Rejection reason (optional)",
            "若选择「不愿拥有」，记录原因永久留档…",
            "Why you choose not to own it (kept in history)…",
            editor.rejection_reason,
        ),
        (
            "复查时点（可选）",
            "Review timing hint (optional)",
            "例如：2026-Q3 10-Q 披露后",
            "e.g. After 2026-Q3 10-Q filing",
            editor.review_at_hint,
        ),
    ];

    let mut form = view()
        .p(px(12.0))
        .rounded_md()
        .bg(rgb(BG_WELL))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(render_understanding_axes_selector(store, editor));

    // Mount all text inputs directly (outside per-keystroke dynamic) so IME & focus stay intact.
    for (zh_lbl, en_lbl, zh_ph, en_ph, sig) in fields {
        form = form.child(
            view()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(move || store.lang.get().t(zh_lbl, en_lbl).to_owned())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_SECONDARY)),
                )
                .child(
                    styled_input(
                        move || sig.get(),
                        move || store.lang.get().t(zh_ph, en_ph).to_owned(),
                        false,
                    )
                    .w_full()
                    .on_change(move |val: &str| {
                        sig.set(val.to_owned());
                        editor.confirm_armed.set(false);
                    }),
                ),
        );
    }

    form.child(dynamic(move || match editor.form_error.get() {
        Some(err) => text(err)
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(CORAL_FG))
            .into_element(),
        None => view().into_element(),
    }))
    .child(render_understanding_actions(store, editor))
    .child(render_revoke_drawer(store, editor))
}

fn render_understanding_axes_selector(store: AppStore, editor: UnderstandingEditorState) -> View {
    view().child(dynamic(move || {
        let l = store.lang.get();
        let u = editor.understanding.get();
        let w = editor.willing_to_own.get();
        let ticker = editor.bound_ticker.get();
        let ver = editor.expected_version.get();
        view()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                text(match l {
                    UiLang::Zh => format!(
                        "正在编辑 {} 理解记录（基线 v{} · 允许「看懂了，但不愿意拥有」）",
                        ticker, ver
                    ),
                    UiLang::En => format!(
                        "Editing {} understanding (base v{} · Understood + Not Willing is valid)",
                        ticker, ver
                    ),
                })
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(INK_HERO)),
            )
            .child(
                view()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                text(l.t("理解程度", "Understanding"))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            )
                            .child(
                                seg_group()
                                    .child(seg_tab(
                                        l.t("未研究", "Unknown"),
                                        u == UnderstandingLevel::Unknown,
                                        None,
                                        false,
                                        move || {
                                            editor.understanding.set(UnderstandingLevel::Unknown);
                                            editor.confirm_armed.set(false);
                                        },
                                    ))
                                    .child(seg_tab(
                                        l.t("尚未看懂", "Not Yet"),
                                        u == UnderstandingLevel::NotYet,
                                        Some((GOLD_FG, GOLD_BG)),
                                        false,
                                        move || {
                                            editor.understanding.set(UnderstandingLevel::NotYet);
                                            editor.confirm_armed.set(false);
                                        },
                                    ))
                                    .child(seg_tab(
                                        l.t("已看懂", "Understood"),
                                        u == UnderstandingLevel::Understood,
                                        Some((EMERALD_FG, EMERALD_BG)),
                                        false,
                                        move || {
                                            editor
                                                .understanding
                                                .set(UnderstandingLevel::Understood);
                                            editor.confirm_armed.set(false);
                                        },
                                    )),
                            ),
                    )
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                text(l.t("长期拥有意愿", "Willing to Own"))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            )
                            .child(
                                seg_group()
                                    .child(seg_tab(
                                        l.t("未决定", "Undecided"),
                                        w == OwnershipWillingness::Undecided,
                                        None,
                                        false,
                                        move || {
                                            editor
                                                .willing_to_own
                                                .set(OwnershipWillingness::Undecided);
                                            editor.confirm_armed.set(false);
                                        },
                                    ))
                                    .child(seg_tab(
                                        l.t("不愿拥有", "No"),
                                        w == OwnershipWillingness::No,
                                        Some((GOLD_FG, GOLD_BG)),
                                        false,
                                        move || {
                                            editor.willing_to_own.set(OwnershipWillingness::No);
                                            editor.confirm_armed.set(false);
                                        },
                                    ))
                                    .child(seg_tab(
                                        l.t("愿意拥有", "Yes"),
                                        w == OwnershipWillingness::Yes,
                                        Some((EMERALD_FG, EMERALD_BG)),
                                        false,
                                        move || {
                                            editor.willing_to_own.set(OwnershipWillingness::Yes);
                                            editor.confirm_armed.set(false);
                                        },
                                    )),
                            ),
                    ),
            )
            .into_element()
    }))
}

fn render_understanding_actions(store: AppStore, editor: UnderstandingEditorState) -> View {
    view().child(dynamic(move || {
        let l = store.lang.get();
        let busy = editor.submitting.get();
        let confirm_armed = editor.confirm_armed.get();
        let revoke_armed = editor.revoke_armed.get();
        let ticker = editor.bound_ticker.get();
        let has_confirmed = store.m2.understanding_ticker.get().as_deref() == Some(ticker.as_str())
            && store
                .m2
                .understanding_record
                .get()
                .and_then(|r| {
                    r.history
                        .last()
                        .map(|v| v.status == JudgmentStatus::Confirmed)
                })
                .unwrap_or(false);

        let mut btn_row = view()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(action_button(
                if busy {
                    l.t("保存中…", "Saving…")
                } else {
                    l.t("保存草稿", "Save Draft")
                },
                false,
                move || submit_understanding_draft(store, editor),
            ))
            .child(action_button(
                if confirm_armed {
                    l.t("取消签字确认", "Cancel Sign-Off")
                } else {
                    l.t("本人确认…", "Confirm Understanding…")
                },
                !confirm_armed,
                move || {
                    editor.revoke_armed.set(false);
                    editor.form_error.set(None);
                    editor.confirm_armed.set(!editor.confirm_armed.get_untracked());
                },
            ));

        if has_confirmed {
            btn_row = btn_row.child(action_button(
                if revoke_armed {
                    l.t("取消撤回", "Cancel Revoke")
                } else {
                    l.t("撤回确认…", "Revoke…")
                },
                false,
                move || {
                    editor.confirm_armed.set(false);
                    editor.form_error.set(None);
                    editor.revoke_armed.set(!editor.revoke_armed.get_untracked());
                },
            ));
        }

        let mut col = view().flex().flex_col().gap(px(8.0)).child(btn_row);
        if confirm_armed {
            let u = editor.understanding.get();
            let w = editor.willing_to_own.get();
            col = col.child(
                view()
                    .p(px(10.0))
                    .rounded_md()
                    .bg(rgba(EMERALD_BG))
                    .border_1()
                    .border_color(rgba(EMERALD_BORDER))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(match l {
                            UiLang::Zh => format!(
                                "二次确认：即将以本人身份（human_direct）签字确认 {} 为 [理解: {} · 拥有意愿: {}]，旧确认版本将完整保留在不可变历史中。",
                                ticker, u, w
                            ),
                            UiLang::En => format!(
                                "Second-step confirmation: sign off {} as human_direct [understanding: {} · willing_to_own: {}]. Prior versions stay immutable.",
                                ticker, u, w
                            ),
                        })
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(EMERALD_FG)),
                    )
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(action_button(
                                l.t("确认本人签字提交", "Confirm Human Sign-Off"),
                                true,
                                move || submit_understanding_confirm(store, editor),
                            ))
                            .child(action_button(l.t("取消", "Cancel"), false, move || {
                                editor.confirm_armed.set(false);
                            })),
                    ),
            );
        }
        col.into_element()
    }))
}

fn render_revoke_drawer(store: AppStore, editor: UnderstandingEditorState) -> View {
    view().child(dynamic(move || {
        if !editor.revoke_armed.get() {
            return view().into_element();
        }
        view()
            .p(px(10.0))
            .rounded_md()
            .bg(rgba(CORAL_BG))
            .border_1()
            .border_color(rgba(CORAL_BORDER))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                text(move || {
                    store
                        .lang
                        .get()
                        .t(
                            "撤回确认必须填写明确原因（原确认版本将永久保留在历史中）：",
                            "Revoking sign-off requires an explicit reason (prior history stays immutable):",
                        )
                        .to_owned()
                })
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(CORAL_FG)),
            )
            .child(
                styled_input(
                    move || editor.revoke_reason.get(),
                    move || {
                        store
                            .lang
                            .get()
                            .t("输入撤回原因（必填）…", "Enter revoke reason (required)…")
                            .to_owned()
                    },
                    false,
                )
                .w_full()
                .on_change(move |val: &str| editor.revoke_reason.set(val.to_owned())),
            )
            .child(
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(action_button(
                        move || {
                            store
                                .lang
                                .get()
                                .t("确认撤回签字", "Confirm Revoke")
                                .to_owned()
                        },
                        true,
                        move || submit_understanding_revoke(store, editor),
                    ))
                    .child(action_button(
                        move || store.lang.get().t("取消", "Cancel").to_owned(),
                        false,
                        move || editor.revoke_armed.set(false),
                    )),
            )
            .into_element()
    }))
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
        )
        .child(ev_view::render_version_evidence_section(ver, l));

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
            "m3_nsh_p2_editor_{name}_{}_{id}",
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
    fn understanding_editor_enforces_two_step_confirm_and_supports_understood_no() {
        let (root, paths) = temp_workspace("draft_confirm_revoke");
        let paths_clone = paths.clone();

        run_in_core(move || {
            let editor = UnderstandingEditorState::new("COST");
            editor.seed_from_record("COST", None);
            editor.understanding.set(UnderstandingLevel::Understood);
            editor.willing_to_own.set(OwnershipWillingness::No);
            editor
                .how_it_makes_money
                .set("Membership fees + warehouse scale".to_owned());
            editor
                .rejection_reason
                .set("Valuation leaves no margin of safety".to_owned());
            editor
                .falsification_facts
                .set("Renewal < 90% / Gross margin < 10%".to_owned());

            // 1. Draft request binds HumanDirect and strips sign-off.
            let draft_req = editor.build_draft_request("COST").expect("build draft req");
            assert_eq!(draft_req.expected_version, 0);
            assert_eq!(draft_req.origin, JudgmentOrigin::HumanDirect);
            assert_eq!(draft_req.notes.falsification_facts.len(), 2);
            let after_draft = understanding::save_understanding_draft(&paths_clone, &draft_req)
                .expect("save draft");
            assert_eq!(after_draft.current_version, 1);
            assert!(!understanding::is_owner_eligible(&after_draft));

            // 2. Stale snapshotted expected_version (0) is rejected as version conflict!
            let stale_req = editor.build_draft_request("COST").expect("build stale req");
            assert!(understanding::save_understanding_draft(&paths_clone, &stale_req).is_err());

            // 3. Re-seed from v1; confirm MUST fail if confirm_armed is false.
            editor.seed_from_record("COST", Some(&after_draft));
            assert_eq!(editor.expected_version.get_untracked(), 1);
            assert!(editor.build_confirm_request("COST").is_err());

            // 4. Arm two-step confirmation -> confirm Understood + No (valid, non-eligible).
            editor.confirm_armed.set(true);
            let confirm_req = editor
                .build_confirm_request("COST")
                .expect("build confirm req");
            let after_confirm = understanding::confirm_understanding(&paths_clone, &confirm_req)
                .expect("confirm understanding");
            assert_eq!(after_confirm.current_version, 2);
            assert_eq!(after_confirm.history.len(), 1);
            assert_eq!(
                after_confirm.history[0].understanding,
                UnderstandingLevel::Understood
            );
            assert_eq!(
                after_confirm.history[0].willing_to_own,
                OwnershipWillingness::No
            );
            assert!(!understanding::is_owner_eligible(&after_confirm));

            // 5. Revoke requires non-empty reason and preserves immutable history.
            editor.seed_from_record("COST", Some(&after_confirm));
            assert!(editor.build_revoke_params("COST").is_err());
            editor
                .revoke_reason
                .set("Re-checking international margin assumptions".to_owned());
            let (t, exp, reason) = editor
                .build_revoke_params("COST")
                .expect("build revoke params");
            assert_eq!(exp, 2);
            let after_revoke = understanding::revoke_understanding(
                &paths_clone,
                &t,
                exp,
                JudgmentOrigin::HumanDirect,
                &reason,
            )
            .expect("revoke understanding");
            assert_eq!(after_revoke.current_version, 3);
            assert_eq!(after_revoke.history.len(), 2);
            assert_eq!(after_revoke.history[1].status, JudgmentStatus::Revoked);
        });

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn understanding_editor_resets_and_blocks_cross_ticker_writes() {
        run_in_core(move || {
            let editor = UnderstandingEditorState::new("AAPL");
            editor.open.set(true);
            editor.confirm_armed.set(true);
            editor.expected_version.set(4);
            editor
                .how_it_makes_money
                .set("Apple ecosystem hardware and services".to_owned());

            assert!(editor.build_draft_request("MSFT").is_err());
            assert!(editor.build_confirm_request("MSFT").is_err());

            editor.sync_ticker_if_changed("MSFT");
            assert_eq!(editor.bound_ticker.get_untracked(), "MSFT");
            assert_eq!(editor.expected_version.get_untracked(), 0);
            assert!(!editor.open.get_untracked());
            assert!(!editor.confirm_armed.get_untracked());
            assert!(editor.how_it_makes_money.get_untracked().is_empty());
        });
    }

    #[test]
    fn understanding_editor_honors_cleared_draft_fields_on_draft_and_sign_off() {
        let (root, paths) = temp_workspace("clear_draft_fields");
        let paths_clone = paths.clone();

        run_in_core(move || {
            let editor = UnderstandingEditorState::new("AAPL");
            editor.seed_from_record("AAPL", None);
            editor.understanding.set(UnderstandingLevel::Understood);
            editor.willing_to_own.set(OwnershipWillingness::Yes);
            editor
                .how_it_makes_money
                .set("Ecosystem devices + services".to_owned());
            editor
                .falsification_facts
                .set("Services growth < 5% / Gross margin < 40%".to_owned());
            editor
                .next_question
                .set("Verify China supply chain concentration".to_owned());

            let req1 = editor.build_draft_request("AAPL").expect("req1");
            let v1 = understanding::save_understanding_draft_replacing(&paths_clone, &req1)
                .expect("save v1");
            assert_eq!(
                v1.active_draft
                    .as_ref()
                    .expect("draft")
                    .notes
                    .falsification_facts
                    .len(),
                2
            );

            // Clear falsification_facts and next_question in the editor, then save draft v2.
            editor.seed_from_record("AAPL", Some(&v1));
            editor.falsification_facts.set(String::new());
            editor.next_question.set(String::new());
            let req2 = editor.build_draft_request("AAPL").expect("req2");
            let v2 = understanding::save_understanding_draft_replacing(&paths_clone, &req2)
                .expect("save v2");
            let v2_draft = v2.active_draft.as_ref().expect("v2 draft");
            assert!(v2_draft.notes.falsification_facts.is_empty());
            assert_eq!(v2_draft.notes.next_question, None);

            // Re-seed from v1-like populated draft, clear how_it_makes_money and falsification_facts,
            // and confirm sign-off: persisted confirmed judgment MUST match the cleared form verbatim.
            editor.seed_from_record("AAPL", Some(&v2));
            editor.how_it_makes_money.set(String::new());
            editor.confirm_armed.set(true);
            let confirm_req = editor.build_confirm_request("AAPL").expect("confirm_req");
            let v3 = understanding::confirm_understanding_replacing(&paths_clone, &confirm_req)
                .expect("confirm v3");
            let confirmed = v3.history.last().expect("confirmed");
            assert!(confirmed.notes.how_it_makes_money.is_empty());
            assert!(confirmed.notes.falsification_facts.is_empty());
            assert_eq!(confirmed.notes.next_question, None);
        });

        let _ = std::fs::remove_dir_all(&root);
    }
}

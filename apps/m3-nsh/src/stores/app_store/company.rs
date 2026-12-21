//! Circle overview, baskets, dossier mutations, sandbox valuation, onboarding, and journal actions for `AppStore`.

use super::*;

impl AppStore {
    // ── Circle Overview / Baskets / Dossier Actions ──────────────────────────

    pub fn focus_basket(self, bucket: Option<Bucket>) {
        self.basket_filter.set(bucket);
        if let Some(b) = bucket {
            self.collapsed_baskets.update(|set| {
                set.remove(&b);
            });
        }
        self.baskets_cursor_index.set(0);
        self.company_open.set(false);
        self.active_tab.set(WorkspaceTab::Baskets);
        self.sync_alan_stage_for_navigation();
    }

    pub fn jump_to_tag(self, tag: String) {
        self.circle_filter.set(Some(tag));
        self.basket_filter.set(None);
        self.baskets_cursor_index.set(0);
        self.company_open.set(false);
        self.active_tab.set(WorkspaceTab::Baskets);
        self.sync_alan_stage_for_navigation();
    }

    pub fn toggle_circle_filter(self, tag: &str) {
        self.circle_filter.update(|cur| {
            if cur.as_deref() == Some(tag) {
                *cur = None;
            } else {
                *cur = Some(tag.to_owned());
            }
        });
        self.baskets_cursor_index.set(0);
    }

    pub fn toggle_status_filter(self, target: StatusQuickFilter) {
        self.status_filter.update(|cur| {
            *cur = if *cur == target {
                StatusQuickFilter::All
            } else {
                target
            };
        });
        self.baskets_cursor_index.set(0);
    }

    pub fn toggle_baskets_view(self) {
        self.baskets_view_mode.update(|m| {
            *m = match *m {
                BasketsViewMode::List => BasketsViewMode::Board,
                BasketsViewMode::Board => BasketsViewMode::List,
            };
        });
        self.company_open.set(false);
        self.active_tab.set(WorkspaceTab::Baskets);
        self.sync_alan_stage_for_navigation();
    }

    pub fn toggle_basket_collapsed(self, bucket: Bucket) {
        self.collapsed_baskets.update(|set| {
            if !set.remove(&bucket) {
                set.insert(bucket);
            }
        });
    }

    pub fn toggle_sort(self, col: SortCol) {
        let cur_col = self.sort_col.get_untracked();
        if cur_col == col {
            if self.sort_asc.get_untracked() {
                self.sort_asc.set(false);
            } else {
                self.sort_col.set(SortCol::Default);
            }
        } else {
            self.sort_col.set(col);
            self.sort_asc.set(matches!(
                col,
                SortCol::Ticker | SortCol::Margin | SortCol::NetDebt
            ));
        }
        self.baskets_cursor_index.set(0);
    }

    pub fn toggle_basis(self) {
        self.use_ttm_basis.update(|b| *b = !*b);
    }

    pub fn toggle_inspector(self) {
        let is_open = self.company_open.get_untracked();
        let cur = self.company_view_tab.get_untracked();
        self.company_view_tab
            .set(if is_open && cur == CompanyViewTab::XbrlInspector {
                CompanyViewTab::FinancialsMemo
            } else {
                CompanyViewTab::XbrlInspector
            });
        self.company_open.set(true);
    }

    pub fn set_company_bucket(self, ticker: &str, target: Bucket) {
        self.move_company_bucket(ticker, target);
    }

    pub fn move_company_bucket(self, ticker: &str, target: Bucket) {
        self.move_company_bucket_with_gate(ticker, target, store::FeynmanGatePolicy::Enforce);
    }

    fn move_company_bucket_with_gate(
        self,
        ticker: &str,
        target: Bucket,
        gate: store::FeynmanGatePolicy,
    ) {
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match store::update_company_bucket_with_gate(&paths, ticker, target, gate) {
            Ok(_) => {
                self.reload_from_disk();
                self.set_info_notice(match l {
                    UiLang::Zh => format!(
                        "已将 {ticker} 分拣至 [{} · {}]（已写入 workbench/watchlist.json）",
                        target.code(),
                        target.short_label_for(UiLang::Zh)
                    ),
                    UiLang::En => format!(
                        "Moved {ticker} to [{} · {}] (saved to workbench/watchlist.json)",
                        target.code(),
                        target.short_label_for(UiLang::En)
                    ),
                });
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("切换能力圈分组失败", "Failed to update Circle tier")
                ));
            }
        }
    }

    /// Requests a Circle tier transition, intercepting `WATCH -> IN (Core)` with the calm
    /// Feynman Graduation Soft Gate when the company has not completed Feynman sign-off yet.
    pub fn request_bucket_change(self, ticker: &str, bucket: Bucket) {
        let norm_ticker = ticker.trim().to_ascii_uppercase();
        if norm_ticker.is_empty() {
            return;
        }
        let paths = self.paths.get_untracked();
        if should_open_graduation_gate(&paths, &norm_ticker, bucket) {
            self.pending_graduation_ticker.set(Some(norm_ticker));
            return;
        }
        self.set_company_bucket(&norm_ticker, bucket);
    }

    /// Confirms direct graduation to `Bucket::Core` (`IN`) despite the Soft Gate warning.
    pub fn confirm_direct_graduation(self, ticker: &str) {
        let norm_ticker = ticker.trim().to_ascii_uppercase();
        self.pending_graduation_ticker.set(None);
        if !norm_ticker.is_empty() {
            self.move_company_bucket_with_gate(
                &norm_ticker,
                Bucket::Core,
                store::FeynmanGatePolicy::HumanOverride,
            );
        }
    }

    /// Dismisses the `WATCH -> IN` Feynman Graduation Soft Gate modal without mutating `Bucket`.
    pub fn cancel_graduation_gate(self) {
        self.pending_graduation_ticker.set(None);
    }

    /// Dismisses the Soft Gate modal, opens Company Research Desk, and starts the
    /// 3-round Socratic Feynman Defense inside the unified Alan Canvas.
    pub fn start_graduation_feynman(self, ticker: &str) {
        let norm_ticker = ticker.trim().to_ascii_uppercase();
        self.pending_graduation_ticker.set(None);
        if norm_ticker.is_empty() {
            return;
        }
        self.open_company(&norm_ticker, CompanyViewTab::FinancialsMemo);
        self.open_alan_for_scope(AlanScope::Company(norm_ticker), AlanCanvasTab::Feynman);
    }

    /// Removes `ticker` from `workbench/watchlist.json` and refreshes DuckDB flags without
    /// deleting human-authored dossiers, memos, or decision journal history.
    pub fn remove_company_from_circle(self, ticker: &str) {
        let trimmed = ticker.trim().to_ascii_uppercase();
        if trimmed.is_empty() {
            return;
        }
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match store::remove_company_from_watchlist(&paths, &trimmed) {
            Ok(true) => {
                if can_start_duckdb_writer(
                    self.universe_syncing.get_untracked(),
                    self.inbox_catching_up.get_untracked(),
                    self.sync_running.get_untracked(),
                ) && let Ok(db) = LakeDb::open(&paths)
                {
                    let _ = db.refresh_watchlist_flags(&paths);
                }
                if self.company_open.get_untracked()
                    && self
                        .selected_ticker
                        .get_untracked()
                        .eq_ignore_ascii_case(&trimmed)
                {
                    self.company_open.set(false);
                }
                self.reload_from_disk();
                if can_open_duckdb_read_only(
                    self.universe_syncing.get_untracked(),
                    self.inbox_catching_up.get_untracked(),
                ) {
                    self.reload_universe_from_lake();
                    self.reload_inbox_from_lake();
                }
                self.set_info_notice(match l {
                    UiLang::Zh => format!("已将 {trimmed} 移出能力圈（已保留研报与历史记录）"),
                    UiLang::En => {
                        format!("Removed {trimmed} from Circle (memos & history preserved)")
                    }
                });
            }
            Ok(false) => {
                self.set_info_notice(match l {
                    UiLang::Zh => format!("{trimmed} 当前不在能力圈中"),
                    UiLang::En => format!("{trimmed} is not currently in your Circle"),
                });
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("移出能力圈失败", "Failed to remove from Circle")
                ));
            }
        }
    }

    pub fn visible_linear_tickers(self) -> Vec<String> {
        let mode = self.baskets_view_mode.get_untracked();
        let basket_filter = self.basket_filter.get_untracked();
        let collapsed = self.collapsed_baskets.get_untracked();
        let circle_filter = self.circle_filter.get_untracked();
        let status_filter = self.status_filter.get_untracked();
        let sort_col = self.sort_col.get_untracked();
        let sort_asc = self.sort_asc.get_untracked();

        let order: Vec<Bucket> = match mode {
            BasketsViewMode::List => match basket_filter {
                Some(b) => vec![b],
                None => Bucket::display_order().to_vec(),
            },
            BasketsViewMode::Board => {
                vec![Bucket::Watch, Bucket::Core, Bucket::Out, Bucket::TooHard]
            }
        };

        let mut out = Vec::new();
        self.reports.with_untracked(|reports| {
            for b in order {
                if mode == BasketsViewMode::List
                    && basket_filter.is_none()
                    && collapsed.contains(&b)
                {
                    continue;
                }
                for r in filter_reports_for_basket(
                    reports,
                    b,
                    circle_filter.as_deref(),
                    status_filter,
                    sort_col,
                    sort_asc,
                ) {
                    out.push(r.ticker.clone());
                }
            }
        });
        out
    }

    pub fn step_selected_company(self, delta: isize) {
        let next_ticker = self.reports.with_untracked(|reps| {
            let len = reps.len();
            if len == 0 {
                return None;
            }
            let cur = self.selected_ticker.get_untracked();
            reps.iter()
                .position(|r| r.ticker == cur)
                .map(|pos| {
                    let next_idx = (pos as isize + delta).rem_euclid(len as isize) as usize;
                    reps[next_idx].ticker.clone()
                })
                .or_else(|| reps.first().map(|r| r.ticker.clone()))
        });
        if let Some(ticker) = next_ticker {
            self.load_selection(&ticker);
        }
    }

    pub fn save_sandbox_assumptions(self) {
        let ticker = self.selected_ticker.get_untracked();
        let has_rep = self
            .reports
            .with_untracked(|reps| reps.iter().any(|r| r.ticker == ticker));
        if !has_rep {
            return;
        }
        let mult = self.sandbox_multiple.get_untracked();
        let ret = self.sandbox_target_return.get_untracked();
        let growth = self.sandbox_expected_growth.get_untracked();
        let next = ValuationAssumptions {
            multiple_low: mult,
            multiple_high: mult + Decimal::from(4),
            target_return_pct: ret,
            expected_growth_pct: growth,
            strike_price_override: None,
        };
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match store::update_company_assumptions(&paths, &ticker, next) {
            Ok(_) => {
                self.reload_from_disk();
                self.set_info_notice(match l {
                    UiLang::Zh => {
                        format!("已保存 {ticker} 假设 · {mult}x · 目标 {ret}% · 增速 {growth}%")
                    }
                    UiLang::En => format!(
                        "Saved {ticker} assumptions · {mult}x · target {ret}% · growth {growth}%"
                    ),
                });
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("保存假设失败", "Failed to save assumptions")
                ));
            }
        }
    }

    pub fn reset_sandbox_to_saved(self) {
        let ticker = self.selected_ticker.get_untracked();
        self.reports.with_untracked(|reps| {
            if let Some(rep) = reps.iter().find(|r| r.ticker == ticker) {
                self.sandbox_multiple.set(rep.assumptions.multiple_low);
                self.sandbox_target_return
                    .set(rep.assumptions.target_return_pct);
                self.sandbox_expected_growth
                    .set(rep.assumptions.expected_growth_pct);
            }
        });
    }

    // ── Guided First-Run Onboarding ──────────────────────────────────────────

    /// Returns `true` when the active workspace is fresh and onboarding has not been dismissed.
    pub fn should_show_onboarding(self) -> bool {
        if !self.startup_hydrated.get()
            || self.landing_onboarding_open.get()
            || self.onboarding_completed.get()
        {
            return false;
        }
        let watchlist_empty = self.reports.with(|r| r.is_empty());
        let dismissed = self.onboarding_dismissed.get();
        self.universe_summary.with(|sum| {
            crate::views::onboarding::is_fresh_workspace_for_onboarding(
                watchlist_empty,
                sum.as_ref(),
                dismissed,
            )
        })
    }

    /// Opens the interactive Landing & Setup Wizard from Settings, Help menu, or Command Palette.
    pub fn open_landing_onboarding(self) {
        self.palette_open.set(false);
        self.message_box_open.set(false);
        self.settings_open.set(false);
        self.landing_onboarding_step
            .set(OnboardingStep::WelcomeConcepts);
        self.landing_onboarding_open.set(true);
        self.refresh_alan_connection_status();
    }

    /// Switches to a specific step inside the Landing & Setup Wizard.
    pub fn set_landing_onboarding_step(self, step: OnboardingStep) {
        self.landing_onboarding_step.set(step);
        if step == OnboardingStep::ConnectAlan {
            self.refresh_alan_connection_status();
        }
    }

    /// Completes or skips the Landing & Setup Wizard and persists completion to `config.json`.
    pub fn complete_landing_onboarding(self) {
        self.landing_onboarding_open.set(false);
        self.onboarding_dismissed.set(true);
        self.onboarding_completed.set(true);
        #[cfg(not(test))]
        let _ = app_config::write_onboarding_completed(true);
    }

    /// Dismisses the first-run onboarding card for the current session.
    pub fn dismiss_onboarding(self) {
        self.onboarding_dismissed.set(true);
    }

    pub fn open_journal_form(self, prefill_ticker: Option<&str>) {
        self.journal_view_tab.set(JournalViewTab::Ledger);
        if let Some(tk) = prefill_ticker {
            self.journal_draft_ticker
                .set(tk.trim().to_ascii_uppercase());
        }
        self.journal_form_error.set(None);
        self.journal_form_open.set(true);
    }

    pub fn close_journal_form(self) {
        self.journal_form_open.set(false);
        self.journal_form_error.set(None);
    }

    pub fn submit_journal_entry(self) {
        let l = self.lang.get_untracked();
        let ticker = self.journal_draft_ticker.get_untracked();
        let action = self.journal_draft_action.get_untracked();
        let note = self.journal_draft_note.get_untracked();
        let note = note.trim();
        let falsif = self.journal_draft_falsification.get_untracked();
        let falsif = falsif.trim();
        let invalid = |message: &str| self.journal_form_error.set(Some(message.to_owned()));

        if ticker.trim().is_empty() {
            return invalid(l.t(
                "请输入股票代码（如 AAPL / COST）",
                "Enter a ticker symbol (e.g., AAPL / COST).",
            ));
        }
        if note.is_empty() {
            return invalid(l.t(
                "请填写判断依据，便于日后对照复盘",
                "Write your rationale before freezing this decision.",
            ));
        }
        let shares_opt = if matches!(action, JournalAction::PaperBuy | JournalAction::PaperSell) {
            let shares = self.journal_draft_shares.get_untracked();
            match shares.trim().parse::<Decimal>() {
                Ok(v) if v > Decimal::ZERO => Some(v),
                _ => {
                    return invalid(l.t(
                        "模拟买入 / 卖出需填写大于 0 的股数",
                        "Paper Buy / Sell requires shares > 0.",
                    ));
                }
            }
        } else {
            None
        };

        let paths = self.paths.get_untracked();
        let falsif_opt = (!falsif.is_empty()).then_some(falsif);
        match store::record_journal_entry(&paths, &ticker, action, note, shares_opt, falsif_opt) {
            Ok(entry) => {
                if let Some((updated_journal, quotes)) = load_journal_snapshot(&paths) {
                    self.journal_quotes.set(quotes);
                    self.journal.set(updated_journal);
                }
                self.journal_draft_ticker.set(String::new());
                self.journal_draft_action.set(JournalAction::Wait);
                self.journal_draft_shares.set(String::new());
                self.journal_draft_note.set(String::new());
                self.journal_draft_falsification.set(String::new());
                self.close_journal_form();
                self.set_info_notice(format!(
                    "{} · {} ({})",
                    journal_intent_label(l),
                    entry.ticker,
                    entry.action.label()
                ));
            }
            Err(err) => {
                self.journal_form_error.set(Some(format!("{err:#}")));
            }
        }
    }
}

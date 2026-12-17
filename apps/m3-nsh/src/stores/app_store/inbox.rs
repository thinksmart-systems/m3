//! Signal inbox loading, filtering, selection, and triage actions for `AppStore`.

use super::*;

impl AppStore {
    pub fn reload_inbox_from_lake(self) {
        if self.universe_syncing.get_untracked() {
            return;
        }
        let paths = self.paths.get_untracked();
        let catching_up = self.inbox_catching_up.get_untracked();
        self.m2
            .refresh_today_review_guarded(paths.clone(), false, catching_up);
        let l = self.lang.get_untracked();
        match LakeDb::open_read_only_if_exists(&paths) {
            Ok(None) => {
                let (s, sigs) =
                    durable_research::list_triaged_inbox_filtered(&paths, None, None, 500);
                self.inbox_summary.set((!sigs.is_empty()).then_some(s));
                self.inbox_signals.set(sigs);
                self.inbox_error.set(None);
                self.sync_inbox_selection();
                self.reload_proactive_from_lake_sync();
            }
            Ok(Some(db)) => {
                let summary_res = db.l1_summary();
                let list_res = db.list_inbox_signals(None, None, 500);
                if let Ok(budget) = db.budget_status_report(&paths) {
                    self.budget_report.set(Some(budget));
                }
                match (summary_res, list_res) {
                    (Ok(summary), Ok(signals)) => {
                        self.inbox_summary.set(Some(summary));
                        self.inbox_signals.set(signals);
                        self.inbox_error.set(None);
                        self.sync_inbox_selection();
                    }
                    (Err(err), _) | (_, Err(err)) => {
                        self.inbox_error.set(Some(format!(
                            "{}: {err:#}",
                            l.t("读取 L1 简报收件箱失败", "Failed to read L1 Briefing Inbox")
                        )));
                    }
                }
                drop(db);
                self.reload_proactive_from_lake_sync();
            }
            Err(err) => {
                self.inbox_error.set(Some(format!(
                    "{}: {err:#}",
                    l.t("打开 m3.duckdb 失败", "Failed to open m3.duckdb")
                )));
            }
        }
    }

    pub fn reload_inbox_selection_details(self) {
        let active_ticker = self
            .active_inbox_signal()
            .map(|s| s.primary_ticker.trim().to_ascii_uppercase())
            .filter(|t| !t.is_empty());
        let Some(ticker) = active_ticker else {
            self.inbox_selected_details.set(None);
            self.inbox_selected_business_chunks.set(Vec::new());
            return;
        };
        if !can_open_duckdb_read_only(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
        ) {
            let keep = self.inbox_selected_details.with_untracked(|opt| {
                opt.as_ref()
                    .is_some_and(|d| d.row.ticker.eq_ignore_ascii_case(&ticker))
            });
            if !keep {
                self.inbox_selected_details.set(None);
                self.inbox_selected_business_chunks.set(Vec::new());
            }
            return;
        }
        let paths = self.paths.get_untracked();
        match LakeDb::open_read_only_if_exists(&paths) {
            Ok(Some(db)) => match db.load_drawer_details_by_ticker(&ticker, 5) {
                Ok(Some(details)) => {
                    let chunks = db
                        .load_company_business_chunks(&details.row.cik, 6)
                        .unwrap_or_default();
                    self.inbox_selected_details.set(Some(details));
                    self.inbox_selected_business_chunks.set(chunks);
                }
                Ok(None) | Err(_) => {
                    self.inbox_selected_details.set(None);
                    self.inbox_selected_business_chunks.set(Vec::new());
                }
            },
            Ok(None) | Err(_) => {
                self.inbox_selected_details.set(None);
                self.inbox_selected_business_chunks.set(Vec::new());
            }
        }
    }

    pub fn sync_inbox_selection(self) {
        let st = self.inbox_state.get_untracked();
        let next = self.inbox_signals.with_untracked(|sigs| {
            let visible = filter_inbox_signals(sigs, st.filter);
            resolve_active_inbox_signal(&visible, st.selected_signal_id.as_deref(), st.cursor_index)
                .map(|(idx, sig)| (idx, sig.signal_id.clone()))
        });
        self.inbox_state.update(|state| match next {
            Some((idx, id)) => {
                state.cursor_index = idx;
                state.selected_signal_id = Some(id);
            }
            None => {
                state.cursor_index = 0;
                state.selected_signal_id = None;
            }
        });
        self.reload_inbox_selection_details();
    }

    pub fn set_inbox_filter(self, filter: InboxFilter) {
        self.inbox_state.update(|st| {
            st.filter = filter;
            st.cursor_index = 0;
            st.selected_signal_id = None;
        });
        self.sync_inbox_selection();
    }

    pub fn select_inbox_signal(self, signal_id: &str, cursor_index: usize) {
        self.inbox_state.update(|st| {
            st.selected_signal_id = Some(signal_id.to_owned());
            st.cursor_index = cursor_index;
        });
        self.reload_inbox_selection_details();
    }

    pub fn step_inbox_cursor(self, delta: isize) {
        let st = self.inbox_state.get_untracked();
        let next = self.inbox_signals.with_untracked(|sigs| {
            let visible = filter_inbox_signals(sigs, st.filter);
            step_inbox_selection(
                &visible,
                st.selected_signal_id.as_deref(),
                st.cursor_index,
                delta,
            )
        });
        if let Some((idx, id)) = next {
            self.inbox_state.update(|state| {
                state.cursor_index = idx;
                state.selected_signal_id = Some(id);
            });
            self.reload_inbox_selection_details();
        }
    }

    pub fn active_inbox_signal(self) -> Option<SignalInboxRow> {
        let st = self.inbox_state.get_untracked();
        self.inbox_signals.with_untracked(|sigs| {
            let visible = filter_inbox_signals(sigs, st.filter);
            resolve_active_inbox_signal(&visible, st.selected_signal_id.as_deref(), st.cursor_index)
                .map(|(_, sig)| sig.clone())
        })
    }

    pub fn triage_inbox_signal(
        self,
        signal_id: &str,
        target_status: SignalStatus,
        promote_watch: bool,
        open_agent: bool,
    ) {
        let l = self.lang.get_untracked();
        if self.universe_syncing.get_untracked() || self.inbox_catching_up.get_untracked() {
            self.set_info_notice(
                l.t(
                    "后台事件追平或湖仓同步进行中，请稍候再分拣",
                    "Background sync or catch-up running — try triage in a moment",
                )
                .to_owned(),
            );
            return;
        }

        let Some(sig) = self
            .inbox_signals
            .with_untracked(|sigs| sigs.iter().find(|s| s.signal_id == signal_id).cloned())
        else {
            self.set_error_notice(format!(
                "{} {signal_id}",
                l.t("未找到信号", "Signal not found:")
            ));
            return;
        };

        let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
        let in_watchlist = self
            .reports
            .with_untracked(|reps| reps.iter().any(|r| r.ticker.eq_ignore_ascii_case(&ticker)));
        let paths = self.paths.get_untracked();

        let Ok(db) = LakeDb::open(&paths) else {
            self.set_error_notice(
                l.t(
                    "打开 m3.duckdb 失败，无法更新信号状态",
                    "Failed to open m3.duckdb to update signal status",
                )
                .to_owned(),
            );
            return;
        };

        match db.triage_signal(signal_id, target_status, store::now_ms()) {
            Ok(true) => {}
            Ok(false) => {
                self.set_error_notice(match l {
                    UiLang::Zh => format!("信号 {signal_id} 不存在或未变更"),
                    UiLang::En => format!("Signal {signal_id} missing or unchanged"),
                });
                return;
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("分拣信号失败", "Failed to triage signal")
                ));
                return;
            }
        }

        let need_watch_add = promote_watch || (open_agent && !in_watchlist);
        if need_watch_add && !ticker.is_empty() {
            let universe_row = db
                .screen_universe(&m3_core::lake::UniverseFilter {
                    exclude_financials: false,
                    query: Some(ticker.clone()),
                    limit: 20,
                    ..Default::default()
                })
                .ok()
                .and_then(|rows| {
                    rows.into_iter()
                        .find(|r| r.ticker.eq_ignore_ascii_case(&ticker))
                });
            let (name_opt, cik_opt, circle_opt) = if let Some(row) = &universe_row {
                let circle = match (row.sic, row.sic_description.as_deref()) {
                    (Some(sic), Some(desc)) if !desc.trim().is_empty() => {
                        Some(format!("{} / SIC {sic}", desc.trim()))
                    }
                    (None, Some(desc)) if !desc.trim().is_empty() => Some(desc.trim().to_owned()),
                    (Some(sic), _) => Some(format!("SIC {sic}")),
                    _ => None,
                };
                let cik = (!row.cik.trim().is_empty()).then_some(row.cik.as_str());
                (Some(row.name.as_str()), cik, circle)
            } else {
                (None, None, None)
            };
            if let Err(err) = store::add_or_update_company_with_cik(
                &paths,
                &ticker,
                Bucket::Watch,
                name_opt,
                cik_opt,
                circle_opt.as_deref(),
                None,
            ) {
                drop(db);
                self.reload_inbox_from_lake();
                self.set_error_notice(match l {
                    UiLang::Zh => format!("已更新信号状态，但加入观察池 ({ticker}) 失败：{err:#}"),
                    UiLang::En => {
                        format!("Updated signal, but failed to add {ticker} to Watch: {err:#}")
                    }
                });
                return;
            }
            let _ = db.refresh_watchlist_flags(&paths);
            drop(db);
            self.reload_from_disk();
            self.reload_universe_from_lake();
        } else {
            drop(db);
        }

        self.reload_inbox_from_lake();

        let status_label = signal_status_badge_for(target_status, l).0;
        self.set_info_notice(if promote_watch {
            match l {
                UiLang::Zh => {
                    format!("已将 {ticker} 加入观察池 [WATCH] 并标记信号为「{status_label}」")
                }
                UiLang::En => {
                    format!("Added {ticker} to [WATCH] and marked signal as {status_label}")
                }
            }
        } else {
            match l {
                UiLang::Zh => format!("已将 {ticker} 信号标记为「{status_label}」"),
                UiLang::En => format!("Marked {ticker} signal as {status_label}"),
            }
        });

        if open_agent && !ticker.is_empty() {
            let canonical = self.reports.with_untracked(|reps| {
                reps.iter()
                    .find(|r| r.ticker.eq_ignore_ascii_case(&ticker))
                    .map(|r| r.ticker.clone())
                    .unwrap_or(ticker)
            });
            self.open_company(&canonical, CompanyViewTab::FinancialsMemo);
            self.start_deep_research(&canonical, None, "inbox");
        }
    }

    pub fn open_inbox_signal_target(self, ticker: &str) {
        let trimmed = ticker.trim();
        if trimmed.is_empty() {
            return;
        }
        let found = self.reports.with_untracked(|reps| {
            reps.iter()
                .find(|r| r.ticker.eq_ignore_ascii_case(trimmed))
                .map(|r| r.ticker.clone())
        });
        if let Some(canonical) = found {
            self.open_company(&canonical, CompanyViewTab::FinancialsMemo);
            return;
        }
        self.universe_state.update(|st| {
            st.search_mode = UniverseSearchMode::Keyword;
            st.query = trimmed.to_owned();
            st.exclude_financials = false;
            st.require_5y_history = false;
        });
        self.open_tab(WorkspaceTab::Universe);
        let exact = self.universe_rows.with_untracked(|rows| {
            rows.iter()
                .find(|r| r.ticker.eq_ignore_ascii_case(trimmed))
                .cloned()
        });
        if let Some(row) = exact {
            self.select_universe_row(&row);
        }
    }
}

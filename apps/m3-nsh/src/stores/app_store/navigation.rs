//! Shell navigation, overlays, palette, language, and notice/message box actions for `AppStore`.

use super::*;

impl AppStore {
    // ── Navigation & Shell Actions ───────────────────────────────────────────

    pub fn open_tab(self, tab: WorkspaceTab) {
        if tab == WorkspaceTab::Settings {
            self.open_settings();
            return;
        }
        self.settings_open.set(false);
        self.company_open.set(false);
        self.active_tab.set(tab);
        match tab {
            WorkspaceTab::Inbox => {
                self.reload_inbox_from_lake();
                self.reload_budget_from_lake();
            }
            WorkspaceTab::Universe => {
                self.reload_universe_from_lake();
            }
            WorkspaceTab::Industry => {
                self.reload_industries_from_disk();
                self.reload_themes_from_disk();
            }
            WorkspaceTab::Baskets | WorkspaceTab::Journal | WorkspaceTab::Settings => {}
        }
        self.sync_alan_stage_for_navigation();
    }

    fn refresh_settings_tab_data(self, tab: SettingsTab, force_storage_rescan: bool) {
        match tab {
            SettingsTab::General => {}
            SettingsTab::Ai => {
                if self.alan_conn_status.with_untracked(|s| s.is_none()) {
                    self.refresh_alan_connection_status();
                }
                if self.budget_report.with_untracked(|r| r.is_none()) {
                    self.reload_budget_from_lake();
                }
            }
            SettingsTab::Data => {
                if !self.storage_scanning.get_untracked()
                    && (force_storage_rescan || self.storage_report.with_untracked(|r| r.is_none()))
                {
                    self.refresh_storage_report();
                }
            }
        }
    }

    pub fn set_settings_tab(self, tab: SettingsTab) {
        self.settings_tab.set(tab);
        self.refresh_settings_tab_data(tab, false);
    }

    pub fn open_settings(self) {
        self.palette_open.set(false);
        self.message_box_open.set(false);
        self.settings_open.set(true);
        let tab = self.settings_tab.get_untracked();
        self.refresh_settings_tab_data(tab, true);
    }

    pub fn close_settings(self) {
        self.settings_open.set(false);
    }

    pub fn toggle_settings(self) {
        if self.settings_open.get_untracked() {
            self.close_settings();
        } else {
            self.open_settings();
        }
    }

    pub fn open_company(self, ticker: &str, tab: CompanyViewTab) {
        let redirected_alan = tab == CompanyViewTab::DeepResearchAlan;
        let effective_tab = if redirected_alan {
            CompanyViewTab::FinancialsMemo
        } else {
            tab
        };
        self.company_view_tab.set(effective_tab);
        self.company_open.set(true);
        self.load_selection(ticker);
        if redirected_alan {
            let norm = self
                .selected_ticker
                .get_untracked()
                .trim()
                .to_ascii_uppercase();
            let scope = if norm.is_empty() {
                AlanScope::Portfolio
            } else {
                AlanScope::Company(norm)
            };
            self.open_alan_for_scope(scope, AlanCanvasTab::Interrogate);
        } else {
            self.sync_alan_stage_for_navigation();
        }
    }

    pub fn open_selected_company(self, tab: CompanyViewTab) {
        let ticker = self.selected_ticker.get_untracked();
        if ticker.trim().is_empty() {
            let l = self.lang.get_untracked();
            self.set_info_notice(
                l.t(
                    "当前未选中公司，请先从能力圈或收件箱选择标的",
                    "No company selected — pick one from Circle or Inbox first",
                )
                .to_owned(),
            );
            return;
        }
        let redirected_alan = tab == CompanyViewTab::DeepResearchAlan;
        let effective_tab = if redirected_alan {
            CompanyViewTab::FinancialsMemo
        } else {
            tab
        };
        self.company_view_tab.set(effective_tab);
        self.company_open.set(true);
        self.reload_research_desk_context(&ticker);
        if redirected_alan {
            self.open_alan_for_scope(
                AlanScope::Company(ticker.trim().to_ascii_uppercase()),
                AlanCanvasTab::Interrogate,
            );
        } else {
            self.sync_alan_stage_for_navigation();
        }
    }

    pub fn open_company_contextual(self, ticker: &str) {
        self.open_company(ticker, CompanyViewTab::FinancialsMemo);
    }

    pub fn close_company_overlay(self) {
        self.company_open.set(false);
        self.sync_alan_stage_for_navigation();
    }

    pub fn toggle_palette(self) {
        let open = !self.palette_open.get_untracked();
        if open {
            self.message_box_open.set(false);
            self.settings_open.set(false);
        }
        self.palette_auto_focus
            .set(open && !nsh_ui_sdk::is_agent_action_in_progress());
        self.palette_open.set(open);
        self.palette_query.set(String::new());
        self.palette_cursor.set(0);
        self.palette_expanded_groups.set(HashSet::new());
    }

    pub fn open_palette(self) {
        self.message_box_open.set(false);
        self.settings_open.set(false);
        self.palette_auto_focus
            .set(!nsh_ui_sdk::is_agent_action_in_progress());
        self.palette_open.set(true);
        self.palette_query.set(String::new());
        self.palette_cursor.set(0);
        self.palette_expanded_groups.set(HashSet::new());
    }

    pub fn close_palette(self) {
        self.palette_auto_focus.set(false);
        self.palette_open.set(false);
        self.palette_query.set(String::new());
        self.palette_cursor.set(0);
        self.palette_expanded_groups.set(HashSet::new());
    }

    pub fn toggle_palette_group(self, group: &str) {
        self.palette_expanded_groups.update(|groups| {
            if !groups.remove(group) {
                groups.insert(group.to_owned());
            }
        });
    }

    pub fn toggle_sidebar(self) {
        self.alan_sidebar_auto_collapsed.set(false);
        self.sidebar_collapsed
            .set(!self.sidebar_collapsed.get_untracked());
    }

    pub fn toggle_message_box(self) {
        let open = !self.message_box_open.get_untracked();
        if open {
            self.settings_open.set(false);
            self.palette_open.set(false);
        }
        self.message_box_open.set(open);
    }

    pub fn close_message_box(self) {
        self.message_box_open.set(false);
    }

    pub fn set_language(self, lang: UiLang) {
        if let Err(err) = app_config::write_ui_language(lang) {
            let cur = self.lang.get_untracked();
            self.set_error_notice(format!(
                "{}: {err:#}",
                cur.t("保存语言设置失败", "Failed to save language preference")
            ));
            return;
        }
        self.lang.set(lang);
        self.set_info_notice(
            lang.t(
                "已切换界面语言为中文",
                "Interface language switched to English",
            )
            .to_owned(),
        );
    }

    pub fn show_about_notice(self) {
        let l = self.lang.get_untracked();
        let ch = self.update_channel.get_untracked();
        let root = self.paths.get_untracked().repo_root;
        self.set_info_notice(format!(
            "Project M3 (Money · Making · Machine) v{} ({}) · Apache-2.0 · {}: {}",
            update::current_binary_version(),
            ch.as_str(),
            l.t("工作区", "Workspace"),
            root.display()
        ));
    }

    pub fn show_m3_engraving_notice(self) {
        let l = self.lang.get_untracked();
        self.set_info_notice(
            l.t(
                "M³ = Money · Making · Machine — 机器读完 6,000 家财报，你只挥击甜区好球。",
                "M³ = Money · Making · Machine — The machine reads 6,000 filings; you swing at fat pitches.",
            )
            .to_owned(),
        );
    }

    pub fn show_budget_status_notice(self) {
        self.reload_budget_from_lake();
        let l = self.lang.get_untracked();
        if let Some(b) = self.budget_report.get_untracked() {
            let used = b.usage.total_cost_usd.round_dp(4).normalize();
            let limit = b.config.monthly_budget_usd.round_dp(2).normalize();
            let rem = b.remaining_monthly_usd.round_dp(4).normalize();
            let tok_used = b
                .usage
                .total_input_tokens
                .saturating_add(b.usage.total_output_tokens);
            self.set_info_notice(match l {
                UiLang::Zh => format!(
                    "本月 AI 预算 ({})：已用 ${used} / ${limit}（剩余 ${rem} · Token {tok_used} / {} · 完成 {} / 拦截 {}）",
                    b.usage.month_utc,
                    b.config.monthly_token_limit,
                    b.usage.completed_runs,
                    b.usage.blocked_runs
                ),
                UiLang::En => format!(
                    "AI Budget ({}): used ${used} / ${limit} (rem ${rem} · tokens {tok_used} / {} · ok {} / blocked {})",
                    b.usage.month_utc,
                    b.config.monthly_token_limit,
                    b.usage.completed_runs,
                    b.usage.blocked_runs
                ),
            });
        } else {
            self.set_error_notice(
                l.t("无法读取 AI 预算状态", "Unable to read AI budget status")
                    .to_owned(),
            );
        }
    }

    fn push_stored_message(self, is_error: bool, message: &str) {
        let already_head = self.messages.with_untracked(|list| {
            list.first()
                .is_some_and(|head| head.is_error == is_error && head.message == message)
        });
        if already_head {
            return;
        }
        let next_id = self.message_seq.with(|seq| {
            *seq = seq.wrapping_add(1);
            *seq
        });
        let entry = StoredAppMessage {
            id: next_id,
            is_error,
            message: message.to_owned(),
        };
        self.messages.update(|list| {
            list.insert(0, entry);
            if list.len() > 20 {
                list.truncate(20);
            }
        });
    }

    pub fn set_info_notice(self, message: String) {
        self.push_stored_message(false, &message);
        self.notice.set(Some((message, false)));
    }

    pub fn set_error_notice(self, message: String) {
        self.push_stored_message(true, &message);
        self.notice.set(Some((message, true)));
    }

    pub fn dismiss_message(self, id: u64) {
        let mut head_before = None;
        let mut head_after = None;
        self.messages.update(|list| {
            head_before = list.first().cloned();
            list.retain(|m| m.id != id);
            head_after = list.first().cloned();
        });
        if head_after.is_none() {
            self.notice.set(None);
        } else if let Some(prev) = head_before
            && prev.id == id
        {
            self.notice.update(|cur| {
                if let Some((msg, err)) = cur.as_ref()
                    && *err == prev.is_error
                    && *msg == prev.message
                {
                    *cur = None;
                }
            });
        }
    }

    pub fn clear_messages(self) {
        self.messages.set(Vec::new());
        self.notice.set(None);
    }

    pub fn clear_notice(self) {
        let first_id = self
            .messages
            .with_untracked(|list| list.first().map(|m| m.id));
        if let Some(id) = first_id {
            self.dismiss_message(id);
        } else {
            self.notice.set(None);
        }
    }

    /// Collects Circle tags & counts from current reports.
    pub fn circle_tags(self) -> Vec<(String, usize)> {
        self.reports.with(|reps| collect_circle_tags(reps))
    }

    /// Builds `PaletteItem` entries for the `⌘K` Command Palette.
    pub fn build_palette_items(self) -> Vec<PaletteItem> {
        crate::palette::build_palette_items_from_store(self)
    }
}

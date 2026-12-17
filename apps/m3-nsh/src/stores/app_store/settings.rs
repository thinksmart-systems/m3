//! Storage management, workspace switching, budget config, and Alan connection settings for `AppStore`.

use super::*;

impl AppStore {
    /// Scans local workspace & updater storage usage on a background thread.
    pub fn refresh_storage_report(self) {
        if self.storage_scanning.get_untracked() {
            return;
        }
        let paths = self.paths.get_untracked();
        let expected_root = paths.repo_root.clone();
        let updater_dir = app_config::updater_dir().ok();
        self.storage_scanning.set(true);

        run_blocking_result(
            move || storage::scan_workspace_storage(&paths, updater_dir.as_deref()),
            move |report| {
                if self.paths.get_untracked().repo_root != expected_root {
                    return;
                }
                self.storage_scanning.set(false);
                self.storage_report.set(Some(report));
            },
        );
    }

    /// Safely cleans a rebuildable local storage bucket and updates Settings telemetry.
    pub fn clean_storage_category(self, category: StorageCategory) {
        let l = self.lang.get_untracked();
        if !category.is_cleanable() {
            return;
        }
        if self.sync_running.get_untracked()
            || self.universe_syncing.get_untracked()
            || self.inbox_catching_up.get_untracked()
            || self.themes_syncing.get_untracked()
        {
            self.set_info_notice(
                l.t(
                    "同步进行中，请等待同步完成后再清理",
                    "Sync in progress — wait before cleaning",
                )
                .to_owned(),
            );
            return;
        }
        if self.storage_cleaning.get_untracked().is_some() {
            return;
        }

        let paths = self.paths.get_untracked();
        let expected_root = paths.repo_root.clone();
        let updater_dir = app_config::updater_dir().ok();
        self.storage_cleaning.set(Some(category));

        run_blocking_result(
            move || {
                let freed =
                    storage::clean_storage_category(&paths, updater_dir.as_deref(), category)
                        .map_err(|e| format!("{e:#}"))?;
                let report = storage::scan_workspace_storage(&paths, updater_dir.as_deref());
                Ok::<(u64, StorageReport), String>((freed, report))
            },
            move |res| {
                self.storage_cleaning.set(None);
                let l = self.lang.get_untracked();
                match res {
                    Ok((freed, report)) => {
                        if self.paths.get_untracked().repo_root == expected_root {
                            self.storage_report.set(Some(report));
                            let p = self.paths.get_untracked();
                            self.backup.refresh_cleanup_preview_if_loaded(p);
                            if matches!(
                                category,
                                StorageCategory::DuckDbLakehouse | StorageCategory::QuotesAndCache
                            ) {
                                self.reload_all();
                                self.reload_universe_from_lake();
                                self.reload_inbox_from_lake();
                            }
                        }
                        let b = storage::format_bytes(freed);
                        self.set_info_notice(format!("{} {b}", l.t("已释放", "Freed")));
                    }
                    Err(err) => {
                        let fail = l.t("清理失败", "Cleanup failed");
                        self.set_error_notice(format!("{fail}: {err}"));
                    }
                }
            },
        );
    }
    // ── Workspace Switch & Settings ──────────────────────────────────────────
    pub fn switch_workspace_to(self, dir: &Path) {
        let l = self.lang.get_untracked();
        match app_config::ensure_initialized_workspace(dir)
            .and_then(|canon| app_config::write_workspace_root(&canon))
        {
            Ok(canonical) => {
                self.alan_handle.with(|opt| {
                    if let Some(h) = opt {
                        h.shutdown();
                    }
                });
                self.alan_handle.replace(None);
                self.paths.set(WorkspacePaths::from_root(canonical.clone()));
                self.selected_ticker.set(String::new());
                self.company_open.set(false);
                self.onboarding_dismissed.set(false);
                self.reload_all();
                let p = self.paths.get_untracked();
                self.m2.reset_for_workspace(p, String::new());
                self.backup.reset_for_workspace();
                self.discovery.reset_for_workspace();
                self.refresh_storage_report();
                let msg = l.t("已切换工作区至", "Switched workspace to");
                self.set_info_notice(format!("{msg}: {}", canonical.display()));
            }
            Err(err) => {
                let fail = l.t("切换工作区失败", "Failed to switch workspace");
                self.set_error_notice(format!("{fail}: {err:#}"));
            }
        }
    }
    pub fn reset_workspace_to_default(self) {
        let l = self.lang.get_untracked();
        let res = app_config::clear_workspace_root()
            .and_then(|()| app_config::default_workspace_dir())
            .and_then(|dir| app_config::ensure_initialized_workspace(&dir));
        match res {
            Ok(canonical) => {
                self.alan_handle.with(|opt| {
                    if let Some(h) = opt {
                        h.shutdown();
                    }
                });
                self.alan_handle.replace(None);
                self.paths.set(WorkspacePaths::from_root(canonical.clone()));
                self.selected_ticker.set(String::new());
                self.company_open.set(false);
                self.onboarding_dismissed.set(false);
                self.reload_all();
                self.m2
                    .reset_for_workspace(self.paths.get_untracked(), String::new());
                self.backup.reset_for_workspace();
                self.discovery.reset_for_workspace();
                self.refresh_storage_report();
                let reset_msg = l.t(
                    "已恢复默认空白工作区",
                    "Reset to default standalone workspace",
                );
                self.set_info_notice(format!("{reset_msg}: {}", canonical.display()));
            }
            Err(err) => {
                let fail = l.t("恢复默认工作区失败", "Failed to reset workspace");
                self.set_error_notice(format!("{fail}: {err:#}"));
            }
        }
    }

    pub fn update_budget_config(self, f: impl FnOnce(&mut BudgetConfig)) {
        let l = self.lang.get_untracked();
        let paths = self.paths.get_untracked();
        let mut next = self.budget_config.get_untracked();
        f(&mut next);
        match budget::save_budget_config(&paths, &next) {
            Ok(()) => {
                self.budget_config.set(next.clone());
                self.settings_monthly_budget_draft
                    .set(next.monthly_budget_usd.to_string());
                self.settings_monthly_tokens_draft
                    .set(next.monthly_token_limit.to_string());
                self.reload_budget_from_lake();
                self.set_info_notice(
                    l.t(
                        "已保存 AI 预算配置到 workbench/budget.json",
                        "Saved AI budget configuration to workbench/budget.json",
                    )
                    .to_owned(),
                );
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("保存预算配置失败", "Failed to save budget config")
                ));
            }
        }
    }

    pub fn apply_budget_drafts(self) {
        let l = self.lang.get_untracked();
        let usd_raw = self.settings_monthly_budget_draft.get_untracked();
        let tok_raw = self.settings_monthly_tokens_draft.get_untracked();
        let usd = usd_raw.trim().parse::<Decimal>();
        let toks = tok_raw.trim().parse::<u64>();
        match (usd, toks) {
            (Ok(u), Ok(t)) if u >= Decimal::ZERO => {
                self.update_budget_config(|cfg| {
                    cfg.monthly_budget_usd = u;
                    cfg.monthly_token_limit = t;
                });
            }
            _ => {
                self.set_error_notice(
                    l.t(
                        "请输入有效的月度美元上限与 Token 上限",
                        "Enter valid monthly USD and token limits",
                    )
                    .to_owned(),
                );
            }
        }
    }

    // ── Alan Connection Setup ────────────────────────────────────────────────

    fn populate_alan_drafts_from_profile(
        self,
        profile: &AlanConnectionProfileSummary,
        provider: AlanConnectionProvider,
    ) {
        self.alan_conn_provider.set(provider);
        self.alan_conn_profile_id_draft.set(profile.id.clone());
        self.alan_conn_model_draft.set(
            profile
                .model
                .clone()
                .unwrap_or_else(|| provider.default_model().to_owned()),
        );
        let custom_base = if provider.uses_base_url() {
            profile
                .base_url
                .as_deref()
                .filter(|url| *url != provider.default_base_url())
                .unwrap_or("")
        } else {
            ""
        };
        self.alan_conn_base_url_draft.set(custom_base.to_owned());
        self.alan_conn_project_id_draft
            .set(profile.project_id.clone().unwrap_or_default());
        self.alan_conn_location_draft.set(
            profile
                .location
                .clone()
                .unwrap_or_else(|| provider.default_location().to_owned()),
        );
    }

    /// Applies an updated [`AlanConnectionStatus`] snapshot and syncs form drafts
    /// to the active or first supported profile when available.
    pub fn apply_alan_connection_status(self, status: AlanConnectionStatus) {
        let preferred = status
            .active_profile()
            .and_then(|p| {
                AlanConnectionProvider::parse(&p.provider)
                    .ok()
                    .map(|prov| (p, prov))
            })
            .or_else(|| {
                status.profiles.iter().find_map(|p| {
                    AlanConnectionProvider::parse(&p.provider)
                        .ok()
                        .map(|prov| (p, prov))
                })
            });

        if let Some((profile, provider)) = preferred {
            self.populate_alan_drafts_from_profile(profile, provider);
        }
        self.alan_conn_status.set(Some(status));
    }

    /// Switches the selected Alan provider in the Settings form and updates default drafts.
    pub fn select_alan_conn_provider(self, provider: AlanConnectionProvider) {
        self.alan_conn_provider.set(provider);
        self.alan_conn_feedback.set(None);
        self.alan_conn_api_key_draft.set(String::new());

        let existing = self.alan_conn_status.with_untracked(|opt| {
            opt.as_ref().and_then(|st| {
                st.profiles
                    .iter()
                    .find(|p| p.provider == provider.as_str() && p.is_default)
                    .or_else(|| st.profiles.iter().find(|p| p.provider == provider.as_str()))
                    .cloned()
            })
        });

        if let Some(profile) = existing {
            self.populate_alan_drafts_from_profile(&profile, provider);
            return;
        }

        let cur_id = self.alan_conn_profile_id_draft.get_untracked();
        let is_any_default_id = AlanConnectionProvider::ALL
            .iter()
            .any(|p| cur_id.trim() == p.default_profile_id());
        if cur_id.trim().is_empty() || is_any_default_id {
            self.alan_conn_profile_id_draft
                .set(provider.default_profile_id().to_owned());
        }
        let cur_model = self.alan_conn_model_draft.get_untracked();
        let is_any_default_model = AlanConnectionProvider::ALL
            .iter()
            .any(|p| cur_model.trim() == p.default_model());
        if cur_model.trim().is_empty() || is_any_default_model {
            self.alan_conn_model_draft
                .set(provider.default_model().to_owned());
        }
        let cur_base = self.alan_conn_base_url_draft.get_untracked();
        let is_any_default_base = AlanConnectionProvider::ALL
            .iter()
            .any(|p| cur_base.trim() == p.default_base_url());
        if !provider.uses_base_url() || is_any_default_base {
            self.alan_conn_base_url_draft.set(String::new());
        }
        if provider == AlanConnectionProvider::GoogleVertex {
            let cur_loc = self.alan_conn_location_draft.get_untracked();
            if cur_loc.trim().is_empty() {
                self.alan_conn_location_draft
                    .set(provider.default_location().to_owned());
            }
        }
    }

    /// Reloads Alan's canonical connection status off-thread.
    pub fn refresh_alan_connection_status(self) {
        run_blocking_result(alan_connection::list_alan_connection_status, move |res| {
            if let Ok(status) = res {
                self.apply_alan_connection_status(status);
            }
        });
    }

    /// Saves the current Alan connection form into Alan's canonical System & Host Stores
    /// and sets the profile as Alan's default.
    pub fn save_alan_connection(self) {
        if self.alan_conn_saving.get_untracked() || self.alan_conn_logging_in.get_untracked() {
            return;
        }

        let provider = self.alan_conn_provider.get_untracked();
        let profile_id = self.alan_conn_profile_id_draft.get_untracked();
        let model = self.alan_conn_model_draft.get_untracked();
        let base_url_raw = self.alan_conn_base_url_draft.get_untracked();
        let api_key_raw = self.alan_conn_api_key_draft.get_untracked();
        let project_id_raw = self.alan_conn_project_id_draft.get_untracked();
        let location_raw = self.alan_conn_location_draft.get_untracked();

        let req = SaveAlanConnectionRequest {
            provider,
            profile_id,
            model,
            base_url: (provider.uses_base_url() && !base_url_raw.trim().is_empty())
                .then_some(base_url_raw),
            api_key: (!api_key_raw.trim().is_empty()).then_some(api_key_raw),
            project_id: (!project_id_raw.trim().is_empty()).then_some(project_id_raw),
            location: (!location_raw.trim().is_empty()).then_some(location_raw),
            set_as_default: true,
        };

        self.alan_conn_saving.set(true);
        self.alan_conn_feedback.set(None);

        run_blocking_result(
            move || -> Result<(AlanConnectionProfileSummary, AlanConnectionStatus), String> {
                let saved =
                    alan_connection::save_alan_connection(&req).map_err(|e| format!("{e:#}"))?;
                let status =
                    alan_connection::list_alan_connection_status().map_err(|e| format!("{e:#}"))?;
                Ok((saved, status))
            },
            move |res| {
                self.alan_conn_saving.set(false);
                let l = self.lang.get_untracked();
                match res {
                    Ok((saved, status)) => {
                        self.alan_conn_api_key_draft.set(String::new());
                        self.apply_alan_connection_status(status);
                        let msg = match l {
                            UiLang::Zh => format!(
                                "已保存并设为默认连接：{} ({})",
                                saved.id,
                                saved.model.as_deref().unwrap_or(&saved.provider)
                            ),
                            UiLang::En => format!(
                                "Saved & set default: {} ({})",
                                saved.id,
                                saved.model.as_deref().unwrap_or(&saved.provider)
                            ),
                        };
                        self.alan_conn_feedback.set(Some((msg.clone(), false)));
                        self.set_info_notice(msg);
                    }
                    Err(err) => {
                        let msg = format!(
                            "{}: {err}",
                            l.t("保存 Alan 连接失败", "Failed to save Alan connection")
                        );
                        self.alan_conn_feedback.set(Some((msg.clone(), true)));
                        self.set_error_notice(msg);
                    }
                }
            },
        );
    }

    /// Launches interactive browser OAuth/ADC sign-in for ChatGPT, OpenRouter, or Vertex AI.
    pub fn start_alan_browser_login(self) {
        if self.alan_conn_logging_in.get_untracked() || self.alan_conn_saving.get_untracked() {
            return;
        }
        let provider = self.alan_conn_provider.get_untracked();
        if !provider.supports_browser_login() {
            return;
        }

        let profile_id = self.alan_conn_profile_id_draft.get_untracked();
        let model = self.alan_conn_model_draft.get_untracked();
        let base_url_raw = self.alan_conn_base_url_draft.get_untracked();
        let project_id_raw = self.alan_conn_project_id_draft.get_untracked();
        let location_raw = self.alan_conn_location_draft.get_untracked();

        let req = BrowserLoginAlanConnectionRequest {
            provider,
            profile_id,
            model,
            base_url: (provider.uses_base_url() && !base_url_raw.trim().is_empty())
                .then_some(base_url_raw),
            project_id: (!project_id_raw.trim().is_empty()).then_some(project_id_raw),
            location: (!location_raw.trim().is_empty()).then_some(location_raw),
            set_as_default: true,
        };

        let l = self.lang.get_untracked();
        self.alan_conn_logging_in.set(true);
        let hint = match l {
            UiLang::Zh => format!("正在打开浏览器完成 {} 授权…", provider.display_name()),
            UiLang::En => format!("Opening browser for {} sign-in…", provider.display_name()),
        };
        self.alan_conn_feedback.set(Some((hint, false)));

        run_blocking_result(
            move || -> Result<(AlanConnectionBrowserLoginResult, AlanConnectionStatus), String> {
                let res = alan_connection::browser_login_alan_connection(&req)
                    .map_err(|e| format!("{e:#}"))?;
                let status =
                    alan_connection::list_alan_connection_status().map_err(|e| format!("{e:#}"))?;
                Ok((res, status))
            },
            move |res| {
                self.alan_conn_logging_in.set(false);
                let l = self.lang.get_untracked();
                match res {
                    Ok((outcome, status)) => {
                        self.alan_conn_api_key_draft.set(String::new());
                        self.apply_alan_connection_status(status);
                        let msg = outcome.message;
                        self.alan_conn_feedback.set(Some((msg.clone(), false)));
                        self.set_info_notice(msg);
                    }
                    Err(err) => {
                        let msg = format!(
                            "{}: {err}",
                            l.t("浏览器登录未完成", "Browser sign-in failed")
                        );
                        self.alan_conn_feedback.set(Some((msg.clone(), true)));
                        self.set_error_notice(msg);
                    }
                }
            },
        );
    }

    /// Tests connectivity for the configured Alan connection profile off-thread.
    pub fn test_alan_connection(self) {
        if self.alan_conn_testing.get_untracked() {
            return;
        }

        let draft_id = self.alan_conn_profile_id_draft.get_untracked();
        let target_profile = self.alan_conn_status.with_untracked(|opt| {
            let trimmed = draft_id.trim();
            if let Some(st) = opt
                && !trimmed.is_empty()
                && st.profiles.iter().any(|p| p.id == trimmed)
            {
                return Some(trimmed.to_owned());
            }
            None
        });

        self.alan_conn_testing.set(true);
        self.alan_conn_feedback.set(None);

        run_blocking_result(
            move || -> Result<AlanConnectionTestResult, String> {
                alan_connection::test_alan_connection(target_profile.as_deref())
                    .map_err(|e| format!("{e:#}"))
            },
            move |res| {
                self.alan_conn_testing.set(false);
                let l = self.lang.get_untracked();
                match res {
                    Ok(report) => {
                        let msg = match l {
                            UiLang::Zh => format!(
                                "连接测试成功：{} · HTTP {} ({}ms)",
                                report.profile_id, report.status_code, report.latency_ms
                            ),
                            UiLang::En => format!(
                                "Connection OK: {} · HTTP {} ({}ms)",
                                report.profile_id, report.status_code, report.latency_ms
                            ),
                        };
                        self.alan_conn_feedback.set(Some((msg.clone(), false)));
                        self.set_info_notice(msg);
                    }
                    Err(err) => {
                        let msg = format!(
                            "{}: {err}",
                            l.t("Alan 连接测试失败", "Alan connection test failed")
                        );
                        self.alan_conn_feedback.set(Some((msg.clone(), true)));
                        self.set_error_notice(msg);
                    }
                }
            },
        );
    }
}

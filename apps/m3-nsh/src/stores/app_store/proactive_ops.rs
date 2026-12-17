//! Proactive watchdog catchup, calm briefings, and background loop for `AppStore`.

use super::*;

impl AppStore {
    // ── Proactive Watchdog & Calm Briefings (Branches A & B) ─────────────────

    pub(super) fn apply_proactive_snapshot(
        self,
        briefings: Vec<CircleBriefing>,
        signal_triages: Vec<SignalTriageRecord>,
    ) {
        let has_briefings = !briefings.is_empty();
        if !self.inbox_view_mode_user_override.get_untracked() {
            self.inbox_view_mode
                .set(resolve_default_inbox_view_mode(has_briefings));
        }
        let period = self.briefing_period.get_untracked();
        let current_id = self.selected_briefing_id.get_untracked();
        let still_exists = current_id
            .as_deref()
            .is_some_and(|id| briefings.iter().any(|b| b.briefing_id == id));
        if !still_exists {
            let next_id = briefings
                .iter()
                .find(|b| b.period == period)
                .or_else(|| briefings.first())
                .map(|b| b.briefing_id.clone());
            self.selected_briefing_id.set(next_id);
        }
        self.briefings.set(briefings);
        self.signal_triages.set(signal_triages);
    }

    pub(super) fn reload_proactive_from_lake_sync(self) {
        if !can_open_duckdb_read_only(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
        ) {
            return;
        }
        let paths = self.paths.get_untracked();
        let (briefings, triages) = match LakeDb::open_read_only_if_exists(&paths) {
            Ok(Some(db)) => (
                db.list_circle_briefings(None, 24).unwrap_or_default(),
                db.list_signal_triages(None, None, 200).unwrap_or_default(),
            ),
            _ => durable_research::load_proactive_snapshot(&paths),
        };
        self.apply_proactive_snapshot(briefings, triages);
    }

    /// Refreshes `briefings` and `signal_triages` off-thread without blocking the UI thread.
    pub fn refresh_proactive_data(self) {
        if !can_open_duckdb_read_only(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
        ) {
            return;
        }
        let paths = self.paths.get_untracked();
        let expected_root = paths.repo_root.clone();
        run_blocking_result(
            move || {
                let Ok(Some(db)) = LakeDb::open_read_only_if_exists(&paths) else {
                    return durable_research::load_proactive_snapshot(&paths);
                };
                let briefings = db.list_circle_briefings(None, 24).unwrap_or_default();
                let triages = db.list_signal_triages(None, None, 200).unwrap_or_default();
                (briefings, triages)
            },
            move |(briefings, triages)| {
                if self.paths.get_untracked().repo_root != expected_root {
                    return;
                }
                self.apply_proactive_snapshot(briefings, triages);
            },
        );
    }

    pub fn set_inbox_view_mode(self, mode: InboxViewMode) {
        self.inbox_view_mode_user_override.set(true);
        self.inbox_view_mode.set(mode);
        self.sync_alan_scope_to_context();
    }

    pub fn set_briefing_period(self, period: BriefingPeriod) {
        self.briefing_period.set(period);
        let matching_id = self.briefings.with_untracked(|list| {
            list.iter()
                .find(|b| b.period == period)
                .map(|b| b.briefing_id.clone())
        });
        if matching_id.is_some() {
            self.selected_briefing_id.set(matching_id);
        }
        self.sync_alan_scope_to_context();
    }

    pub fn select_briefing(self, briefing_id: &str) {
        self.selected_briefing_id.set(Some(briefing_id.to_owned()));
        self.sync_alan_scope_to_context();
    }

    pub fn toggle_inbox_noise_expanded(self) {
        self.inbox_noise_expanded.update(|v| *v = !*v);
    }

    /// Runs L1.5 Circle Filing Watchdog triage (strictly `WATCH + IN`) followed by
    /// Calm Briefing generation, respecting re-entry guards and daily/monthly quotas.
    pub fn run_proactive_catchup(self) {
        let l = self.lang.get_untracked();
        if self.proactive_running.get_untracked() {
            return;
        }
        if !can_start_duckdb_writer(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
            self.sync_running.get_untracked(),
        ) {
            self.set_info_notice(
                l.t(
                    "后台同步任务正在进行中，请稍候再巡检能力圈",
                    "Another background sync is active; try Circle catch-up in a moment",
                )
                .to_owned(),
            );
            return;
        }

        let paths = self.paths.get_untracked();
        let expected_root = paths.repo_root.clone();
        let period = self.briefing_period.get_untracked();
        let cfg = self.budget_config.get_untracked();
        let triage_limit = cfg.daily_triage_quota;

        self.proactive_running.set(true);
        self.set_info_notice(
            l.t(
                "Alan 正在巡检能力圈公告并生成简报…",
                "Alan is checking Circle filings and updating briefing…",
            )
            .to_owned(),
        );

        struct ProactiveCatchupOutcome {
            triage_summary: TriageRunSummary,
            briefing: CircleBriefing,
            briefings: Vec<CircleBriefing>,
            triages: Vec<SignalTriageRecord>,
            budget_report: Option<BudgetStatusReport>,
        }

        run_blocking_or_err(
            move || -> Result<ProactiveCatchupOutcome, String> {
                let lake = LakeDb::open(&paths).map_err(|e| format!("{e:#}"))?;
                let triage_summary =
                    proactive::run_l15_circle_triage_blocking(&paths, &lake, triage_limit, false)
                        .map_err(|e| format!("{e:#}"))?;
                let briefing =
                    proactive::generate_and_save_briefing_blocking(&paths, &lake, period, l, true)
                        .map_err(|e| format!("{e:#}"))?;
                let briefings = lake.list_circle_briefings(None, 24).unwrap_or_default();
                let triages = lake
                    .list_signal_triages(None, None, 200)
                    .unwrap_or_default();
                let budget_report = lake.budget_status_report(&paths).ok();
                Ok(ProactiveCatchupOutcome {
                    triage_summary,
                    briefing,
                    briefings,
                    triages,
                    budget_report,
                })
            },
            move |outcome| {
                self.proactive_running.set(false);
                let l = self.lang.get_untracked();
                match outcome {
                    Ok(Ok(res)) => {
                        if self.paths.get_untracked().repo_root != expected_root {
                            return;
                        }
                        self.apply_proactive_snapshot(res.briefings, res.triages);
                        self.selected_briefing_id
                            .set(Some(res.briefing.briefing_id.clone()));
                        self.inbox_view_mode.set(InboxViewMode::Briefing);
                        if let Some(report) = res.budget_report {
                            self.budget_report.set(Some(report));
                        }
                        let evaluated = res.triage_summary.evaluated;
                        let alerts = res.triage_summary.falsification_alert_count;
                        let headline = res.briefing.headline;
                        self.set_info_notice(match l {
                            UiLang::Zh => format!(
                                "能力圈巡检完成 · 初筛 {evaluated} 条（证伪预警 {alerts}）· {headline}"
                            ),
                            UiLang::En => format!(
                                "Circle catch-up complete · triaged {evaluated} ({alerts} falsification alerts) · {headline}"
                            ),
                        });
                    }
                    Ok(Err(err)) | Err(err) => {
                        self.set_error_notice(format!(
                            "{}: {err}",
                            l.t("能力圈巡检失败", "Circle catch-up failed")
                        ));
                    }
                }
            },
        );
    }

    /// Generates and persists a Calm Briefing for `period` (with optional single Alan summary).
    pub fn generate_briefing_now(self, period: BriefingPeriod, allow_llm_summary: bool) {
        let l = self.lang.get_untracked();
        self.briefing_period.set(period);
        if self.proactive_running.get_untracked() {
            return;
        }
        if !can_start_duckdb_writer(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
            self.sync_running.get_untracked(),
        ) {
            self.set_info_notice(
                l.t(
                    "后台同步任务正在进行中，请稍候再生成简报",
                    "Another background sync is active; try generating briefing in a moment",
                )
                .to_owned(),
            );
            return;
        }

        let paths = self.paths.get_untracked();
        let expected_root = paths.repo_root.clone();
        self.proactive_running.set(true);

        struct BriefingGenerationOutcome {
            briefing: CircleBriefing,
            briefings: Vec<CircleBriefing>,
            triages: Vec<SignalTriageRecord>,
            budget_report: Option<BudgetStatusReport>,
        }

        run_blocking_or_err(
            move || -> Result<BriefingGenerationOutcome, String> {
                let lake = LakeDb::open(&paths).map_err(|e| format!("{e:#}"))?;
                let briefing = proactive::generate_and_save_briefing_blocking(
                    &paths,
                    &lake,
                    period,
                    l,
                    allow_llm_summary,
                )
                .map_err(|e| format!("{e:#}"))?;
                let briefings = lake.list_circle_briefings(None, 24).unwrap_or_default();
                let triages = lake
                    .list_signal_triages(None, None, 200)
                    .unwrap_or_default();
                let budget_report = lake.budget_status_report(&paths).ok();
                Ok(BriefingGenerationOutcome {
                    briefing,
                    briefings,
                    triages,
                    budget_report,
                })
            },
            move |outcome| {
                self.proactive_running.set(false);
                let l = self.lang.get_untracked();
                match outcome {
                    Ok(Ok(res)) => {
                        if self.paths.get_untracked().repo_root != expected_root {
                            return;
                        }
                        self.apply_proactive_snapshot(res.briefings, res.triages);
                        self.selected_briefing_id
                            .set(Some(res.briefing.briefing_id.clone()));
                        self.inbox_view_mode.set(InboxViewMode::Briefing);
                        if let Some(report) = res.budget_report {
                            self.budget_report.set(Some(report));
                        }
                        self.set_info_notice(res.briefing.headline);
                    }
                    Ok(Err(err)) | Err(err) => {
                        self.set_error_notice(format!(
                            "{}: {err}",
                            l.t("生成简报失败", "Failed to generate briefing")
                        ));
                    }
                }
            },
        );
    }

    /// Saves proactive watchdog & briefing cadence settings to `workbench/budget.json`.
    pub fn save_proactive_settings(
        self,
        enabled: bool,
        daily_triage_quota: usize,
        daily_briefing_summary_quota: usize,
        background_refresh_hours: u64,
    ) {
        let clamped_hours = background_refresh_hours.max(1);
        self.update_budget_config(|cfg| {
            cfg.proactive_triage_enabled = enabled;
            cfg.daily_triage_quota = daily_triage_quota;
            cfg.daily_briefing_summary_quota = daily_briefing_summary_quota;
            cfg.background_refresh_hours = clamped_hours;
        });
    }

    #[cfg(not(test))]
    pub(super) fn start_proactive_background_loop(self) {
        if !os().is_desktop() {
            return;
        }
        crate::stores::async_bridge::spawn_detached(async move {
            let mut last_run = Instant::now();
            loop {
                timer(Duration::from_secs(60)).await;
                let cfg = self.budget_config.get_untracked();
                if !cfg.proactive_triage_enabled {
                    continue;
                }
                let interval = Duration::from_secs(cfg.background_refresh_hours.max(1) * 3600);
                if last_run.elapsed() >= interval
                    && !self.proactive_running.get_untracked()
                    && self.universe_lake_present.get_untracked()
                    && can_start_duckdb_writer(
                        self.universe_syncing.get_untracked(),
                        self.inbox_catching_up.get_untracked(),
                        self.sync_running.get_untracked(),
                    )
                {
                    last_run = Instant::now();
                    self.run_proactive_catchup();
                }
            }
        });
    }
}

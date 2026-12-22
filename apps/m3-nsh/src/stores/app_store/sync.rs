//! Starter pack, lakehouse sync, L1 catchup, and 10-K profile fetch workflows for `AppStore`.

use super::*;

impl AppStore {
    /// Applies the curated starter pack, syncs the 8 classics (~5s), and queues
    /// non-blocking progressive L0 lakehouse synchronization right afterward if L0 is empty.
    pub fn start_starter_pack_and_progressive_l0(self) {
        self.pending_progressive_l0_after_sync.set(true);
        self.start_starter_pack_and_sync();
    }

    /// Applies the curated Berkshire × Munger starter pack, refreshes store state,
    /// switches to Circle Overview, and launches background SEC/price sync.
    pub fn start_starter_pack_and_sync(self) {
        let l = self.lang.get_untracked();
        if self.onboarding_applying.get_untracked()
            || self.sync_running.get_untracked()
            || self.universe_syncing.get_untracked()
        {
            if self.universe_syncing.get_untracked() {
                self.set_info_notice(
                    l.t(
                        "全美股 L0 正在后台同步中，请等待完成后再装载经典能力圈",
                        "US L0 lakehouse is syncing in background; wait until it finishes",
                    )
                    .to_owned(),
                );
            }
            return;
        }
        self.onboarding_applying.set(true);
        self.set_info_notice(
            l.t(
                "正在装载 8 家伯克希尔 × 芒格经典标的…",
                "Loading 8 Berkshire × Munger classic companies…",
            )
            .to_owned(),
        );
        let root = self.paths.get_untracked().repo_root;
        run_blocking_result(
            move || {
                let paths = WorkspacePaths::from_root(root);
                m3_core::starter::apply_starter_pack(&paths).map_err(|e| format!("{e:#}"))
            },
            move |res| {
                self.onboarding_applying.set(false);
                let l = self.lang.get_untracked();
                match res {
                    Ok(report) => {
                        self.reload_from_disk();
                        self.open_tab(WorkspaceTab::Baskets);
                        self.set_info_notice(match l {
                            UiLang::Zh => format!(
                                "已装载 {} 家经典标的（共 {} 家）· 正在后台同步财报、股价与 K 线…",
                                report.added_tickers.len(),
                                report.watchlist_total
                            ),
                            UiLang::En => format!(
                                "Loaded {} classic companies ({} total) · syncing filings, quotes & K-lines…",
                                report.added_tickers.len(),
                                report.watchlist_total
                            ),
                        });
                        self.start_sync();
                    }
                    Err(err) => {
                        self.set_error_notice(format!(
                            "{}: {err}",
                            l.t("装载经典能力圈失败", "Failed to load starter pack")
                        ));
                    }
                }
            },
        );
    }

    // ── Circle Sync (Event-Driven Blocking) ──────────────────────────────────

    pub fn start_sync(self) {
        let l = self.lang.get_untracked();
        if self.sync_running.get_untracked() || self.universe_syncing.get_untracked() {
            if self.universe_syncing.get_untracked() {
                self.set_info_notice(
                    l.t(
                        "全美股 L0 正在后台同步中，请等待完成后再同步自选池",
                        "US L0 lakehouse is syncing in background; wait until it finishes",
                    )
                    .to_owned(),
                );
            }
            return;
        }
        self.sync_running.set(true);
        self.sync_stage.set(Some(
            l.t("SEC EDGAR / 行情同步", "SEC EDGAR / Quote Sync")
                .to_owned(),
        ));
        self.sync_progress.set(Some(0.15));
        self.set_info_notice(
            l.t(
                "正在同步 SEC EDGAR 财报、公开股价与 K 线历史…",
                "Syncing SEC EDGAR filings, market quotes, and price history…",
            )
            .to_owned(),
        );
        let root = self.paths.get_untracked().repo_root;
        let started_root = root.clone();
        run_blocking_result(
            move || {
                let paths = WorkspacePaths::from_root(root);
                crate::stores::sync_review_bridge::run_sync_with_review_hook(&paths)
            },
            move |res| {
                crate::stores::sync_review_bridge::apply_sync_completion(self, &started_root, res);
            },
        );
    }

    // ── L1 Briefing Inbox ────────────────────────────────────────────────────

    pub fn maybe_start_startup_catchup(self) {
        if should_skip_auto_catchup(self.universe_lake_present.get_untracked()) {
            return;
        }
        let bootstrap = self
            .inbox_summary
            .with_untracked(|s| s.as_ref().is_none_or(|x| x.last_sec_bootstrap_ms.is_none()));
        self.spawn_l1_catchup_worker(bootstrap, true);
    }

    pub fn trigger_l1_catchup(self) {
        self.open_tab(WorkspaceTab::Inbox);
        self.start_l1_catchup(false);
    }

    pub fn start_l1_catchup(self, bootstrap: bool) {
        let l = self.lang.get_untracked();
        if !can_start_duckdb_writer(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
            self.sync_running.get_untracked(),
        ) {
            if self.universe_syncing.get_untracked() || self.sync_running.get_untracked() {
                self.set_info_notice(
                    l.t(
                        "其他后台同步任务进行中，请等待完成后再追平事件流",
                        "Another background sync is active; wait until it finishes",
                    )
                    .to_owned(),
                );
            }
            return;
        }
        self.spawn_l1_catchup_worker(bootstrap, false);
    }

    fn spawn_l1_catchup_worker(self, bootstrap: bool, silent_startup: bool) {
        if !can_start_duckdb_writer(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
            self.sync_running.get_untracked(),
        ) {
            return;
        }
        let l = self.lang.get_untracked();
        self.inbox_catching_up.set(true);
        self.inbox_last_auto_catchup_at
            .replace(Some(Instant::now()));
        self.inbox_catchup_progress.set(Some(if silent_startup {
            l.t("启动后台追平 L1 事件流…", "Starting L1 catch-up…")
                .into()
        } else {
            l.t(
                "正在追平 SEC 公告、新闻与语义索引…",
                "Catching up SEC filings, news & semantic index…",
            )
            .into()
        }));
        if !silent_startup {
            self.set_info_notice(
                l.t(
                    "正在后台追平 L1 事件流（SEC 公告 + 候选新闻 + 本地语义索引，0 Flagship Token）…",
                    "Catching up L1 stream in background (SEC filings + news + local index, 0 Flagship Tokens)…",
                )
                .to_owned(),
            );
        }

        let root = self.paths.get_untracked().repo_root;
        run_streamed_blocking(
            move |tx| {
                let paths = WorkspacePaths::from_root(root);
                let opts = EventCatchupOptions {
                    bootstrap,
                    ..EventCatchupOptions::default()
                };
                let res = catchup_events_with_progress(&paths, &opts, |msg| {
                    let _ = tx.send(CatchupMsg::Progress(msg.to_owned()));
                })
                .map_err(|e| format!("{e:#}"));
                let _ = tx.send(CatchupMsg::Finished(Box::new(res)));
            },
            move |msg| match msg {
                CatchupMsg::Progress(p) => {
                    self.inbox_catchup_progress.set(Some(p));
                }
                CatchupMsg::Finished(res) => {
                    let res = *res;
                    self.inbox_catching_up.set(false);
                    self.inbox_catchup_progress.set(None);
                    self.inbox_last_auto_catchup_at
                        .replace(Some(Instant::now()));
                    let l = self.lang.get_untracked();
                    match res {
                        Ok(report) => {
                            crate::stores::sync_review_bridge::refresh_today_after_l1_catchup(self);
                            self.set_info_notice(match l {
                                UiLang::Zh => format!(
                                    "L1 事件流追平完成 · 新增公告 {} / 新闻 {} / 索引 {} 片段 / 信号 {}（未读 {} · {} Flagship Token）",
                                    report.sec_filings_ingested,
                                    report.news_events_ingested,
                                    report.chunks_indexed,
                                    report.signals_created_or_updated,
                                    report.summary.unread_signals,
                                    report.flagship_tokens_used,
                                ),
                                UiLang::En => format!(
                                    "L1 catch-up complete · +{} filings / +{} news / {} chunks / {} signals ({} unread · {} Flagship Tokens)",
                                    report.sec_filings_ingested,
                                    report.news_events_ingested,
                                    report.chunks_indexed,
                                    report.signals_created_or_updated,
                                    report.summary.unread_signals,
                                    report.flagship_tokens_used,
                                ),
                            });
                        }
                        Err(err) => {
                            self.set_error_notice(format!(
                                "{}: {}",
                                l.t("L1 事件流追平失败", "L1 catch-up failed"),
                                crate::format::format_data_source_error(&err, l)
                            ));
                        }
                    }
                }
            },
            move || {
                self.inbox_catching_up.set(false);
            },
        );
    }

    pub fn maybe_schedule_periodic_catchup(self) {
        if should_skip_auto_catchup(self.universe_lake_present.get_untracked()) {
            return;
        }
        let elapsed_ok = self
            .inbox_last_auto_catchup_at
            .with(|opt| opt.is_some_and(|t| t.elapsed() >= AUTO_CATCHUP_INTERVAL));
        if elapsed_ok
            && can_start_duckdb_writer(
                self.universe_syncing.get_untracked(),
                self.inbox_catching_up.get_untracked(),
                self.sync_running.get_untracked(),
            )
        {
            self.spawn_l1_catchup_worker(false, true);
        }
    }

    pub fn trigger_profile_fetch(self, ticker: &str, cik: &str) {
        let l = self.lang.get_untracked();
        if !can_start_duckdb_writer(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
            self.sync_running.get_untracked(),
        ) {
            self.set_info_notice(
                l.t(
                    "后台同步或事件追平进行中，请稍候再拉取 10-K 原文",
                    "Background sync active — try fetching 10-K in a moment",
                )
                .to_owned(),
            );
            return;
        }
        if self.inbox_profile_fetching_ticker.get_untracked().is_some() {
            return;
        }
        let upper = ticker.trim().to_ascii_uppercase();
        let cik_owned = cik.trim().to_owned();
        if upper.is_empty() || cik_owned.is_empty() {
            return;
        }
        self.inbox_profile_fetching_ticker.set(Some(upper.clone()));
        self.set_info_notice(match l {
            UiLang::Zh => format!("正在从 SEC EDGAR 拉取 {upper} 最新 10-K 业务简介…"),
            UiLang::En => format!("Fetching {upper} latest 10-K business profile from SEC…"),
        });

        let root = self.paths.get_untracked().repo_root;
        run_blocking_result(
            move || {
                let paths = WorkspacePaths::from_root(root);
                fetch_company_10k_profile(&paths, &upper, &cik_owned).map_err(|e| format!("{e:#}"))
            },
            move |res: Result<CompanyProfileFetchReport, String>| {
                self.inbox_profile_fetching_ticker.set(None);
                let l = self.lang.get_untracked();
                match res {
                    Ok(rep) => {
                        self.reload_inbox_from_lake();
                        self.reload_inbox_selection_details();
                        self.set_info_notice(match l {
                            UiLang::Zh => format!(
                                "已拉取 {} 10-K 业务简介（{} 个文本片段，0 LLM Token）",
                                rep.ticker, rep.chunks_indexed
                            ),
                            UiLang::En => format!(
                                "Fetched {} 10-K business profile ({} chunks, 0 LLM tokens)",
                                rep.ticker, rep.chunks_indexed
                            ),
                        });
                    }
                    Err(err) => {
                        let detail = crate::format::format_data_source_error(&err, l);
                        self.set_error_notice(match l {
                            UiLang::Zh => format!("拉取 10-K 业务简介失败：{detail}"),
                            UiLang::En => format!("Failed to fetch 10-K profile: {detail}"),
                        });
                    }
                }
            },
        );
    }
}

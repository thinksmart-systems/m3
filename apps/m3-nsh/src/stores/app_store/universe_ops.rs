//! Universe radar, lookalike search, universe sync, watch promotion, and themes for `AppStore`.

use super::*;

impl AppStore {
    // ── Universe Radar (L0/L1 DuckDB + Async Lookalike) ───────────────────────

    pub fn trigger_universe_sync(self) {
        self.open_tab(WorkspaceTab::Universe);
        self.start_universe_sync(false);
    }

    pub fn reload_universe_from_lake(self) {
        if self.universe_syncing.get_untracked() {
            return;
        }
        let st = self.universe_state.get_untracked();
        let trimmed_query = st.query.trim().to_owned();
        if st.search_mode == UniverseSearchMode::Similar && !trimmed_query.is_empty() {
            self.run_universe_lookalike_async();
            return;
        }

        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match LakeDb::open_read_only_if_exists(&paths) {
            Ok(None) => {
                self.universe_lake_present.set(false);
                self.universe_summary.set(None);
                self.universe_rows.set(Vec::new());
                self.universe_similar_hits.set(Vec::new());
                self.universe_similar_query_ms.set(None);
                self.universe_strike_zone_ciks.set(HashSet::new());
                self.universe_selected_cik.set(None);
                self.universe_selected_row.set(None);
                self.clear_universe_drawer_details();
                self.universe_error.set(None);
            }
            Ok(Some(db)) => {
                self.universe_lake_present.set(true);
                self.universe_similar_hits.set(Vec::new());
                self.universe_similar_query_ms.set(None);
                let sel_cik = self.universe_selected_cik.get_untracked();
                match db.load_universe_snapshot(&st.to_lake_filter(), sel_cik.as_deref(), 5) {
                    Ok(snapshot) => {
                        self.universe_summary.set(Some(snapshot.summary));
                        self.universe_strike_zone_ciks
                            .set(snapshot.strike_zone_ciks);
                        self.universe_rows
                            .set(apply_ui_row_guards(snapshot.rows, st.require_5y_history));
                        self.universe_error.set(None);
                        self.sync_universe_drawer_selection(&db, snapshot.selected_details);
                    }
                    Err(err) => {
                        self.clear_universe_drawer_details();
                        self.universe_error.set(Some(match l {
                            UiLang::Zh => format!("读取全市场湖仓失败: {err:#}"),
                            UiLang::En => format!("Failed to load Universe lakehouse: {err:#}"),
                        }));
                    }
                }
            }
            Err(err) => {
                self.universe_lake_present
                    .set(paths.lake_db_path().exists());
                self.clear_universe_drawer_details();
                self.universe_error.set(Some(match l {
                    UiLang::Zh => format!("打开 m3.duckdb 失败: {err:#}"),
                    UiLang::En => format!("Failed to open m3.duckdb: {err:#}"),
                }));
            }
        }
    }

    /// Executes Lookalike semantic search on Tokio's blocking pool so the UI never stalls.
    pub fn run_universe_lookalike_async(self) {
        let st = self.universe_state.get_untracked();
        let trimmed_query = st.query.trim().to_owned();
        if trimmed_query.is_empty() {
            self.reload_universe_from_lake();
            return;
        }
        if !can_open_duckdb_read_only(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
        ) {
            return;
        }

        let next_seq = self.universe_search_seq.with(|s| *s + 1);
        self.universe_search_seq.replace(next_seq);
        self.universe_search_running.set(true);

        let paths = self.paths.get_untracked();
        let sim_filter = st.to_similar_filter();
        let as_ticker = st.similar_as_ticker;
        let sel_cik = self.universe_selected_cik.get_untracked();

        run_blocking_result(
            move || {
                let db = match LakeDb::open_read_only_if_exists(&paths) {
                    Ok(Some(db)) => db,
                    Ok(None) => return Ok(None),
                    Err(err) => return Err(format!("open: {err:#}")),
                };
                let summary = db
                    .universe_summary()
                    .map_err(|e| format!("summary: {e:#}"))?;
                let started = Instant::now();
                let hits = db
                    .search_similar(&trimmed_query, as_ticker, &sim_filter)
                    .map_err(|e| format!("search: {e:#}"))?;
                let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                let first_cik = sel_cik
                    .filter(|c| hits.iter().any(|h| h.company.cik == *c))
                    .or_else(|| hits.first().map(|h| h.company.cik.clone()));
                let details = first_cik
                    .as_deref()
                    .and_then(|c| db.load_drawer_details_by_cik(c, 5).ok().flatten());
                Ok(Some((summary, hits, elapsed_ms, details)))
            },
            move |res| {
                let cur_seq = self.universe_search_seq.get();
                if cur_seq != next_seq {
                    return;
                }
                self.universe_search_running.set(false);
                let l = self.lang.get_untracked();
                match res {
                    Ok(None) => {
                        self.universe_lake_present.set(false);
                        self.universe_summary.set(None);
                        self.universe_rows.set(Vec::new());
                        self.universe_similar_hits.set(Vec::new());
                        self.universe_similar_query_ms.set(None);
                        self.clear_universe_drawer_details();
                    }
                    Ok(Some((summary, hits, elapsed_ms, details))) => {
                        self.universe_lake_present.set(true);
                        self.universe_summary.set(Some(summary));
                        self.universe_similar_query_ms.set(Some(elapsed_ms));
                        let rows: Vec<UniverseRow> =
                            hits.iter().map(|h| h.company.clone()).collect();
                        self.universe_rows.set(rows.clone());
                        self.universe_similar_hits.set(hits);
                        self.universe_error.set(None);
                        if let Some(d) = details {
                            self.universe_selected_cik.set(Some(d.row.cik.clone()));
                            let idx = rows.iter().position(|r| r.cik == d.row.cik).unwrap_or(0);
                            self.universe_state.update(|s| s.cursor_index = idx);
                            self.apply_universe_drawer_details(d);
                        } else if let Some(first) = rows.first() {
                            self.universe_selected_cik.set(Some(first.cik.clone()));
                            self.universe_selected_row.set(Some(first.clone()));
                            self.universe_state.update(|s| s.cursor_index = 0);
                            self.clear_universe_drawer_details();
                        } else {
                            self.universe_selected_cik.set(None);
                            self.universe_selected_row.set(None);
                            self.clear_universe_drawer_details();
                        }
                    }
                    Err(err) => {
                        self.universe_similar_hits.set(Vec::new());
                        self.universe_similar_query_ms.set(None);
                        self.universe_rows.set(Vec::new());
                        self.clear_universe_drawer_details();
                        self.universe_error.set(Some(match l {
                            UiLang::Zh => format!("混合语义相似搜索失败: {err}"),
                            UiLang::En => format!("Hybrid similarity search failed: {err}"),
                        }));
                    }
                }
            },
        );
    }

    fn clear_universe_drawer_details(self) {
        self.universe_selected_annuals.set(Vec::new());
        self.universe_selected_peers.set(None);
    }

    pub(super) fn apply_universe_drawer_details(self, details: UniverseDrawerDetails) {
        if self.universe_selected_cik.get_untracked().as_deref() != Some(details.row.cik.as_str()) {
            return;
        }
        self.universe_rows.update(|rows| {
            if let Some(existing) = rows.iter_mut().find(|r| r.cik == details.row.cik) {
                *existing = details.row.clone();
            }
        });
        self.universe_selected_row.set(Some(details.row));
        self.universe_selected_annuals.set(details.annuals);
        self.universe_selected_peers.set(details.peers);
    }

    fn sync_universe_drawer_selection(
        self,
        db: &LakeDb,
        snapshot_details: Option<UniverseDrawerDetails>,
    ) {
        let sel = self.universe_selected_cik.get_untracked();
        let target = self.universe_rows.with_untracked(|rows| {
            let idx = sel
                .as_ref()
                .and_then(|s| rows.iter().position(|r| r.cik == *s))
                .or_else(|| (!rows.is_empty()).then_some(0))?;
            Some((idx, rows[idx].clone()))
        });
        let Some((idx, target_row)) = target else {
            self.universe_state.update(|s| s.cursor_index = 0);
            self.universe_selected_cik.set(None);
            self.universe_selected_row.set(None);
            self.clear_universe_drawer_details();
            return;
        };
        let target_cik = target_row.cik.clone();
        self.universe_state.update(|s| s.cursor_index = idx);
        self.universe_selected_cik.set(Some(target_cik.clone()));
        self.universe_selected_row.set(Some(target_row));
        if let Some(details) = snapshot_details.filter(|d| d.row.cik == target_cik) {
            self.apply_universe_drawer_details(details);
        } else {
            self.clear_universe_drawer_details();
            match db.load_drawer_details_by_cik(&target_cik, 5) {
                Ok(Some(details)) => self.apply_universe_drawer_details(details),
                Ok(None) => self.clear_universe_drawer_details(),
                Err(err) => {
                    let l = self.lang.get_untracked();
                    self.clear_universe_drawer_details();
                    self.universe_error.set(Some(match l {
                        UiLang::Zh => format!("读取全市场湖仓详情失败: {err:#}"),
                        UiLang::En => format!("Failed to read Universe drawer details: {err:#}"),
                    }));
                }
            }
        }
    }

    pub fn select_universe_row(self, row: &UniverseRow) {
        self.universe_selected_cik.set(Some(row.cik.clone()));
        self.universe_selected_row.set(Some(row.clone()));
        self.clear_universe_drawer_details();
        let idx_opt = self
            .universe_rows
            .with_untracked(|rows| rows.iter().position(|r| r.cik == row.cik));
        if let Some(idx) = idx_opt {
            self.universe_state.update(|s| s.cursor_index = idx);
        }
        if self.universe_syncing.get_untracked() {
            return;
        }
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match LakeDb::open_read_only_if_exists(&paths) {
            Ok(Some(db)) => match db.load_drawer_details_by_cik(&row.cik, 5) {
                Ok(Some(details)) => self.apply_universe_drawer_details(details),
                Ok(None) => self.clear_universe_drawer_details(),
                Err(err) => {
                    self.clear_universe_drawer_details();
                    self.universe_error.set(Some(match l {
                        UiLang::Zh => format!("读取全市场湖仓详情失败: {err:#}"),
                        UiLang::En => format!("Failed to read Universe drawer details: {err:#}"),
                    }));
                }
            },
            Ok(None) => {}
            Err(err) => {
                self.clear_universe_drawer_details();
                self.universe_error.set(Some(match l {
                    UiLang::Zh => format!("打开 m3.duckdb 失败: {err:#}"),
                    UiLang::En => format!("Failed to open m3.duckdb: {err:#}"),
                }));
            }
        }
    }

    pub fn step_universe_cursor(self, delta: isize) {
        let next_row = self.universe_rows.with_untracked(|rows| {
            let len = rows.len();
            if len == 0 {
                return None;
            }
            let cur = self
                .universe_state
                .get_untracked()
                .cursor_index
                .min(len - 1);
            let next = (cur as isize + delta).clamp(0, (len - 1) as isize) as usize;
            rows.get(next).cloned()
        });
        if let Some(row) = next_row {
            self.select_universe_row(&row);
        }
    }

    pub fn set_universe_query(self, query: String) {
        self.universe_state.update(|st| {
            st.query = query;
            st.similar_as_ticker = false;
            st.cursor_index = 0;
        });
        self.reload_universe_from_lake();
    }

    pub fn apply_universe_preset(self, preset: UniversePreset) {
        self.universe_state.update(|st| st.apply_preset(preset));
        self.reload_universe_from_lake();
    }

    pub fn toggle_universe_sort(self, col: UniverseSortBy) {
        self.universe_state.update(|st| st.toggle_sort(col));
        self.reload_universe_from_lake();
    }

    pub fn set_universe_search_mode(self, mode: UniverseSearchMode) {
        self.universe_state.update(|st| st.set_search_mode(mode));
        self.reload_universe_from_lake();
    }

    pub fn find_similar_for_company(self, ticker: &str) {
        self.universe_state
            .update(|st| st.start_similar_for_ticker(ticker));
        self.universe_selected_cik.set(None);
        self.universe_selected_row.set(None);
        self.reload_universe_from_lake();
    }

    pub fn start_universe_sync(self, full_sec: bool) {
        let l = self.lang.get_untracked();
        if !can_start_duckdb_writer(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
            self.sync_running.get_untracked(),
        ) {
            if self.sync_running.get_untracked() || self.inbox_catching_up.get_untracked() {
                self.set_info_notice(
                    l.t(
                        "自选池或事件流正在后台同步中，请等待完成后再同步全美股 L0",
                        "Another sync is running; start US Universe L0 sync after it completes.",
                    )
                    .to_owned(),
                );
            }
            return;
        }
        self.universe_syncing.set(true);
        self.universe_sync_progress_detail.set(None);
        self.universe_sync_progress.set(Some(
            l.t(
                "正在启动全美股 L0 同步（SEC EDGAR Bulk + 质量分层）…",
                "Starting US Universe L0 sync (SEC EDGAR Bulk + quality tiering)…",
            )
            .to_owned(),
        ));
        self.set_info_notice(
            l.t(
                "正在后台同步全美股 L0 确定性湖仓（SEC companyfacts.zip + Top 400 报价）…",
                "Syncing US Universe L0 deterministic lakehouse (SEC companyfacts.zip + Top 400 quotes)…",
            )
            .to_owned(),
        );
        let root = self.paths.get_untracked().repo_root;
        run_streamed_blocking(
            move |tx| {
                let paths = WorkspacePaths::from_root(root);
                let opts = UniverseSyncOptions {
                    full_sec,
                    ..UniverseSyncOptions::default()
                };
                let res = universe::sync_universe_with_structured_progress(&paths, &opts, |prog| {
                    let _ = tx.send(UniverseSyncMsg::Progress(prog));
                })
                .map_err(|e| format!("{e:#}"));
                let _ = tx.send(UniverseSyncMsg::Finished(Box::new(res)));
            },
            move |msg| match msg {
                UniverseSyncMsg::Progress(prog) => {
                    let l = self.lang.get_untracked();
                    let was_lake_ready = self
                        .universe_sync_progress_detail
                        .with_untracked(|d| d.as_ref().is_some_and(|p| p.lake_ready));
                    let formatted = format_universe_sync_progress(&prog, l);
                    let became_ready = !was_lake_ready && prog.lake_ready;
                    self.universe_sync_progress.set(Some(formatted));
                    self.universe_sync_progress_detail.set(Some(prog));
                    if became_ready {
                        self.reload_universe_from_lake();
                    }
                }
                UniverseSyncMsg::Finished(res) => {
                    let res = *res;
                    self.universe_syncing.set(false);
                    self.universe_sync_progress.set(None);
                    self.universe_sync_progress_detail.set(None);
                    let l = self.lang.get_untracked();
                    let p = self.paths.get_untracked();
                    let c = self.inbox_catching_up.get_untracked();
                    self.m2
                        .refresh_discovery_guarded(p, false, c, res.as_ref().err().cloned());
                    match res {
                        Ok(report) => {
                            self.reload_universe_from_lake();
                            self.notice
                                .set(Some(Self::format_universe_sync_banner(&report, l)));
                        }
                        Err(err) => {
                            let detail = crate::format::format_data_source_error(&err, l);
                            self.set_error_notice(match l {
                                UiLang::Zh => format!("全美股 L0 同步失败：{detail}"),
                                UiLang::En => format!("US Universe L0 sync failed: {detail}"),
                            });
                        }
                    }
                }
            },
            move || {
                self.universe_syncing.set(false);
                self.universe_sync_progress.set(None);
                self.universe_sync_progress_detail.set(None);
            },
        );
    }
    fn format_universe_sync_banner(report: &UniverseSyncReport, lang: UiLang) -> (String, bool) {
        let base = match lang {
            UiLang::Zh => format!(
                "全美股 L0 同步完成 · 解析 {} 家 / 质量池 {} 家 / 报价 {}/{} 家",
                report.parsed_companies,
                report.quality_pool_count,
                report.prices_succeeded,
                report.prices_attempted
            ),
            UiLang::En => format!(
                "US Universe L0 sync complete · parsed {} / quality {} / quotes {}/{}",
                report.parsed_companies,
                report.quality_pool_count,
                report.prices_succeeded,
                report.prices_attempted
            ),
        };
        match report.sic_warning.as_deref() {
            Some(warn) => (
                match lang {
                    UiLang::Zh => format!("{base}（SIC 提示: {warn}）"),
                    UiLang::En => format!("{base} (SIC note: {warn})"),
                },
                true,
            ),
            None => (base, false),
        }
    }
    /// Promotes a non-watchlist ticker (from Company Desk preview / external trigger)
    /// into `[WATCH]` and reloads deterministic reports so full Research Desk renders.
    pub fn promote_ticker_to_watch(
        self,
        ticker: &str,
        name_hint: Option<&str>,
        cik_hint: Option<&str>,
        circle_hint: Option<&str>,
    ) {
        self.add_company_to_watch_inner(ticker, name_hint, cik_hint, circle_hint);
    }

    pub fn add_universe_company_to_watch(self, row: &UniverseRow) {
        let circle = match (row.sic, row.sic_description.as_deref()) {
            (Some(sic), Some(desc)) if !desc.trim().is_empty() => {
                Some(format!("{} / SIC {sic}", desc.trim()))
            }
            (None, Some(desc)) if !desc.trim().is_empty() => Some(desc.trim().to_owned()),
            (Some(sic), _) => Some(format!("SIC {sic}")),
            _ => None,
        };
        let verified_cik = (!row.cik.trim().is_empty()).then_some(row.cik.as_str());
        self.add_company_to_watch_inner(
            &row.ticker,
            Some(&row.name),
            verified_cik,
            circle.as_deref(),
        );
    }

    fn add_company_to_watch_inner(
        self,
        ticker: &str,
        name_hint: Option<&str>,
        cik_hint: Option<&str>,
        circle_hint: Option<&str>,
    ) {
        let clean_ticker = ticker.trim().to_ascii_uppercase();
        if clean_ticker.is_empty() {
            return;
        }
        let clean_name = name_hint.map(str::trim).filter(|s| !s.is_empty());
        let display_name = clean_name.unwrap_or(&clean_ticker).to_owned();
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match store::add_or_update_company_with_cik(
            &paths,
            &clean_ticker,
            Bucket::Watch,
            clean_name,
            cik_hint.map(str::trim).filter(|s| !s.is_empty()),
            circle_hint.map(str::trim).filter(|s| !s.is_empty()),
            None,
        ) {
            Ok(_) => {
                let lake_err =
                    if !self.universe_syncing.get_untracked() && paths.lake_db_path().exists() {
                        LakeDb::open(&paths)
                            .and_then(|db| db.refresh_watchlist_flags(&paths))
                            .err()
                            .map(|e| format!("{e:#}"))
                    } else {
                        None
                    };
                self.reload_from_disk();
                if !self.universe_syncing.get_untracked() {
                    self.reload_universe_from_lake();
                }
                if let Some(err) = lake_err {
                    self.set_error_notice(format!("{clean_ticker} ({display_name}): {err}"));
                } else {
                    self.set_info_notice(match l {
                        UiLang::Zh => format!("已将 {clean_ticker}（{display_name}）加入 [WATCH]"),
                        UiLang::En => {
                            format!("Added {clean_ticker} ({display_name}) to [WATCH]")
                        }
                    });
                }
            }
            Err(err) => {
                self.set_error_notice(match l {
                    UiLang::Zh => format!("加入观察池失败 ({clean_ticker})：{err:#}"),
                    UiLang::En => format!("Failed to add {clean_ticker} to Watch: {err:#}"),
                });
            }
        }
    }

    pub fn dispatch_universe_company_research(self, row: &UniverseRow) {
        let in_wl = self.reports.with_untracked(|reps| {
            reps.iter()
                .any(|r| r.ticker.eq_ignore_ascii_case(&row.ticker))
        });
        if !in_wl {
            self.add_universe_company_to_watch(row);
        }
        let canonical = self.reports.with_untracked(|reps| {
            reps.iter()
                .find(|r| r.ticker.eq_ignore_ascii_case(&row.ticker))
                .map(|r| r.ticker.clone())
                .unwrap_or_else(|| row.ticker.clone())
        });
        self.open_company(&canonical, CompanyViewTab::FinancialsMemo);
        self.start_deep_research(&canonical, None, "universe");
    }

    // ── Themes & Industry Research Studio ────────────────────────────────────

    pub fn reload_themes_from_disk(self) {
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match budget::load_themes(&paths) {
            Ok(themes) => {
                self.themes_file.set(themes);
                self.themes_error.set(None);
            }
            Err(err) => {
                self.themes_error.set(Some(format!(
                    "{}: {err:#}",
                    l.t(
                        "读取 workbench/themes.json 失败",
                        "Failed to read workbench/themes.json"
                    )
                )));
            }
        }
    }

    pub fn trigger_themes_sync(self) {
        self.open_tab(WorkspaceTab::Industry);
        self.start_themes_sync();
    }

    pub fn start_themes_sync(self) {
        let l = self.lang.get_untracked();
        if self.themes_syncing.get_untracked() || self.universe_syncing.get_untracked() {
            if self.universe_syncing.get_untracked() {
                self.set_info_notice(
                    l.t(
                        "全美股 L0 湖仓正在同步，请完成后再同步主题图谱",
                        "US L0 lakehouse is syncing; wait until it finishes to sync themes",
                    )
                    .to_owned(),
                );
            }
            return;
        }
        self.themes_syncing.set(true);
        self.themes_error.set(None);
        self.set_info_notice(
            l.t(
                "正在从 DuckDB 湖仓同步跨公司商业原型主题图谱…",
                "Syncing cross-company business archetype clusters from DuckDB…",
            )
            .to_owned(),
        );
        let root = self.paths.get_untracked().repo_root;
        run_blocking_result(
            move || {
                let paths = WorkspacePaths::from_root(root);
                match LakeDb::open_read_only_if_exists(&paths) {
                    Ok(Some(db)) => db
                        .sync_and_load_themes(&paths)
                        .map_err(|e| format!("{e:#}")),
                    Ok(None) => Err(l
                        .t(
                            "全美股湖仓尚未同步，请先同步全美股 L0",
                            "US lakehouse not synced yet — sync L0 first",
                        )
                        .to_owned()),
                    Err(e) => Err(format!(
                        "{}: {e:#}",
                        l.t("打开 m3.duckdb 失败", "Failed to open m3.duckdb")
                    )),
                }
            },
            move |res| {
                self.themes_syncing.set(false);
                let l = self.lang.get_untracked();
                match res {
                    Ok(themes) => {
                        let clusters = themes.clusters.len();
                        let indexed = themes.total_indexed_companies;
                        self.themes_file.set(themes);
                        self.themes_error.set(None);
                        self.set_info_notice(match l {
                            UiLang::Zh => format!(
                                "主题图谱已同步 · {clusters} 个商业原型簇 / 覆盖 {indexed} 家公司（保留人类批注）"
                            ),
                            UiLang::En => format!(
                                "Themes synced · {clusters} archetype clusters across {indexed} companies (human notes preserved)"
                            ),
                        });
                    }
                    Err(err) => {
                        self.themes_error.set(Some(err.clone()));
                        self.set_error_notice(format!(
                            "{}: {err}",
                            l.t("同步主题图谱失败", "Theme sync failed")
                        ));
                    }
                }
            },
        );
    }

    pub fn open_theme_member(self, ticker: &str) {
        self.open_inbox_signal_target(ticker);
    }
}

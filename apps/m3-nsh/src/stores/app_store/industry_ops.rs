//! Industry notebook CRUD, peer context, deep research, and batch 10-K fetch for `AppStore`.

use super::*;

impl AppStore {
    pub fn reload_industries_from_disk(self) {
        let paths = self.paths.get_untracked();
        let list = industry::list_industries(&paths).unwrap_or_default();
        let cur = self.selected_industry_slug.get_untracked();
        let next_slug = if let Some(slug) = cur {
            if list.iter().any(|p| p.slug == slug) {
                Some(slug)
            } else {
                list.first().map(|p| p.slug.clone())
            }
        } else {
            list.first().map(|p| p.slug.clone())
        };
        self.industries.set(list);
        self.selected_industry_slug.set(next_slug);
        self.reload_selected_industry_context();
        if !self.company_open.get_untracked()
            && self.active_tab.get_untracked() == WorkspaceTab::Industry
        {
            self.sync_alan_scope_to_context();
        }
    }

    pub fn selected_industry(self) -> Option<IndustryProfile> {
        let slug = self.selected_industry_slug.get_untracked()?;
        self.industries
            .with_untracked(|list| list.iter().find(|p| p.slug == slug).cloned())
    }

    pub fn select_industry(self, slug: &str) {
        self.industry_delete_confirm_slug.set(None);
        self.selected_industry_slug.set(Some(slug.to_owned()));
        self.industry_live_perspectives.set(BTreeMap::new());
        self.reload_selected_industry_context();
        if !self.company_open.get_untracked()
            && self.active_tab.get_untracked() == WorkspaceTab::Industry
        {
            self.sync_alan_scope_to_context();
        }
    }

    pub fn delete_industry(self, slug: &str) {
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match industry::delete_industry(&paths, slug) {
            Ok(removed) => {
                self.industry_delete_confirm_slug.set(None);
                self.reload_industries_from_disk();
                if removed {
                    self.set_info_notice(
                        l.t("已删除行业研究", "Deleted industry study").to_owned(),
                    );
                }
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("删除行业研究失败", "Failed to delete industry study")
                ));
            }
        }
    }

    pub fn reload_selected_industry_context(self) {
        let Some(profile) = self.selected_industry() else {
            self.industry_peer_rows.set(Vec::new());
            self.industry_primer_md.set(None);
            self.industry_human_note_draft.set(String::new());
            return;
        };
        let paths = self.paths.get_untracked();
        self.industry_human_note_draft
            .set(profile.human_notes.clone());
        self.industry_anchor_low_draft.set(
            profile
                .multiple_low
                .map(|d| d.round_dp(1).normalize().to_string())
                .unwrap_or_default(),
        );
        self.industry_anchor_high_draft.set(
            profile
                .multiple_high
                .map(|d| d.round_dp(1).normalize().to_string())
                .unwrap_or_default(),
        );
        self.industry_primer_md
            .set(industry::load_industry_primer_md(&paths, &profile.slug));

        if !can_open_duckdb_read_only(
            self.universe_syncing.get_untracked(),
            self.inbox_catching_up.get_untracked(),
        ) {
            self.industry_peer_rows.set(Vec::new());
            return;
        }
        let rows = if let Ok(Some(db)) = LakeDb::open_read_only_if_exists(&paths) {
            db.load_universe_rows_by_tickers(&profile.bound_tickers)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        self.industry_peer_rows.set(rows);
    }

    pub fn open_or_create_industry_from_topic(self, raw_topic: &str) {
        let trimmed = raw_topic.trim();
        let l = self.lang.get_untracked();
        if trimmed.is_empty() {
            self.set_info_notice(
                l.t(
                    "请输入行业名称或关键词再发起研究",
                    "Enter an industry topic first",
                )
                .to_owned(),
            );
            return;
        }
        let paths = self.paths.get_untracked();
        match industry::create_or_open_from_topic(&paths, trimmed) {
            Ok(profile) => {
                self.industry_new_topic_input.set(String::new());
                self.selected_industry_slug.set(Some(profile.slug.clone()));
                self.reload_industries_from_disk();
                self.open_tab(WorkspaceTab::Industry);
                let n = profile.bound_tickers.len();
                self.set_info_notice(match l {
                    UiLang::Zh => format!(
                        "已打开行业研究「{}」（自动匹配 {n} 家代表公司），可点击启动 Alan 4 视角深研",
                        profile.title
                    ),
                    UiLang::En => format!(
                        "Opened Industry Study \"{}\" (matched {n} peer tickers). Ready for Alan 4-Lens Research.",
                        profile.title
                    ),
                });
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("创建行业研究失败", "Failed to create study")
                ));
            }
        }
    }

    pub fn open_or_create_industry_for_company(
        self,
        ticker: &str,
        company_name: &str,
        sic: Option<u32>,
        sic_desc: Option<&str>,
    ) {
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match industry::create_or_open_from_company(&paths, ticker, company_name, sic, sic_desc) {
            Ok(profile) => {
                self.selected_industry_slug.set(Some(profile.slug.clone()));
                self.reload_industries_from_disk();
                self.open_tab(WorkspaceTab::Industry);
                self.set_info_notice(match l {
                    UiLang::Zh => format!(
                        "已打开 {ticker} 所在行业「{}」（已绑定 {} 家代表公司）",
                        profile.title,
                        profile.bound_tickers.len()
                    ),
                    UiLang::En => format!(
                        "Opened industry \"{}\" for {ticker} ({} representative peers bound)",
                        profile.title,
                        profile.bound_tickers.len()
                    ),
                });
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("打开行业研究失败", "Failed to open industry study")
                ));
            }
        }
    }

    pub fn open_or_create_industry_from_theme(self, theme: &ThemeCluster) {
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match industry::create_or_open_from_theme(&paths, theme) {
            Ok(profile) => {
                self.selected_industry_slug.set(Some(profile.slug.clone()));
                self.reload_industries_from_disk();
                self.open_tab(WorkspaceTab::Industry);
                self.set_info_notice(match l {
                    UiLang::Zh => format!(
                        "已将主题「{}」升级为独立行业研究项目（{} 家代表公司）",
                        profile.title,
                        profile.bound_tickers.len()
                    ),
                    UiLang::En => format!(
                        "Promoted theme \"{}\" to Industry Study ({} bound companies)",
                        profile.title,
                        profile.bound_tickers.len()
                    ),
                });
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("转换主题失败", "Failed to promote theme")
                ));
            }
        }
    }

    pub fn set_selected_industry_status(self, status: IndustryStatus) {
        let Some(slug) = self.selected_industry_slug.get_untracked() else {
            return;
        };
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match industry::set_industry_status(&paths, &slug, status) {
            Ok(updated) => {
                self.reload_industries_from_disk();
                let msg = match (status, l) {
                    (IndustryStatus::InsideCircle, UiLang::Zh) => format!(
                        "「{}」已毕业进入【能力圈内】· 下次事件流追平起，该行业公司将按您的估值锚进入击球区雷达",
                        updated.title
                    ),
                    (IndustryStatus::InsideCircle, UiLang::En) => format!(
                        "\"{}\" graduated to Inside Circle · Bound companies now qualify for Circle-gated Strike signals",
                        updated.title
                    ),
                    (IndustryStatus::TooHard, UiLang::Zh) => format!(
                        "已将「{}」标为 Too Hard · 系统将屏蔽该行业个股的击球区与量化候选提醒",
                        updated.title
                    ),
                    (IndustryStatus::TooHard, UiLang::En) => format!(
                        "Marked \"{}\" as Too Hard · Strike and discovery signals suppressed for this industry",
                        updated.title
                    ),
                    (IndustryStatus::Studying, UiLang::Zh) => {
                        format!("已将「{}」恢复为「学习中」状态", updated.title)
                    }
                    (IndustryStatus::Studying, UiLang::En) => {
                        format!("Set \"{}\" back to Studying", updated.title)
                    }
                };
                self.set_info_notice(msg);
            }
            Err(err) => {
                self.set_error_notice(format!("{err:#}"));
            }
        }
    }

    pub fn set_selected_industry_anchor(self, low: Option<Decimal>, high: Option<Decimal>) {
        let Some(slug) = self.selected_industry_slug.get_untracked() else {
            return;
        };
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match industry::set_industry_valuation_anchor(&paths, &slug, low, high) {
            Ok(updated) => {
                self.reload_industries_from_disk();
                let lbl = updated
                    .valuation_anchor_label()
                    .unwrap_or_else(|| l.t("已清除", "Cleared").to_owned());
                self.set_info_notice(match l {
                    UiLang::Zh => format!("已保存「{}」人类估值锚：{lbl}", updated.title),
                    UiLang::En => {
                        format!("Saved valuation anchor for \"{}\": {lbl}", updated.title)
                    }
                });
            }
            Err(err) => {
                self.set_error_notice(format!("{err:#}"));
            }
        }
    }

    pub fn add_ticker_to_selected_industry(self, raw_ticker: &str) {
        let Some(slug) = self.selected_industry_slug.get_untracked() else {
            return;
        };
        let trimmed = raw_ticker.trim();
        if trimmed.is_empty() {
            return;
        }
        let paths = self.paths.get_untracked();
        match industry::add_bound_ticker(&paths, &slug, trimmed) {
            Ok(_) => {
                self.industry_add_ticker_input.set(String::new());
                self.reload_industries_from_disk();
            }
            Err(err) => self.set_error_notice(format!("{err:#}")),
        }
    }

    pub fn remove_ticker_from_selected_industry(self, ticker: &str) {
        let Some(slug) = self.selected_industry_slug.get_untracked() else {
            return;
        };
        let paths = self.paths.get_untracked();
        match industry::remove_bound_ticker(&paths, &slug, ticker) {
            Ok(_) => self.reload_industries_from_disk(),
            Err(err) => self.set_error_notice(format!("{err:#}")),
        }
    }

    pub fn toggle_selected_industry_feynman(self, idx: usize) {
        let Some(slug) = self.selected_industry_slug.get_untracked() else {
            return;
        };
        let paths = self.paths.get_untracked();
        match industry::toggle_feynman_check(&paths, &slug, idx) {
            Ok(_) => self.reload_industries_from_disk(),
            Err(err) => self.set_error_notice(format!("{err:#}")),
        }
    }

    pub fn save_selected_industry_human_notes(self, note: &str) {
        let Some(slug) = self.selected_industry_slug.get_untracked() else {
            return;
        };
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match industry::save_human_notes(&paths, &slug, note) {
            Ok(_) => {
                self.reload_industries_from_disk();
                self.set_info_notice(
                    l.t(
                        "已保存人类行业笔记（同步受保护的 ## Human Notes）",
                        "Saved human industry notes (protected ## Human Notes synced)",
                    )
                    .to_owned(),
                );
            }
            Err(err) => self.set_error_notice(format!("{err:#}")),
        }
    }

    pub fn start_industry_deep_research(self) {
        let l = self.lang.get_untracked();
        if self.industry_research_running.get_untracked()
            || self.deep_research_running.get_untracked()
        {
            self.set_info_notice(
                l.t(
                    "已有 Alan 深研任务正在运行，请稍候",
                    "Another Alan research run is active",
                )
                .to_owned(),
            );
            return;
        }
        let Some(profile) = self.selected_industry() else {
            return;
        };
        if self.universe_syncing.get_untracked() || self.inbox_catching_up.get_untracked() {
            self.set_info_notice(
                l.t(
                    "后台湖仓同步中，请稍候完成后再启动行业深研",
                    "Wait for lakehouse sync to finish before starting industry research",
                )
                .to_owned(),
            );
            return;
        }

        self.industry_research_running.set(true);
        self.industry_research_slug.set(Some(profile.slug.clone()));
        self.industry_live_perspectives.set(BTreeMap::new());
        self.industry_research_progress.set(Some(match l {
            UiLang::Zh => format!("正在准备「{}」4 视角行业深研…", profile.title),
            UiLang::En => format!("Preparing 4-lens research for \"{}\"…", profile.title),
        }));

        let root = self.paths.get_untracked().repo_root;
        let slug = profile.slug.clone();
        run_streamed_blocking(
            move |tokio_tx| {
                let paths = WorkspacePaths::from_root(root);
                let (std_tx, std_rx) = std::sync::mpsc::channel::<IndustryResearchEvent>();
                let fwd_tx = tokio_tx.clone();
                let fwd = std::thread::spawn(move || {
                    while let Ok(ev) = std_rx.recv() {
                        if fwd_tx.send(ev).is_err() {
                            break;
                        }
                    }
                });
                if let Err(err) = industry_research::run_industry_deep_research(
                    &paths,
                    &slug,
                    None,
                    Some(std_tx.clone()),
                ) {
                    let _ = std_tx.send(IndustryResearchEvent::Failed {
                        run_id: String::new(),
                        slug,
                        error: format!("{err:#}"),
                    });
                }
                drop(std_tx);
                let _ = fwd.join();
            },
            move |ev| self.apply_industry_research_event(ev),
            move || {
                self.industry_research_running.set(false);
            },
        );
    }

    fn apply_industry_research_event(self, ev: IndustryResearchEvent) {
        let l = self.lang.get_untracked();
        match ev {
            IndustryResearchEvent::Started { slug, .. } => {
                self.industry_research_progress.set(Some(match l {
                    UiLang::Zh => {
                        format!("正在检查/拉取「{slug}」代表公司 10-K 与启动 4 视角 Alan…")
                    }
                    UiLang::En => {
                        format!("Bootstrapping 10-K filings & Alan 4-lens for \"{slug}\"…")
                    }
                }));
            }
            IndustryResearchEvent::Fetching10K { ticker, idx, total } => {
                self.industry_research_progress.set(Some(match l {
                    UiLang::Zh => {
                        format!("正在拉取代表公司 10-K（{idx}/{total}）：{ticker} (0 LLM)…")
                    }
                    UiLang::En => format!("Fetching peer 10-K ({idx}/{total}): {ticker} (0 LLM)…"),
                }));
            }
            IndustryResearchEvent::PerspectiveStarted { perspective, label } => {
                self.industry_live_perspectives.update(|map| {
                    map.entry(perspective).or_default();
                });
                self.industry_research_progress.set(Some(match l {
                    UiLang::Zh => format!("Alan 视角运行中：{label}…"),
                    UiLang::En => format!("Alan lens running: {label}…"),
                }));
            }
            IndustryResearchEvent::PerspectiveDelta { perspective, chunk } => {
                self.industry_live_perspectives.update(|map| {
                    map.entry(perspective).or_default().push_str(&chunk);
                });
            }
            IndustryResearchEvent::ToolStarted { name, title, .. } => {
                self.industry_research_progress
                    .set(Some(format!("{name}: {title}")));
            }
            IndustryResearchEvent::PerspectiveFinished { .. } => {}
            IndustryResearchEvent::Completed(outcome) => {
                self.industry_research_running.set(false);
                self.industry_research_progress.set(None);
                let cost = outcome.cost_usd_str;
                self.set_info_notice(match l {
                    UiLang::Zh => format!(
                        "行业深研完成（拉取 {} 家 10-K · {} in / {} out · ${cost}）· 已写入活手册",
                        outcome.sec_10k_fetched_count, outcome.input_tokens, outcome.output_tokens,
                    ),
                    UiLang::En => format!(
                        "Industry research complete ({} 10-Ks fetched · {} in / {} out · ${cost})",
                        outcome.sec_10k_fetched_count, outcome.input_tokens, outcome.output_tokens,
                    ),
                });
                self.reload_industries_from_disk();
                self.reload_budget_from_lake();
            }
            IndustryResearchEvent::Failed { error, .. } => {
                self.industry_research_running.set(false);
                self.industry_research_progress.set(None);
                self.set_error_notice(error);
            }
        }
    }

    pub fn start_industry_batch_10k_fetch(self) {
        let l = self.lang.get_untracked();
        if self.industry_batch_10k_running.get_untracked()
            || self.universe_syncing.get_untracked()
            || self.inbox_catching_up.get_untracked()
        {
            return;
        }
        if self.selected_industry().is_none() {
            return;
        }
        let targets: Vec<(String, String)> = self.industry_peer_rows.with_untracked(|rows| {
            rows.iter()
                .take(5)
                .map(|r| (r.ticker.clone(), r.cik.clone()))
                .collect()
        });
        if targets.is_empty() {
            self.set_info_notice(
                l.t(
                    "代表公司尚未在本地 L0 湖仓找到 CIK，请先同步全美股 L0",
                    "Bound companies not yet in L0 lakehouse — sync L0 first",
                )
                .to_owned(),
            );
            return;
        }
        self.industry_batch_10k_running.set(true);
        let count = targets.len();
        self.set_info_notice(match l {
            UiLang::Zh => {
                format!("正在后台拉取 {count} 家代表公司最近 SEC 10-K 原文（0 Flagship Token）…")
            }
            UiLang::En => {
                format!("Fetching latest SEC 10-K Item 1/1A for {count} peers (0 Flagship Tokens)…")
            }
        });

        let root = self.paths.get_untracked().repo_root;
        run_blocking_result(
            move || {
                let paths = WorkspacePaths::from_root(root);
                let mut ok_tickers = Vec::new();
                let mut total_chunks = 0usize;
                for (ticker, cik) in targets {
                    if let Ok(rep) = events::fetch_company_10k_profile(&paths, &ticker, &cik) {
                        ok_tickers.push(rep.ticker);
                        total_chunks += rep.chunks_indexed;
                    }
                }
                (ok_tickers, total_chunks)
            },
            move |(ok_tickers, chunks)| {
                self.industry_batch_10k_running.set(false);
                let l = self.lang.get_untracked();
                let tickers = ok_tickers.join(", ");
                self.set_info_notice(match l {
                    UiLang::Zh => {
                        format!("代表公司 10-K 原文同步完成：{tickers}（新增 {chunks} 条片段）")
                    }
                    UiLang::En => format!("Fetched 10-K profiles for {tickers} (+{chunks} chunks)"),
                });
                self.reload_selected_industry_context();
            },
        );
    }
}

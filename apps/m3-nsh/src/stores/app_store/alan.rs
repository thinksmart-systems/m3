//! Deep research orchestration and Alan sidecar session/canvas actions for `AppStore`.

use super::*;

impl AppStore {
    // ── Deep Research & Alan ─────────────────────────────────────────────────

    pub fn run_deep_research_selected(self) {
        let ticker = self.selected_ticker.get_untracked();
        if ticker.trim().is_empty() {
            let l = self.lang.get_untracked();
            self.set_info_notice(
                l.t(
                    "当前能力圈为空，请先从「全市场雷达」或「简报收件箱」添加标的",
                    "Your Circle is empty — add a company from Universe Radar or Briefing Inbox first",
                )
                .to_owned(),
            );
            return;
        }
        self.open_company(&ticker, CompanyViewTab::FinancialsMemo);
        self.start_deep_research(&ticker, None, "menu");
    }

    pub fn start_deep_research(self, ticker: &str, focus: Option<String>, trigger: &str) {
        let upper = ticker.trim().to_ascii_uppercase();
        if upper.is_empty() {
            return;
        }
        let l = self.lang.get_untracked();
        if self.deep_research_running.get_untracked() {
            self.set_info_notice(
                l.t(
                    "Deep Research 任务正在执行中，请等待当前运行完成",
                    "Deep Research is already running; wait for completion.",
                )
                .to_owned(),
            );
            return;
        }
        if self.universe_syncing.get_untracked() {
            self.set_info_notice(
                l.t(
                    "全美股 L0 湖仓正在同步，请完成后再发起 Deep Research",
                    "US universe L0 lakehouse is syncing; start Deep Research after it finishes.",
                )
                .to_owned(),
            );
            return;
        }

        self.deep_research_running.set(true);
        self.deep_research_ticker.set(Some(upper.clone()));
        self.deep_research_run_id.set(None);
        self.deep_research_budget_blocked.set(None);
        self.deep_research_perspectives
            .set(default_deep_research_perspectives());
        self.deep_research_status_note.set(Some(match l {
            UiLang::Zh => format!("正在准备 {upper} · 4 视角并行深研…"),
            UiLang::En => format!("Preparing {upper} · 4-perspective Deep Research…"),
        }));

        let root = self.paths.get_untracked().repo_root;
        let req = DeepResearchRequest {
            ticker: upper,
            focus,
            trigger: trigger.to_owned(),
        };

        run_streamed_blocking(
            move |tokio_tx| {
                let paths = WorkspacePaths::from_root(root);
                let (std_tx, std_rx) = std::sync::mpsc::channel::<DeepResearchEvent>();
                let fwd_tx = tokio_tx.clone();
                let fwd = std::thread::spawn(move || {
                    while let Ok(ev) = std_rx.recv() {
                        if fwd_tx.send(ev).is_err() {
                            break;
                        }
                    }
                });
                if let Err(err) = research::run_deep_research(&paths, &req, Some(std_tx.clone())) {
                    let _ = std_tx.send(DeepResearchEvent::Failed {
                        run_id: String::new(),
                        ticker: req.ticker,
                        error: format!("{err:#}"),
                    });
                }
                drop(std_tx);
                let _ = fwd.join();
            },
            move |ev| {
                let l = self.lang.get_untracked();
                let mut running = self.deep_research_running.get_untracked();
                let mut run_id = self.deep_research_run_id.get_untracked();
                let mut status_note = self.deep_research_status_note.get_untracked();
                let mut budget_blocked = self.deep_research_budget_blocked.get_untracked();
                let mut perspectives = self.deep_research_perspectives.get_untracked();
                let mut last_result = self.deep_research_last_result.get_untracked();
                let mut tape = self.agent_tape.get_untracked();

                let (reload_ctx, banner) = apply_deep_research_event_compat(
                    &mut running,
                    &mut run_id,
                    &mut status_note,
                    &mut budget_blocked,
                    &mut perspectives,
                    &mut last_result,
                    &mut tape,
                    &ev,
                    l,
                );

                self.deep_research_running.set(running);
                self.deep_research_run_id.set(run_id);
                self.deep_research_status_note.set(status_note);
                self.deep_research_budget_blocked.set(budget_blocked);
                self.deep_research_perspectives.set(perspectives);
                self.deep_research_last_result.set(last_result);
                self.agent_tape.set(tape);

                if let Some(b) = banner {
                    self.notice.set(Some(b));
                }
                if reload_ctx {
                    let target = self
                        .deep_research_ticker
                        .get_untracked()
                        .unwrap_or_else(|| self.selected_ticker.get_untracked());
                    self.reload_research_desk_context(&target);
                }
            },
            move || {
                self.deep_research_running.set(false);
            },
        );
    }

    fn ensure_alan_handle(self) -> M3InterrogatorHandle {
        if let Some(existing) = self.alan_handle.with(|opt| opt.clone()) {
            existing.refresh_fs();
            return existing;
        }
        let notify = Arc::new(Notify::new());
        let handle = M3InterrogatorHandle::start_shared_credentials_notified(
            self.paths.get_untracked(),
            Arc::clone(&notify),
        );
        self.alan_handle.replace(Some(handle.clone()));
        spawn_notify_listener(notify, move || {
            self.drain_alan_events();
        });
        handle
    }

    fn next_agent_seq(self) -> usize {
        let cur = self.agent_seq.get();
        self.agent_seq.replace(cur + 1);
        cur
    }

    fn append_tape(
        self,
        call_id: Option<String>,
        kind: TuringTapeKind,
        summary: String,
        detail: Option<String>,
        status: String,
    ) {
        self.agent_tape.update(|tape| {
            let seq = tape.len() + 1;
            tape.push(TuringTapeEntry {
                seq,
                call_id,
                kind,
                summary,
                detail,
                status,
            });
        });
    }

    // ── Unified Alan Dual Canvas, Scope Pin & Bounded Session State ──────────

    /// Returns `true` when the active M3 viewport is a deep research surface
    /// (Company Research Desk or Industry Research Studio).
    pub fn is_deep_research_view(self) -> bool {
        self.company_open.get_untracked()
            || self.active_tab.get_untracked() == WorkspaceTab::Industry
    }

    /// Computes the natural [`AlanScope`] matching the active M3 view and selection.
    pub fn active_context_scope(self) -> AlanScope {
        if self.company_open.get_untracked() {
            let ticker = self
                .selected_ticker
                .get_untracked()
                .trim()
                .to_ascii_uppercase();
            return if ticker.is_empty() {
                AlanScope::Portfolio
            } else {
                AlanScope::Company(ticker)
            };
        }
        match self.active_tab.get_untracked() {
            WorkspaceTab::Industry => self
                .selected_industry_slug
                .get_untracked()
                .filter(|s| !s.trim().is_empty())
                .map(AlanScope::Industry)
                .unwrap_or(AlanScope::Portfolio),
            WorkspaceTab::Inbox => {
                let id = self
                    .selected_briefing_id
                    .get_untracked()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "latest".to_owned());
                AlanScope::Briefing(id)
            }
            WorkspaceTab::Universe
            | WorkspaceTab::Baskets
            | WorkspaceTab::Journal
            | WorkspaceTab::Settings => AlanScope::Portfolio,
        }
    }

    fn apply_alan_sidebar_layout(self, mode: AlanStageMode) {
        match mode {
            AlanStageMode::Split => {
                let is_radar = !self.company_open.get_untracked()
                    && self.active_tab.get_untracked() == WorkspaceTab::Universe;
                let should_collapse = self.is_deep_research_view()
                    || is_radar
                    || self.alan_window_width.get_untracked() < 1260.0;
                if should_collapse {
                    if !self.sidebar_collapsed.get_untracked() {
                        self.sidebar_collapsed.set(true);
                        self.alan_sidebar_auto_collapsed.set(true);
                    }
                } else if self.alan_sidebar_auto_collapsed.get_untracked() {
                    self.sidebar_collapsed.set(false);
                    self.alan_sidebar_auto_collapsed.set(false);
                }
            }
            AlanStageMode::Closed => {
                if self.alan_sidebar_auto_collapsed.get_untracked() {
                    self.sidebar_collapsed.set(false);
                    self.alan_sidebar_auto_collapsed.set(false);
                }
            }
            AlanStageMode::Immersive => {}
        }
    }

    /// Updates tracked window width and auto-collapses the sidebar on narrower Split widths.
    pub fn sync_alan_for_window_width(self, width: f32) {
        self.alan_window_width.set(width);
        let mode = self.alan_stage_mode.get_untracked();
        if mode == AlanStageMode::Split {
            self.apply_alan_sidebar_layout(mode);
        }
    }

    pub(super) fn sync_alan_stage_for_navigation(self) {
        let is_deep = self.is_deep_research_view();
        let cur_mode = self.alan_stage_mode.get_untracked();
        let pinned = self.alan_context_pinned.get_untracked();

        if is_deep {
            if cur_mode == AlanStageMode::Closed
                && self.alan_deep_research_split_pref.get_untracked()
            {
                self.alan_stage_mode.set(AlanStageMode::Split);
                self.apply_alan_sidebar_layout(AlanStageMode::Split);
            } else if cur_mode == AlanStageMode::Split {
                self.alan_deep_research_split_pref.set(true);
                self.apply_alan_sidebar_layout(AlanStageMode::Split);
            } else {
                self.apply_alan_sidebar_layout(cur_mode);
            }
        } else if !pinned && cur_mode != AlanStageMode::Closed {
            self.alan_stage_mode.set(AlanStageMode::Closed);
            self.apply_alan_sidebar_layout(AlanStageMode::Closed);
        } else if cur_mode == AlanStageMode::Split {
            self.apply_alan_sidebar_layout(AlanStageMode::Split);
        }

        self.sync_alan_scope_to_context();
    }

    pub(super) fn sync_alan_scope_to_context(self) {
        if self.alan_context_pinned.get_untracked() {
            return;
        }
        let next = self.active_context_scope().normalized();
        self.switch_alan_scope(next);
    }

    fn switch_alan_scope(self, next_scope: AlanScope) {
        let norm = next_scope.normalized();
        if self.alan_scope.get_untracked() == norm {
            return;
        }
        self.flush_pending_agent_stream();
        self.save_alan_session();
        batch(|| {
            self.alan_scope.set(norm.clone());
            self.agent_expanded_evidence.set(None);
            self.agent_expanded_tape.set(None);
            self.alan_anchor_label.set(None);
            self.agent_tape.set(Vec::new());
            self.agent_streaming.set(false);
            self.agent_status_hint.set(None);
            self.agent_session_ticker.set(match &norm {
                AlanScope::Company(t) => Some(t.clone()),
                _ => None,
            });
        });
        if self.alan_handle.with(|opt| opt.is_some()) {
            self.alan_ignore_reset_done.with(|cnt| *cnt += 1);
            self.alan_handle.with(|opt| {
                if let Some(h) = opt {
                    h.reset();
                }
            });
        }
        self.load_alan_session(&norm);
    }

    /// Toggles the App-Shell Dual Canvas between `Closed ↔ Split` (or steps `Immersive → Split`).
    pub fn toggle_alan_split(self) {
        let cur = self.alan_stage_mode.get_untracked();
        let next = match cur {
            AlanStageMode::Closed => AlanStageMode::Split,
            AlanStageMode::Split => AlanStageMode::Closed,
            AlanStageMode::Immersive => AlanStageMode::Split,
        };
        if next == AlanStageMode::Split {
            self.sync_alan_scope_to_context();
            let scope = self.alan_scope.get_untracked();
            if self.agent_messages.with_untracked(|m| m.is_empty()) {
                self.load_alan_session(&scope);
            }
        } else {
            self.save_alan_session();
        }
        if self.is_deep_research_view() {
            self.alan_deep_research_split_pref
                .set(next == AlanStageMode::Split);
        }
        self.alan_stage_mode.set(next);
        self.apply_alan_sidebar_layout(next);
    }

    /// Toggles the unified Alan Studio between `Split ↔ Immersive` (entering `Immersive` if `Closed`).
    pub fn toggle_alan_immersive(self) {
        let cur = self.alan_stage_mode.get_untracked();
        let next = match cur {
            AlanStageMode::Immersive => AlanStageMode::Split,
            AlanStageMode::Closed | AlanStageMode::Split => AlanStageMode::Immersive,
        };
        if cur == AlanStageMode::Closed {
            self.sync_alan_scope_to_context();
            let scope = self.alan_scope.get_untracked();
            if self.agent_messages.with_untracked(|m| m.is_empty()) {
                self.load_alan_session(&scope);
            }
        }
        self.alan_stage_mode.set(next);
        self.apply_alan_sidebar_layout(next);
    }

    /// Sets [`AlanStageMode`] explicitly (e.g. `Esc` stepping `Immersive → Split`).
    pub fn set_alan_stage_mode(self, mode: AlanStageMode) {
        if mode == AlanStageMode::Closed {
            self.save_alan_session();
        } else if self.alan_stage_mode.get_untracked() == AlanStageMode::Closed {
            self.sync_alan_scope_to_context();
            let scope = self.alan_scope.get_untracked();
            if self.agent_messages.with_untracked(|m| m.is_empty()) {
                self.load_alan_session(&scope);
            }
        }
        if self.is_deep_research_view() {
            self.alan_deep_research_split_pref
                .set(mode != AlanStageMode::Closed);
        }
        self.alan_stage_mode.set(mode);
        self.apply_alan_sidebar_layout(mode);
    }

    /// Closes the unified Alan Canvas (`[✕]` button).
    pub fn close_alan_canvas(self) {
        self.set_alan_stage_mode(AlanStageMode::Closed);
    }

    /// Switches the active sub-tab inside the unified Alan Canvas (`Interrogate | Feynman`).
    pub fn set_alan_canvas_tab(self, tab: AlanCanvasTab) {
        self.alan_canvas_tab.set(tab);
        if tab == AlanCanvasTab::Feynman {
            match self.alan_scope.get_untracked() {
                AlanScope::Company(ticker) => {
                    let same = self.feynman_mode_active.get_untracked()
                        && matches!(
                            self.feynman_scope.get_untracked(),
                            Some(FeynmanScope::Company { ticker: ref t }) if t.eq_ignore_ascii_case(&ticker)
                        );
                    if !same && !ticker.trim().is_empty() {
                        self.start_company_feynman(&ticker);
                    }
                }
                AlanScope::Industry(slug) => {
                    let same = self.feynman_mode_active.get_untracked()
                        && matches!(
                            self.feynman_scope.get_untracked(),
                            Some(FeynmanScope::Industry { slug: ref s }) if s == &slug
                        );
                    if !same && !slug.trim().is_empty() {
                        self.start_industry_feynman(&slug);
                    }
                }
                AlanScope::Briefing(_) | AlanScope::Portfolio => {}
            }
        }
    }

    /// Opens the unified Alan Canvas in `Split` (or preserves `Immersive`) scoped to `scope`
    /// on the requested `tab`.
    pub fn open_alan_for_scope(self, scope: AlanScope, tab: AlanCanvasTab) {
        let norm = scope.normalized();
        self.switch_alan_scope(norm.clone());
        self.alan_canvas_tab.set(tab);

        if self.alan_stage_mode.get_untracked() == AlanStageMode::Closed {
            self.alan_stage_mode.set(AlanStageMode::Split);
            if self.is_deep_research_view() {
                self.alan_deep_research_split_pref.set(true);
            }
        }
        self.apply_alan_sidebar_layout(self.alan_stage_mode.get_untracked());

        if tab == AlanCanvasTab::Feynman {
            match &norm {
                AlanScope::Company(ticker) if !ticker.trim().is_empty() => {
                    let same = self.feynman_mode_active.get_untracked()
                        && matches!(
                            self.feynman_scope.get_untracked(),
                            Some(FeynmanScope::Company { ticker: ref t }) if t.eq_ignore_ascii_case(ticker)
                        );
                    if !same {
                        self.start_company_feynman(ticker);
                    }
                }
                AlanScope::Industry(slug) if !slug.trim().is_empty() => {
                    let same = self.feynman_mode_active.get_untracked()
                        && matches!(
                            self.feynman_scope.get_untracked(),
                            Some(FeynmanScope::Industry { slug: ref s }) if s == slug
                        );
                    if !same {
                        self.start_industry_feynman(slug);
                    }
                }
                _ => {}
            }
        }
    }

    /// Opens the unified Alan Canvas for `scope`, attaching an anchor label and prefilling
    /// the interrogation draft with `seed_prompt` (0 LLM tokens until submitted).
    pub fn open_alan_with_anchor(self, scope: AlanScope, label: &str, seed_prompt: &str) {
        self.open_alan_for_scope(scope, AlanCanvasTab::Interrogate);
        let clean_label = label.trim();
        self.alan_anchor_label
            .set((!clean_label.is_empty()).then(|| clean_label.to_owned()));
        let clean_seed = seed_prompt.trim();
        if !clean_seed.is_empty() {
            self.agent_input_draft.set(clean_seed.to_owned());
        }
    }

    /// Toggles `📌` context pinning; unpinning immediately snaps scope back to the active view.
    pub fn toggle_alan_pin(self) {
        let next = !self.alan_context_pinned.get_untracked();
        self.alan_context_pinned.set(next);
        if !next {
            self.sync_alan_scope_to_context();
        }
    }

    /// Loads bounded persisted Alan conversation turns for `scope` and resolves deterministic
    /// [`InlineEvidenceCard`]s for each assistant reply's Acme tokens.
    pub fn load_alan_session(self, scope: &AlanScope) {
        let paths = self.paths.get_untracked();
        let norm = scope.normalized();
        let persisted = alan_session::load_alan_session(&paths, &norm);
        let focus_ticker = match &norm {
            AlanScope::Company(t) => t.as_str(),
            _ => "",
        };
        let reports = self.reports.get_untracked();
        let mut dossier_map = HashMap::new();
        for rep in &reports {
            if !focus_ticker.is_empty() && rep.ticker.eq_ignore_ascii_case(focus_ticker) {
                dossier_map.insert(rep.ticker.clone(), self.selected_dossier.get_untracked());
            } else if let Ok(d) = store::load_dossier(&paths, &rep.ticker) {
                dossier_map.insert(rep.ticker.clone(), d);
            }
        }

        let mut cards_map: HashMap<String, Vec<InlineEvidenceCard>> = HashMap::new();
        let mut ui_msgs = Vec::with_capacity(persisted.messages.len());
        for m in persisted.messages {
            let role = match m.role {
                PersistedAlanRole::User => AgentMessageRole::User,
                PersistedAlanRole::Assistant => AgentMessageRole::Assistant,
                PersistedAlanRole::SystemNote => AgentMessageRole::SystemNote,
            };
            let raw_src = if m.raw_text.is_empty() {
                m.text.clone()
            } else {
                m.raw_text.clone()
            };
            let (text, tokens) = if role == AgentMessageRole::Assistant {
                let (cleaned, toks) =
                    parse_acme_evidence_tokens(&raw_src, focus_ticker, &reports, &dossier_map);
                if !toks.is_empty() {
                    let resolved = resolve_inline_evidence_cards(&paths, &toks);
                    if !resolved.is_empty() {
                        cards_map.insert(m.id.clone(), resolved);
                    }
                }
                (if cleaned.is_empty() { m.text } else { cleaned }, toks)
            } else {
                (m.text, Vec::new())
            };
            ui_msgs.push(AgentUiMessage {
                id: m.id,
                role,
                raw_text: raw_src,
                text,
                tokens,
                streaming: false,
            });
        }

        self.alan_evidence_cards.set(cards_map);
        self.agent_messages.set(ui_msgs);
    }

    /// Atomically persists the active Alan conversation turns to `<workbench>/alan_sessions/`.
    pub fn save_alan_session(self) {
        let paths = self.paths.get_untracked();
        let scope = self.alan_scope.get_untracked().normalized();
        let msgs = self.agent_messages.get_untracked();
        if msgs.is_empty() {
            return;
        }
        let now = store::now_ms();
        let mut persisted_msgs = Vec::with_capacity(msgs.len());
        for (idx, m) in msgs.into_iter().enumerate() {
            if m.streaming && m.text.trim().is_empty() && m.raw_text.trim().is_empty() {
                continue;
            }
            let role = match m.role {
                AgentMessageRole::User => PersistedAlanRole::User,
                AgentMessageRole::Assistant => PersistedAlanRole::Assistant,
                AgentMessageRole::SystemNote => PersistedAlanRole::SystemNote,
            };
            persisted_msgs.push(PersistedAlanMessage {
                id: m.id,
                role,
                text: m.text,
                raw_text: m.raw_text,
                created_at_ms: now.saturating_add(idx as u64),
            });
        }
        if persisted_msgs.is_empty() {
            return;
        }
        let mut session = PersistedAlanSession::empty(&scope);
        session.updated_at_ms = now;
        session.messages = persisted_msgs;
        if let Err(err) = alan_session::save_alan_session(&paths, &session) {
            log::warn!(
                "Failed to save Alan session ({}): {err:#}",
                scope.scope_key()
            );
        }
    }

    /// Submits a scoped interrogation question inside the unified Alan Canvas across any [`AlanScope`].
    pub fn submit_scoped_alan_question(self, raw_question: String) {
        let trimmed = raw_question.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let l = self.lang.get_untracked();
        let scope = self.alan_scope.get_untracked().normalized();
        let anchor = self.alan_anchor_label.get_untracked();
        self.alan_anchor_label.set(None);
        self.agent_input_draft.set(String::new());
        self.alan_reply_target.set(AlanReplyTarget::Company);
        self.agent_session_ticker.set(match &scope {
            AlanScope::Company(t) => Some(t.clone()),
            _ => None,
        });
        self.flush_pending_agent_stream();
        self.agent_streaming.set(true);
        self.agent_status_hint.set(Some(
            l.t("正在连接 Alan…", "Connecting to Alan…").to_owned(),
        ));

        let display_q = match anchor {
            Some(ref label) if !label.is_empty() => format!("[{label}] {trimmed}"),
            _ => trimmed.clone(),
        };
        let short_q: String = display_q.chars().take(72).collect();
        self.append_tape(
            None,
            TuringTapeKind::Input,
            format!("{} · {short_q}", scope.label_for(l)),
            Some(display_q.clone()),
            "sent".to_owned(),
        );

        let user_seq = self.next_agent_seq();
        self.agent_messages.update(|msgs| {
            msgs.push(AgentUiMessage {
                id: format!("user-{user_seq}"),
                role: AgentMessageRole::User,
                raw_text: display_q.clone(),
                text: display_q.clone(),
                tokens: Vec::new(),
                streaming: false,
            });
        });

        self.save_alan_session();
        let handle = self.ensure_alan_handle();
        handle.submit_scoped(&scope, l, display_q);
    }

    pub fn submit_alan_question(
        self,
        ticker: &str,
        name: &str,
        bucket: Bucket,
        raw_question: String,
    ) {
        let question = raw_question.trim().to_owned();
        if question.is_empty() {
            return;
        }
        let l = self.lang.get_untracked();
        let short_q: String = question.chars().take(72).collect();
        batch(|| {
            self.flush_pending_agent_stream();
            let user_seq = self.next_agent_seq();
            self.agent_input_draft.set(String::new());
            self.alan_reply_target.set(AlanReplyTarget::Company);
            self.agent_session_ticker.set(Some(ticker.to_owned()));
            self.agent_streaming.set(true);
            self.agent_status_hint.set(Some(
                l.t("正在连接 Alan…", "Connecting to Alan…").to_owned(),
            ));
            self.append_tape(
                None,
                TuringTapeKind::Input,
                format!("{ticker} · {short_q}"),
                Some(question.clone()),
                "sent".to_owned(),
            );
            self.agent_messages.update(|msgs| {
                msgs.push(AgentUiMessage {
                    id: format!("user-{user_seq}"),
                    role: AgentMessageRole::User,
                    raw_text: question.clone(),
                    text: question.clone(),
                    tokens: Vec::new(),
                    streaming: false,
                });
            });
        });

        self.save_alan_session();
        let handle = self.ensure_alan_handle();
        handle.submit(ticker, name, bucket, question);
    }

    pub fn start_feynman_interrogation(self, ticker: &str, name: &str, bucket: Bucket) {
        let l = self.lang.get_untracked();
        let starter = match l {
            UiLang::Zh => format!(
                "请使用 m3_report 与 m3_dossier 获取 {ticker}（{name}）的确定性财务报告与现有审讯档案，指出当前估值与护城河中最脆弱的核心假设，并向我发起一轮费曼审讯追问。"
            ),
            UiLang::En => format!(
                "Please use m3_report and m3_dossier to fetch the deterministic financial report and existing interrogation dossier for {ticker} ({name}), identify the most fragile assumptions in current valuation and moat, and initiate a round of Feynman interrogation."
            ),
        };
        self.submit_alan_question(ticker, name, bucket, starter);
    }

    pub fn submit_industry_alan_question(self, raw_question: &str) {
        let question = raw_question.trim().to_owned();
        if question.is_empty() {
            return;
        }
        let Some(profile) = self.selected_industry() else {
            return;
        };
        let primer = self.industry_primer_md.get_untracked().unwrap_or_default();
        let full_prompt = compose_industry_tutor_turn(&profile, &primer, &question);
        let l = self.lang.get_untracked();

        self.industry_alan_input.set(String::new());
        self.alan_reply_target
            .set(AlanReplyTarget::Industry(profile.slug.clone()));
        self.industry_alan_streaming.set(true);
        self.industry_streaming_text.set(String::new());
        self.industry_alan_status_hint.set(Some(
            l.t("Alan 行业导师思考中…", "Alan industry tutor thinking…")
                .to_owned(),
        ));

        let user_seq = self.next_agent_seq();
        self.industry_alan_messages.update(|msgs| {
            msgs.push(AgentUiMessage {
                id: format!("ind-u-{user_seq}"),
                role: AgentMessageRole::User,
                raw_text: question.clone(),
                text: question.clone(),
                tokens: Vec::new(),
                streaming: false,
            });
        });

        let handle = self.ensure_alan_handle();
        handle.submit_prompt(question, full_prompt);
    }

    pub fn trigger_industry_feynman_quiz(self) {
        let Some(profile) = self.selected_industry() else {
            return;
        };
        let primer = self.industry_primer_md.get_untracked().unwrap_or_default();
        let full_prompt = compose_feynman_quiz_turn(&profile, &primer);
        let l = self.lang.get_untracked();
        let display = match l {
            UiLang::Zh => format!("对「{}」发起费曼通关自测（4 道尖锐追问）", profile.title),
            UiLang::En => format!(
                "Start Feynman Mastery Quiz for \"{}\" (4 sharp questions)",
                profile.title
            ),
        };

        self.alan_reply_target
            .set(AlanReplyTarget::Industry(profile.slug.clone()));
        self.industry_alan_streaming.set(true);
        self.industry_streaming_text.set(String::new());
        self.industry_alan_status_hint.set(Some(
            l.t("正在生成费曼通关考题…", "Generating Feynman quiz…")
                .to_owned(),
        ));

        let user_seq = self.next_agent_seq();
        self.industry_alan_messages.update(|msgs| {
            msgs.push(AgentUiMessage {
                id: format!("ind-fq-u-{user_seq}"),
                role: AgentMessageRole::User,
                raw_text: display.clone(),
                text: display.clone(),
                tokens: Vec::new(),
                streaming: false,
            });
        });

        let handle = self.ensure_alan_handle();
        handle.submit_prompt(display, full_prompt);
    }

    pub fn interrupt_alan(self) {
        self.alan_handle.with(|opt| {
            if let Some(h) = opt {
                h.interrupt();
            }
        });
        let l = self.lang.get_untracked();
        batch(|| {
            self.flush_pending_agent_stream();
            self.agent_streaming.set(false);
            self.industry_alan_streaming.set(false);
            self.industry_streaming_text.set(String::new());
            self.agent_status_hint.set(Some(
                l.t("已中断当前审讯", "Interrogation interrupted")
                    .to_owned(),
            ));
        });
    }

    pub fn reset_alan_session(self) {
        let paths = self.paths.get_untracked();
        let scope = self.alan_scope.get_untracked().normalized();
        let _ = alan_session::clear_alan_session(&paths, &scope);
        self.alan_handle.with(|opt| {
            if let Some(h) = opt {
                h.reset();
            }
        });
        batch(|| {
            self.agent_messages.set(Vec::new());
            self.alan_evidence_cards.set(HashMap::new());
            self.alan_anchor_label.set(None);
            self.industry_alan_messages.set(Vec::new());
            self.agent_tape.set(Vec::new());
            self.agent_expanded_evidence.set(None);
            self.agent_expanded_tape.set(None);
            self.agent_streaming.set(false);
            self.agent_streaming_text.set(String::new());
            self.industry_alan_streaming.set(false);
            self.industry_streaming_text.set(String::new());
            self.agent_status_hint.set(None);
            self.industry_alan_status_hint.set(None);
        });
    }

    fn drain_alan_events(self) {
        let events = self
            .alan_handle
            .with(|opt| opt.as_ref().map(|h| h.drain_events()).unwrap_or_default());
        if events.is_empty() {
            return;
        }
        let target = self.alan_reply_target.get_untracked();
        // O(1) fast path: pure streaming TextDelta batch updates only the streaming text leaf
        // signal without cloning agent_messages, reports, or rebuilding the chat DOM.
        if is_pure_streaming_delta_batch(&events) {
            let (hint_sig, buf_sig) = match target {
                AlanReplyTarget::Company => (self.agent_status_hint, self.agent_streaming_text),
                AlanReplyTarget::Industry(_) => {
                    (self.industry_alan_status_hint, self.industry_streaming_text)
                }
            };
            batch(|| {
                if hint_sig.with_untracked(|h| h.is_some()) {
                    hint_sig.set(None);
                }
                buf_sig.update(|buf| append_text_deltas(buf, &events));
            });
            return;
        }
        let paths = self.paths.get_untracked();
        let scope = self.alan_scope.get_untracked();
        let focus_ticker =
            self.agent_session_ticker
                .get_untracked()
                .unwrap_or_else(|| match &scope {
                    AlanScope::Company(t) => t.clone(),
                    _ => self.selected_ticker.get_untracked(),
                });
        let reports = self.reports.get_untracked();
        let mut dossier_map = HashMap::new();
        if !focus_ticker.is_empty() {
            dossier_map.insert(focus_ticker.clone(), self.selected_dossier.get_untracked());
        }
        let l = self.lang.get_untracked();
        let (mut streaming, mut status_hint, mut streaming_buf, mut messages) = match target {
            AlanReplyTarget::Company => (
                self.agent_streaming.get_untracked(),
                self.agent_status_hint.get_untracked(),
                self.agent_streaming_text.get_untracked(),
                self.agent_messages.get_untracked(),
            ),
            AlanReplyTarget::Industry(_) => (
                self.industry_alan_streaming.get_untracked(),
                self.industry_alan_status_hint.get_untracked(),
                self.industry_streaming_text.get_untracked(),
                self.industry_alan_messages.get_untracked(),
            ),
        };
        let (prev_streaming, prev_status_hint, prev_streaming_buf) =
            (streaming, status_hint.clone(), streaming_buf.clone());
        let prev_tape = self.agent_tape.get_untracked();
        let mut tape = prev_tape.clone();
        let prev_msg_len = messages.len();
        let prev_last_text_len = messages.last().map(|m| m.raw_text.len()).unwrap_or(0);
        let prev_last_tokens = messages.last().map(|m| m.tokens.clone());
        let mut seq = self.agent_seq.get();
        let (mut reload_disk, mut turn_finished) = (false, false);

        for ev in &events {
            if matches!(ev, InterrogatorEvent::ResetDone)
                && self.alan_ignore_reset_done.with(|cnt| {
                    let skip = *cnt > 0;
                    if skip {
                        *cnt -= 1;
                    }
                    skip
                })
            {
                continue;
            }
            if matches!(ev, InterrogatorEvent::TurnDone { .. }) {
                turn_finished = true;
            }
            if apply_interrogator_event_buffered(
                &mut streaming,
                &mut status_hint,
                &mut streaming_buf,
                &mut messages,
                &mut tape,
                &mut seq,
                ev,
                &focus_ticker,
                &reports,
                &dossier_map,
                l,
            ) {
                reload_disk = true;
            }
        }
        if turn_finished {
            enrich_cross_ticker_tokens(
                &mut messages,
                &focus_ticker,
                &paths,
                &reports,
                &mut dossier_map,
            );
        }

        let tape_changed = tape != prev_tape;
        let streaming_buf_changed = streaming_buf != prev_streaming_buf;
        let last_tokens_changed = messages.last().map(|m| &m.tokens) != prev_last_tokens.as_ref();
        let msgs_changed = messages.len() != prev_msg_len
            || messages.last().map(|m| m.raw_text.len()).unwrap_or(0) != prev_last_text_len
            || last_tokens_changed
            || events.iter().any(|e| {
                matches!(
                    e,
                    InterrogatorEvent::ResetDone | InterrogatorEvent::Error { .. }
                )
            });
        self.agent_seq.replace(seq);
        batch(|| {
            if tape_changed {
                self.agent_tape.set(tape);
            }
            match target {
                AlanReplyTarget::Company => {
                    if last_tokens_changed || turn_finished {
                        let mut cards_map = self.alan_evidence_cards.get_untracked();
                        if refresh_evidence_cards_map(
                            &mut cards_map,
                            &messages,
                            &paths,
                            turn_finished,
                        ) {
                            self.alan_evidence_cards.set(cards_map);
                        }
                    }
                    if streaming != prev_streaming {
                        self.agent_streaming.set(streaming);
                    }
                    if streaming_buf_changed {
                        self.agent_streaming_text.set(streaming_buf);
                    }
                    if status_hint != prev_status_hint {
                        self.agent_status_hint.set(status_hint);
                    }
                    if msgs_changed {
                        self.agent_messages.set(messages);
                    }
                }
                AlanReplyTarget::Industry(_) => {
                    if streaming != prev_streaming {
                        self.industry_alan_streaming.set(streaming);
                    }
                    if streaming_buf_changed {
                        self.industry_streaming_text.set(streaming_buf);
                    }
                    if status_hint != prev_status_hint {
                        self.industry_alan_status_hint.set(status_hint);
                    }
                    if msgs_changed {
                        self.industry_alan_messages.set(messages);
                    }
                }
            }
        });
        if matches!(target, AlanReplyTarget::Company) && turn_finished {
            self.save_alan_session();
        }
        if reload_disk {
            self.reload_from_disk();
        }
    }
}

//! Falsification metrics CRUD and 3-round Feynman defense coach for `AppStore`.

use super::*;

impl AppStore {
    // ── Falsification Metrics CRUD & 3-Round Feynman Coach (Branch C) ────────

    /// Appends a human-authored falsification metric to `workbench/dossiers/<TICKER>.json`.
    pub fn add_falsification_metric(self, ticker: &str, metric: &str) {
        let trimmed = metric.trim();
        let norm_ticker = ticker.trim().to_ascii_uppercase();
        if norm_ticker.is_empty() || trimmed.is_empty() {
            return;
        }
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match crate::stores::add_confirmed_falsification_metric(&paths, &norm_ticker, trimmed) {
            Ok(dossier) => {
                if self
                    .selected_ticker
                    .get_untracked()
                    .eq_ignore_ascii_case(&norm_ticker)
                {
                    self.selected_dossier.set(Some(dossier));
                }
                self.set_info_notice(match l {
                    UiLang::Zh => format!("已为 {norm_ticker} 添加事前证伪指标"),
                    UiLang::En => format!("Added falsification metric for {norm_ticker}"),
                });
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("保存证伪指标失败", "Failed to save falsification metric")
                ));
            }
        }
    }

    /// Removes a falsification metric at `index` from `workbench/dossiers/<TICKER>.json`.
    pub fn remove_falsification_metric(self, ticker: &str, index: usize) {
        let norm_ticker = ticker.trim().to_ascii_uppercase();
        if norm_ticker.is_empty() {
            return;
        }
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        match crate::stores::remove_confirmed_falsification_metric(&paths, &norm_ticker, index) {
            Ok(dossier) => {
                if self
                    .selected_ticker
                    .get_untracked()
                    .eq_ignore_ascii_case(&norm_ticker)
                {
                    self.selected_dossier.set(Some(dossier));
                }
                self.set_info_notice(match l {
                    UiLang::Zh => format!("已移除 {norm_ticker} 的事前证伪指标"),
                    UiLang::En => format!("Removed falsification metric for {norm_ticker}"),
                });
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("移除证伪指标失败", "Failed to remove falsification metric")
                ));
            }
        }
    }

    /// Adopts a suggested falsification metric into the active company's dossier (and into
    /// the current Feynman draft metrics when a Feynman Coach session is active).
    pub fn adopt_suggested_falsification_metric(self, metric: &str) {
        let trimmed = metric.trim();
        if trimmed.is_empty() {
            return;
        }
        let target_ticker = match self.feynman_scope.get_untracked() {
            Some(FeynmanScope::Company { ticker }) if self.feynman_mode_active.get_untracked() => {
                ticker
            }
            _ => self.selected_ticker.get_untracked(),
        };
        if !target_ticker.trim().is_empty() {
            self.add_falsification_metric(&target_ticker, trimmed);
        }
        if self.feynman_mode_active.get_untracked() {
            self.add_feynman_draft_metric(trimmed);
        }
    }

    /// Initializes the 3-round Socratic Feynman Coach session for a Company Dossier.
    pub fn start_company_feynman(self, ticker: &str) {
        let norm_ticker = ticker.trim().to_ascii_uppercase();
        if norm_ticker.is_empty() {
            return;
        }
        let paths = self.paths.get_untracked();
        let scope = FeynmanScope::Company {
            ticker: norm_ticker.clone(),
        };
        let dossier = store::load_dossier(&paths, &norm_ticker).ok().flatten();
        let archive = feynman::load_defense_history(&paths, &scope).unwrap_or_default();

        self.feynman_scope.set(Some(scope));
        self.feynman_round.set(1);
        self.feynman_turns.set(Vec::new());
        self.feynman_input.set(String::new());
        self.feynman_draft_stance.set(
            dossier
                .as_ref()
                .and_then(|d| d.human_judgment().my_stance.clone())
                .unwrap_or_default(),
        );
        self.feynman_draft_metrics.set(
            dossier
                .as_ref()
                .map(|d| d.human_judgment().falsification_metrics.clone())
                .unwrap_or_default(),
        );
        self.feynman_busy.set(false);
        self.feynman_archive_markdown.set(archive);
        self.feynman_mode_active.set(true);
    }

    /// Initializes the 3-round Socratic Feynman Coach session for an Industry Study.
    pub fn start_industry_feynman(self, slug: &str) {
        let trimmed = slug.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let paths = self.paths.get_untracked();
        let scope = FeynmanScope::Industry { slug: trimmed };
        let archive = feynman::load_defense_history(&paths, &scope).unwrap_or_default();

        self.feynman_scope.set(Some(scope));
        self.feynman_round.set(1);
        self.feynman_turns.set(Vec::new());
        self.feynman_input.set(String::new());
        self.feynman_draft_stance.set(String::new());
        self.feynman_draft_metrics.set(Vec::new());
        self.feynman_busy.set(false);
        self.feynman_archive_markdown.set(archive);
        self.feynman_mode_active.set(true);
    }

    /// Submits the current Feynman defense round answer to Alan for structured Socratic critique.
    pub fn submit_feynman_round(self) {
        if self.feynman_busy.get_untracked() {
            return;
        }
        let Some(scope) = self.feynman_scope.get_untracked() else {
            return;
        };
        let l = self.lang.get_untracked();
        let answer = self.feynman_input.get_untracked().trim().to_owned();
        if answer.is_empty() {
            self.set_info_notice(
                l.t(
                    "请先输入你对本轮费曼问题的回答",
                    "Write your answer for this Feynman round first",
                )
                .to_owned(),
            );
            return;
        }
        let round_num = self.feynman_round.get_untracked().clamp(1, 3);
        let Some(round) = FeynmanRound::from_u8(round_num) else {
            return;
        };

        let paths = self.paths.get_untracked();
        let expected_root = paths.repo_root.clone();
        let (question, prompt) = match &scope {
            FeynmanScope::Company { ticker } => {
                let report = self.reports.with_untracked(|reps| {
                    reps.iter()
                        .find(|r| r.ticker.eq_ignore_ascii_case(ticker))
                        .cloned()
                });
                let dossier = self
                    .selected_dossier
                    .get_untracked()
                    .filter(|d| d.ticker.eq_ignore_ascii_case(ticker))
                    .or_else(|| store::load_dossier(&paths, ticker).ok().flatten());
                let subject_label = report
                    .as_ref()
                    .map(|r| format!("{} ({})", r.ticker, r.name))
                    .unwrap_or_else(|| ticker.clone());
                let question = feynman::round_question_prompt(&scope, round, &subject_label, l);
                let report_summary =
                    build_company_feynman_summary(ticker, report.as_ref(), dossier.as_ref());
                let metrics = self.feynman_draft_metrics.get_untracked();
                let prompt = feynman::compose_company_feynman_critique_prompt(
                    ticker,
                    &report_summary,
                    round,
                    &question,
                    &answer,
                    &metrics,
                    l,
                );
                (question, prompt)
            }
            FeynmanScope::Industry { slug } => {
                let profile_opt = self
                    .industries
                    .with_untracked(|list| list.iter().find(|p| p.slug == *slug).cloned())
                    .or_else(|| industry::load_industry(&paths, slug).ok());
                let Some(profile) = profile_opt else {
                    self.set_error_notice(format!(
                        "{}: {slug}",
                        l.t("未找到行业研究档案", "Industry study not found")
                    ));
                    return;
                };
                let primer_excerpt = self
                    .industry_primer_md
                    .get_untracked()
                    .filter(|_| {
                        self.selected_industry_slug.get_untracked().as_deref() == Some(slug)
                    })
                    .or_else(|| industry::load_industry_primer_md(&paths, slug))
                    .unwrap_or_default();
                let question = feynman::round_question_prompt(&scope, round, &profile.title, l);
                let prompt = feynman::compose_industry_feynman_critique_prompt(
                    &profile,
                    &primer_excerpt,
                    round,
                    &question,
                    &answer,
                    l,
                );
                (question, prompt)
            }
        };

        self.feynman_busy.set(true);
        let expected_scope = scope.normalized();

        run_blocking_or_err(
            move || -> Result<feynman::ParsedFeynmanCritique, String> {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("tokio runtime error: {e}"))?;
                let (parsed, _raw) = rt
                    .block_on(feynman::evaluate_feynman_round_with_alan(&paths, prompt, l))
                    .map_err(|e| format!("{e:#}"))?;
                Ok(parsed)
            },
            move |outcome| {
                self.feynman_busy.set(false);
                let l = self.lang.get_untracked();
                if self.paths.get_untracked().repo_root != expected_root {
                    return;
                }
                if self.feynman_scope.get_untracked().map(|s| s.normalized())
                    != Some(expected_scope)
                {
                    return;
                }
                match outcome {
                    Ok(Ok(parsed)) => {
                        self.feynman_input.set(String::new());
                        let turn = FeynmanTurn {
                            round: round_num,
                            prompt: question,
                            human_answer: answer,
                            alan_critique: parsed.critique,
                            blind_spots: parsed.blind_spots,
                            suggested_metrics: parsed.suggested_falsification_metrics,
                        };
                        self.feynman_turns.update(|turns| {
                            if let Some(existing) = turns.iter_mut().find(|t| t.round == round_num)
                            {
                                *existing = turn;
                            } else {
                                turns.push(turn);
                                turns.sort_by_key(|t| t.round);
                            }
                        });
                        if let Some(next_round) = round.next() {
                            self.feynman_round.set(next_round.as_u8());
                        }
                    }
                    Ok(Err(err)) | Err(err) => {
                        self.set_error_notice(format!(
                            "{}: {err}",
                            l.t("Alan 费曼点评未完成", "Alan Feynman critique failed")
                        ));
                    }
                }
            },
        );
    }

    pub fn add_feynman_draft_metric(self, metric: &str) {
        let trimmed = metric.trim();
        if trimmed.is_empty() {
            return;
        }
        self.feynman_draft_metrics.update(|list| {
            if !list.iter().any(|existing| existing.trim() == trimmed) {
                list.push(trimmed.to_owned());
            }
        });
    }

    pub fn remove_feynman_draft_metric(self, index: usize) {
        self.feynman_draft_metrics.update(|list| {
            if index < list.len() {
                list.remove(index);
            }
        });
    }

    /// Persists human sign-off (`feynman_checked_at`, `my_stance`, `falsification_metrics`)
    /// and appends the Feynman Defense transcript to the markdown archive.
    pub fn sign_off_feynman_defense(self) {
        if self.feynman_busy.get_untracked() {
            return;
        }
        let Some(scope) = self.feynman_scope.get_untracked() else {
            return;
        };
        let paths = self.paths.get_untracked();
        let l = self.lang.get_untracked();
        let my_stance = self.feynman_draft_stance.get_untracked().trim().to_owned();
        let metrics = self.feynman_draft_metrics.get_untracked();
        let turns = self.feynman_turns.get_untracked();
        let mut blind_spots = Vec::new();
        let mut seen = HashSet::new();
        for t in &turns {
            for b in &t.blind_spots {
                let bt = b.trim();
                if !bt.is_empty() && seen.insert(bt.to_owned()) {
                    blind_spots.push(bt.to_owned());
                }
            }
        }
        let completed_at = store::civil_today_iso();
        let summary = feynman::FeynmanDefenseSummary {
            scope: scope.normalized(),
            completed_at: completed_at.clone(),
            my_stance: my_stance.clone(),
            falsification_metrics: metrics.clone(),
            blind_spots,
            turns,
        };

        if let Err(err) = feynman::append_defense_summary(&paths, &summary) {
            self.set_error_notice(format!(
                "{}: {err:#}",
                l.t("写入费曼答辩归档失败", "Failed to archive Feynman defense")
            ));
            return;
        }

        let archive = feynman::load_defense_history(&paths, &summary.scope).unwrap_or_default();
        self.feynman_archive_markdown.set(archive);

        match summary.scope {
            FeynmanScope::Company { ticker } => {
                match store::apply_feynman_sign_off(
                    &paths,
                    &ticker,
                    my_stance,
                    metrics,
                    completed_at,
                ) {
                    Ok(updated) => {
                        if self
                            .selected_ticker
                            .get_untracked()
                            .eq_ignore_ascii_case(&ticker)
                        {
                            self.selected_dossier.set(Some(updated));
                        }
                        self.feynman_mode_active.set(false);
                        self.set_info_notice(match l {
                            UiLang::Zh => {
                                format!("已完成 {ticker} 费曼答辩签字并归档（现可平顺移入 IN）")
                            }
                            UiLang::En => {
                                format!("Signed off Feynman defense for {ticker} and archived")
                            }
                        });
                    }
                    Err(err) => {
                        self.set_error_notice(format!(
                            "{}: {err:#}",
                            l.t("保存人类签字结论失败", "Failed to save human sign-off")
                        ));
                    }
                }
            }
            FeynmanScope::Industry { slug } => {
                self.feynman_mode_active.set(false);
                self.set_info_notice(match l {
                    UiLang::Zh => format!("已完成行业「{slug}」费曼答辩并归档"),
                    UiLang::En => format!("Archived Feynman defense for industry \"{slug}\""),
                });
            }
        }
    }

    pub fn exit_feynman_mode(self) {
        self.feynman_mode_active.set(false);
        self.feynman_busy.set(false);
    }
}

pub(crate) fn should_open_graduation_gate(
    paths: &WorkspacePaths,
    ticker: &str,
    target: Bucket,
) -> bool {
    if target != Bucket::Core {
        return false;
    }
    let upper = ticker.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return false;
    }
    let dossier = store::load_dossier(paths, &upper)
        .ok()
        .flatten()
        .or_else(|| store::load_dossier(paths, ticker.trim()).ok().flatten());
    feynman::needs_feynman_graduation_gate(dossier.as_ref())
}

fn build_company_feynman_summary(
    ticker: &str,
    report: Option<&MungerReport>,
    dossier: Option<&Dossier>,
) -> String {
    let mut lines = Vec::new();
    if let Some(rep) = report {
        lines.push(format!(
            "Ticker: {} | Name: {} | Bucket: {}",
            rep.ticker,
            rep.name,
            rep.bucket.code()
        ));
        if let Some(p) = &rep.price {
            lines.push(format!("Latest Price: {} {}", rep.currency, p.price));
        }
        if let Some(v) = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref())
            && let Some(strike) = v.strike_price
        {
            lines.push(format!(
                "Strike Price ({}): {} {strike}",
                v.basis_label, rep.currency
            ));
        }
        if let Some(roic) = rep.roic_5y_avg_pct {
            lines.push(format!("5Y Avg ROIC: {}%", roic.round_dp(2).normalize()));
        }
        if let Some(gm) = rep.gross_margin_5y_avg_pct {
            lines.push(format!(
                "5Y Avg Gross Margin: {}%",
                gm.round_dp(2).normalize()
            ));
        }
    } else {
        lines.push(format!("Ticker: {ticker}"));
    }
    if let Some(dos) = dossier {
        if !dos.three_sentence_business.trim().is_empty() {
            lines.push(format!(
                "3-Sentence Business: {}",
                dos.three_sentence_business.trim()
            ));
        }
        if !dos.premortem.is_empty() {
            lines.push(format!("Premortem Risks: {}", dos.premortem.join("; ")));
        }
    }
    lines.join("\n")
}

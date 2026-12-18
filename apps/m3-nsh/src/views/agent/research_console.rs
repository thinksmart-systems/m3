use super::*;

pub(super) fn render_alan_feynman_pane(store: AppStore) -> impl IntoElement {
    scroll()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(
            view()
                .w_full()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(dynamic(move || {
                    let l = store.lang.get();
                    let scope = store.alan_scope.get();
                    let feynman_active = store.feynman_mode_active.get();
                    let feynman_scope = store.feynman_scope.get();

                    match &scope {
                        AlanScope::Company(ticker) => {
                            let matches_active = feynman_active
                                && matches!(
                                    &feynman_scope,
                                    Some(FeynmanScope::Company { ticker: t }) if t.eq_ignore_ascii_case(ticker)
                                );
                            if matches_active {
                                return view().into_element();
                            }
                            let tk = ticker.clone();
                            obsidian_card()
                                .p(px(16.0))
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(
                                    text(match l {
                                        UiLang::Zh => format!("3 轮费曼答辩 · {ticker}"),
                                        UiLang::En => format!("3-Round Feynman Defense · {ticker}"),
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(INK_HERO)),
                                )
                                .child(
                                    text(l.t(
                                        "通过「护城河与单位经济 → 5年死法与可证伪指标 → 估值纪律」三轮苏格拉底反刍后，由你亲手签字写入 Dossier。",
                                        "Complete 3 Socratic rounds (Moat & Economics -> 5Y Failure Modes -> Valuation Discipline), then sign off personally into your Dossier.",
                                    ))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .line_height(px(18.0))
                                    .text_color(rgb(INK_SECONDARY)),
                                )
                                .child(
                                    view().pt(px(4.0)).flex().flex_row().child(action_button(
                                        l.t("开始 3 轮费曼答辩", "Start 3-Round Feynman Coach"),
                                        true,
                                        move || store.start_company_feynman(&tk),
                                    )),
                                )
                                .into_element()
                        }
                        AlanScope::Industry(slug) => {
                            let matches_active = feynman_active
                                && matches!(
                                    &feynman_scope,
                                    Some(FeynmanScope::Industry { slug: s }) if s == slug
                                );
                            if matches_active {
                                return view().into_element();
                            }
                            let sl = slug.clone();
                            let label = scope_pill_label(store, &scope, l);
                            obsidian_card()
                                .p(px(16.0))
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(
                                    text(match l {
                                        UiLang::Zh => format!("行业 3 轮费曼答辩 · {label}"),
                                        UiLang::En => format!("Industry Feynman Defense · {label}"),
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(INK_HERO)),
                                )
                                .child(
                                    text(l.t(
                                        "用大白话讲清该行业利润池归属、失败模式与估值锚区间，完成后归档至行业研究手册。",
                                        "Articulate value-chain profit pools, failure modes, and valuation bounds in plain language to archive your defense.",
                                    ))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .line_height(px(18.0))
                                    .text_color(rgb(INK_SECONDARY)),
                                )
                                .child(
                                    view().pt(px(4.0)).flex().flex_row().child(action_button(
                                        l.t("开始行业费曼答辩", "Start Industry Feynman Coach"),
                                        true,
                                        move || store.start_industry_feynman(&sl),
                                    )),
                                )
                                .into_element()
                        }
                        AlanScope::Briefing(_) | AlanScope::Portfolio => {
                            let sel_ticker = store.selected_ticker.get();
                            let sel_ind = store.selected_industry_slug.get();
                            let mut btns = view().flex().flex_row().flex_wrap().gap(px(8.0));
                            if !sel_ticker.trim().is_empty() {
                                let tk = sel_ticker.clone();
                                btns = btns.child(action_button(
                                    match l {
                                        UiLang::Zh => format!("答辩 {sel_ticker}"),
                                        UiLang::En => format!("Defend {sel_ticker}"),
                                    },
                                    true,
                                    move || {
                                        store.open_alan_for_scope(
                                            AlanScope::Company(tk.clone()),
                                            AlanCanvasTab::Feynman,
                                        );
                                    },
                                ));
                            }
                            if let Some(slug) = sel_ind {
                                let sl = slug.clone();
                                btns = btns.child(action_button(
                                    l.t("答辩当前行业", "Defend Selected Industry"),
                                    false,
                                    move || {
                                        store.open_alan_for_scope(
                                            AlanScope::Industry(sl.clone()),
                                            AlanCanvasTab::Feynman,
                                        );
                                    },
                                ));
                            }
                            obsidian_card()
                                .p(px(16.0))
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(
                                    text(l.t(
                                        "费曼答辩需绑定具体公司或行业",
                                        "Feynman Defense Scopes to a Company or Industry",
                                    ))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(INK_HERO)),
                                )
                                .child(
                                    text(l.t(
                                        "当前上下文为全局视图。请打开一家公司研报或行业研究，或使用下方快捷入口启动 3 轮费曼答辩。",
                                        "Current scope is overview. Open a company dossier or industry study, or launch a 3-round defense below.",
                                    ))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .line_height(px(18.0))
                                    .text_color(rgb(INK_SECONDARY)),
                                )
                                .child(btns)
                                .into_element()
                        }
                    }
                }))
                .child(feynman_coach_panel_for_canvas(store)),
        )
}

/// Renders the legacy Company Desk view wrapper (retained while feature views migrate).
pub fn agent_view(store: AppStore) -> impl IntoElement {
    let focus_draft = signal(String::new());
    let tape_drawer_open = signal(false);

    scroll().flex_1().min_w(px(0.0)).min_h(px(0.0)).child(
        view()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(deep_research_console(store, focus_draft))
            .child(feynman_coach_panel(store, false))
            .child(cross_company_context_strip(store))
            .child(living_research_memo_card(store, false))
            .child(research_runs_history_card(store))
            .child(alan_console(store, tape_drawer_open))
            .child(dossier_staff_draft_section(store)),
    )
}

pub(super) fn current_report_untracked(store: AppStore) -> Option<MungerReport> {
    let ticker = store.selected_ticker.get_untracked();
    store
        .reports
        .with_untracked(|reps| reps.iter().find(|r| r.ticker == ticker).cloned())
}

pub(super) fn perspective_title_for(id: &str, fallback_cn: &str, lang: UiLang) -> String {
    match (lang, id) {
        (UiLang::En, "moat") => "Moat".to_owned(),
        (UiLang::En, "accounting") => "Accounting".to_owned(),
        (UiLang::En, "latent_peers") => "Latent Peers".to_owned(),
        (UiLang::En, "premortem") => "5Y Pre-Mortem".to_owned(),
        _ => fallback_cn.to_owned(),
    }
}

pub(super) fn deep_research_console(store: AppStore, focus_draft: Signal<String>) -> View {
    obsidian_card()
        .child(dynamic(move || {
            let l = store.lang.get();
            let ticker = store.selected_ticker.get();
            let running = store.deep_research_running.get();
            let active_for_ticker = store
                .deep_research_ticker
                .get()
                .as_deref()
                .is_some_and(|t| t.eq_ignore_ascii_case(&ticker));
            let blocked_reason = store.deep_research_budget_blocked.get();
            let last_completed = store
                .deep_research_last_result
                .with(|r| r.as_ref().is_some_and(|x| x.status == "completed"));

            let (budget_txt, budget_fg, budget_bg, budget_br) = match store.budget_report.get() {
                Some(b) => {
                    let used = b.usage.total_cost_usd.round_dp(2).normalize();
                    let limit = b.config.monthly_budget_usd.round_dp(2).normalize();
                    let exhausted = b.remaining_monthly_usd <= Decimal::ZERO
                        || b.remaining_monthly_tokens == 0;
                    let (fg, bg, br) = if exhausted {
                        (CORAL_FG, CORAL_BG, CORAL_BORDER)
                    } else if b.config.monthly_budget_usd > Decimal::ZERO
                        && used * Decimal::from(10) >= b.config.monthly_budget_usd * Decimal::from(8)
                    {
                        (GOLD_FG, GOLD_BG, GOLD_BORDER)
                    } else {
                        (EMERALD_FG, EMERALD_BG, EMERALD_BORDER)
                    };
                    let lbl = match l {
                        UiLang::Zh => format!("本月 AI 预算 ${used:.2} / ${limit:.2}"),
                        UiLang::En => format!("Monthly AI Budget ${used:.2} / ${limit:.2}"),
                    };
                    (lbl, fg, bg, br)
                }
                None => (
                    l.t("本月 AI 预算 $0.00 / $10.00", "Monthly AI Budget $0.00 / $10.00")
                        .to_owned(),
                    EMERALD_FG,
                    EMERALD_BG,
                    EMERALD_BORDER,
                ),
            };

            let status_badge = if running {
                badge_pill(
                    l.t("4 视角并行分析中…", "4-perspective analysis running…"),
                    VIOLET_FG,
                    VIOLET_BG,
                    VIOLET_BORDER,
                )
            } else if active_for_ticker && blocked_reason.is_some() {
                badge_pill(
                    l.t("预算闸门已拦截", "Budget Gate Blocked"),
                    CORAL_FG,
                    CORAL_BG,
                    CORAL_BORDER,
                )
            } else if active_for_ticker && last_completed {
                badge_pill(
                    l.t("最近运行已完成", "Latest Run Complete"),
                    EMERALD_FG,
                    EMERALD_BG,
                    EMERALD_BORDER,
                )
            } else {
                badge_pill(
                    l.t(
                        "受预算硬门控 · 只读湖仓工具",
                        "Budget Hard-Gated · Read-only Lakehouse Tools",
                    ),
                    SKY_FG,
                    SKY_BG,
                    SKY_BORDER,
                )
            };

            let header_title = if ticker.is_empty() {
                "Research Desk · Deep Research".to_owned()
            } else {
                format!("Research Desk · Deep Research ({ticker})")
            };

            view()
                .px(px(16.0))
                .py(px(12.0))
                .bg(rgb(BG_WELL))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(VIOLET_FG)))
                        .child(
                            text(header_title)
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(status_badge)
                        .child(badge_pill(budget_txt, budget_fg, budget_bg, budget_br)),
                )
                .child(action_button(
                    if running {
                        l.t("4 视角并行运行中…", "4-Perspective Run Active…")
                    } else {
                        l.t("启动 4 视角深研", "Run 4-Lens Deep Research")
                    },
                    !running,
                    move || {
                        let cur_ticker = store.selected_ticker.get_untracked();
                        let focus = focus_draft.get_untracked().trim().to_owned();
                        if focus.is_empty() || cur_ticker.trim().is_empty() {
                            store.run_deep_research_selected();
                        } else {
                            store.start_deep_research(&cur_ticker, Some(focus), "manual");
                        }
                    },
                ))
        }))
        // Optional Focus Input mounted once outside dynamic() so IME & focus stay intact
        .child(
            view()
                .px(px(16.0))
                .py(px(10.0))
                .bg(rgb(BG_SURFACE))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    text(move || store.lang.get().t("聚焦维度", "Focus").to_owned())
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED)),
                )
                .child(
                    styled_input(
                        move || focus_draft.get(),
                        move || {
                            store
                                .lang
                                .get()
                                .t(
                                    "可选：指定 4 视角深研重点（例如：定价权 / SBC 稀释 / 客户集中度）…",
                                    "Optional focus for 4-lens research (e.g. pricing power, SBC, churn)…",
                                )
                                .to_owned()
                        },
                        false,
                    )
                    .flex_1()
                    .on_change(move |val: &str| {
                        focus_draft.set(val.to_owned());
                    })
                    .on_submit(move |val: &str| {
                        let cur_ticker = store.selected_ticker.get_untracked();
                        let focus = val.trim().to_owned();
                        if focus.is_empty() || cur_ticker.trim().is_empty() {
                            store.run_deep_research_selected();
                        } else {
                            store.start_deep_research(&cur_ticker, Some(focus), "manual");
                        }
                    }),
                )
                .child(when(
                    move || !focus_draft.with(|f| f.trim().is_empty()),
                    move || {
                        action_button(
                            move || store.lang.get().t("清除", "Clear").to_owned(),
                            false,
                            move || focus_draft.set(String::new()),
                        )
                    },
                )),
        )
        .child(dynamic(move || {
            let l = store.lang.get();
            let ticker = store.selected_ticker.get();
            let active_for_ticker = store
                .deep_research_ticker
                .get()
                .as_deref()
                .is_some_and(|t| t.eq_ignore_ascii_case(&ticker));

            let mut body = view().flex().flex_col();

            if active_for_ticker && let Some(reason) = store.deep_research_budget_blocked.get() {
                body = body.child(
                    view()
                        .px(px(16.0))
                        .py(px(10.0))
                        .bg(rgba(CORAL_BG))
                        .border_b_1()
                        .border_color(rgba(CORAL_BORDER))
                        .child(
                            text(match l {
                                UiLang::Zh => format!("预算硬闸门已拦截（0 LLM Token 消耗）：{reason}"),
                                UiLang::En => {
                                    format!("Hard budget gate blocked (0 LLM tokens used): {reason}")
                                }
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(CORAL_FG)),
                        ),
                );
            } else if active_for_ticker && let Some(note) = store.deep_research_status_note.get() {
                body = body.child(
                    view()
                        .px(px(16.0))
                        .py(px(8.0))
                        .bg(rgb(BG_ROW_ALT))
                        .border_b_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .child(
                            text(note)
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_SECONDARY)),
                        ),
                );
            }

            let perspectives: Vec<DeepResearchPerspectiveUi> = if active_for_ticker {
                let live = store.deep_research_perspectives.get();
                if live.is_empty() {
                    default_deep_research_perspectives()
                } else {
                    live
                }
            } else {
                default_deep_research_perspectives()
            };

            let top_pair: Vec<DeepResearchPerspectiveUi> = perspectives.iter().take(2).cloned().collect();
            let bot_pair: Vec<DeepResearchPerspectiveUi> =
                perspectives.iter().skip(2).take(2).collect::<Vec<_>>().into_iter().cloned().collect();

            body.child(
                view()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .gap(px(10.0))
                            .children(top_pair.into_iter().map(|p| perspective_card(&p, l))),
                    )
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .gap(px(10.0))
                            .children(bot_pair.into_iter().map(|p| perspective_card(&p, l))),
                    ),
            )
        }))
}

pub(super) fn perspective_card(p: &DeepResearchPerspectiveUi, lang: UiLang) -> View {
    let (st_fg, st_bg, st_br) = match p.status {
        PerspectiveUiStatus::Pending => (INK_MUTED, BG_WELL, BORDER_SUBTLE),
        PerspectiveUiStatus::Running => (VIOLET_FG, VIOLET_BG, VIOLET_BORDER),
        PerspectiveUiStatus::Completed => (EMERALD_FG, EMERALD_BG, EMERALD_BORDER),
        PerspectiveUiStatus::Failed => (CORAL_FG, CORAL_BG, CORAL_BORDER),
    };
    let trimmed = p.stream_text.trim();
    let excerpt: String = if trimmed.is_empty() {
        match p.status {
            PerspectiveUiStatus::Pending => lang
                .t(
                    "点击「启动 4 视角深研」后，由独立只读子会话并行核验一手财报与公告证据。",
                    "Click \"Run 4-Lens Deep Research\" to launch parallel read-only sub-sessions verifying primary filings.",
                )
                .to_owned(),
            PerspectiveUiStatus::Running => lang
                .t(
                    "正在检索 Lakehouse 工具与生成分析结论…",
                    "Querying Lakehouse tools and synthesizing findings…",
                )
                .to_owned(),
            PerspectiveUiStatus::Completed => match lang {
                UiLang::Zh => format!("已完成（{} 字符，已合并至 Living Research Memo）", p.summary_chars),
                UiLang::En => format!("Completed ({} chars, merged into Living Research Memo)", p.summary_chars),
            },
            PerspectiveUiStatus::Failed => lang
                .t(
                    "未产生输出（已保留既有工作区状态）",
                    "No output produced (existing workspace preserved)",
                )
                .to_owned(),
        }
    } else {
        let chars: Vec<char> = trimmed.chars().collect();
        if chars.len() > 240 {
            let head: String = chars[..240].iter().collect();
            format!("{head}…")
        } else {
            trimmed.to_owned()
        }
    };

    let tools_line = if p.tools_used.is_empty() {
        "tools: —".to_owned()
    } else {
        format!("tools: {}", p.tools_used.join(", "))
    };
    let tok_line = if p.input_tokens > 0 || p.output_tokens > 0 {
        format!("{}in / {}out", p.input_tokens, p.output_tokens)
    } else if p.summary_chars > 0 {
        format!("{} chars", p.summary_chars)
    } else {
        p.id.clone()
    };

    view()
        .flex_1()
        .min_w(px(0.0))
        .p(px(12.0))
        .rounded_md()
        .bg(rgb(BG_VIEWPORT))
        .border_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(perspective_title_for(&p.id, &p.title_cn, lang))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                )
                .child(badge_pill(p.status.label_for(lang), st_fg, st_bg, st_br)),
        )
        .child(
            text(excerpt)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .line_height(px(18.0))
                .text_color(rgb(if trimmed.is_empty() {
                    INK_MUTED
                } else {
                    INK_PRIMARY
                })),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view().flex_1().min_w(px(0.0)).child(
                        text(tools_line)
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(INK_MUTED))
                            .truncate()
                            .number_of_lines(1),
                    ),
                )
                .child(
                    text(tok_line)
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(INK_MUTED)),
                ),
        )
}

/// Shared SIC Peer Percentiles & Lookalike Neighbors strip (used by both Tab 1 & Tab 2).
pub(crate) fn cross_company_context_strip(store: AppStore) -> View {
    obsidian_card()
        .p(px(16.0))
        .child(dynamic(move || {
            let l = store.lang.get();
            let ticker = store.selected_ticker.get();
            let peers_opt = store
                .selected_peers
                .get()
                .filter(|p| p.target.ticker.eq_ignore_ascii_case(&ticker) && p.peer_count > 1);
            let sim_hits = store.selected_similar_hits.get();
            let has_data = peers_opt.is_some() || !sim_hits.is_empty();

            let mut card = view().flex().flex_col().gap(px(12.0)).child(section_header(
                l.t(
                    "跨公司对照 · 同业分位数与语义相似",
                    "Cross-Company Comparison · Peer Percentiles & Latent Lookalikes",
                ),
                if has_data {
                    l.t("本地 L0/L1 · 0 LLM Token", "DUCKDB L0/L1 · 0 LLM TOKEN")
                        .to_owned()
                } else {
                    l.t("等待 L0/L1 湖仓数据", "Awaiting L0/L1 Lakehouse Data")
                        .to_owned()
                },
            ));

            if !has_data {
                return card.child(
                    text(l.t(
                        "同步全美股 L0/L1 湖仓后，此处展示 SIC 同业 ROIC/毛利/FCF 分位数与语义相似近邻公司。",
                        "After syncing US L0/L1 lakehouse, SIC peer ROIC/gross margin/strict FCF percentiles and semantic lookalikes appear here.",
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED)),
                );
            }

            if let Some(peers) = peers_opt {
                let roic_p = peers
                    .roic_percentile
                    .map(|v| format!("P{v:.0}"))
                    .unwrap_or_else(|| "—".to_owned());
                let gm_p = peers
                    .gross_margin_percentile
                    .map(|v| format!("P{v:.0}"))
                    .unwrap_or_else(|| "—".to_owned());
                let fcf_p = peers
                    .strict_fcf_yield_percentile
                    .map(|v| format!("P{v:.0}"))
                    .unwrap_or_else(|| "—".to_owned());

                card = card.child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .flex_wrap()
                                .gap(px(8.0))
                                .child(badge_pill(
                                    match l {
                                        UiLang::Zh => {
                                            format!("{} · {} 家同行", peers.sic_group, peers.peer_count)
                                        }
                                        UiLang::En => {
                                            format!("{} · {} peers", peers.sic_group, peers.peer_count)
                                        }
                                    },
                                    SKY_FG,
                                    SKY_BG,
                                    SKY_BORDER,
                                ))
                                .child(
                                    text(match l {
                                        UiLang::Zh => format!(
                                            "ROIC {roic_p} · 毛利率 {gm_p} · 严苛 FCF {fcf_p}"
                                        ),
                                        UiLang::En => format!(
                                            "ROIC {roic_p} · Gross Margin {gm_p} · Strict FCF {fcf_p}"
                                        ),
                                    })
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_PRIMARY)),
                                ),
                        )
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .children(peers.top_peers.into_iter().take(5).map(|p| {
                                    let jump = p.ticker.clone();
                                    let roic_s = p
                                        .roic_5y_avg_pct
                                        .map(|v| format!("{v:.0}%"))
                                        .unwrap_or_else(|| "—".to_owned());
                                    view()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded_xs()
                                        .bg(rgb(BG_WELL))
                                        .border_1()
                                        .border_color(rgb(BORDER_SUBTLE))
                                        .hover(|s| s.bg(rgb(BG_HOVER)))
                                        .cursor_pointer()
                                        .on_press(move || store.open_theme_member(&jump))
                                        .child(
                                            text(format!("{} {roic_s}", p.ticker))
                                                .font_family(FONT_MONO_NUM)
                                                .text_size(px(TEXT_XS))
                                                .text_color(rgb(INK_SECONDARY)),
                                        )
                                })),
                        ),
                );
            }

            if !sim_hits.is_empty() {
                card = card.child(
                    view()
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            text(l.t("语义相似公司:", "Latent Lookalike:"))
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_MUTED)),
                        )
                        .children(sim_hits.into_iter().map(|hit| {
                            let jump = hit.company.ticker.clone();
                            let sim_pct = (hit.score * 100.0).round() as i64;
                            let doc_type = hit
                                .evidence
                                .first()
                                .map_or("10-K", |e| e.doc_type.as_str())
                                .to_owned();
                            view()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_xs()
                                .bg(rgba(VIOLET_BG))
                                .border_1()
                                .border_color(rgba(VIOLET_BORDER))
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .cursor_pointer()
                                .on_press(move || store.open_theme_member(&jump))
                                .child(
                                    text(format!("{} · {}% · {}", hit.company.ticker, sim_pct, doc_type))
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(VIOLET_FG)),
                                )
                        })),
                );
            }

            card
        }))
}

/// Shared Living Research Memo card (compact summary for Tab 1, full 4-lens + citations for Tab 2).
pub(super) fn living_research_memo_card(store: AppStore, compact: bool) -> View {
    obsidian_card().child(dynamic(move || {
        let l = store.lang.get();
        let ticker = store.selected_ticker.get();
        let memo_rel = format!("workbench/memos/{ticker}.md");
        let raw_opt = store.selected_memo_raw.get();
        let parsed_opt = store.selected_memo_parsed.get();

        let mut actions = view().flex().flex_row().items_center().gap(px(8.0));
        if let Some(md) = raw_opt {
            let t_copy = ticker.clone();
            actions = actions.child(action_button(
                l.t("复制 Markdown", "Copy Markdown"),
                false,
                move || {
                    copy_text_with_notice(store, md.clone(), &format!("Memo {t_copy}"));
                },
            ));
        }
        if compact {
            actions = actions.child(action_button(
                l.t("展开 4 视角 & Alan →", "Open Deep Research & Alan →"),
                false,
                move || store.company_view_tab.set(CompanyViewTab::DeepResearchAlan),
            ));
        }
        let t_refresh = ticker.clone();
        actions = actions.child(action_button(l.t("刷新", "Refresh"), false, move || {
            store.reload_research_desk_context(&t_refresh);
            let cur_l = store.lang.get_untracked();
            store.set_info_notice(match cur_l {
                UiLang::Zh => format!("已从磁盘刷新 {t_refresh} Memo"),
                UiLang::En => format!("Reloaded {t_refresh} Memo from disk"),
            });
        }));

        let header = view()
            .px(px(16.0))
            .py(px(10.0))
            .bg(rgb(BG_WELL))
            .border_b_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(EMERALD_FG)))
                    .child(
                        text(format!("Living Research Memo · {memo_rel}"))
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                    ),
            )
            .child(actions);

        let mut card = view().flex().flex_col().child(header);

        let Some(memo) = parsed_opt else {
            return card.child(
                view().p(px(16.0)).child(
                    text(match l {
                        UiLang::Zh => format!(
                            "尚未生成 {memo_rel}。点击「启动 4 视角深研」或运行 `m3 research run {ticker}` 后将在此展示结构化活研报与一手引用。"
                        ),
                        UiLang::En => format!(
                            "{memo_rel} not generated yet. Click \"Run 4-Lens Deep Research\" or run `m3 research run {ticker}` to render the structured living memo and primary citations."
                        ),
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .line_height(px(19.0))
                    .text_color(rgb(INK_MUTED)),
                ),
            );
        };

        if !memo.metadata.is_empty() {
            card = card.child(
                view()
                    .px(px(16.0))
                    .py(px(8.0))
                    .bg(rgb(BG_ROW_ALT))
                    .border_b_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(12.0))
                    .children(memo.metadata.iter().map(|(k, v)| {
                        view()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                text(format!("{k}:"))
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED)),
                            )
                            .child(
                                text(v.clone())
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_PRIMARY)),
                            )
                    })),
            );
        }

        let perspective_sections: Vec<&MemoSection> = memo
            .sections
            .iter()
            .filter(|s| matches!(s.id.as_str(), "moat" | "accounting" | "latent_peers" | "premortem"))
            .collect();

        let mut body = view().p(px(16.0)).flex().flex_col().gap(px(12.0));
        if compact {
            for sec in perspective_sections {
                let first_line = sec
                    .body
                    .lines()
                    .map(str::trim)
                    .find(|ln| !ln.is_empty())
                    .unwrap_or("—");
                let chars: Vec<char> = first_line.chars().collect();
                let summary_line = if chars.len() > 160 {
                    let head: String = chars[..160].iter().collect();
                    format!("{head}…")
                } else {
                    first_line.to_owned()
                };
                body = body.child(
                    view()
                        .p(px(10.0))
                        .rounded_sm()
                        .bg(rgb(BG_VIEWPORT))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(sec.heading.clone())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(
                            text(summary_line)
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .line_height(px(18.0))
                                .text_color(rgb(INK_SECONDARY)),
                        ),
                );
            }
            if !memo.citations.is_empty() {
                body = body.child(
                    text(match l {
                        UiLang::Zh => format!("已挂载一手引用 {} 条（完整列表见 Tab 2）", memo.citations.len()),
                        UiLang::En => format!("{} primary citations attached (full list in Tab 2)", memo.citations.len()),
                    })
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(SKY_FG)),
                );
            }
        } else {
            for sec in perspective_sections {
                body = body.child(
                    view()
                        .p(px(12.0))
                        .rounded_sm()
                        .bg(rgb(BG_VIEWPORT))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(sec.heading.clone())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(
                            text(sec.body.clone())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .line_height(px(20.0))
                                .text_color(rgb(INK_SECONDARY)),
                        ),
                );
            }

            if !memo.citations.is_empty() {
                body = body.child(
                    view()
                        .p(px(12.0))
                        .rounded_sm()
                        .bg(rgb(BG_VIEWPORT))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            text(format!("EVIDENCE & CITATIONS ({})", memo.citations.len()))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(SKY_FG)),
                        )
                        .children(memo.citations.iter().take(10).map(|cite| {
                            text(cite.clone())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .line_height(px(17.0))
                                .text_color(rgb(INK_SECONDARY))
                        })),
                );
            }
        }

        if let Some(notes) = &memo.human_notes {
            body = body.child(
                view()
                    .p(px(12.0))
                    .rounded_sm()
                    .bg(rgba(GOLD_BG))
                    .border_1()
                    .border_color(rgba(GOLD_BORDER))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(l.t(
                            "人类主权区（深度研究永不覆盖）",
                            "## Human Notes (Human-Owned · Never Overwritten by Deep Research)",
                        ))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(GOLD_FG)),
                    )
                    .child(
                        text(notes.clone())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .line_height(px(19.0))
                            .text_color(rgb(INK_PRIMARY)),
                    ),
            );
        }

        card.child(body)
    }))
}

pub(super) fn research_runs_history_card(store: AppStore) -> View {
    obsidian_card().p(px(16.0)).child(dynamic(move || {
        let l = store.lang.get();
        let ticker = store.selected_ticker.get();
        let runs = store.selected_research_runs.get();

        let mut card = view().flex().flex_col().gap(px(10.0)).child(section_header(
            &match l {
                UiLang::Zh => format!("Deep Research 审计记录 · {ticker}"),
                UiLang::En => format!("Deep Research Audit Log · {ticker}"),
            },
            match l {
                UiLang::Zh => format!("{} 条最近运行（m3.duckdb · research_runs）", runs.len()),
                UiLang::En => format!("{} recent runs (m3.duckdb · research_runs)", runs.len()),
            },
        ));

        if runs.is_empty() {
            return card.child(
                text(l.t(
                    "暂无该标的的 Deep Research 运行记录。",
                    "No Deep Research runs recorded for this ticker yet.",
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED)),
            );
        }
        let len = runs.len();
        for (idx, run) in runs.into_iter().enumerate() {
            let (st_label, st_fg, st_bg, st_br) = match run.status {
                ResearchRunStatus::Reserved => ("reserved", SKY_FG, SKY_BG, SKY_BORDER),
                ResearchRunStatus::Completed => {
                    ("completed", EMERALD_FG, EMERALD_BG, EMERALD_BORDER)
                }
                ResearchRunStatus::BlockedBudget => {
                    ("blocked_budget", CORAL_FG, CORAL_BG, CORAL_BORDER)
                }
                ResearchRunStatus::Failed => ("failed", GOLD_FG, GOLD_BG, GOLD_BORDER),
                ResearchRunStatus::Running => ("running", VIOLET_FG, VIOLET_BG, VIOLET_BORDER),
            };
            let detail_txt = run
                .error
                .as_deref()
                .or(run.memo_path.as_deref())
                .unwrap_or("—")
                .to_owned();
            let mut row = view()
                .py(px(8.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0));
            if idx + 1 < len {
                row = row.border_b_1().border_color(rgb(BORDER_HAIRLINE));
            }
            card = card.child(
                row.child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge_pill(st_label, st_fg, st_bg, st_br))
                        .child(
                            text(run.run_id)
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_PRIMARY)),
                        )
                        .child(
                            text(format!("[{}]", run.trigger))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        )
                        .child(
                            view().flex_1().min_w(px(0.0)).child(
                                text(detail_txt)
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_SECONDARY))
                                    .truncate()
                                    .number_of_lines(1),
                            ),
                        ),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            text(format!("{}in/{}out", run.input_tokens, run.output_tokens))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(
                            text(format!("${:.4}", run.cost_usd.round_dp(4).normalize()))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(
                            text(fmt_time_cn_for(Some(run.started_at_ms), l))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                ),
            );
        }
        card
    }))
}

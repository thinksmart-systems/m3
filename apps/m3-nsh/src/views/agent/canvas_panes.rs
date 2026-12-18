use super::*;

pub(super) fn render_alan_interrogate_pane(store: AppStore, tape_expanded: Signal<bool>) -> View {
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        // Single-line collapsible Turing Tape status capsule (collapsed by default)
        .child(render_turing_tape_capsule(store, tape_expanded))
        // Scrollable conversation stream + deterministic InlineEvidenceCards
        .child(
            scroll().flex_1().min_h(px(0.0)).w_full().child(
                view()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(dynamic(move || render_alan_message_stream(store)))
                    .child(render_alan_streaming_tail(store, 14.0, 21.0, true)),
            ),
        )
        // Native IME-safe Composer mounted ONCE outside dynamic()
        .child(render_alan_composer_footer(store))
}

pub(super) fn render_turing_tape_capsule(store: AppStore, tape_expanded: Signal<bool>) -> View {
    view().child(dynamic(move || {
        let l = store.lang.get();
        let streaming = store.agent_streaming.get();
        let hint = store.agent_status_hint.get();
        let tape = store.agent_tape.get();
        if !streaming && tape.is_empty() {
            return view();
        }
        let open = tape_expanded.get();
        let expanded_seq = store.agent_expanded_tape.get();
        let len = tape.len();
        let latest = tape.last();

        let dot_col = if streaming {
            VIOLET_FG
        } else if let Some(entry) = latest {
            match entry.kind {
                TuringTapeKind::Policy | TuringTapeKind::Error => CORAL_FG,
                TuringTapeKind::Out => EMERALD_FG,
                TuringTapeKind::Tool => SKY_FG,
                TuringTapeKind::Input => INK_MUTED,
            }
        } else {
            EMERALD_FG
        };

        let capsule_text = if streaming {
            hint.or_else(|| latest.map(|e| format!("[{}] {}", e.kind.tag(), e.summary)))
                .unwrap_or_else(|| l.t("Alan 正在思考…", "Alan thinking…").to_owned())
        } else if let Some(entry) = latest {
            format!("[{}] {}", entry.kind.tag(), entry.summary)
        } else {
            l.t("确定性工具轨迹就绪", "Deterministic trace ready")
                .to_owned()
        };

        let mut wrapper = view()
            .w_full()
            .flex_shrink_0()
            .bg(rgb(BG_ROW_ALT))
            .border_b_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .flex()
            .flex_col()
            .child(
                view()
                    .h(px(30.0))
                    .px(px(12.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_press(move || tape_expanded.update(|v| *v = !*v))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(rgb(dot_col)),
                            )
                            .child(
                                text(capsule_text)
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_SECONDARY))
                                    .truncate()
                                    .number_of_lines(1),
                            ),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                text(format!("{len}"))
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED)),
                            )
                            .child(
                                icon(
                                    if open {
                                        ICON_CHEVRON_DOWN
                                    } else {
                                        ICON_CHEVRON_RIGHT
                                    },
                                    11.0,
                                )
                                .text_color(rgb(INK_MUTED)),
                            ),
                    ),
            );

        if open && !tape.is_empty() {
            wrapper = wrapper.child(
                scroll().w_full().max_h(px(180.0)).child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .border_t_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .bg(rgb(BG_WELL))
                        .flex()
                        .flex_col()
                        .children(tape.into_iter().enumerate().map(|(idx, row)| {
                            let row_seq = row.seq;
                            let row_expanded = expanded_seq == Some(row_seq);
                            let tag_color = match row.kind {
                                TuringTapeKind::Input => INK_MUTED,
                                TuringTapeKind::Tool => SKY_FG,
                                TuringTapeKind::Out => EMERALD_FG,
                                TuringTapeKind::Policy => CORAL_FG,
                                TuringTapeKind::Error => GOLD_FG,
                            };
                            let mut entry = view()
                                .py(px(4.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .on_press(move || {
                                    store.agent_expanded_tape.update(|cur| {
                                        *cur = if *cur == Some(row_seq) {
                                            None
                                        } else {
                                            Some(row_seq)
                                        };
                                    });
                                });
                            if idx + 1 < len {
                                entry = entry.border_b_1().border_color(rgb(BORDER_HAIRLINE));
                            }
                            entry = entry.child(
                                view()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        view()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                text(format!("{:04}", row.seq))
                                                    .font_family(FONT_MONO_TERM)
                                                    .text_size(px(TEXT_2XS))
                                                    .text_color(rgb(INK_MUTED)),
                                            )
                                            .child(
                                                text(format!("[{}]", row.kind.tag()))
                                                    .font_family(FONT_MONO_TERM)
                                                    .text_size(px(TEXT_2XS))
                                                    .text_color(rgb(tag_color)),
                                            )
                                            .child(
                                                view().flex_1().min_w(px(0.0)).child(
                                                    text(row.summary)
                                                        .font_family(FONT_MONO_TERM)
                                                        .text_size(px(TEXT_2XS))
                                                        .text_color(rgb(INK_PRIMARY))
                                                        .truncate()
                                                        .number_of_lines(1),
                                                ),
                                            ),
                                    )
                                    .child(
                                        text(row.status)
                                            .font_family(FONT_MONO_TERM)
                                            .text_size(px(TEXT_2XS))
                                            .text_color(rgb(INK_MUTED)),
                                    ),
                            );
                            if row_expanded && let Some(detail) = row.detail {
                                entry = entry.child(
                                    view().pl(px(20.0)).child(
                                        text(detail)
                                            .font_family(FONT_MONO_TERM)
                                            .text_size(px(TEXT_2XS))
                                            .line_height(px(16.0))
                                            .text_color(rgb(INK_SECONDARY)),
                                    ),
                                );
                            }
                            entry
                        })),
                ),
            );
        }

        wrapper
    }))
}

pub(super) fn scope_starter_prompts(
    scope: &AlanScope,
    lang: UiLang,
) -> Vec<(&'static str, String)> {
    match scope {
        AlanScope::Company(ticker) => vec![
            (
                lang.t("护城河与财务质量", "Moat & Accounting Check"),
                match lang {
                    UiLang::Zh => format!(
                        "基于 /mnt/m3 和确定性报告，检验 {ticker} 的 ROIC、严苛自由现金流转化率与护城河脆弱点。"
                    ),
                    UiLang::En => format!(
                        "Using /mnt/m3 and deterministic reports, stress-test {ticker}'s ROIC, strict FCF conversion, and moat fragility."
                    ),
                },
            ),
            (
                lang.t("5 年逆向事前验尸", "5Y Pre-Mortem"),
                match lang {
                    UiLang::Zh => format!(
                        "站在 5 年后回看，找出 {ticker} 最可能导致永久性本金损失的 3 条失败路径与可证伪指标。"
                    ),
                    UiLang::En => format!(
                        "Looking back from 5 years ahead, what are the 3 likeliest paths to >50% permanent drawdown for {ticker} and testable falsification metrics?"
                    ),
                },
            ),
        ],
        AlanScope::Industry(slug) => vec![
            (
                lang.t("产业链利润池", "Value Chain Profit Pool"),
                match lang {
                    UiLang::Zh => format!(
                        "读取行业 {slug} 档案与同行数据，拆解该产业链的定价权归属、单位经济模型与最容易看走眼的护城河幻觉。"
                    ),
                    UiLang::En => format!(
                        "Inspect industry {slug} and peer data to break down value-chain pricing power, unit economics, and moat illusions."
                    ),
                },
            ),
            (
                lang.t("行业典型死法", "Industry Failure Modes"),
                match lang {
                    UiLang::Zh => format!(
                        "在 {slug} 行业里，历史上的赢家或扩张者通常死于哪几类周期/技术/资本配置陷阱？"
                    ),
                    UiLang::En => format!(
                        "In {slug}, which cycle, tech, or capital-allocation traps typically destroy incumbents?"
                    ),
                },
            ),
        ],
        AlanScope::Briefing(_) => vec![
            (
                lang.t("解读本期异动", "Interpret Latest Briefing"),
                lang.t(
                    "结合最新简报与能力圈信号，哪条变化最值得我今天花时间深挖，哪几条属于可以忽略的噪音？",
                    "Based on the latest briefing and Circle signals, which delta truly merits deep work today and what is noise?",
                )
                .to_owned(),
            ),
            (
                lang.t("击球区优先排序", "Prioritize Strike Radar"),
                lang.t(
                    "对当前接近或处于击球区的 WATCH/IN 标的，按确定性与安全边际排序，并指出最需要补充证伪指标的公司。",
                    "Rank WATCH/IN companies near or in the Strike Zone by certainty and margin of safety, and flag missing falsification criteria.",
                )
                .to_owned(),
            ),
        ],
        AlanScope::Portfolio => vec![
            (
                lang.t("全局能力圈体检", "Circle Health Check"),
                lang.t(
                    "审视当前 watchlist 与决策账本：核心池 (IN) 存在哪些共性风险暴露或待处理红灯？",
                    "Review my watchlist and decision journal: what shared risks or open red flags exist in Core (IN)?",
                )
                .to_owned(),
            ),
            (
                lang.t("机会成本对照", "Opportunity Cost Audit"),
                lang.t(
                    "对照 IN 与 WATCH 中的候选标的，当前哪家公司的期望回报与确定性最占优？",
                    "Compare IN and WATCH candidates: where is expected return vs certainty strongest right now?",
                )
                .to_owned(),
            ),
        ],
    }
}

pub(super) fn render_inline_evidence_card(
    store: AppStore,
    card: InlineEvidenceCard,
    lang: UiLang,
) -> View {
    let jump_ticker = card.ticker.clone();
    let is_xbrl = card.source_kind == AcmeEvidenceKind::Xbrl;
    let cur = card.currency.as_deref().unwrap_or("USD");
    let price_str = fmt_price(card.latest_price, cur);
    let strike_str = fmt_price(card.strike_price, cur);
    let (gap_str, gap_pol) = fmt_pct_clean(card.strike_gap_pct, true);
    let roic_str = card
        .roic_5y
        .map(|v| format!("{:.1}%", v))
        .unwrap_or_else(|| "—".to_owned());
    let fcf_str = card
        .fcf_conversion_or_yield
        .map(|v| format!("{:.1}%", v))
        .unwrap_or_else(|| "—".to_owned());

    let (src_lbl, src_fg, src_bg, src_br) = match card.source_kind {
        AcmeEvidenceKind::Report => ("REPORT", EMERALD_FG, EMERALD_BG, EMERALD_BORDER),
        AcmeEvidenceKind::Xbrl => ("XBRL", SKY_FG, SKY_BG, SKY_BORDER),
        AcmeEvidenceKind::Dossier => ("DOSSIER", GOLD_FG, GOLD_BG, GOLD_BORDER),
    };

    let mut header_left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(card.ticker.clone())
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(INK_HERO)),
        )
        .child(
            view().flex_1().min_w(px(0.0)).child(
                text(card.name)
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_SECONDARY))
                    .truncate()
                    .number_of_lines(1),
            ),
        );
    if let Some(b) = card.bucket {
        let (bfg, bbg, bbr) = bucket_colors(b);
        header_left = header_left.child(badge_pill(b.code(), bfg, bbg, bbr));
    }

    let mut header_right = view()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(badge_pill(src_lbl, src_fg, src_bg, src_br));
    if card.warning_count > 0 {
        header_right = header_right.child(badge_pill(
            match lang {
                UiLang::Zh => format!("{} 警示", card.warning_count),
                UiLang::En => format!("{} warn", card.warning_count),
            },
            CORAL_FG,
            CORAL_BG,
            CORAL_BORDER,
        ));
    }

    let gap_col = if gap_pol < 0 {
        EMERALD_FG
    } else if gap_pol > 0 {
        GOLD_FG
    } else {
        INK_SECONDARY
    };

    view()
        .w_full()
        .p(px(10.0))
        .rounded_md()
        .cursor_pointer()
        .bg(rgb(BG_SURFACE))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .on_press(move || {
            let exists = store.reports.with_untracked(|reps| {
                reps.iter()
                    .any(|r| r.ticker.eq_ignore_ascii_case(&jump_ticker))
            });
            if exists {
                store.open_company(
                    &jump_ticker,
                    if is_xbrl {
                        CompanyViewTab::XbrlInspector
                    } else {
                        CompanyViewTab::FinancialsMemo
                    },
                );
            } else {
                store.open_inbox_signal_target(&jump_ticker);
            }
        })
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(header_left)
                .child(header_right),
        )
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
                .child(evidence_kv(lang.t("现价", "Price"), price_str, INK_PRIMARY))
                .child(evidence_kv(
                    lang.t("击球价", "Strike"),
                    strike_str,
                    INK_PRIMARY,
                ))
                .child(evidence_kv(lang.t("距击球", "Gap"), gap_str, gap_col))
                .child(evidence_kv("5Y ROIC", roic_str, SKY_FG))
                .child(evidence_kv("FCF", fcf_str, EMERALD_FG)),
        )
}

pub(super) fn evidence_kv(label: &str, val: String, val_col: u32) -> View {
    view()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(4.0))
        .child(
            text(label.to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(INK_MUTED)),
        )
        .child(
            text(val)
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(val_col)),
        )
}

/// Fine-grained O(1) streaming assistant tail mounted outside the history `dynamic(...)`.
/// Updates ONLY the leaf `text(...)` node on each streamed token without rebuilding chat DOM.
pub(super) fn render_alan_streaming_tail(
    store: AppStore,
    pad_x: f32,
    line_h: f32,
    selectable: bool,
) -> impl IntoElement {
    when(
        move || store.agent_streaming.get(),
        move || {
            let is_empty = computed(move || store.agent_streaming_text.with(|s| s.is_empty()));
            let txt = text(move || {
                let buf = store.agent_streaming_text.get();
                if buf.is_empty() {
                    store
                        .lang
                        .get()
                        .t(
                            "Alan 正在读取 /mnt/m3 与确定性报告…",
                            "Alan is reading /mnt/m3 and deterministic reports…",
                        )
                        .to_owned()
                } else {
                    buf
                }
            })
            .font_family(FONT_UI)
            .text_size(px(TEXT_BASE))
            .line_height(px(line_h))
            .text_color(move || {
                rgb(if is_empty.get() {
                    INK_MUTED
                } else {
                    INK_PRIMARY
                })
            });
            let txt = if selectable {
                txt.selectable(true)
            } else {
                txt
            };
            view().w_full().px(px(pad_x)).pb(px(14.0)).child(txt)
        },
    )
}

pub(super) fn render_evidence_chips(
    store: AppStore,
    tokens: Vec<AcmeEvidenceToken>,
    expanded_ev: Option<&str>,
    gap_px: f32,
    pad_x: f32,
    text_sz: f32,
) -> View {
    view()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(gap_px))
        .children(tokens.into_iter().map(|tok| {
            let tok_id = tok.id.clone();
            let selected = expanded_ev == Some(tok_id.as_str());
            let (fg, bg, border) = match tok.kind {
                AcmeEvidenceKind::Report => (EMERALD_FG, EMERALD_BG, EMERALD_BORDER),
                AcmeEvidenceKind::Xbrl => (SKY_FG, SKY_BG, SKY_BORDER),
                AcmeEvidenceKind::Dossier => (GOLD_FG, GOLD_BG, GOLD_BORDER),
            };
            view()
                .px(px(pad_x))
                .py(px(2.0))
                .rounded_sm()
                .bg(if selected { rgb(BG_ACTIVE) } else { rgba(bg) })
                .border_1()
                .border_color(rgba(border))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .cursor_pointer()
                .on_press(move || {
                    store.agent_expanded_evidence.update(|cur| {
                        *cur = if cur.as_deref() == Some(tok_id.as_str()) {
                            None
                        } else {
                            Some(tok_id.clone())
                        };
                    });
                })
                .child(
                    text(tok.label)
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(text_sz))
                        .text_color(rgb(fg)),
                )
        }))
}

pub(super) fn render_expanded_evidence_panel(
    store: AppStore,
    tok: AcmeEvidenceToken,
    l: UiLang,
    compact: bool,
) -> View {
    let jump_ticker = tok.ticker.clone();
    let cite_text = format!("[{}:{}] {}", tok.kind.prefix(), tok.ticker, tok.summary);
    let cite_label = tok.label.clone();
    let mut hdr_actions =
        view()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(if compact { 6.0 } else { 8.0 }));
    if tok.kind == AcmeEvidenceKind::Xbrl {
        let lbl = if compact {
            l.t("跳至 XBRL 底表 →", "XBRL Ledger →")
        } else {
            l.t("跳至 3 XBRL 底表 →", "Jump to 3 XBRL Ledger →")
        };
        hdr_actions = hdr_actions.child(action_button(lbl, false, move || {
            let exists = store.reports.with_untracked(|reps| {
                reps.iter()
                    .any(|r| r.ticker.eq_ignore_ascii_case(&jump_ticker))
            });
            if compact {
                if exists {
                    store.open_company(&jump_ticker, CompanyViewTab::XbrlInspector);
                }
            } else {
                if exists {
                    store.load_selection(&jump_ticker);
                }
                store.company_view_tab.set(CompanyViewTab::XbrlInspector);
            }
        }));
    }
    hdr_actions = hdr_actions
        .child(action_button(
            if compact {
                l.t("复制引用", "Copy")
            } else {
                l.t("复制引用", "Copy Citation")
            },
            false,
            move || copy_text_with_notice(store, cite_text.clone(), &cite_label),
        ))
        .child(action_button(
            if compact {
                l.t("收起", "Hide")
            } else {
                l.t("收起", "Collapse")
            },
            false,
            move || store.agent_expanded_evidence.set(None),
        ));
    let title = match (compact, l) {
        (true, UiLang::Zh) => format!("证据核验 · {}", tok.label),
        (true, UiLang::En) => format!("Evidence · {}", tok.label),
        (false, UiLang::Zh) => format!("Acme 证据核验 · {}", tok.label),
        (false, UiLang::En) => format!("Acme Evidence Verification · {}", tok.label),
    };
    view()
        .p(px(if compact { 10.0 } else { 12.0 }))
        .rounded_sm()
        .bg(rgb(BG_WELL))
        .border_1()
        .border_color(rgb(BORDER_PILL))
        .flex()
        .flex_col()
        .gap(px(if compact { 6.0 } else { 8.0 }))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(title)
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                )
                .child(hdr_actions),
        )
        .child(
            text(tok.summary)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .line_height(px(if compact { 18.0 } else { 19.0 }))
                .text_color(rgb(INK_SECONDARY)),
        )
}

pub(super) fn render_alan_message_stream(store: AppStore) -> View {
    let l = store.lang.get();
    let scope = store.alan_scope.get();
    let msgs = store.agent_messages.get();
    let cards_map = store.alan_evidence_cards.get();
    let expanded_ev = store.agent_expanded_evidence.get();

    let expanded_token = expanded_ev.as_ref().and_then(|eid| {
        msgs.iter()
            .flat_map(|m| m.tokens.iter())
            .find(|t| &t.id == eid)
            .cloned()
    });

    let mut stream = view().w_full().p(px(14.0)).flex().flex_col().gap(px(12.0));

    if msgs.is_empty() {
        let starters = scope_starter_prompts(&scope, l);
        stream = stream.child(
            obsidian_card()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(badge_pill(
                            scope_pill_label(store, &scope, l),
                            VIOLET_FG,
                            VIOLET_BG,
                            VIOLET_BORDER,
                        ))
                        .child(badge_pill(
                            l.t(
                                "只读 /mnt/m3 · 红线保护",
                                "Read-only /mnt/m3 · Redline Guarded",
                            ),
                            EMERALD_FG,
                            EMERALD_BG,
                            EMERALD_BORDER,
                        )),
                )
                .child(
                    text(l.t(
                        "直接提问或从下方切入分析；Alan 基于本地确定性财务与只读挂载树推演，严禁篡改人类主权区。",
                        "Ask a question or pick a prompt below; Alan reasons over deterministic financials and read-only /mnt/m3 without mutating human judgment.",
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .line_height(px(18.0))
                    .text_color(rgb(INK_SECONDARY)),
                )
                .child(
                    view()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .children(starters.into_iter().map(|(label, prompt)| {
                            view()
                                .w_full()
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgb(BG_WELL))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .on_press(move || store.submit_scoped_alan_question(prompt.clone()))
                                .child(
                                    text(format!("→ {label}"))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(INK_PRIMARY)),
                                )
                        })),
                ),
        );
        return stream;
    }

    for msg in msgs {
        match msg.role {
            AgentMessageRole::User => {
                stream = stream.child(
                    view()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded_md()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .child(
                            text(match l {
                                UiLang::Zh => format!("你  ·  {}", msg.text),
                                UiLang::En => format!("You  ·  {}", msg.text),
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .line_height(px(19.0))
                            .text_color(rgb(INK_HERO)),
                        ),
                );
            }
            AgentMessageRole::SystemNote => {
                stream = stream.child(
                    view()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded_md()
                        .bg(rgba(GOLD_BG))
                        .border_1()
                        .border_color(rgba(GOLD_BORDER))
                        .child(
                            text(msg.text)
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_XS))
                                .line_height(px(18.0))
                                .text_color(rgb(GOLD_FG)),
                        ),
                );
            }
            AgentMessageRole::Assistant => {
                let mut box_el = view().flex().flex_col().gap(px(8.0)).child(
                    text(msg.text)
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_BASE))
                        .line_height(px(21.0))
                        .text_color(rgb(INK_PRIMARY))
                        .selectable(true),
                );

                if let Some(cards) = cards_map.get(&msg.id)
                    && !cards.is_empty()
                {
                    box_el = box_el.child(
                        view().flex().flex_col().gap(px(6.0)).children(
                            cards
                                .iter()
                                .cloned()
                                .map(|card| render_inline_evidence_card(store, card, l)),
                        ),
                    );
                }

                if !msg.tokens.is_empty() {
                    box_el = box_el.child(render_evidence_chips(
                        store,
                        msg.tokens,
                        expanded_ev.as_deref(),
                        5.0,
                        7.0,
                        TEXT_2XS,
                    ));
                }
                stream = stream.child(box_el);
            }
        }
    }

    if let Some(tok) = expanded_token {
        stream = stream.child(render_expanded_evidence_panel(store, tok, l, true));
    }

    stream
}

pub(super) fn render_alan_composer_footer(store: AppStore) -> View {
    let has_history = computed(move || store.agent_messages.with(|m| !m.is_empty()));
    view()
        .flex_shrink_0()
        .w_full()
        .p(px(12.0))
        .bg(rgb(BG_SURFACE))
        .border_t_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(when(
            move || store.alan_anchor_label.with(|a| a.is_some()),
            move || {
                view()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded_sm()
                    .bg(rgba(SKY_BG))
                    .border_1()
                    .border_color(rgba(SKY_BORDER))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(move || {
                            let lbl = store.alan_anchor_label.get().unwrap_or_default();
                            match store.lang.get() {
                                UiLang::Zh => format!("引用锚点：{lbl}"),
                                UiLang::En => format!("Anchor: {lbl}"),
                            }
                        })
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(SKY_FG))
                        .truncate()
                        .number_of_lines(1),
                    )
                    .child(
                        view()
                            .cursor_pointer()
                            .on_press(move || store.alan_anchor_label.set(None))
                            .child(icon(ICON_CLOSE, 11.0).text_color(rgb(INK_MUTED))),
                    )
            },
        ))
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    styled_input(
                        move || store.agent_input_draft.get(),
                        move || {
                            let l = store.lang.get();
                            let scope = store.alan_scope.get();
                            let label = scope.label_for(l);
                            match l {
                                UiLang::Zh => format!("向 Alan 追问「{label}」（Enter 发送）…"),
                                UiLang::En => format!("Ask Alan about {label} (Enter to send)…"),
                            }
                        },
                        false,
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .on_change(move |val: &str| store.agent_input_draft.set(val.to_owned()))
                    .on_submit(move |val: &str| {
                        store.submit_scoped_alan_question(val.to_owned());
                    }),
                )
                .child(action_button(
                    move || store.lang.get().t("发送", "Send").to_owned(),
                    true,
                    move || {
                        let q = store.agent_input_draft.get_untracked();
                        store.submit_scoped_alan_question(q);
                    },
                )),
        )
        .child(dynamic(move || {
            let l = store.lang.get();
            let streaming = store.agent_streaming.get();
            let has_history = has_history.get();
            let scope = store.alan_scope.get();
            let row = view()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(l.t(
                        "会话已按作用域自动持久化 · 最多保留 30 轮",
                        "Session persisted per scope · bounded to 30 turns",
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_MUTED)),
                );

            let mut btns = view().flex().flex_row().items_center().gap(px(6.0));
            if streaming {
                btns = btns.child(action_button(
                    l.t("中断", "Interrupt"),
                    false,
                    move || store.interrupt_alan(),
                ));
            } else if has_history {
                btns = btns.child(action_button(l.t("清空", "Reset"), false, move || {
                    store.reset_alan_session()
                }));
            }
            if let AlanScope::Company(ticker) = scope {
                let t_prompt = ticker.clone();
                btns = btns.child(action_button(
                    l.t("复制 Prompt", "Copy Prompt"),
                    false,
                    move || {
                        let cur_l = store.lang.get_untracked();
                        let (name, bucket) = store
                            .reports
                            .with_untracked(|reps| {
                                reps.iter()
                                    .find(|r| r.ticker.eq_ignore_ascii_case(&t_prompt))
                                    .map(|r| (r.name.clone(), r.bucket))
                            })
                            .unwrap_or_else(|| (t_prompt.clone(), Bucket::Watch));
                        let p =
                            build_alan_interrogation_prompt_for(&t_prompt, &name, bucket, cur_l);
                        copy_text_with_notice(store, p, &format!("Alan Prompt {t_prompt}"));
                    },
                ));
            }

            row.child(btns)
        }))
}

use super::canvas_panes::*;
use super::research_console::*;
use super::*;

pub(super) fn alan_console(store: AppStore, tape_drawer_open: Signal<bool>) -> View {
    let has_history = computed(move || {
        store.agent_messages.with(|m| !m.is_empty()) || store.agent_tape.with(|t| !t.is_empty())
    });
    obsidian_card()
        // Header bar
        .child(dynamic(move || {
            let (l, ticker, streaming, hint, has_history) = (
                store.lang.get(),
                store.selected_ticker.get(),
                store.agent_streaming.get(),
                store.agent_status_hint.get(),
                has_history.get(),
            );

            let status_pill = if streaming {
                let txt = hint.unwrap_or_else(|| {
                    l.t("Alan 审讯运行中…", "Alan interrogation running…").to_owned()
                });
                badge_pill(txt, VIOLET_FG, VIOLET_BG, VIOLET_BORDER)
            } else {
                let txt = l.t(
                    "只读 /mnt/m3 · 确定性工具",
                    "Read-only /mnt/m3 · Deterministic Tools",
                );
                badge_pill(txt, EMERALD_FG, EMERALD_BG, EMERALD_BORDER)
            };

            let mut actions = view().flex().flex_row().items_center().gap(px(8.0));
            if streaming {
                actions = actions.child(action_button(
                    l.t("中断生成", "Interrupt"),
                    false,
                    move || store.interrupt_alan(),
                ));
            } else {
                let feynman_tk = ticker.clone();
                actions = actions
                    .child(action_button(
                        l.t("3 轮费曼答辩", "3-Round Feynman Coach"),
                        true,
                        move || {
                            if !feynman_tk.is_empty() {
                                store.start_company_feynman(&feynman_tk);
                            }
                        },
                    ))
                    .child(action_button(
                        l.t("费曼审讯", "Feynman Interrogation"),
                        false,
                        move || {
                            if let Some(rep) = current_report_untracked(store) {
                                store.start_feynman_interrogation(
                                    &rep.ticker,
                                    &rep.name,
                                    rep.bucket,
                                );
                            } else {
                                let t = store.selected_ticker.get_untracked();
                                if !t.is_empty() {
                                    store.start_feynman_interrogation(&t, &t, Bucket::Watch);
                                }
                            }
                        },
                    ));
            }
            if has_history {
                actions = actions.child(action_button(l.t("清空", "Reset"), false, move || {
                    store.reset_alan_session();
                }));
            }
            actions = actions.child(action_button(
                l.t("复制审讯 Prompt", "Copy Prompt"),
                false,
                move || {
                    let cur_l = store.lang.get_untracked();
                    if let Some(rep) = current_report_untracked(store) {
                        let p = build_alan_interrogation_prompt_for(
                            &rep.ticker,
                            &rep.name,
                            rep.bucket,
                            cur_l,
                        );
                        copy_text_with_notice(store, p, &format!("Alan Prompt {}", rep.ticker));
                    }
                },
            ));

            view()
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
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(VIOLET_FG)))
                        .child(
                            text(match l {
                                UiLang::Zh => format!("Alan 费曼审讯台 · {ticker}"),
                                UiLang::En => format!("Alan Feynman Desk · {ticker}"),
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                        )
                        .child(status_pill),
                )
                .child(actions)
        }))
        // Native IME-safe Composer mounted ONCE outside dynamic()
        .child(
            view()
                .p(px(12.0))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    styled_input(
                        move || store.agent_input_draft.get(),
                        move || {
                            let t = store.selected_ticker.get();
                            match store.lang.get() {
                                UiLang::Zh => {
                                    format!("输入对 {t} 的费曼追问（Enter 发送，支持中文输入法）…")
                                }
                                UiLang::En => {
                                    format!("Ask {t} a Feynman follow-up (Enter to send)…")
                                }
                            }
                        },
                        false,
                    )
                    .flex_1()
                    .on_change(move |val: &str| {
                        store.agent_input_draft.set(val.to_owned());
                    })
                    .on_submit(move |val: &str| {
                        let q = val.trim().to_owned();
                        if q.is_empty() {
                            return;
                        }
                        if let Some(rep) = current_report_untracked(store) {
                            store.submit_alan_question(&rep.ticker, &rep.name, rep.bucket, q);
                        } else {
                            let t = store.selected_ticker.get_untracked();
                            if !t.is_empty() {
                                store.submit_alan_question(&t, &t, Bucket::Watch, q);
                            }
                        }
                    }),
                )
                .child(action_button(
                    move || store.lang.get().t("发送", "Send").to_owned(),
                    true,
                    move || {
                        let q = store.agent_input_draft.get_untracked();
                        if q.trim().is_empty() {
                            return;
                        }
                        if let Some(rep) = current_report_untracked(store) {
                            store.submit_alan_question(&rep.ticker, &rep.name, rep.bucket, q);
                        } else {
                            let t = store.selected_ticker.get_untracked();
                            if !t.is_empty() {
                                store.submit_alan_question(&t, &t, Bucket::Watch, q);
                            }
                        }
                    },
                )),
        )
        // Message stream + clickable Acme evidence tokens
        .child(dynamic(move || {
            let l = store.lang.get();
            let msgs = store.agent_messages.get();
            let expanded_ev = store.agent_expanded_evidence.get();

            let expanded_token = expanded_ev.as_ref().and_then(|eid| {
                msgs.iter()
                    .flat_map(|m| m.tokens.iter())
                    .find(|t| &t.id == eid)
                    .cloned()
            });

            let mut stream = view().p(px(16.0)).flex().flex_col().gap(px(12.0));
            if msgs.is_empty() {
                stream = stream.child(
                    text(l.t(
                        "点击「费曼审讯」或在上方输入追问，直接与内置 Alan 对话；工具受红线策略钩子硬保护（严禁触碰 human_judgment 与 computed/*）。",
                        "Click \"Feynman Interrogation\" or enter a follow-up above to talk directly with Alan; tools are enforced by redline policy hooks (blocking human_judgment and computed/*).",
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .line_height(px(20.0))
                    .text_color(rgb(INK_MUTED)),
                );
            } else {
                for msg in msgs {
                    match msg.role {
                        AgentMessageRole::User => {
                            stream = stream.child(
                                view()
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .rounded_sm()
                                    .bg(rgb(BG_WELL))
                                    .border_1()
                                    .border_color(rgb(BORDER_HAIRLINE))
                                    .child(
                                        text(match l {
                                            UiLang::Zh => format!("你  ·  {}", msg.text),
                                            UiLang::En => format!("You  ·  {}", msg.text),
                                        })
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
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
                                    .rounded_sm()
                                    .bg(rgba(GOLD_BG))
                                    .border_1()
                                    .border_color(rgba(GOLD_BORDER))
                                    .child(
                                        text(msg.text)
                                            .font_family(FONT_MONO_TERM)
                                            .text_size(px(TEXT_XS))
                                            .line_height(px(19.0))
                                            .text_color(rgb(GOLD_FG)),
                                    ),
                            );
                        }
                        AgentMessageRole::Assistant => {
                            let mut box_el = view().flex().flex_col().gap(px(8.0)).child(
                                text(msg.text)
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_BASE))
                                    .line_height(px(22.0))
                                    .text_color(rgb(INK_PRIMARY)),
                            );
                            if !msg.tokens.is_empty() {
                                box_el = box_el.child(render_evidence_chips(
                                    store,
                                    msg.tokens,
                                    expanded_ev.as_deref(),
                                    6.0,
                                    8.0,
                                    TEXT_XS,
                                ));
                            }
                            stream = stream.child(box_el);
                        }
                    }
                }
            }

            if let Some(tok) = expanded_token {
                stream = stream.child(render_expanded_evidence_panel(store, tok, l, false));
            }

            stream
        }))
        .child(render_alan_streaming_tail(store, 16.0, 22.0, false))
        // Expandable Turing Tape event drawer
        .child(dynamic(move || {
            let l = store.lang.get();
            let tape = store.agent_tape.get();
            if tape.is_empty() {
                return view();
            }
            let open = tape_drawer_open.get();
            let expanded_seq = store.agent_expanded_tape.get();
            let len = tape.len();

            let mut drawer = view()
                .border_t_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .bg(rgb(BG_WELL))
                .px(px(16.0))
                .py(px(10.0))
                .flex()
                .flex_col()
                .child(
                    view()
                        .pb(px(if open { 6.0 } else { 0.0 }))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .on_press(move || tape_drawer_open.update(|v| *v = !*v))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    icon(
                                        if open {
                                            ICON_CHEVRON_DOWN
                                        } else {
                                            ICON_CHEVRON_RIGHT
                                        },
                                        12.0,
                                    )
                                    .text_color(rgb(INK_MUTED)),
                                )
                                .child(
                                    text(format!("TURING TAPE · DETERMINISTIC TRACE ({len})"))
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_2XS))
                                        .text_color(rgb(INK_MUTED)),
                                ),
                        )
                        .child(
                            text(if open {
                                l.t("点击折叠", "Collapse")
                            } else {
                                l.t("点击展开", "Expand")
                            })
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(INK_MUTED)),
                        ),
                );

            if open {
                for (idx, row) in tape.into_iter().enumerate() {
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
                        .gap(px(4.0))
                        .on_press(move || {
                            store.agent_expanded_tape.update(|cur| {
                                if *cur == Some(row_seq) {
                                    *cur = None;
                                } else {
                                    *cur = Some(row_seq);
                                }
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
                            .gap(px(8.0))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        text(format!("{:04}", row.seq))
                                            .font_family(FONT_MONO_TERM)
                                            .text_size(px(TEXT_XS))
                                            .text_color(rgb(INK_MUTED)),
                                    )
                                    .child(
                                        text(format!("[{}]", row.kind.tag()))
                                            .font_family(FONT_MONO_TERM)
                                            .text_size(px(TEXT_XS))
                                            .text_color(rgb(tag_color)),
                                    )
                                    .child(
                                        view().flex_1().min_w(px(0.0)).child(
                                            text(row.summary)
                                                .font_family(FONT_MONO_TERM)
                                                .text_size(px(TEXT_XS))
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
                            view().pl(px(24.0)).child(
                                text(detail)
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_XS))
                                    .line_height(px(17.0))
                                    .text_color(rgb(INK_SECONDARY)),
                            ),
                        );
                    }
                    drawer = drawer.child(entry);
                }
            }
            drawer
        }))
}

pub(super) fn dossier_staff_draft_section(store: AppStore) -> View {
    view().child(dynamic(move || {
        let l = store.lang.get();
        let ticker = store.selected_ticker.get();
        let dossier_opt = store.selected_dossier.get();
        let draft_source = dossier_opt
            .as_ref()
            .map(|d| d.draft_source.clone())
            .unwrap_or_else(|| "agent_draft".to_owned());
        let updated_at = dossier_opt
            .as_ref()
            .map(|d| d.updated_at.clone())
            .unwrap_or_else(|| "—".to_owned());
        let dossier_file = format!("workbench/dossiers/{ticker}.json");
        let dossier_cmd = format!("m3 dossier {ticker}");
        let ticker_cli = ticker.clone();

        let mut col = view().flex().flex_col().gap(px(16.0)).child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(VIOLET_FG)))
                        .child(
                            text(match l {
                                UiLang::Zh => format!("AI 幕僚草稿 · {draft_source}"),
                                UiLang::En => format!("AI Staff Draft · {draft_source}"),
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(VIOLET_FG)),
                        ),
                )
                .child(
                    text(match l {
                        UiLang::Zh => format!("更新于 {updated_at}"),
                        UiLang::En => format!("Updated {updated_at}"),
                    })
                    .font_family(FONT_MONO_NUM)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED)),
                ),
        );

        if let Some(dossier) = dossier_opt {
            let pending = dossier.human_judgment().pending_human_review;
            let quad = |title: &str, body: &str| {
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(title.to_owned())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                    )
                    .child(
                        text(body.to_owned())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_BASE))
                            .line_height(px(21.0))
                            .text_color(rgb(INK_SECONDARY)),
                    )
            };

            let pm_len = dossier.premortem.len();
            let q_len = dossier.open_questions.len();

            col = col
                .child(
                    obsidian_card()
                        .p(px(16.0))
                        .child(prose_block(
                            l.t("能力圈三句话过滤", "3-Sentence Business Filter"),
                            &dossier.three_sentence_business,
                        )),
                )
                .child(
                    obsidian_card()
                        .child(
                            view()
                                .px(px(16.0))
                                .py(px(10.0))
                                .bg(rgb(BG_WELL))
                                .border_b_1()
                                .border_color(rgb(BORDER_HAIRLINE))
                                .child(
                                    text(l.t("跨学科思维格栅", "Interdisciplinary Latticework"))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK_HERO)),
                                ),
                        )
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .border_b_1()
                                .border_color(rgb(BORDER_HAIRLINE))
                                .child(
                                    quad(
                                        l.t("微观经济与护城河", "Microeconomics & Moat"),
                                        &dossier.latticework.microeconomics,
                                    )
                                    .border_r_1()
                                    .border_color(rgb(BORDER_HAIRLINE)),
                                )
                                .child(quad(
                                    l.t("生态位与技术演化", "Ecosystem & Tech Evolution"),
                                    &dossier.latticework.ecology,
                                )),
                        )
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .child(
                                    quad(
                                        l.t("心理学与管理层激励", "Psychology & Incentives"),
                                        &dossier.latticework.psychology_incentives,
                                    )
                                    .border_r_1()
                                    .border_color(rgb(BORDER_HAIRLINE)),
                                )
                                .child(quad(
                                    l.t("资本配置历史", "Capital Allocation History"),
                                    &dossier.latticework.capital_allocation,
                                )),
                        ),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .gap(px(16.0))
                        .child(
                            obsidian_card()
                                .flex_1()
                                .min_w(px(0.0))
                                .p(px(16.0))
                                .flex()
                                .flex_col()
                                .child(
                                    view()
                                        .pb(px(10.0))
                                        .border_b_1()
                                        .border_color(rgb(BORDER_HAIRLINE))
                                        .child(
                                            text(l.t(
                                                "5 年逆向事前验尸（亏损 >50% 路径）",
                                                "5-Year Pre-Mortem (>50% Drawdown Paths)",
                                            ))
                                            .font_family(FONT_UI)
                                            .text_size(px(TEXT_SM))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(CORAL_FG)),
                                        ),
                                )
                                .child(if dossier.premortem.is_empty() {
                                    view().pt(px(12.0)).child(
                                        text(l.t(
                                            "（尚无事前验尸草稿）",
                                            "(No pre-mortem draft yet)",
                                        ))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_MUTED)),
                                    )
                                } else {
                                    view().flex().flex_col().children(
                                        dossier.premortem.into_iter().enumerate().map(|(i, item)| {
                                            let mut row = view().py(px(10.0)).child(
                                                text(format!("{}. {item}", i + 1))
                                                    .font_family(FONT_UI)
                                                    .text_size(px(TEXT_BASE))
                                                    .line_height(px(21.0))
                                                    .text_color(rgb(INK_PRIMARY)),
                                            );
                                            if i + 1 < pm_len {
                                                row = row
                                                    .border_b_1()
                                                    .border_color(rgb(BORDER_HAIRLINE));
                                            }
                                            row
                                        }),
                                    )
                                }),
                        )
                        .child(
                            obsidian_card()
                                .w(px(320.0))
                                .flex_shrink_0()
                                .p(px(16.0))
                                .flex()
                                .flex_col()
                                .child(
                                    view()
                                        .pb(px(10.0))
                                        .border_b_1()
                                        .border_color(rgb(BORDER_HAIRLINE))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            text(l.t(
                                                "费曼待答辩关键质疑",
                                                "Open Feynman Interrogation Questions",
                                            ))
                                            .font_family(FONT_UI)
                                            .text_size(px(TEXT_SM))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(INK_HERO)),
                                        )
                                        .child(if pending {
                                            badge_pill(
                                                l.t("待作答", "Open"),
                                                GOLD_FG,
                                                GOLD_BG,
                                                GOLD_BORDER,
                                            )
                                        } else {
                                            badge_pill(
                                                l.t("已通过", "Cleared"),
                                                EMERALD_FG,
                                                EMERALD_BG,
                                                EMERALD_BORDER,
                                            )
                                        }),
                                )
                                .child(
                                    view().flex().flex_col().children(
                                        dossier.open_questions.into_iter().enumerate().map(|(i, q)| {
                                            let mut row = view().py(px(10.0)).child(
                                                text(format!("? {q}"))
                                                    .font_family(FONT_UI)
                                                    .text_size(px(TEXT_BASE))
                                                    .line_height(px(20.0))
                                                    .text_color(rgb(INK_SECONDARY)),
                                            );
                                            if i + 1 < q_len {
                                                row = row
                                                    .border_b_1()
                                                    .border_color(rgb(BORDER_HAIRLINE));
                                            }
                                            row
                                        }),
                                    ),
                                ),
                        ),
                );
        } else {
            col = col.child(
                obsidian_card().p(px(16.0)).child(
                    text(match l {
                        UiLang::Zh => format!(
                            "尚无 {ticker} 审讯档案（{dossier_file}），可点击上方「费曼审讯」或「启动 4 视角深研」生成。"
                        ),
                        UiLang::En => format!(
                            "No interrogation dossier for {ticker} ({dossier_file}). Start Feynman Interrogation or Run 4-Lens Deep Research above."
                        ),
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED)),
                ),
            );
        }

        // Keep card_title import used cleanly if needed, or expose footer
        let _ = card_title;

        col.child(
            view()
                .pt(px(8.0))
                .border_t_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(dossier_file)
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED)),
                )
                .child(action_button("Copy dossier CLI", false, move || {
                    copy_text_with_notice(store, dossier_cmd.clone(), &format!("dossier {ticker_cli}"));
                })),
        )
    }))
}

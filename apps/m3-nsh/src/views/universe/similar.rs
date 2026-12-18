use super::header::sync_action_pill;
use super::table::{format_sic_line, live_watchlist_bucket};
use super::*;

// ── Empty States (NeedsSync / Loading / NoMatches) ───────────────────────────

pub(super) fn render_universe_empty_state(store: AppStore) -> View {
    let sync_cli = "m3 universe sync --full --prices-top 400";

    obsidian_card()
        .p(px(24.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .pb(px(12.0))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(view().w(px(7.0)).h(px(7.0)).rounded_full().bg(rgb(SKY_FG)))
                        .child(
                            text(move || {
                                let l = store.lang.get();
                                if store.universe_syncing.get() {
                                    l.t(
                                        "正在同步全美股 L0 确定性湖仓…",
                                        "Syncing US Universe L0 Lakehouse…",
                                    )
                                    .to_owned()
                                } else {
                                    l.t(
                                        "全美股 L0 确定性湖仓尚未同步",
                                        "US Universe L0 Lakehouse Not Synced Yet",
                                    )
                                    .to_owned()
                                }
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_MD))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                        ),
                )
                .child(badge_pill(
                    store.lang.get().t("本地零模型 L0", "ZERO-LLM L0"),
                    SKY_FG,
                    SKY_BG,
                    SKY_BORDER,
                )),
        )
        .child(
            text(move || {
                store
                    .lang
                    .get()
                    .t(
                        "点击「立即同步全美股 L0」或在终端运行 CLI，即可从 SEC EDGAR 官方全量归档（company_tickers_exchange.json + companyfacts.zip）拉取美股财报，使用与 m3 report 完全一致的 rust_decimal 引擎并行计算 5,000+ 公司护城河指标，并对 Top 400 质量候选池拉取免费日级股价。",
                        "Click \"Sync US Universe L0 Now\" or run the CLI to ingest SEC EDGAR bulk archives (company_tickers_exchange.json + companyfacts.zip), compute moat metrics across 5,000+ US companies with the deterministic rust_decimal engine, and fetch daily prices for the Top 400 quality pool.",
                    )
                    .to_owned()
            })
            .font_family(FONT_UI)
            .text_size(px(TEXT_BASE))
            .line_height(px(22.0))
            .text_color(rgb(INK_SECONDARY)),
        )
        .child(when(
            move || store.universe_sync_progress.with(|p| p.is_some()),
            move || {
                view()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded_md()
                    .bg(rgba(SKY_BG))
                    .border_1()
                    .border_color(rgba(SKY_BORDER))
                    .child(
                        text(move || {
                            let l = store.lang.get();
                            let msg = store.universe_sync_progress.get().unwrap_or_default();
                            match l {
                                UiLang::Zh => format!("同步进度：{msg}"),
                                UiLang::En => format!("Sync progress: {msg}"),
                            }
                        })
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(SKY_FG)),
                    )
            },
        ))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(10.0))
                .child(sync_action_pill(
                    move || {
                        let l = store.lang.get();
                        if store.universe_syncing.get() {
                            l.t("正在后台同步 SEC 湖仓…", "Syncing SEC Lakehouse…")
                                .to_owned()
                        } else {
                            l.t("立即同步全美股 L0 (Full SEC)", "Sync US Universe L0 (Full SEC)")
                                .to_owned()
                        }
                    },
                    true,
                    move || store.universe_syncing.get(),
                    move || store.start_universe_sync(true),
                ))
                .child(sync_action_pill(
                    move || {
                        store
                            .lang
                            .get()
                            .t("增量同步 L0", "Incremental Sync L0")
                            .to_owned()
                    },
                    false,
                    move || store.universe_syncing.get(),
                    move || store.start_universe_sync(false),
                ))
                .child(
                    view()
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded_md()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_PILL))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .on_press(move || {
                            copy_text_with_notice(store, sync_cli.to_owned(), "universe sync");
                        })
                        .child(
                            text(sync_cli)
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_PRIMARY)),
                        )
                        .child(
                            view()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded_xs()
                                .bg(rgb(BG_WELL))
                                .border_1()
                                .border_color(rgb(BORDER_PILL))
                                .child(
                                    text(move || store.lang.get().t("复制", "Copy").to_owned())
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_2XS))
                                        .text_color(rgb(INK_MUTED)),
                                ),
                        ),
                ),
        )
}

pub(super) fn render_universe_no_matches(store: AppStore) -> View {
    view()
        .p(px(24.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            text(move || {
                let l = store.lang.get();
                let req_5y = store.universe_state.with(|s| s.require_5y_history);
                if req_5y {
                    l.t(
                        "当前芒格滤镜（含 5Y+ 完整财报）或搜索词下无匹配公司。可关闭「5Y+ 完整财报」或重置。",
                        "No companies match the active filters (including 5Y+ Filings) or search query.",
                    )
                    .to_owned()
                } else {
                    l.t(
                        "当前芒格滤镜或搜索词下无匹配公司。可放宽筛选条件或重置。",
                        "No companies match the active filters or search query. Relax filters or reset.",
                    )
                    .to_owned()
                }
            })
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_SECONDARY))
            .flex_1()
            .min_w(px(0.0)),
        )
        .child(action_button(
            move || {
                store
                    .lang
                    .get()
                    .t("重置全部滤镜", "Reset All Filters")
                    .to_owned()
            },
            false,
            move || {
                store.universe_state.update(|s| s.reset());
                store.reload_universe_from_lake();
            },
        ))
}

// ── Async Lookalike Semantic Search Pane ─────────────────────────────────────

pub(super) fn render_universe_similar_pane(store: AppStore) -> View {
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(dynamic(move || {
                    let query_empty = store.universe_state.with(|s| s.query.trim().is_empty());
                    if query_empty {
                        return render_universe_similar_prompt(store).into_element();
                    }
                    if store.universe_search_running.get() {
                        return render_universe_similar_loading(store).into_element();
                    }
                    let hits = store.universe_similar_hits.get();
                    if hits.is_empty() {
                        return render_universe_similar_empty(store).into_element();
                    }
                    render_universe_similar_results(store, &hits).into_element()
                })),
        )
}

fn render_universe_similar_prompt(store: AppStore) -> View {
    let l = store.lang.get();
    obsidian_card()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(section_header(
            l.t("混合语义相似搜索", "Hybrid Semantic Search · Lookalike Discovery"),
            l.t("本地硬过滤 × 语义相似度 × BM25", "L1 SQL HARD FILTER × LATENT COSINE × BM25").to_owned(),
        ))
        .child(
            text(
                l.t(
                    "在右上角搜索框输入商业模式关键词（例如 \"recurring industrial CAD subscription\"）或直接输入美股 Ticker（如 ADSK），也可在右侧详情抽屉点击「找相似公司」。前置叠加当前左侧芒格财务硬过滤条件（剔除金融 / 报价池 / ROIC / SBC），零大模型 Token 异步毫秒级返回可溯源相似标的。",
                    "Enter business keywords (e.g., \"recurring industrial CAD subscription\") or a US ticker (e.g., ADSK) above, or click \"Find Similar\" in the drawer. Applies active financial hard filters and returns traceable lookalikes asynchronously with 0 LLM tokens.",
                )
                .to_owned(),
            )
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .line_height(px(20.0))
            .text_color(rgb(INK_SECONDARY)),
        )
}

fn render_universe_similar_loading(store: AppStore) -> View {
    let l = store.lang.get();
    let q = store.universe_state.with(|s| s.query.trim().to_owned());
    obsidian_card()
        .p(px(20.0))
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
                .gap(px(10.0))
                .child(
                    view()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded_full()
                        .bg(rgb(VIOLET_FG)),
                )
                .child(
                    text(match l {
                        UiLang::Zh => format!("正在后台检索与「{q}」相似的护城河公司…"),
                        UiLang::En => format!("Searching lookalike moat companies for \"{q}\"…"),
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_SM))
                    .text_color(rgb(INK_PRIMARY)),
                ),
        )
        .child(badge_pill("ASYNC L1", VIOLET_FG, VIOLET_BG, VIOLET_BORDER))
}

fn render_universe_similar_empty(store: AppStore) -> View {
    let l = store.lang.get();
    let l1_chunks = store
        .inbox_summary
        .with(|s| s.as_ref().map(|x| x.doc_chunks_count).unwrap_or(0));
    let hint = if l1_chunks == 0 {
        l.t(
            "本地 L1 语义索引片段尚为空（doc_chunks=0）。请先到「简报收件箱」点击「追平事件流」或运行 `m3 events catchup --bootstrap` 构建文本索引。",
            "Local L1 semantic index is empty (doc_chunks=0). Open Inbox and click Catch-Up or run `m3 events catchup --bootstrap` to build text chunks.",
        )
    } else {
        l.t(
            "当前相似搜索或财务硬过滤条件无匹配公司，可放宽过滤条件或更换关键词。",
            "No companies match this similarity query and financial hard filters. Relax filters or adjust keywords.",
        )
    };

    let mut actions = view()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0();
    if l1_chunks == 0 {
        actions = actions.child(action_button(
            l.t("追平 L1 文本索引", "Build L1 Text Index").to_owned(),
            true,
            move || {
                store.open_tab(WorkspaceTab::Inbox);
                store.start_l1_catchup(true);
            },
        ));
    }
    actions = actions.child(action_button(
        l.t("返回关键词筛选", "Back to Keyword Screen").to_owned(),
        false,
        move || store.set_universe_search_mode(UniverseSearchMode::Keyword),
    ));

    obsidian_card()
        .p(px(20.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            text(hint.to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .text_color(rgb(INK_SECONDARY))
                .flex_1()
                .min_w(px(0.0)),
        )
        .child(actions)
}

fn render_universe_similar_results(store: AppStore, hits: &[SimilarCompanyHit]) -> View {
    let l = store.lang.get();
    let q = store.universe_state.with(|s| s.query.trim().to_owned());
    let elapsed = store
        .universe_similar_query_ms
        .get()
        .map(|ms| format!("{ms}ms"))
        .unwrap_or_else(|| "—".to_owned());
    let subtitle = match l {
        UiLang::Zh => format!("命中 {} 家 · 查询 {elapsed} · 0 Flagship Token", hits.len()),
        UiLang::En => format!("{} hits · {elapsed} · 0 Flagship Tokens", hits.len()),
    };
    let selected_cik = store.universe_selected_cik.get();

    view()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(obsidian_card().p(px(14.0)).child(section_header(
            &match l {
                UiLang::Zh => format!("相似公司 · {q}"),
                UiLang::En => format!("Lookalike Companies · {q}"),
            },
            subtitle,
        )))
        .children(hits.iter().enumerate().map(|(idx, hit)| {
            render_universe_similar_card(store, hit, idx, selected_cik.as_deref(), l)
        }))
}

fn render_universe_similar_card(
    store: AppStore,
    hit: &SimilarCompanyHit,
    idx: usize,
    selected_cik: Option<&str>,
    l: UiLang,
) -> View {
    let row = &hit.company;
    let is_selected = selected_cik == Some(row.cik.as_str());
    let row_click = row.clone();
    let row_watch = row.clone();
    let ticker_dossier = row.ticker.clone();
    let live_bkt = live_watchlist_bucket(store, row);
    let (roic_s, _) = fmt_pct_clean(row.roic_5y_avg_pct, false);
    let (fcf_s, _) = fmt_pct_clean(row.strict_fcf_yield_pct, false);
    let (sbc_s, _) = fmt_pct_clean(row.sbc_to_ocf_pct, false);

    let mut header_left = view()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_w(px(0.0))
        .flex_1()
        .child(
            text(format!("#{}", idx + 1))
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED)),
        )
        .child(
            text(row.ticker.clone())
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_MD))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(INK_HERO)),
        )
        .child(
            view().flex_1().min_w(px(0.0)).child(
                text(row.name.clone())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_PRIMARY))
                    .truncate()
                    .number_of_lines(1),
            ),
        );
    if let Some(bkt) = live_bkt {
        let (fg, bg, br) = bucket_colors(bkt);
        header_left = header_left.child(badge_pill(bkt.code().to_owned(), fg, bg, br));
    }

    let action_btn = if live_bkt.is_some() {
        action_button(
            l.t("打开研报 →", "Open Dossier →").to_owned(),
            false,
            move || store.open_company(&ticker_dossier, CompanyViewTab::FinancialsMemo),
        )
    } else {
        action_button(
            l.t("+ 入观察池", "+ Add to Watch").to_owned(),
            false,
            move || store.add_universe_company_to_watch(&row_watch),
        )
    };

    view()
        .rounded_lg()
        .bg(rgb(if is_selected {
            BG_SELECTED_ROW
        } else {
            BG_SURFACE
        }))
        .border_1()
        .border_color(if is_selected {
            rgba(VIOLET_BORDER)
        } else {
            rgb(BORDER_SUBTLE)
        })
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .cursor_pointer()
        .p(px(14.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .on_press(move || store.select_universe_row(&row_click))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(header_left)
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(badge_pill(
                            match l {
                                UiLang::Zh => format!("综合 {:.0}%", hit.score * 100.0),
                                UiLang::En => format!("Score {:.0}%", hit.score * 100.0),
                            },
                            VIOLET_FG,
                            VIOLET_BG,
                            VIOLET_BORDER,
                        ))
                        .child(
                            text(match l {
                                UiLang::Zh => format!(
                                    "语义 {:.0}% · BM25 {:.2} · {} 片段",
                                    hit.semantic_score * 100.0,
                                    hit.lexical_score,
                                    hit.matched_chunk_count
                                ),
                                UiLang::En => format!(
                                    "Semantic {:.0}% · BM25 {:.2} · {} chunks",
                                    hit.semantic_score * 100.0,
                                    hit.lexical_score,
                                    hit.matched_chunk_count
                                ),
                            })
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(INK_MUTED)),
                        ),
                ),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(10.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            text(format!("ROIC {roic_s}"))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(
                            text(format!("FCF% {fcf_s}"))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(
                            text(format!("SBC/OCF {sbc_s}"))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(
                            text(format_sic_line(row, l))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_MUTED))
                                .truncate()
                                .number_of_lines(1),
                        ),
                )
                .child(action_btn),
        )
        .children(
            hit.evidence
                .iter()
                .take(2)
                .map(|ev| render_evidence_card(store, ev, l)),
        )
}

fn render_evidence_card(store: AppStore, ev: &SignalEvidence, l: UiLang) -> View {
    let date_str = ev.filing_date.as_deref().unwrap_or("—");
    let copy_url = ev.source_url.clone();
    let open_url_str = ev.source_url.clone();
    let copy_label = format!("{} {}", ev.ticker, ev.doc_type);

    let mut right = view().flex().flex_row().items_center().gap(px(8.0)).child(
        text(format!(
            "{} {:.0}%",
            l.t("相似度", "Sim"),
            ev.similarity * 100.0
        ))
        .font_family(FONT_MONO_NUM)
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(EMERALD_FG)),
    );
    if !ev.source_url.trim().is_empty() {
        right = right
            .child(action_button(
                l.t("复制 URL", "Copy URL").to_owned(),
                false,
                move || copy_text_with_notice(store, copy_url.clone(), &copy_label),
            ))
            .child(action_button(
                l.t("打开原文 ↗", "Open SEC ↗").to_owned(),
                false,
                move || open_external_url(&open_url_str),
            ));
    }

    let mut card = obsidian_card()
        .p(px(12.0))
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
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(badge_pill(ev.doc_type.clone(), SKY_FG, SKY_BG, SKY_BORDER))
                        .child(
                            view()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded_xs()
                                .bg(rgb(BG_WELL))
                                .child(
                                    text(ev.section.clone())
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_2XS))
                                        .text_color(rgb(INK_SECONDARY)),
                                ),
                        )
                        .child(
                            text(format!("{} · {date_str}", ev.ticker))
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_MUTED)),
                        ),
                )
                .child(right),
        );

    if !ev.title.trim().is_empty() {
        card = card.child(
            text(ev.title.clone())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        );
    }

    card = card.child(
        view()
            .px(px(10.0))
            .py(px(8.0))
            .rounded_md()
            .bg(rgb(BG_SHELL))
            .border_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .child(
                text(ev.quote.clone())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .line_height(px(18.0))
                    .text_color(rgb(INK_PRIMARY)),
            ),
    );

    if !ev.source_url.trim().is_empty() {
        card = card.child(
            text(ev.source_url.clone())
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(INK_MUTED))
                .truncate()
                .number_of_lines(1),
        );
    }

    card
}

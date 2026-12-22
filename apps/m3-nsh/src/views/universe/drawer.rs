use super::table::{format_sic_line, live_watchlist_bucket, universe_distance_color};
use super::*;

// ── Right Inspection Drawer ──────────────────────────────────────────────────

pub(super) fn render_universe_drawer_shell(store: AppStore) -> View {
    view()
        .w(px(DRAWER_WIDTH))
        .flex_shrink_0()
        .h_full()
        .bg(rgb(0x111118))
        .border_l_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .p(px(16.0))
                .child(dynamic(move || {
                    let Some(row) = store.universe_selected_row.get() else {
                        return view().into_element();
                    };
                    let l = store.lang.get();
                    let strike_ciks = store.universe_strike_zone_ciks.get();
                    let live_bkt = live_watchlist_bucket(store, &row);
                    let annuals = store.universe_selected_annuals.get();
                    let peers = store.universe_selected_peers.get();
                    render_universe_drawer_content(
                        store,
                        &row,
                        live_bkt,
                        &strike_ciks,
                        &annuals,
                        peers.as_ref(),
                        l,
                    )
                    .into_element()
                })),
        )
}

fn render_universe_drawer_content(
    store: AppStore,
    row: &UniverseRow,
    live_bkt: Option<Bucket>,
    strike_ciks: &HashSet<String>,
    annuals: &[LakeAnnualRow],
    peers: Option<&m3_core::lake::PeerComparison>,
    l: UiLang,
) -> View {
    let warnings = row.parsed_warnings();
    let roic_txt = match (row.roic_5y_avg_pct, row.roic_5y_stddev_pct) {
        (Some(avg), Some(sd)) => format!("{avg:.1}% ± {sd:.1}%"),
        (Some(avg), None) => format!("{avg:.1}%"),
        _ => "—".to_owned(),
    };
    let gm_txt = match (row.gross_margin_5y_avg_pct, row.gross_margin_5y_stddev_pct) {
        (Some(avg), Some(sd)) => format!("{avg:.1}% ± {sd:.1}%"),
        (Some(avg), None) => format!("{avg:.1}%"),
        _ => "—".to_owned(),
    };
    let (fcf_txt, fcf_pol) = fmt_pct_clean(row.strict_fcf_yield_pct, false);
    let (share_txt, share_pol) = fmt_pct_clean(row.share_change_3y_pct, true);
    let (sbc_txt, _) = fmt_pct_clean(row.sbc_to_ocf_pct, false);
    let (dist_txt, _) = fmt_pct_clean(row.distance_to_strike_pct, true);

    let below_18x_ref = row
        .distance_to_strike_pct
        .is_some_and(|d| d <= Decimal::ZERO);
    let in_core_strike = live_bkt == Some(Bucket::Core)
        && row.in_price_pool
        && strike_ciks.contains(&row.cik)
        && below_18x_ref;

    let (elig_title, elig_detail, elig_fg, elig_bg, elig_br) = if in_core_strike {
        (
            l.t("击球区达标", "Strike Zone Eligible"),
            l.t(
                "已纳入 IN 核心能力圈，且最新报价低于或等于击球价（7 日报价校验通过）。",
                "In your IN Core Circle and latest quote is at or below Strike Price (7-day quote check passed).",
            ),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        )
    } else if live_bkt == Some(Bucket::Watch) && below_18x_ref {
        (
            l.t("观察池折价 · 尚未进入核心击球", "Watchlist Discount · Not in Core"),
            l.t(
                "当前报价已低于参考击球价，但标的仍处于 WATCH 待审讯池。完成研究并晋升为 IN 核心池后，才会触发正式击球区信号。",
                "Price is at or below Strike, but still in WATCH. Promote to IN (Core Circle) to trigger formal Strike Zone signals.",
            ),
            GOLD_FG,
            GOLD_BG,
            GOLD_BORDER,
        )
    } else if live_bkt.is_none() && below_18x_ref {
        (
            l.t("低于 18x 参考价 · 尚未入能力圈", "Below 18x Ref · Outside Circle"),
            l.t(
                "当前价格低于全市场 18x 统一参考价，但尚未加入你的能力圈，不触发击球区信号。可先加入 WATCH 观察研究。",
                "Below the uniform 18x reference price, but outside your Circle. Add to WATCH first; formal Strike Zone signals require IN (Core Circle) membership.",
            ),
            GOLD_FG,
            GOLD_BG,
            GOLD_BORDER,
        )
    } else if live_bkt == Some(Bucket::Core) {
        (
            l.t(
                "已在 IN 核心池 · 等待击球价",
                "In Core Circle · Waiting for Strike",
            ),
            l.t(
                "已纳入 IN 核心能力圈，当前尚未进入击球折扣区间。",
                "In your IN Core Circle; waiting for price to reach your Strike Price.",
            ),
            SKY_FG,
            SKY_BG,
            SKY_BORDER,
        )
    } else if live_bkt == Some(Bucket::Watch) {
        (
            l.t("已在 WATCH 观察池 · 持续跟踪", "In WATCH · Tracking"),
            l.t(
                "处于 WATCH 待审讯池，持续跟踪基本面与估值锚；确认进入能力圈后可晋升为 IN。",
                "In WATCH tier; tracking fundamentals and valuation anchor before promoting to IN.",
            ),
            SKY_FG,
            SKY_BG,
            SKY_BORDER,
        )
    } else if matches!(live_bkt, Some(Bucket::Out | Bucket::TooHard)) {
        (
            l.t("已归档 · 不触发击球信号", "Archived · Signals Suppressed"),
            l.t(
                "已标记为能力圈外（OUT）或暂不碰（TOO HARD），不触发击球区信号。",
                "Marked OUT or TOO HARD; Strike Zone signals are suppressed.",
            ),
            SLATE_FG,
            SLATE_BG,
            SLATE_BORDER,
        )
    } else {
        (
            l.t(
                "未入能力圈 · 18x 统一参考口径",
                "Outside Circle · 18x Ref Basis",
            ),
            l.t(
                "可先加入 WATCH 观察池，或进入行业研究完成系统梳理。",
                "Add to WATCH or research its industry in Industry Studio.",
            ),
            SLATE_FG,
            SLATE_BG,
            SLATE_BORDER,
        )
    };

    let ticker_dossier = row.ticker.clone();
    let ticker_similar = row.ticker.clone();
    let ticker_remove = row.ticker.clone();
    let row_watch = row.clone();
    let row_research = row.clone();
    let row_ind_tk = row.ticker.clone();
    let row_ind_nm = row.name.clone();
    let row_ind_sic = row.sic;
    let row_ind_desc = row.sic_description.clone();

    let mut drawer = view()
        .flex()
        .flex_col()
        .gap(px(14.0))
        // Header
        .child(
            view()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(row.ticker.clone())
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_LG))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child({
                            let mut badges = view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .flex_wrap()
                                .gap(px(4.0));
                            if row.is_financial {
                                badges = badges.child(badge_pill(
                                    l.t("金融口径预警", "Financials Flag"),
                                    ORANGE_FG,
                                    ORANGE_BG,
                                    ORANGE_BORDER,
                                ));
                            }
                            if row.sic.is_none() {
                                badges = badges.child(badge_pill(
                                    l.t("未分类SIC", "Unclassified SIC"),
                                    SLATE_FG,
                                    SLATE_BG,
                                    SLATE_BORDER,
                                ));
                            }
                            if let Some(bkt) = live_bkt {
                                let (fg, bg, br) = bucket_colors(bkt);
                                badges = badges.child(badge_pill(
                                    match l {
                                        UiLang::Zh => format!("已入池 · {}", bkt.code()),
                                        UiLang::En => format!("In Circle · {}", bkt.code()),
                                    },
                                    fg,
                                    bg,
                                    br,
                                ));
                            }
                            badges
                        }),
                )
                .child(
                    text(row.name.clone())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_PRIMARY)),
                )
                .child(
                    text(format_sic_line(row, l))
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(INK_MUTED)),
                ),
        )
        // Strike Zone & Circle Status Banner
        .child(
            view()
                .p(px(10.0))
                .rounded_md()
                .bg(rgba(elig_bg))
                .border_1()
                .border_color(rgba(elig_br))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    text(elig_title)
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(elig_fg)),
                )
                .child(
                    text(elig_detail)
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_2XS))
                        .line_height(px(15.0))
                        .text_color(rgb(INK_PRIMARY)),
                ),
        )
        // Quick Actions
        .child({
            let ticker_alan = row.ticker.clone();
            let row_name_alan = row.name.clone();
            let seed_alan = match l {
                UiLang::Zh => format!(
                    "请结合 {} ({}) 的 L0 多年财务底表与 SEC 10-K 原文，快速评估它的商业质量与主要风险。",
                    row.ticker, row.name
                ),
                UiLang::En => format!(
                    "Evaluate {} ({}) using L0 multi-year financials and primary SEC 10-K filings.",
                    row.ticker, row.name
                ),
            };
            let mut actions = view().flex().flex_col().gap(px(6.0));
            if live_bkt.is_some() {
                actions = actions
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(
                                drawer_button(
                                    l.t("打开研报 →", "Open Dossier →"),
                                    CTA_INK,
                                    CTA_BG,
                                    CTA_BG,
                                    move || {
                                        store.open_company(
                                            &ticker_dossier,
                                            CompanyViewTab::FinancialsMemo,
                                        );
                                    },
                                )
                                .flex_1(),
                            )
                            .child(drawer_button(
                                l.t("深度研究", "Deep Research"),
                                VIOLET_FG,
                                VIOLET_BG,
                                VIOLET_BORDER,
                                move || store.dispatch_universe_company_research(&row_research),
                            )),
                    )
                    .child(drawer_button(
                        l.t("移出能力圈", "Remove from Circle"),
                        SLATE_FG,
                        SLATE_BG,
                        SLATE_BORDER,
                        move || store.remove_company_from_circle(&ticker_remove),
                    ));
            } else {
                actions = actions
                    .child(drawer_button(
                        l.t("+ WATCH · 加入观察池", "+ WATCH · Add to Watch"),
                        CTA_INK,
                        CTA_BG,
                        CTA_BG,
                        move || store.add_universe_company_to_watch(&row_watch),
                    ))
                    .child(drawer_button(
                        l.t("入池并派 Alan 深研", "Add & Dispatch Deep Research"),
                        VIOLET_FG,
                        VIOLET_BG,
                        VIOLET_BORDER,
                        move || store.dispatch_universe_company_research(&row_research),
                    ));
            }
            actions
                .child(drawer_button(
                    l.t("问 Alan ↗", "Ask Alan ↗"),
                    VIOLET_FG,
                    VIOLET_BG,
                    VIOLET_BORDER,
                    move || {
                        animate_shell_spring();
                        store.open_alan_with_anchor(
                            AlanScope::Company(ticker_alan.clone()),
                            &row_name_alan,
                            &seed_alan,
                        );
                    },
                ))
                .child(drawer_button(
                    l.t("发起 / 查看行业研究", "Study Industry"),
                    SKY_FG,
                    SKY_BG,
                    SKY_BORDER,
                    move || {
                        store.open_or_create_industry_for_company(
                            &row_ind_tk,
                            &row_ind_nm,
                            row_ind_sic,
                            row_ind_desc.as_deref(),
                        );
                    },
                ))
                .child(drawer_button(
                    l.t("找相似公司", "Find Similar"),
                    VIOLET_FG,
                    VIOLET_BG,
                    VIOLET_BORDER,
                    move || store.find_similar_for_company(&ticker_similar),
                ))
        })
        // 5Y Deterministic Snapshot
        .child(
            prop_section(l.t("5 年确定性快照", "5Y DETERMINISTIC SNAPSHOT"))
                .child(kv_line(
                    if live_bkt.is_some() {
                        l.t("现价 / 击球价", "Price / Strike")
                    } else {
                        l.t("现价 / 参考价 (18x)", "Price / Ref (18x)")
                    },
                    format!(
                        "{} / {}",
                        fmt_price(row.latest_price, "USD"),
                        fmt_price(row.strike_price, "USD")
                    ),
                    INK_HERO,
                ))
                .child(kv_line(
                    if live_bkt.is_some() {
                        l.t("距击球价", "Dist. to Strike")
                    } else {
                        l.t("距参考价", "Dist. to Ref")
                    },
                    dist_txt,
                    universe_distance_color(row, live_bkt, strike_ciks),
                ))
                .child(kv_line(
                    l.t("严苛 FCF 收益率", "Strict FCF Yield"),
                    fcf_txt,
                    if fcf_pol < 0 {
                        CORAL_FG
                    } else if row.strict_fcf_yield_pct.is_some() {
                        INK_PRIMARY
                    } else {
                        INK_MUTED
                    },
                ))
                .child(kv_line(
                    l.t("最新严苛 OE", "Latest Strict OE"),
                    row.strict_owner_earnings
                        .map(|oe| fmt_money_compact(oe, "USD"))
                        .unwrap_or_else(|| "—".to_owned()),
                    match row.strict_owner_earnings {
                        Some(oe) if oe > Decimal::ZERO => EMERALD_FG,
                        Some(_) => CORAL_FG,
                        None => INK_MUTED,
                    },
                ))
                .child(kv_line("5Y ROIC", roic_txt, INK_HERO))
                .child(kv_line(
                    l.t("5Y 毛利率", "5Y Gross Margin"),
                    gm_txt,
                    INK_PRIMARY,
                ))
                .child(kv_line(
                    l.t("3Y 股本变化", "3Y Share Change"),
                    share_txt,
                    share_delta_color(row.share_change_3y_pct, share_pol),
                ))
                .child(kv_line("SBC / OCF", sbc_txt, INK_SECONDARY))
                .child(kv_line(
                    l.t("净负债 / 严苛 OE", "Net Debt / Strict OE"),
                    row.net_debt_to_oe
                        .map(|v| format!("{v:.2}x"))
                        .unwrap_or_else(|| "—".to_owned()),
                    INK_SECONDARY,
                ))
                .child(kv_line(
                    l.t("质量综合分", "Quality Score"),
                    format!("{:.1}", row.quality_score),
                    SKY_FG,
                )),
        )
        // 5Y Annuals Mini-Table
        .child(render_universe_annuals_table(annuals, &row.cik, l));

    // SIC Peer Comparison
    if let Some(peers_sec) = render_universe_drawer_peers(store, peers, &row.cik, l) {
        drawer = drawer.child(peers_sec);
    }

    // Warnings
    if !warnings.is_empty() {
        drawer = drawer.child(render_universe_drawer_warnings(&warnings, l));
    }

    // XBRL Provenance
    drawer.child(render_universe_drawer_provenance(store, row, l))
}

fn drawer_button(
    label: &str,
    fg: u32,
    bg: u32,
    border: u32,
    on_press: impl Fn() + 'static,
) -> View {
    let is_solid = bg == CTA_BG;
    view()
        .px(px(10.0))
        .py(px(6.0))
        .rounded_md()
        .cursor_pointer()
        .bg(if is_solid { rgb(bg) } else { rgba(bg) })
        .border_1()
        .border_color(if is_solid { rgb(border) } else { rgba(border) })
        .hover(move |s| {
            s.bg(if is_solid {
                rgb(CTA_BG_HOVER)
            } else {
                rgb(BG_HOVER)
            })
        })
        .active(move |s| {
            s.bg(if is_solid {
                rgb(CTA_BG_ACTIVE)
            } else {
                rgb(BG_ACTIVE)
            })
        })
        .flex()
        .items_center()
        .justify_center()
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(fg))
                .number_of_lines(1),
        )
}

fn render_universe_annuals_table(annuals: &[LakeAnnualRow], target_cik: &str, l: UiLang) -> View {
    let sec = prop_section(l.t("5 年财报底表", "ANNUAL METRICS · 5Y Ledger"));
    let recent: Vec<&LakeAnnualRow> = annuals
        .iter()
        .filter(|a| a.cik == target_cik)
        .rev()
        .take(5)
        .collect();
    if recent.is_empty() {
        return sec.child(
            text(l.t("暂无年度明细行", "No annual rows yet").to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED)),
        );
    }

    let recent_len = recent.len();
    let header = view()
        .flex()
        .flex_row()
        .items_center()
        .py(px(4.0))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .child(
            view().w(px(46.0)).flex_shrink_0().child(
                text(l.t("财年", "FY").to_owned())
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_MUTED)),
            ),
        )
        .child(
            view()
                .w(px(54.0))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .child(
                    text(l.t("营收", "Rev").to_owned())
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(INK_MUTED)),
                ),
        )
        .child(
            view()
                .w(px(42.0))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .child(
                    text(l.t("毛利%", "GM%").to_owned())
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(INK_MUTED)),
                ),
        )
        .child(
            view()
                .w(px(44.0))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .child(
                    text("ROIC")
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(INK_MUTED)),
                ),
        )
        .child(
            view().flex_1().min_w(px(0.0)).flex().justify_end().child(
                text(l.t("严苛OE", "Strict OE").to_owned())
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_MUTED)),
            ),
        );

    let mut box_view = view()
        .rounded_sm()
        .bg(rgb(BG_VIEWPORT))
        .px(px(8.0))
        .py(px(4.0))
        .flex()
        .flex_col()
        .child(header);

    for (idx, a) in recent.into_iter().enumerate() {
        let gm = a
            .gross_margin_pct
            .map(|v| format!("{v:.1}%"))
            .unwrap_or_else(|| "—".to_owned());
        let roic = a
            .roic_pct
            .map(|v| format!("{v:.1}%"))
            .unwrap_or_else(|| "—".to_owned());
        let roic_col = match a.roic_pct {
            Some(v) if v >= Decimal::from(15) => EMERALD_FG,
            Some(_) => GOLD_FG,
            None => INK_MUTED,
        };
        let (oe_str, oe_col) = match a.strict_owner_earnings {
            Some(oe) => {
                let col = if oe > Decimal::ZERO {
                    EMERALD_FG
                } else {
                    CORAL_FG
                };
                (fmt_money_compact(oe, "USD"), col)
            }
            None => ("—".to_owned(), INK_MUTED),
        };
        let mut row_el = view().flex().flex_row().items_center().py(px(4.0));
        if idx + 1 < recent_len {
            row_el = row_el.border_b_1().border_color(rgb(BORDER_HAIRLINE));
        }
        box_view = box_view.child(
            row_el
                .child(
                    view().w(px(46.0)).flex_shrink_0().child(
                        text(a.label.clone())
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(INK_PRIMARY))
                            .tabular_nums(),
                    ),
                )
                .child(
                    view()
                        .w(px(54.0))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .child(
                            text(fmt_money_compact(a.revenue, "USD"))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_SECONDARY))
                                .tabular_nums(),
                        ),
                )
                .child(
                    view()
                        .w(px(42.0))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .child(
                            text(gm)
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_SECONDARY))
                                .tabular_nums(),
                        ),
                )
                .child(
                    view()
                        .w(px(44.0))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .child(
                            text(roic)
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(roic_col))
                                .tabular_nums(),
                        ),
                )
                .child(
                    view().flex_1().min_w(px(0.0)).flex().justify_end().child(
                        text(oe_str)
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(oe_col))
                            .tabular_nums(),
                    ),
                ),
        );
    }

    sec.child(box_view)
}

fn render_universe_drawer_peers(
    store: AppStore,
    peers: Option<&m3_core::lake::PeerComparison>,
    target_cik: &str,
    l: UiLang,
) -> Option<View> {
    let peers = peers?;
    if peers.target.cik != target_cik || peers.peer_count <= 1 {
        return None;
    }
    let roic_p = peers
        .roic_percentile
        .map(|p| format!("P{p:.0}"))
        .unwrap_or_else(|| "—".to_owned());
    let gm_p = peers
        .gross_margin_percentile
        .map(|p| format!("P{p:.0}"))
        .unwrap_or_else(|| "—".to_owned());
    let fcf_p = peers
        .strict_fcf_yield_percentile
        .map(|p| format!("P{p:.0}"))
        .unwrap_or_else(|| "—".to_owned());

    let mut sec = prop_section(&match l {
        UiLang::Zh => format!("同业对照 · {} 家", peers.peer_count),
        UiLang::En => format!("SIC PEERS · N={}", peers.peer_count),
    })
    .child(kv_line(
        l.t(
            "同业 ROIC / 毛利 / FCF 分位",
            "Peer ROIC / Margin / FCF Pct",
        ),
        format!("{roic_p} / {gm_p} / {fcf_p}"),
        SKY_FG,
    ));

    if !peers.top_peers.is_empty() {
        sec = sec.child(view().flex().flex_row().flex_wrap().gap(px(5.0)).children(
            peers.top_peers.iter().take(4).map(|p| {
                let peer_row = p.clone();
                view()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded_xs()
                    .bg(rgb(BG_WELL))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .cursor_pointer()
                    .on_press(move || store.select_universe_row(&peer_row))
                    .child(
                        text(p.ticker.clone())
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(INK_SECONDARY)),
                    )
            }),
        ));
    }

    Some(sec)
}

fn render_universe_drawer_warnings(warnings: &[WarningFlag], l: UiLang) -> View {
    let heading = match l {
        UiLang::Zh => format!("WARNINGS · {} 项预警", warnings.len()),
        UiLang::En => format!("WARNINGS · {} Flags", warnings.len()),
    };
    prop_section(&heading).children(warnings.iter().map(|w| {
        let (fg, bg, br) = match w.severity {
            WarningSeverity::Red => (CORAL_FG, CORAL_BG, CORAL_BORDER),
            WarningSeverity::Amber => (GOLD_FG, GOLD_BG, GOLD_BORDER),
            WarningSeverity::Info => (SLATE_FG, SLATE_BG, SLATE_BORDER),
        };
        view()
            .p(px(8.0))
            .rounded_sm()
            .bg(rgba(bg))
            .border_1()
            .border_color(rgba(br))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                text(w.title.clone())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(fg)),
            )
            .child(
                text(w.detail.clone())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_PRIMARY)),
            )
    }))
}

fn render_universe_drawer_provenance(store: AppStore, row: &UniverseRow, l: UiLang) -> View {
    let sha_short = row
        .raw_sha256
        .as_deref()
        .map(|s| &s[..s.len().min(16)])
        .unwrap_or("—");
    let peers_cli = format!("m3 universe peers {}", row.ticker);
    let edgar_url = edgar::normalize_cik(&row.cik)
        .ok()
        .map(|norm| format!("https://www.sec.gov/edgar/browse/?CIK={norm}"));

    let mut action_row = view()
        .mt(px(4.0))
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(
            view()
                .px(px(10.0))
                .py(px(5.0))
                .rounded_sm()
                .bg(rgb(BG_WELL))
                .border_1()
                .border_color(rgb(BORDER_PILL))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .cursor_pointer()
                .on_press(move || {
                    copy_text_with_notice(store, peers_cli.clone(), "universe peers");
                })
                .child(
                    text(match l {
                        UiLang::Zh => format!("复制 CLI: m3 universe peers {}", row.ticker),
                        UiLang::En => format!("Copy CLI: m3 universe peers {}", row.ticker),
                    })
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_SECONDARY))
                    .truncate()
                    .number_of_lines(1),
                ),
        );
    if let Some(url) = edgar_url {
        action_row = action_row.child(
            view()
                .px(px(10.0))
                .py(px(5.0))
                .rounded_sm()
                .bg(rgba(SKY_BG))
                .border_1()
                .border_color(rgba(SKY_BORDER))
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .cursor_pointer()
                .on_press(move || open_external_url(&url))
                .child(
                    text(l.t("打开 SEC EDGAR ↗", "Open SEC EDGAR ↗"))
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(SKY_FG))
                        .number_of_lines(1),
                ),
        );
    }

    prop_section(l.t("XBRL 财报溯源", "PROVENANCE · XBRL Trace"))
        .child(kv_line("CIK", row.cik.clone(), INK_SECONDARY))
        .child(kv_line(
            l.t("最近财报", "Latest Filing"),
            row.latest_filing_end
                .clone()
                .unwrap_or_else(|| "—".to_owned()),
            INK_SECONDARY,
        ))
        .child(kv_line(
            l.t("年报年数", "Annual Years"),
            match l {
                UiLang::Zh => format!("{} 年", row.years_of_data),
                UiLang::En => format!("{} yr", row.years_of_data),
            },
            INK_SECONDARY,
        ))
        .child(kv_line("RAW_SHA256", sha_short.to_owned(), INK_MUTED))
        .child(action_row)
}

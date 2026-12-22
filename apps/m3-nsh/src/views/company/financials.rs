use super::*;

pub(super) fn deterministic_kpi_section(
    store: AppStore,
    rep: &MungerReport,
    row_opt: Option<&AnnualMetricRow>,
    val_opt: Option<&ValuationSnapshot>,
) -> View {
    let l = store.lang.get();
    let Some(row) = row_opt else {
        return view()
            .p(px(16.0))
            .rounded_lg()
            .bg(rgba(GOLD_BG))
            .border_1()
            .border_color(rgba(GOLD_BORDER))
            .child(
                text(match l {
                    UiLang::Zh => format!(
                        "{} 暂无结构化财报数据；如需接入计算器，可录入 workbench/manual_financials/{}.json。",
                        rep.ticker, rep.ticker
                    ),
                    UiLang::En => format!(
                        "No structured SEC financials for {} yet; add workbench/manual_financials/{}.json if manual entry is needed.",
                        rep.ticker, rep.ticker
                    ),
                })
                .font_family(FONT_UI)
                .text_size(px(TEXT_BASE))
                .line_height(px(21.0))
                .text_color(rgb(GOLD_FG)),
            );
    };

    let roic_display = match (rep.roic_5y_avg_pct, rep.roic_5y_stddev_pct) {
        (Some(avg), Some(std)) => format!("{avg:.1}% ± {std:.1}%"),
        _ => row
            .roic_total_capital_pct
            .map(|v| match l {
                UiLang::Zh => format!("总资本 {v:.1}% (净现金 > 账面)"),
                UiLang::En => format!("Total Cap {v:.1}% (Net Cash > Equity)"),
            })
            .unwrap_or_else(|| "—".to_owned()),
    };
    let gm_display = match (rep.gross_margin_5y_avg_pct, rep.gross_margin_5y_stddev_pct) {
        (Some(avg), Some(std)) => format!("{avg:.1}% ± {std:.1}%"),
        _ => fmt_pct_clean(row.gross_margin_pct, false).0,
    };
    let (s3_str, s3_pol) = fmt_pct_clean(rep.share_change_3y_pct, true);
    let s3_col = share_delta_color(rep.share_change_3y_pct, s3_pol);
    let (s5_str, s5_pol) = fmt_pct_clean(rep.share_change_5y_pct, true);
    let s5_col = if s5_pol == 0 {
        INK_MUTED
    } else {
        INK_SECONDARY
    };

    let (ym_str, ym_pol) = fmt_pct_clean(val_opt.and_then(|v| v.strict_fcf_yield_mcap_pct), false);
    let (ye_str, _) = fmt_pct_clean(val_opt.and_then(|v| v.strict_fcf_yield_ev_pct), false);

    let ytd_callout = rep.latest_ytd.as_ref().map(|y| {
        let q_part = match (
            &y.latest_quarter_label,
            y.latest_quarter_ocf,
            y.latest_quarter_capex,
        ) {
            (Some(ql), Some(qo), Some(qc)) => format!(
                " | {ql}: OCF {} vs CapEx {}",
                fmt_money_compact(qo, &rep.currency),
                fmt_money_compact(qc, &rep.currency)
            ),
            _ => String::new(),
        };
        format!(
            "{}: OCF {} vs CapEx {}{}",
            y.period_label,
            fmt_money_compact_opt(y.ocf, &rep.currency),
            fmt_money_compact_opt(y.capex, &rep.currency),
            q_part
        )
    });

    // Quality score from L0 DuckDB PeerComparison if available
    let quality_score_str = store
        .selected_peers
        .get()
        .filter(|p| p.target.ticker.eq_ignore_ascii_case(&rep.ticker))
        .map(|p| format!("{:.1}", p.target.quality_score.round_dp(1)))
        .unwrap_or_else(|| "— (L0)".to_owned());

    let strike_price = val_opt.and_then(|v| v.strike_price);
    let fv_band_str = match (
        val_opt.and_then(|v| v.fair_value_low),
        val_opt.and_then(|v| v.fair_value_high),
    ) {
        (Some(lo), Some(hi)) => format!(
            "{} – {}",
            fmt_price(Some(lo), &rep.currency),
            fmt_price(Some(hi), &rep.currency)
        ),
        (Some(lo), None) => fmt_price(Some(lo), &rep.currency),
        _ => "—".to_owned(),
    };

    let dossier_verdict = store.selected_dossier.with(|d| match d {
        Some(dos) if !dos.human_judgment().pending_human_review => {
            l.t("已费曼核验", "Feynman Verified")
        }
        Some(_) => l.t("待人类答辩", "Pending Human Review"),
        None => l.t("尚无审讯档案", "No Dossier Yet"),
    });

    let mut card1 = obsidian_card()
        .flex_1()
        .min_w(px(0.0))
        .p(px(16.0))
        .child(card_title(
            l.t("护城河 & 股本质量", "Moat & Share Discipline"),
            l.t("5Y 稳定性", "5Y Consistency"),
        ))
        .child(kv_line("5Y ROIC", roic_display, INK_HERO))
        .child(kv_line(
            l.t("5Y 毛利率", "5Y Gross Margin"),
            gm_display,
            INK_PRIMARY,
        ))
        .child(kv_line(
            l.t("质量评分 (L0)", "Quality Score"),
            quality_score_str,
            SKY_FG,
        ))
        .child(kv_line(
            l.t("当期净负债", "Net Debt"),
            fmt_money_compact_opt(row.net_debt, &rep.currency),
            match row.net_debt {
                Some(v) if v <= Decimal::ZERO => EMERALD_FG,
                Some(_) => INK_PRIMARY,
                None => INK_MUTED,
            },
        ))
        .child(kv_line(
            l.t("总债务 / 现金", "Total Debt / Cash"),
            format!(
                "{} / {}",
                fmt_money_compact_opt(row.total_debt, &rep.currency),
                fmt_money_compact_opt(row.cash_and_st, &rep.currency)
            ),
            INK_SECONDARY,
        ))
        .child(kv_line(
            l.t("净负债 / 严苛 OE", "Net Debt / Strict OE"),
            rep.net_debt_to_owner_earnings
                .map(|v| format!("{v:.2}x"))
                .unwrap_or_else(|| "—".to_owned()),
            if rep.net_debt_to_owner_earnings.is_some() {
                INK_SECONDARY
            } else {
                INK_MUTED
            },
        ))
        .child(kv_line(
            l.t("3Y 稀释股本Δ", "3Y Diluted Shares Δ"),
            s3_str,
            s3_col,
        ))
        .child(kv_line(
            l.t("5Y 稀释股本Δ", "5Y Diluted Shares Δ"),
            s5_str,
            s5_col,
        ));
    if !rep.annual_rows.is_empty() {
        card1 = card1.child(roic_sparkline_for(&rep.annual_rows, l));
    }

    let mut card2 = obsidian_card()
        .flex_1()
        .min_w(px(0.0))
        .p(px(16.0))
        .child(card_title(
            l.t("现金流与估值真相", "Cash Flow & Valuation Reality"),
            &row.label,
        ))
        .child(kv_line(
            l.t("经营现金流 (OCF)", "Operating Cash Flow (OCF)"),
            fmt_money_compact(row.ocf, &rep.currency),
            INK_HERO,
        ))
        .child(kv_line(
            l.t("严苛 OE (OCF−CapEx−SBC)", "Strict OE (OCF−CapEx−SBC)"),
            fmt_money_compact_opt(row.strict_owner_earnings, &rep.currency),
            match row.strict_owner_earnings {
                Some(v) if v > Decimal::ZERO => EMERALD_FG,
                Some(_) => CORAL_FG,
                None => INK_MUTED,
            },
        ))
        .child(kv_line(
            l.t("严苛 FCF% (市值 / EV)", "Strict FCF Yield (MCap / EV)"),
            format!("{ym_str} / {ye_str}"),
            if ym_pol < 0 {
                CORAL_FG
            } else if ym_str == "—" && ye_str == "—" {
                INK_MUTED
            } else {
                INK_PRIMARY
            },
        ))
        .child(kv_line(
            l.t("击球价 (Strike Price)", "Strike Price"),
            fmt_price(strike_price, &rep.currency),
            if strike_price.is_some() {
                EMERALD_FG
            } else {
                INK_MUTED
            },
        ))
        .child(kv_line(
            l.t("合理价值区间 (Low–High)", "Fair Value (Low–High)"),
            fv_band_str,
            INK_PRIMARY,
        ))
        .child(kv_line(
            l.t("芒格裁决", "Munger Verdict"),
            format!(
                "{} · {} · {}",
                rep.bucket.code(),
                rep.status.label_for(l),
                dossier_verdict
            ),
            status_colors(rep.status).0,
        ))
        .child(ratio_bar(
            l.t("CapEx 开支", "CapEx").to_owned(),
            fmt_money_compact(row.capex, &rep.currency),
            Some(row.capex),
            row.ocf,
            GOLD_FG,
        ))
        .child(ratio_bar(
            l.t("SBC 激励", "SBC Dilution").to_owned(),
            fmt_money_compact_opt(row.sbc, &rep.currency),
            row.sbc,
            row.ocf,
            CORAL_FG,
        ))
        .child(ratio_bar(
            l.t("剩余严苛 OE", "Remaining Strict OE").to_owned(),
            fmt_money_compact_opt(row.strict_owner_earnings, &rep.currency),
            row.strict_owner_earnings.map(|v| v.max(Decimal::ZERO)),
            row.ocf,
            EMERALD_FG,
        ))
        .child(kv_line(
            l.t("回购 / SBC", "Buybacks / SBC"),
            format!(
                "{} / {}",
                fmt_money_compact_opt(row.buybacks, &rep.currency),
                fmt_money_compact_opt(row.sbc, &rep.currency)
            ),
            if row.buybacks.is_some() || row.sbc.is_some() {
                INK_SECONDARY
            } else {
                INK_MUTED
            },
        ));

    if let Some(note) = ytd_callout {
        card2 = card2.child(
            view()
                .mt(px(10.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded_sm()
                .bg(rgb(BG_WELL))
                .child(
                    text(note)
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_SECONDARY))
                        .tabular_nums()
                        .truncate()
                        .number_of_lines(1),
                ),
        );
    }

    view()
        .flex()
        .flex_row()
        .gap(px(16.0))
        .child(card1)
        .child(card2)
}

pub(super) fn render_multi_year_table(rep: &MungerReport, l: UiLang) -> View {
    let mut all_rows: Vec<&AnnualMetricRow> = rep.annual_rows.iter().collect();
    if let Some(ttm) = &rep.ttm_row {
        all_rows.push(ttm);
    }
    if all_rows.is_empty() {
        return obsidian_card().p(px(16.0)).child(
            text(l.t(
                "暂无多年结构化财务底表。",
                "No multi-year financial history yet.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
    }

    let fin_cols: &[(&str, f32, bool)] = &[
        (l.t("期间", "Period"), 116.0, false),
        (l.t("营收", "Revenue"), 82.0, true),
        (l.t("毛利率", "GM%"), 66.0, true),
        ("ROIC", 66.0, true),
        ("OCF", 82.0, true),
        ("CapEx", 76.0, true),
        ("SBC", 72.0, true),
        (l.t("严苛 OE", "Strict OE"), 84.0, true),
        (l.t("回购", "Buyback"), 76.0, true),
        (l.t("稀释股本", "Shares"), 0.0, true),
    ];

    let sha_short = rep
        .raw_sha256
        .as_deref()
        .map(|s| &s[..s.len().min(16)])
        .unwrap_or("—");
    let tag_summary = rep
        .provenance_summary
        .iter()
        .take(5)
        .map(|p| format!("{}:{}", p.field, p.source_tag))
        .collect::<Vec<_>>()
        .join(" · ");

    let mut card = obsidian_card()
        .child(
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
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(l.t("多年财务底表", "Multi-Year Ledger"))
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_SM))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(concept_hint_static(l.t(
                            "直接从 SEC EDGAR XBRL 一手解析的确定性口径，绝不由 LLM 补全。",
                            "Parsed deterministically from primary SEC EDGAR XBRL filings; never LLM-estimated.",
                        ))),
                )
                .child(
                    text(format!(
                        "CIK {} · SHA256 {}",
                        rep.cik.as_deref().unwrap_or("MANUAL"),
                        sha_short
                    ))
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED)),
                ),
        )
        .child(
            view()
                .flex()
                .flex_row()
                .px(px(12.0))
                .py(px(8.0))
                .bg(rgb(BG_ROW_ALT))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .children(fin_cols.iter().map(|(lbl, w, right)| {
                    let mut cell = view()
                        .px(px(if *right { 6.0 } else { 4.0 }))
                        .flex()
                        .flex_row()
                        .items_center();
                    if *right {
                        cell = cell.justify_end();
                    }
                    if *w > 0.0 {
                        cell = cell.w(px(*w)).flex_shrink_0();
                    } else {
                        cell = cell.flex_1().min_w(px(0.0));
                    }
                    let t = text((*lbl).to_owned())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_MUTED));
                    cell.child(t)
                })),
        )
        .children(all_rows.into_iter().rev().enumerate().map(|(i, r)| {
            let is_ttm = r.label.starts_with("TTM");
            let row_bg = if is_ttm {
                rgba(EMERALD_BG)
            } else {
                rgb(if i % 2 == 0 { BG_SURFACE } else { BG_ROW_ALT })
            };
            let (gm_str, _) = fmt_pct_clean(r.gross_margin_pct, false);
            let (roic_str, _) = fmt_pct_clean(r.roic_pct, false);

            view()
                .flex()
                .flex_row()
                .items_center()
                .px(px(12.0))
                .py(px(8.0))
                .bg(row_bg)
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .child(
                    view().w(px(116.0)).flex_shrink_0().px(px(4.0)).child(
                        text(r.label.clone())
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_SM))
                            .font_weight(if is_ttm {
                                FontWeight::BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if is_ttm { EMERALD_FG } else { INK_PRIMARY }))
                            .tabular_nums()
                            .truncate()
                            .number_of_lines(1),
                    ),
                )
                .child(mono_right(
                    fmt_money_compact(r.revenue, &rep.currency),
                    82.0,
                    INK_PRIMARY,
                ))
                .child(mono_right(
                    gm_str,
                    66.0,
                    if r.gross_margin_pct.is_some() {
                        INK_SECONDARY
                    } else {
                        INK_MUTED
                    },
                ))
                .child(mono_right(
                    roic_str,
                    66.0,
                    match r.roic_pct {
                        Some(v) if v >= Decimal::from(15) => INK_PRIMARY,
                        Some(_) => GOLD_FG,
                        None => INK_MUTED,
                    },
                ))
                .child(mono_right(
                    fmt_money_compact(r.ocf, &rep.currency),
                    82.0,
                    INK_SECONDARY,
                ))
                .child(mono_right(
                    fmt_money_compact(r.capex, &rep.currency),
                    76.0,
                    INK_SECONDARY,
                ))
                .child(mono_right(
                    fmt_money_compact_opt(r.sbc, &rep.currency),
                    72.0,
                    if r.sbc.is_some() {
                        INK_SECONDARY
                    } else {
                        INK_MUTED
                    },
                ))
                .child(mono_right(
                    fmt_money_compact_opt(r.strict_owner_earnings, &rep.currency),
                    84.0,
                    match r.strict_owner_earnings {
                        Some(v) if v > Decimal::ZERO => EMERALD_FG,
                        Some(_) => CORAL_FG,
                        None => INK_MUTED,
                    },
                ))
                .child(mono_right(
                    fmt_money_compact_opt(r.buybacks, &rep.currency),
                    76.0,
                    if r.buybacks.is_some() {
                        INK_SECONDARY
                    } else {
                        INK_MUTED
                    },
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .px(px(6.0))
                        .flex()
                        .flex_row()
                        .justify_end()
                        .child(
                            text(fmt_shares_compact(r.diluted_shares))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_SM))
                                .text_color(rgb(INK_SECONDARY))
                                .tabular_nums()
                                .truncate()
                                .number_of_lines(1),
                        ),
                )
        }));

    if !tag_summary.is_empty() {
        card = card.child(
            view().px(px(16.0)).py(px(8.0)).bg(rgb(BG_WELL)).child(
                text(format!("{}: {tag_summary}", l.t("XBRL 溯源", "XBRL Trace")))
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED))
                    .truncate()
                    .number_of_lines(1),
            ),
        );
    }

    card
}

use super::financials::render_multi_year_table;
use super::*;

pub(super) fn xbrl_inspector_body(store: AppStore, rep: &MungerReport) -> View {
    let l = store.lang.get();
    let use_ttm = store.use_ttm_basis.get();
    let row_opt = primary_row(rep, use_ttm);
    let val_opt = primary_val(rep, use_ttm);

    let sha_full = rep
        .raw_sha256
        .as_deref()
        .unwrap_or_else(|| l.t("— (无一手 XBRL 源文件)", "— (No primary XBRL source)"))
        .to_owned();
    let raw_file_path = match &rep.cik {
        Some(cik) => format!("data/munger/raw/sec/CIK{cik}.json"),
        None => format!("workbench/manual_financials/{}.json", rep.ticker),
    };
    let edgar_url = rep
        .cik
        .as_deref()
        .and_then(|c| edgar::normalize_cik(c).ok())
        .map(|norm| format!("https://www.sec.gov/edgar/browse/?CIK={norm}"));
    let report_cmd = format!("m3 report {}", rep.ticker);
    let t_report = rep.ticker.clone();

    let formula_lines: Vec<(&str, String)> = match (row_opt, val_opt) {
        (Some(r), Some(v)) => {
            let oe_ps = v
                .owner_earnings_per_share
                .map(|x| format!("{}{:.4}/sh", currency_prefix(&rep.currency), x))
                .unwrap_or_else(|| "—".into());
            let roic_str = r
                .roic_pct
                .map(|x| format!("{x:.2}%"))
                .unwrap_or_else(|| roic_unavailable_label(r.roic_note.as_deref()));
            let mcap = fmt_money_compact_opt(v.market_cap, &rep.currency);
            let yield_s = fmt_pct_clean(v.strict_fcf_yield_mcap_pct, false).0;
            let imp_s = fmt_pct_clean(v.implied_growth_for_target_pct, true).0;
            vec![
                (
                    l.t("严苛股东盈余", "Strict Owner Earnings"),
                    format!(
                        "Strict_OE = OCF({}) - CapEx({}) - SBC({}) = {}",
                        fmt_money_compact(r.ocf, &rep.currency),
                        fmt_money_compact(r.capex, &rep.currency),
                        fmt_money_compact_opt(r.sbc, &rep.currency),
                        fmt_money_compact_opt(r.strict_owner_earnings, &rep.currency)
                    ),
                ),
                (
                    l.t("投入资本回报率", "Return on Invested Cap"),
                    format!(
                        "ROIC = NOPAT({}) / IC(Debt {} + Eq {} - Cash {} = {}) = {}",
                        fmt_money_compact_opt(r.nopat, &rep.currency),
                        fmt_money_compact_opt(r.total_debt, &rep.currency),
                        fmt_money_compact(r.equity, &rep.currency),
                        fmt_money_compact_opt(r.cash_and_st, &rep.currency),
                        fmt_money_compact_opt(r.invested_capital, &rep.currency),
                        roic_str
                    ),
                ),
                (
                    l.t("保守击球价格", "Conservative Strike"),
                    format!(
                        "Strike = OE_per_share({oe_ps}) * Multiple_low({}x) = {}",
                        rep.assumptions.multiple_low,
                        fmt_price(v.strike_price, &rep.currency)
                    ),
                ),
                (
                    l.t("反向隐含增速", "Reverse Implied Growth"),
                    format!(
                        "Implied_g = Target({}%) - Strict_OE/MCap({} / {} = {yield_s}) = {imp_s}",
                        rep.assumptions.target_return_pct,
                        fmt_money_compact_opt(v.strict_owner_earnings, &rep.currency),
                        mcap,
                    ),
                ),
            ]
        }
        (Some(r), None) => vec![(
            l.t("严苛股东盈余", "Strict Owner Earnings"),
            format!(
                "Strict_OE = OCF({}) - CapEx({}) - SBC({}) = {}",
                fmt_money_compact(r.ocf, &rep.currency),
                fmt_money_compact(r.capex, &rep.currency),
                fmt_money_compact_opt(r.sbc, &rep.currency),
                fmt_money_compact_opt(r.strict_owner_earnings, &rep.currency)
            ),
        )],
        _ => vec![(
            "STATUS",
            l.t(
                "无一手结构化财务事实（绝不由 LLM 补全）。",
                "No primary structured financial facts (never fabricated by LLM).",
            )
            .into(),
        )],
    };

    let dossier_opt = store.selected_dossier.get();
    let dossier_provenance = dossier_opt
        .as_ref()
        .map(|d| {
            let status = if d.human_judgment().pending_human_review {
                l.t("待人类答辩", "pending_human_review")
            } else {
                l.t("已费曼核验", "verified")
            };
            format!(
                "{} · updated {} · {} ({})",
                d.draft_source,
                d.updated_at,
                status,
                d.human_judgment()
                    .feynman_checked_at
                    .as_deref()
                    .unwrap_or("—")
            )
        })
        .unwrap_or_else(|| l.t("— (尚无审讯档案)", "— (No dossier yet)").to_owned());

    let mut prov_actions = view()
        .mt(px(16.0))
        .pt(px(12.0))
        .border_t_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(action_button(
            l.t("复制 `m3 report` CLI", "Copy CLI"),
            false,
            move || {
                copy_text_with_notice(store, report_cmd.clone(), &format!("report {t_report}"));
            },
        ));

    if let Some(sha_raw) = rep.raw_sha256.clone() {
        let t_sha = rep.ticker.clone();
        prov_actions = prov_actions.child(action_button(
            l.t("复制 SHA-256", "Copy SHA-256"),
            false,
            move || {
                copy_text_with_notice(store, sha_raw.clone(), &format!("{t_sha} SHA-256"));
            },
        ));
    }

    if let Some(url) = edgar_url {
        let url_copy = url.clone();
        let url_open = url.clone();
        let t_url = rep.ticker.clone();
        prov_actions = prov_actions
            .child(action_button(
                l.t("复制 SEC EDGAR 链接", "Copy SEC EDGAR Link"),
                false,
                move || {
                    copy_text_with_notice(store, url_copy.clone(), &format!("{t_url} EDGAR"));
                },
            ))
            .child(action_button(
                l.t("在浏览器打开 SEC EDGAR", "Open SEC EDGAR"),
                true,
                move || {
                    open_external_url(&url_open);
                },
            ));
    }

    view()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(render_multi_year_table(rep, l))
        .child(
            obsidian_card()
                .p(px(20.0))
                .child(section_header(
                    l.t(
                        "确定性 Rust 算术推导 (rust_decimal)",
                        "Deterministic Rust Arithmetic Trace (rust_decimal)",
                    ),
                    l.t("零 LLM 估算", "ZERO LLM ESTIMATION").to_owned(),
                ))
                .children(formula_lines.into_iter().map(|(lbl, expr)| {
                    view()
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(16.0))
                        .child(
                            view().w(px(130.0)).flex_shrink_0().child(
                                text(lbl.to_owned())
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            ),
                        )
                        .child(
                            view().flex_1().min_w(px(0.0)).child(
                                text(expr)
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_PRIMARY)),
                            ),
                        )
                })),
        )
        .child(
            obsidian_card()
                .p(px(20.0))
                .child(section_header(
                    l.t(
                        "一手溯源与 SHA-256 校验",
                        "Source Provenance & SHA-256 Verification",
                    ),
                    format!("CIK {}", rep.cik.as_deref().unwrap_or("MANUAL")),
                ))
                .child(
                    view()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(inspector_kv("SOURCE_FILE", raw_file_path))
                        .child(inspector_kv("RAW_SHA256", sha_full))
                        .child(inspector_kv(
                            "FILING_END",
                            rep.latest_filing_end
                                .clone()
                                .unwrap_or_else(|| "—".to_owned()),
                        ))
                        .child(inspector_kv("DOSSIER_STATE", dossier_provenance))
                        .child(inspector_kv(
                            "PRICE_URL",
                            rep.price
                                .as_ref()
                                .map(|p| p.source_url.clone())
                                .unwrap_or_else(|| "—".to_owned()),
                        )),
                )
                .child(prov_actions),
        )
        .child(
            obsidian_card()
                .child(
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
                        .child(
                            text(l.t(
                                "SEC XBRL 科目映射 (最新年报溯源)",
                                "SEC XBRL Concept Mapping (Latest Annual Provenance)",
                            ))
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                        )
                        .child(
                            text(format!(
                                "{} {}",
                                rep.provenance_summary.len(),
                                l.t("个字段", "fields")
                            ))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_MUTED)),
                        ),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .px(px(16.0))
                        .py(px(8.0))
                        .bg(rgb(BG_ROW_ALT))
                        .border_b_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .child(
                            view().w(px(130.0)).flex_shrink_0().child(
                                text("FIELD")
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            ),
                        )
                        .child(
                            view().flex_1().min_w(px(0.0)).child(
                                text("XBRL_TAG / FORMULA")
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            ),
                        )
                        .child(
                            view().w(px(105.0)).flex_shrink_0().child(
                                text("PERIOD_END")
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            ),
                        )
                        .child(
                            view().w(px(105.0)).flex_shrink_0().child(
                                text("FILED")
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            ),
                        )
                        .child(
                            view().w(px(170.0)).flex_shrink_0().child(
                                text("NOTE")
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            ),
                        ),
                )
                .child(if rep.provenance_summary.is_empty() {
                    view().p(px(16.0)).child(
                        text(l.t(
                            "(暂无 XBRL 科目溯源记录)",
                            "(no XBRL concept provenance records)",
                        ))
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED)),
                    )
                } else {
                    view().flex().flex_col().children(
                        rep.provenance_summary.iter().enumerate().map(|(i, p)| {
                            view()
                                .flex()
                                .flex_row()
                                .px(px(16.0))
                                .py(px(8.0))
                                .bg(rgb(if i % 2 == 0 { BG_SURFACE } else { BG_ROW_ALT }))
                                .border_b_1()
                                .border_color(rgb(BORDER_HAIRLINE))
                                .child(
                                    view().w(px(130.0)).flex_shrink_0().child(
                                        text(p.field.clone())
                                            .font_family(FONT_MONO_TERM)
                                            .text_size(px(TEXT_XS))
                                            .text_color(rgb(INK_HERO)),
                                    ),
                                )
                                .child(
                                    view().flex_1().min_w(px(0.0)).child(
                                        text(p.source_tag.clone())
                                            .font_family(FONT_MONO_TERM)
                                            .text_size(px(TEXT_XS))
                                            .text_color(rgb(SKY_FG))
                                            .truncate()
                                            .number_of_lines(1),
                                    ),
                                )
                                .child(
                                    view().w(px(105.0)).flex_shrink_0().child(
                                        text(p.period_end.clone())
                                            .font_family(FONT_MONO_NUM)
                                            .text_size(px(TEXT_XS))
                                            .text_color(rgb(INK_SECONDARY)),
                                    ),
                                )
                                .child(
                                    view().w(px(105.0)).flex_shrink_0().child(
                                        text(p.filed.clone().unwrap_or_else(|| "—".to_owned()))
                                            .font_family(FONT_MONO_NUM)
                                            .text_size(px(TEXT_XS))
                                            .text_color(rgb(INK_MUTED)),
                                    ),
                                )
                                .child(
                                    view().w(px(170.0)).flex_shrink_0().child(
                                        text(p.note.clone().unwrap_or_else(|| {
                                            l.t("直接映射", "direct").to_owned()
                                        }))
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_MUTED))
                                        .truncate()
                                        .number_of_lines(1),
                                    ),
                                )
                        }),
                    )
                }),
        )
}

pub(super) fn properties_rail(store: AppStore) -> Scroll {
    scroll()
        .w(px(256.0))
        .flex_shrink_0()
        .h_full()
        .bg(rgb(0x111118))
        .border_l_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .child(dynamic(move || {
            let l = store.lang.get();
            let Some(rep) = active_report(store) else {
                return view();
            };
            let use_ttm = store.use_ttm_basis.get();
            let val_opt = primary_val(&rep, use_ttm);
            let cur_price = rep.price.as_ref().map(|p| p.price);
            let oe_ps = val_opt.and_then(|v| v.owner_earnings_per_share);
            let mult = store.sandbox_multiple.get();
            let ret = store.sandbox_target_return.get();
            let gro = store.sandbox_expected_growth.get();
            let sb = calculator::evaluate_sandbox(oe_ps, cur_price, mult, ret, gro);
            let active_strike = sb
                .fair_value
                .or_else(|| val_opt.and_then(|v| v.strike_price));
            let dist_live = match (cur_price, active_strike) {
                (Some(p), Some(s)) if s > Decimal::ZERO => Some(((p - s) / s) * Decimal::from(100)),
                _ => val_opt.and_then(|v| v.distance_to_strike_pct),
            };
            let (dist_live_str, _) = fmt_pct_clean(dist_live, true);

            let basis_tag = val_opt
                .map(|v| format!("{} · {}", v.basis_label, v.period_end))
                .unwrap_or_else(|| l.t("待录入", "Pending").to_owned());
            let sha_short = rep
                .raw_sha256
                .as_deref()
                .map(|s| &s[..s.len().min(12)])
                .unwrap_or("—");
            let tag = primary_circle_tag(&rep.circle);
            let tag_jump = tag.clone();
            let sub_circle = secondary_circle_detail(&rep.circle);

            let red_cnt = rep
                .warnings
                .iter()
                .filter(|w| w.severity == WarningSeverity::Red)
                .count();
            let amber_cnt = rep
                .warnings
                .iter()
                .filter(|w| w.severity == WarningSeverity::Amber)
                .count();
            let (fin_dot, fin_lbl, fin_col) = if rep.annual_rows.is_empty() {
                ("○", l.t("待录财报", "No Filings").to_owned(), INK_MUTED)
            } else if red_cnt > 0 {
                ("●", format!("{} {red_cnt}", l.t("红灯", "Red")), CORAL_FG)
            } else if amber_cnt > 0 {
                (
                    "○",
                    format!("{} {amber_cnt}", l.t("黄灯", "Amber")),
                    GOLD_FG,
                )
            } else {
                ("●", l.t("无红灯", "Clean").to_owned(), EMERALD_FG)
            };

            let pending_feynman = store.selected_dossier.with(|d| {
                d.as_ref()
                    .is_none_or(|x| x.human_judgment().pending_human_review)
            });
            let (strike_dot, strike_lbl, strike_col) = match dist_live {
                Some(d) if d <= Decimal::ZERO => {
                    ("●", l.t("击球区", "Strike Zone").to_owned(), EMERALD_FG)
                }
                Some(_) => ("○", dist_live_str.clone(), INK_SECONDARY),
                None => ("○", "—".to_owned(), INK_MUTED),
            };

            let bucket_btn = |target: Bucket| {
                let active = rep.bucket == target;
                let (fg, bg, br) = bucket_colors(target);
                let t_move = rep.ticker.clone();
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgba(if active { bg } else { 0x161620FF }))
                    .border_1()
                    .border_color(rgba(if active {
                        br
                    } else {
                        BORDER_SUBTLE << 8 | 0xFF
                    }))
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .on_press(move || {
                        if !active {
                            store.request_bucket_change(&t_move, target);
                        }
                    })
                    .child(view().w(px(5.0)).h(px(5.0)).rounded_full().bg(rgb(fg)))
                    .child(
                        text(target.code())
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .font_weight(if active {
                                FontWeight::BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if active { fg } else { INK_SECONDARY }))
                            .truncate()
                            .number_of_lines(1),
                    )
            };

            view()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(
                    text("PROPERTIES")
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_2XS))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(INK_MUTED)),
                )
                // 1. Valuation Anchor
                .child(
                    view()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_baseline()
                                .justify_between()
                                .child(
                                    text(l.t("现价", "Price"))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_MUTED)),
                                )
                                .child(
                                    text(fmt_price(cur_price, &rep.currency))
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_XL))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(INK_HERO)),
                                ),
                        )
                        .child(kv_line(
                            l.t("沙盒击球价", "Sandbox Strike"),
                            fmt_price(active_strike, &rep.currency),
                            if active_strike.is_some() {
                                EMERALD_FG
                            } else {
                                INK_MUTED
                            },
                        ))
                        .child(kv_line(
                            l.t("距击球价", "vs Strike"),
                            dist_live_str,
                            match dist_live {
                                Some(d) if d <= Decimal::ZERO => EMERALD_FG,
                                Some(_) => GOLD_FG,
                                None => INK_MUTED,
                            },
                        ))
                        .child(kv_line(
                            l.t("市值", "Market Cap"),
                            val_opt
                                .and_then(|v| v.market_cap)
                                .map(|m| fmt_money_compact(m, &rep.currency))
                                .unwrap_or_else(|| "—".to_owned()),
                            INK_SECONDARY,
                        ))
                        .child(kv_line(
                            l.t("企业价值 (EV)", "Enterprise Value (EV)"),
                            val_opt
                                .and_then(|v| v.enterprise_value)
                                .map(|m| fmt_money_compact(m, &rep.currency))
                                .unwrap_or_else(|| "—".to_owned()),
                            INK_SECONDARY,
                        )),
                )
                // 2. Decision Gate
                .child(
                    prop_section(l.t("决策检查", "DECISION GATE"))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .py(px(2.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                .on_press(move || {
                                    store.company_view_tab.set(CompanyViewTab::FinancialsMemo);
                                })
                                .child(
                                    text(l.t("财务体检", "Financial Check"))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_SECONDARY)),
                                )
                                .child(
                                    text(format!("{fin_dot} {fin_lbl}"))
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(fin_col)),
                                ),
                        )
                        .child({
                            let tk_feynman_rail = rep.ticker.clone();
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .py(px(2.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(RAIL_HOVER)))
                                .on_press(move || {
                                    animate_shell_spring();
                                    store.open_alan_for_scope(
                                        AlanScope::Company(tk_feynman_rail.clone()),
                                        AlanCanvasTab::Feynman,
                                    );
                                })
                                .child(
                                    text(l.t("费曼答辩", "Feynman Gate"))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_SECONDARY)),
                                )
                                .child(
                                    text(if pending_feynman {
                                        l.t("○ 待答辩 →", "○ Pending →")
                                    } else {
                                        l.t("● 已确认", "● Verified")
                                    })
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(
                                        if pending_feynman { GOLD_FG } else { EMERALD_FG },
                                    )),
                                )
                        })
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .py(px(2.0))
                                .child(
                                    text(l.t("击球价格", "Strike Price"))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_SECONDARY)),
                                )
                                .child(
                                    text(format!("{strike_dot} {strike_lbl}"))
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(strike_col)),
                                ),
                        ),
                )
                // 3. Circle 2x2 Switcher
                .child({
                    let tk_remove = rep.ticker.clone();
                    prop_section(l.t("能力圈分层", "CIRCLE · TIER"))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .child(bucket_btn(Bucket::Watch))
                                .child(bucket_btn(Bucket::Core)),
                        )
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .child(bucket_btn(Bucket::Out))
                                .child(bucket_btn(Bucket::TooHard)),
                        )
                        .child(
                            view()
                                .w_full()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgb(BG_WELL))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .hover(|s| s.bg(rgba(CORAL_BG)))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .on_press(move || store.remove_company_from_circle(&tk_remove))
                                .child(icon(ICON_CLOSE, 11.0).text_color(rgb(INK_MUTED)))
                                .child(
                                    text(l.t("移出能力圈", "Remove from Circle"))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_MUTED))
                                        .number_of_lines(1),
                                ),
                        )
                })
                // 4. Circle Tag Linkage
                .child(
                    prop_section(l.t("能力圈标签", "LABELS · CIRCLE")).child(
                        view()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.0))
                            .child(crate::components::circle_tag_button(
                                tag,
                                false,
                                false,
                                None,
                                move || store.jump_to_tag(tag_jump.clone()),
                            ))
                            .child(if let Some(det) = sub_circle {
                                view().child(
                                    text(det)
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_SECONDARY)),
                                )
                            } else {
                                view()
                            }),
                    ),
                )
                // 5. Provenance Metadata
                .child(
                    prop_section(l.t("财报溯源", "PROVENANCE"))
                        .child(kv_line(
                            "CIK",
                            rep.cik.clone().unwrap_or_else(|| "MANUAL".to_owned()),
                            INK_SECONDARY,
                        ))
                        .child(kv_line(l.t("口径", "Basis"), basis_tag, INK_SECONDARY))
                        .child(kv_line(
                            l.t("最近财报", "Last Filing"),
                            rep.latest_filing_end
                                .clone()
                                .unwrap_or_else(|| l.t("待录入", "Pending").to_owned()),
                            INK_SECONDARY,
                        ))
                        .child(kv_line("SHA-256", sha_short.to_owned(), INK_MUTED)),
                )
        }))
}

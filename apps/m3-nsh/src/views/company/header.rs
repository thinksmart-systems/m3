use super::*;

pub(super) fn empty_company_state(store: AppStore, l: UiLang) -> View {
    let ticker = store.selected_ticker.get();
    let clean_ticker = ticker.trim().to_ascii_uppercase();
    if clean_ticker.is_empty() {
        return view().p(px(24.0)).child(
            obsidian_card()
                .p(px(24.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    text(l.t("未选择公司", "No Company Selected"))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_HERO)),
                )
                .child(
                    text(l.t(
                        "当前能力圈中暂无已选标的，请先从「全市场雷达」将公司加入能力圈，或在「能力圈总览」中选择一家标的。",
                        "No holding is selected in your Circle. Promote a company from Universe Radar or pick one in Circle Overview.",
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .line_height(px(18.0))
                    .text_color(rgb(INK_SECONDARY)),
                )
                .child(view().pt(px(4.0)).flex().flex_row().gap(px(8.0)).child(
                    action_button(
                        l.t("前往全市场雷达", "Open Universe Radar"),
                        true,
                        move || store.open_tab(WorkspaceTab::Universe),
                    ),
                )),
        );
    }

    let paths = store.paths.get_untracked();
    let cached_rep =
        m3_core::store::read_json::<MungerReport>(&paths.computed_report_path(&clean_ticker)).ok();
    let dossier = store
        .selected_dossier
        .get()
        .filter(|d| d.ticker.eq_ignore_ascii_case(&clean_ticker))
        .or_else(|| {
            m3_core::store::load_dossier(&paths, &clean_ticker)
                .ok()
                .flatten()
        });
    let uni_row = store
        .universe_selected_row
        .get()
        .filter(|r| r.ticker.eq_ignore_ascii_case(&clean_ticker));

    let name_hint = cached_rep
        .as_ref()
        .map(|r| r.name.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            dossier
                .as_ref()
                .map(|d| d.name.clone())
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| {
            uni_row
                .as_ref()
                .map(|r| r.name.clone())
                .filter(|s| !s.trim().is_empty())
        });
    let cik_hint = cached_rep.as_ref().and_then(|r| r.cik.clone()).or_else(|| {
        uni_row
            .as_ref()
            .map(|r| r.cik.clone())
            .filter(|s| !s.trim().is_empty())
    });
    let circle_hint = cached_rep
        .as_ref()
        .map(|r| r.circle.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            uni_row
                .as_ref()
                .and_then(|r| r.sic_description.clone())
                .filter(|s| !s.trim().is_empty())
        });

    let heading = match name_hint.as_deref() {
        Some(name) => format!(
            "{} · {} ({})",
            l.t("尚未加入能力圈", "Not Yet in Circle"),
            clean_ticker,
            name
        ),
        None => format!(
            "{} · {}",
            l.t("尚未加入能力圈", "Not Yet in Circle"),
            clean_ticker
        ),
    };

    let mut card = obsidian_card()
        .p(px(24.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            text(heading)
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        )
        .child(
            text(l.t(
                "该标的尚未写入你的能力圈观察池（WATCH / IN / OUT / TOO HARD）。加入 [WATCH] 后即可查看完整 5 年财务底表、K 线估值沙盒、4 视角深研与 XBRL 溯源。",
                "This ticker is not in your Circle watchlist yet. Add it to [WATCH] to unlock the full 5-year financials, K-line valuation sandbox, 4-lens deep research, and XBRL provenance.",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .line_height(px(18.0))
            .text_color(rgb(INK_SECONDARY)),
        );

    if let Some(rep) = cached_rep.as_ref() {
        let (roic, _) = fmt_pct_clean(rep.roic_5y_avg_pct, false);
        let (gm, _) = fmt_pct_clean(rep.gross_margin_5y_avg_pct, false);
        let (share_d, _) = fmt_pct_clean(rep.share_change_3y_pct, true);
        let warns = rep.warnings.len();
        let warn_col = if warns > 0 { GOLD_FG } else { EMERALD_FG };
        card = card.child(
            view()
                .p(px(12.0))
                .rounded_sm()
                .bg(rgb(BG_VIEWPORT))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(16.0))
                .child(kv_line(l.t("5Y ROIC", "5Y ROIC"), roic, INK_PRIMARY))
                .child(kv_line(
                    l.t("5Y 毛利率", "5Y Gross Margin"),
                    gm,
                    INK_PRIMARY,
                ))
                .child(kv_line(
                    l.t("3Y 股本变化", "3Y Share Δ"),
                    share_d,
                    INK_PRIMARY,
                ))
                .child(kv_line(
                    l.t("预警项", "Warnings"),
                    format!("{warns}"),
                    warn_col,
                )),
        );
    }

    if let Some(d) = dossier.as_ref()
        && !d.three_sentence_business.trim().is_empty()
    {
        card = card.child(
            view()
                .p(px(12.0))
                .rounded_sm()
                .bg(rgb(BG_VIEWPORT))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(l.t("商业模式档案摘要", "Dossier Business Summary"))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(INK_PRIMARY)),
                )
                .child(
                    text(d.three_sentence_business.trim().to_owned())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .line_height(px(18.0))
                        .text_color(rgb(INK_SECONDARY)),
                ),
        );
    }

    let promote_ticker = clean_ticker.clone();
    let promote_name = name_hint.clone();
    let promote_cik = cik_hint.clone();
    let promote_circle = circle_hint.clone();

    let ask_ticker = clean_ticker.clone();
    let ask_anchor_label = name_hint
        .as_ref()
        .map(|n| format!("{clean_ticker} · {n}"))
        .unwrap_or_else(|| clean_ticker.clone());
    let ask_seed = match l {
        UiLang::Zh => format!(
            "请结合 /mnt/m3/dossiers/{clean_ticker}.json 与 /mnt/m3/computed/{clean_ticker}.json，帮我快速评估 {clean_ticker} 的商业模式与 5 年 ROIC，值不值得加入 WATCH 观察池？"
        ),
        UiLang::En => format!(
            "Inspect /mnt/m3/dossiers/{clean_ticker}.json and /mnt/m3/computed/{clean_ticker}.json and summarize whether {clean_ticker} merits adding to WATCH."
        ),
    };

    card = card.child(
        view()
            .pt(px(4.0))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .child(action_button(
                l.t(
                    "+ WATCH · 加入观察池并查看完整研报",
                    "+ WATCH · Add & Open Full Desk",
                ),
                true,
                move || {
                    store.promote_ticker_to_watch(
                        &promote_ticker,
                        promote_name.as_deref(),
                        promote_cik.as_deref(),
                        promote_circle.as_deref(),
                    );
                },
            ))
            .child(action_button(
                l.t("问 Alan ↗", "Ask Alan ↗"),
                false,
                move || {
                    animate_shell_spring();
                    store.open_alan_with_anchor(
                        AlanScope::Company(ask_ticker.clone()),
                        &ask_anchor_label,
                        &ask_seed,
                    );
                },
            ))
            .child(action_button(
                l.t("前往全市场雷达", "Open Universe Radar"),
                false,
                move || store.open_tab(WorkspaceTab::Universe),
            )),
    );

    crate::views::operating_conditions_panel::with_conditions(store, view().p(px(24.0)).child(card))
}

pub(super) fn rich_top_bar(store: AppStore) -> View {
    view()
        .min_h(px(42.0))
        .px(px(18.0))
        .py(px(6.0))
        .bg(rgb(BG_SURFACE))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .child(dynamic(move || {
            let l = store.lang.get();
            let cur_tab = store.company_view_tab.get();
            let rep_opt = active_report(store);

            let mut left_group = view()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(icon_label_button(
                    ICON_ARROW_LEFT,
                    l.t("返回", "Back"),
                    false,
                    move || {
                        store.close_company_overlay();
                    },
                ))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(icon_button(ICON_CHEVRON_LEFT, 12.0, move || {
                            store.step_selected_company(-1);
                        }))
                        .child(icon_button(ICON_CHEVRON_RIGHT, 12.0, move || {
                            store.step_selected_company(1);
                        })),
                );

            let mut right_group = view()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0));

            if let Some(rep) = rep_opt {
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
                    (Some(p), Some(s)) if s > Decimal::ZERO => {
                        Some(((p - s) / s) * Decimal::from(100))
                    }
                    _ => val_opt.and_then(|v| v.distance_to_strike_pct),
                };
                let (dist_str, _) = fmt_pct_clean(dist_live, true);
                let (st_fg, st_bg, st_br) = if matches!(rep.bucket, Bucket::Out | Bucket::TooHard) {
                    status_colors(rep.status)
                } else if rep.bucket == Bucket::Watch
                    && dist_live.is_some_and(|d| d <= Decimal::ZERO)
                {
                    (GOLD_FG, GOLD_BG, GOLD_BORDER)
                } else if rep.bucket == Bucket::Core
                    && dist_live.is_some_and(|d| d <= Decimal::ZERO)
                {
                    (EMERALD_FG, EMERALD_BG, EMERALD_BORDER)
                } else {
                    status_colors(rep.status)
                };
                let mos_label = if matches!(rep.bucket, Bucket::Out | Bucket::TooHard) {
                    rep.status.label_for(l).to_owned()
                } else {
                    match dist_live {
                        Some(d) if d <= Decimal::ZERO && rep.bucket == Bucket::Core => {
                            format!("{} ({dist_str})", l.t("击球区", "Strike Zone"))
                        }
                        Some(d) if d <= Decimal::ZERO && rep.bucket == Bucket::Watch => {
                            format!("{} ({dist_str})", l.t("观察池折价", "Watch Discount"))
                        }
                        Some(d) if d <= Decimal::ZERO => {
                            format!("{}: {dist_str}", l.t("距参考", "vs Ref"))
                        }
                        Some(_) => format!("{}: {dist_str}", l.t("距击球", "vs Strike")),
                        None => rep.status.label_for(l).to_owned(),
                    }
                };

                left_group = left_group
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .items_baseline()
                            .gap(px(8.0))
                            .child(
                                text(rep.ticker.clone())
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_LG))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(INK_HERO)),
                            )
                            .child(
                                text(rep.name.clone())
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_SM))
                                    .text_color(rgb(INK_SECONDARY)),
                            )
                            .child(
                                text(fmt_price(cur_price, &rep.currency))
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(INK_PRIMARY))
                                    .tabular_nums(),
                            ),
                    )
                    .child(badge_pill(mos_label, st_fg, st_bg, st_br))
                    .child(v_divider())
                    .child(
                        seg_group().children(Bucket::display_order().into_iter().map(|b| {
                            let active = rep.bucket == b;
                            let (bfg, bbg, _) = bucket_colors(b);
                            let t_move = rep.ticker.clone();
                            seg_tab(
                                b.code(),
                                active,
                                active.then_some((bfg, bbg)),
                                true,
                                move || {
                                    if !active {
                                        store.request_bucket_change(&t_move, b);
                                    }
                                },
                            )
                        })),
                    );

                let ind_ticker = rep.ticker.clone();
                let ind_name = rep.name.clone();
                let ind_circle = rep.circle.clone();
                let peers_sic = store.selected_peers.with(|p| {
                    p.as_ref().and_then(|pc| {
                        if pc.target.ticker.eq_ignore_ascii_case(&ind_ticker) {
                            Some((pc.target.sic, pc.target.sic_description.clone()))
                        } else {
                            None
                        }
                    })
                });
                right_group = right_group.child(action_button(
                    l.t("研究所属行业", "Research Industry"),
                    false,
                    move || {
                        let (sic, sic_desc) = match &peers_sic {
                            Some((s, d)) => (*s, d.clone()),
                            None => (
                                parse_sic_from_circle(&ind_circle),
                                (!ind_circle.trim().is_empty()).then(|| ind_circle.clone()),
                            ),
                        };
                        store.open_or_create_industry_for_company(
                            &ind_ticker,
                            &ind_name,
                            sic,
                            sic_desc.as_deref(),
                        );
                    },
                ));

                let company_basis = nsh_ui_sdk::use_part::<nsh_ui_sdk::SwitchParts>(
                    crate::agent_bridge::ids::COMPANY_BASIS,
                );
                let basis_ttm = company_basis.clone();
                let basis_fy = company_basis;
                right_group = right_group.child(
                    seg_group()
                        .child(seg_tab(
                            "TTM",
                            use_ttm,
                            Some((EMERALD_FG, EMERALD_BG)),
                            true,
                            move || {
                                if let Some(ref b) = basis_ttm {
                                    let _ = b.set_checked(true);
                                } else if !store.use_ttm_basis.get_untracked() {
                                    store.toggle_basis();
                                }
                            },
                        ))
                        .child(seg_tab(
                            "FY",
                            !use_ttm,
                            Some((SKY_FG, SKY_BG)),
                            true,
                            move || {
                                if let Some(ref b) = basis_fy {
                                    let _ = b.set_checked(false);
                                } else if store.use_ttm_basis.get_untracked() {
                                    store.toggle_basis();
                                }
                            },
                        )),
                );
            }

            let company_tabs = nsh_ui_sdk::use_part::<nsh_ui_sdk::TabsParts>(
                crate::agent_bridge::ids::COMPANY_TABS,
            );
            let memo_label = l.t("1 财报与活研报", "1 Financials & Memo");
            let xbrl_label = l.t("2 XBRL 底表", "2 XBRL Ledger");
            let tab_group = if let Some(ref ct) = company_tabs {
                ct.bind_list(seg_group())
                    .child(ct.bind_trigger(
                        seg_tab_view(
                            memo_label,
                            cur_tab != CompanyViewTab::XbrlInspector,
                            None,
                            false,
                        ),
                        nsh_ui_sdk::AgentChoice::to_wire(&CompanyViewTab::FinancialsMemo),
                        memo_label,
                    ))
                    .child(ct.bind_trigger(
                        seg_tab_view(
                            xbrl_label,
                            cur_tab == CompanyViewTab::XbrlInspector,
                            None,
                            false,
                        ),
                        nsh_ui_sdk::AgentChoice::to_wire(&CompanyViewTab::XbrlInspector),
                        xbrl_label,
                    ))
            } else {
                seg_group()
                    .child(seg_tab(
                        memo_label,
                        cur_tab != CompanyViewTab::XbrlInspector,
                        None,
                        false,
                        move || store.company_view_tab.set(CompanyViewTab::FinancialsMemo),
                    ))
                    .child(seg_tab(
                        xbrl_label,
                        cur_tab == CompanyViewTab::XbrlInspector,
                        None,
                        false,
                        move || store.company_view_tab.set(CompanyViewTab::XbrlInspector),
                    ))
            };
            right_group = right_group.child(tab_group);

            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(12.0))
                .child(left_group)
                .child(right_group)
        }))
}

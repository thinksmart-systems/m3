use super::*;

pub(super) fn kline_and_sandbox_card(
    store: AppStore,
    rep: &MungerReport,
    row_opt: Option<&AnnualMetricRow>,
    val_opt: Option<&ValuationSnapshot>,
    mult_text: Signal<String>,
    ret_text: Signal<String>,
    gro_text: Signal<String>,
) -> View {
    let l = store.lang.get();
    let cur_price = rep.price.as_ref().map(|p| p.price);
    let oe_per_share = val_opt.and_then(|v| v.owner_earnings_per_share);
    let saved_mult = rep.assumptions.multiple_low;
    let saved_ret = rep.assumptions.target_return_pct;
    let saved_gro = rep.assumptions.expected_growth_pct;
    let currency = rep.currency.clone();
    let currency_hdr = currency.clone();
    let fallback_strike = val_opt.and_then(|v| v.strike_price);

    let active_bars = move || {
        let tf = store.chart_timeframe.get();
        match tf {
            ChartTimeframe::FiveYearWeekly => store
                .selected_history_wk
                .with(|h| h.as_ref().map(|x| x.bars.clone()).unwrap_or_default()),
            ChartTimeframe::ThreeYearWeekly => store.selected_history_wk.with(|h| {
                h.as_ref()
                    .map(|x| {
                        let keep = 156usize.min(x.bars.len());
                        x.bars[x.bars.len() - keep..].to_vec()
                    })
                    .unwrap_or_default()
            }),
            ChartTimeframe::OneYearDaily => store
                .selected_history_1d
                .with(|h| h.as_ref().map(|x| x.bars.clone()).unwrap_or_default()),
        }
    };

    let mut card = obsidian_card()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        // K-line Header + Timeframe switcher (reactive so switching TF never rebuilds parent)
        .child(dynamic(move || {
            let cur_l = store.lang.get();
            let tf = store.chart_timeframe.get();
            let bars = active_bars();
            let ohlc_readout = match bars.last() {
                Some(b) => {
                    let pfx = currency_prefix(&currency_hdr);
                    format!(
                        "O {pfx}{:.2}   H {pfx}{:.2}   L {pfx}{:.2}   C {pfx}{:.2}",
                        b.open, b.high, b.low, b.close
                    )
                }
                None => cur_l
                    .t("暂无本地 K 线缓存", "No local K-line cache")
                    .to_owned(),
            };
            let peak_high = bars
                .iter()
                .map(|b| b.high)
                .fold(Decimal::ZERO, Decimal::max);
            let drawdown_pct = match (bars.last(), peak_high) {
                (Some(b), pk) if pk > Decimal::ZERO => {
                    Some(((b.close - pk) / pk) * Decimal::from(100))
                }
                _ => None,
            };
            let (dd_str, _) = fmt_pct_clean(drawdown_pct, true);
            let date_range = match (bars.first(), bars.last()) {
                (Some(f), Some(last)) => format!(
                    "{} → {} ({})",
                    civil_ym_from_ms(f.ts_ms),
                    civil_ym_from_ms(last.ts_ms),
                    bars.len()
                ),
                _ => String::new(),
            };

            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(12.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(12.0))
                        .child(
                            seg_group().children(
                                [
                                    ChartTimeframe::FiveYearWeekly,
                                    ChartTimeframe::ThreeYearWeekly,
                                    ChartTimeframe::OneYearDaily,
                                ]
                                .into_iter()
                                .map(|item_tf| {
                                    seg_tab(
                                        item_tf.label_for(cur_l),
                                        tf == item_tf,
                                        None,
                                        true,
                                        move || store.chart_timeframe.set(item_tf),
                                    )
                                }),
                            ),
                        )
                        .child(
                            text(ohlc_readout)
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_SECONDARY)),
                        ),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(if date_range.is_empty() {
                            view()
                        } else {
                            view().child(
                                text(date_range)
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED)),
                            )
                        })
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_baseline()
                                .gap(px(4.0))
                                .child(
                                    text(cur_l.t("高点回撤", "Drawdown"))
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_MUTED)),
                                )
                                .child(
                                    text(dd_str)
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_SECONDARY)),
                                ),
                        ),
                )
        }))
        // Interactive K-Line & Intrinsic Value Canvas
        .child(chart_placeholder(store));

    // Charlie Sandbox Interactive Valuation Card (inputs mounted outside dynamic!)
    if row_opt.is_some() {
        let cur_for_preview = currency.clone();
        card = card.child(
            view()
                .pt(px(12.0))
                .border_t_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_col()
                .gap(px(12.0))
                // Controls row: Steppers + Native IME-safe numeric inputs
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .flex_wrap()
                                .gap(px(12.0))
                                .child(
                                    view()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(stepper_inline(
                                            l.t("倍数", "Mult"),
                                            move || {
                                                format!(
                                                    "{}x",
                                                    store.sandbox_multiple.get().normalize()
                                                )
                                            },
                                            move || {
                                                store.sandbox_multiple.update(|m| {
                                                    if *m > Decimal::from(5) {
                                                        *m -= Decimal::ONE;
                                                    }
                                                });
                                            },
                                            move || {
                                                store.sandbox_multiple.update(|m| {
                                                    if *m < Decimal::from(45) {
                                                        *m += Decimal::ONE;
                                                    }
                                                });
                                            },
                                        ))
                                        .child(
                                            styled_input(
                                                move || mult_text.get(),
                                                move || "18".to_owned(),
                                                true,
                                            )
                                            .w(px(52.0))
                                            .py(px(3.0))
                                            .on_change(move |val: &str| {
                                                mult_text.set(val.to_owned());
                                                if let Ok(d) = val.trim().parse::<Decimal>()
                                                    && d >= Decimal::from(1)
                                                    && d <= Decimal::from(100)
                                                {
                                                    store.sandbox_multiple.set(d);
                                                }
                                            }),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(stepper_inline(
                                            l.t("目标", "Target"),
                                            move || {
                                                format!(
                                                    "{}%",
                                                    store.sandbox_target_return.get().normalize()
                                                )
                                            },
                                            move || {
                                                store.sandbox_target_return.update(|r| {
                                                    if *r > Decimal::from(5) {
                                                        *r -= Decimal::ONE;
                                                    }
                                                });
                                            },
                                            move || {
                                                store.sandbox_target_return.update(|r| {
                                                    if *r < Decimal::from(25) {
                                                        *r += Decimal::ONE;
                                                    }
                                                });
                                            },
                                        ))
                                        .child(
                                            styled_input(
                                                move || ret_text.get(),
                                                move || "10".to_owned(),
                                                true,
                                            )
                                            .w(px(52.0))
                                            .py(px(3.0))
                                            .on_change(move |val: &str| {
                                                ret_text.set(val.to_owned());
                                                if let Ok(d) = val.trim().parse::<Decimal>()
                                                    && d >= Decimal::from(1)
                                                    && d <= Decimal::from(50)
                                                {
                                                    store.sandbox_target_return.set(d);
                                                }
                                            }),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(stepper_inline(
                                            l.t("增速", "Growth"),
                                            move || {
                                                format!(
                                                    "{}%",
                                                    store.sandbox_expected_growth.get().normalize()
                                                )
                                            },
                                            move || {
                                                store.sandbox_expected_growth.update(|g| {
                                                    if *g > Decimal::from(-10) {
                                                        *g -= Decimal::ONE;
                                                    }
                                                });
                                            },
                                            move || {
                                                store.sandbox_expected_growth.update(|g| {
                                                    if *g < Decimal::from(25) {
                                                        *g += Decimal::ONE;
                                                    }
                                                });
                                            },
                                        ))
                                        .child(
                                            styled_input(
                                                move || gro_text.get(),
                                                move || "8".to_owned(),
                                                true,
                                            )
                                            .w(px(52.0))
                                            .py(px(3.0))
                                            .on_change(move |val: &str| {
                                                gro_text.set(val.to_owned());
                                                if let Ok(d) = val.trim().parse::<Decimal>()
                                                    && d >= Decimal::from(-50)
                                                    && d <= Decimal::from(60)
                                                {
                                                    store.sandbox_expected_growth.set(d);
                                                }
                                            }),
                                        ),
                                ),
                        )
                        // Live recalculated preview + Save/Reset buttons
                        .child(dynamic(move || {
                            let cur_l = store.lang.get();
                            let mult = store.sandbox_multiple.get();
                            let ret = store.sandbox_target_return.get();
                            let gro = store.sandbox_expected_growth.get();
                            let sb = calculator::evaluate_sandbox(
                                oe_per_share,
                                cur_price,
                                mult,
                                ret,
                                gro,
                            );
                            let live_strike = sb.fair_value.or(fallback_strike);
                            let live_high = oe_per_share
                                .filter(|v| *v > Decimal::ZERO)
                                .map(|v| v * (mult + Decimal::from(4)));
                            let dirty = mult != saved_mult || ret != saved_ret || gro != saved_gro;
                            let (imp_s, _) = fmt_pct_clean(sb.implied_growth_for_target_pct, true);
                            let (exp_s, _) = fmt_pct_clean(sb.expected_total_return_pct, false);
                            let (dist_s, _) = fmt_pct_clean(sb.distance_to_strike_pct, true);

                            let band_txt = match (live_strike, live_high) {
                                (Some(lo), Some(hi)) => format!(
                                    "{} – {}",
                                    fmt_price(Some(lo), &cur_for_preview),
                                    fmt_price(Some(hi), &cur_for_preview)
                                ),
                                (Some(lo), None) => fmt_price(Some(lo), &cur_for_preview),
                                _ => "—".to_owned(),
                            };

                            let mut row = view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .flex_wrap()
                                .gap(px(12.0))
                                .child(
                                    view()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(px(4.0))
                                        .child(
                                            text(cur_l.t("击球价", "Strike"))
                                                .font_family(FONT_UI)
                                                .text_size(px(TEXT_XS))
                                                .text_color(rgb(INK_MUTED)),
                                        )
                                        .child(
                                            text(fmt_price(live_strike, &cur_for_preview))
                                                .font_family(FONT_MONO_NUM)
                                                .text_size(px(TEXT_XS))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(EMERALD_FG)),
                                        )
                                        .child(
                                            text(format!("({dist_s})"))
                                                .font_family(FONT_MONO_NUM)
                                                .text_size(px(TEXT_2XS))
                                                .text_color(rgb(INK_MUTED)),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(px(4.0))
                                        .child(
                                            text(cur_l.t("合理区间", "Fair Band"))
                                                .font_family(FONT_UI)
                                                .text_size(px(TEXT_XS))
                                                .text_color(rgb(INK_MUTED)),
                                        )
                                        .child(
                                            text(band_txt)
                                                .font_family(FONT_MONO_NUM)
                                                .text_size(px(TEXT_XS))
                                                .text_color(rgb(INK_PRIMARY)),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(px(4.0))
                                        .child(
                                            text(cur_l.t("隐含增速", "Implied g"))
                                                .font_family(FONT_UI)
                                                .text_size(px(TEXT_XS))
                                                .text_color(rgb(INK_MUTED)),
                                        )
                                        .child(
                                            text(imp_s)
                                                .font_family(FONT_MONO_NUM)
                                                .text_size(px(TEXT_XS))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(GOLD_FG)),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex()
                                        .flex_row()
                                        .items_baseline()
                                        .gap(px(4.0))
                                        .child(
                                            text(cur_l.t("预期年化", "Exp IRR"))
                                                .font_family(FONT_UI)
                                                .text_size(px(TEXT_XS))
                                                .text_color(rgb(INK_MUTED)),
                                        )
                                        .child(
                                            text(exp_s)
                                                .font_family(FONT_MONO_NUM)
                                                .text_size(px(TEXT_XS))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(INK_HERO)),
                                        ),
                                );

                            if dirty {
                                row = row.child(action_button(
                                    cur_l.t("重置", "Reset"),
                                    false,
                                    move || store.reset_sandbox_to_saved(),
                                ));
                            }
                            row.child(action_button(
                                if dirty {
                                    cur_l.t("保存沙盒", "Save Sandbox")
                                } else {
                                    cur_l.t("已保存", "Saved")
                                },
                                dirty,
                                move || store.save_sandbox_assumptions(),
                            ))
                        })),
                ),
        );
    }

    card
}

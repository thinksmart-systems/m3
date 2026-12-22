use super::similar::render_universe_no_matches;
use super::*;

// ── Virtualized 6,000-Row Screener Table ─────────────────────────────────────

pub(super) fn render_universe_table_card(store: AppStore) -> View {
    let quality_sorted = move || {
        store
            .universe_state
            .with(|s| s.sort_by == UniverseSortBy::QualityScore)
    };

    obsidian_card()
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            view()
                .flex_shrink_0()
                .px(px(12.0))
                .py(px(7.0))
                .bg(rgb(BG_WELL))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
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
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .child(
                            text(move || {
                                let l = store.lang.get();
                                let n = store.universe_rows.with(|r| r.len());
                                match l {
                                    UiLang::Zh => format!("全市场筛选榜单 ({n} 家)"),
                                    UiLang::En => format!("Screened Universe ({n} companies)"),
                                }
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                        ),
                )
                .child(
                    view()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_xs()
                        .cursor_pointer()
                        .border_1()
                        .bg(move || {
                            if quality_sorted() {
                                rgba(SKY_BG)
                            } else {
                                rgb(BG_SURFACE)
                            }
                        })
                        .border_color(move || {
                            if quality_sorted() {
                                rgba(SKY_BORDER)
                            } else {
                                rgb(BORDER_SUBTLE)
                            }
                        })
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .on_press(move || store.toggle_universe_sort(UniverseSortBy::QualityScore))
                        .child(
                            text(move || {
                                let l = store.lang.get();
                                let arrow = store.universe_state.with(|s| {
                                    if s.sort_by == UniverseSortBy::QualityScore {
                                        if s.sort_asc { " ↑" } else { " ↓" }
                                    } else {
                                        ""
                                    }
                                });
                                match l {
                                    UiLang::Zh => format!("按质量分{arrow}"),
                                    UiLang::En => format!("By Quality{arrow}"),
                                }
                            })
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(move || {
                                rgb(if quality_sorted() { SKY_FG } else { INK_MUTED })
                            }),
                        ),
                ),
        )
        .child(render_universe_table_header(store))
        .child(
            list(
                move || store.universe_rows.with(|r| r.len()),
                move |pos: Position| render_universe_virtual_row(store, pos),
            )
            .flex_1()
            .min_h(px(0.0))
            .scrollbar(true)
            .estimated_item_size(px(TABLE_ROW_HEIGHT))
            .keys(move || {
                store
                    .universe_rows
                    .with(|r| r.iter().map(|x| x.cik.clone()).collect::<Vec<_>>())
            })
            .empty(render_universe_no_matches(store)),
        )
}

fn render_universe_table_header(store: AppStore) -> View {
    let cols: &[(&str, &str, f32, bool, Option<UniverseSortBy>)] = &[
        (
            "标的 / 能力圈 · SIC",
            "Ticker / Circle · SIC",
            0.0,
            false,
            Some(UniverseSortBy::Ticker),
        ),
        (
            "5Y ROIC",
            "5Y ROIC",
            COL_ROIC_W,
            true,
            Some(UniverseSortBy::Roic5yAvg),
        ),
        (
            "FCF%",
            "FCF Yield",
            COL_FCF_W,
            true,
            Some(UniverseSortBy::StrictFcfYield),
        ),
        (
            "3Y 股本Δ",
            "3Y Shrs Δ",
            COL_SHRS_W,
            true,
            Some(UniverseSortBy::ShareChange3y),
        ),
        (
            "SBC/OCF",
            "SBC/OCF",
            COL_SBC_W,
            true,
            Some(UniverseSortBy::SbcToOcf),
        ),
        ("净债/OE", "ND/OE", COL_NDOE_W, true, None),
        (
            "现价",
            "Price",
            COL_PRICE_W,
            true,
            Some(UniverseSortBy::LatestPrice),
        ),
        (
            "参考/击球",
            "Ref / Strike",
            COL_STRIKE_W,
            true,
            Some(UniverseSortBy::StrikePrice),
        ),
        (
            "距参考",
            "vs Ref",
            COL_GAP_W,
            true,
            Some(UniverseSortBy::DistanceToStrike),
        ),
        (
            "预警",
            "Warn",
            COL_WARN_W,
            true,
            Some(UniverseSortBy::WarningsCount),
        ),
    ];

    view()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .px(px(12.0))
        .py(px(6.0))
        .bg(rgb(BG_ROW_ALT))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .children(cols.iter().map(|(zh, en, width, right, sort_opt)| {
            let zh = *zh;
            let en = *en;
            let width = *width;
            let right = *right;
            let sort_opt = *sort_opt;

            let mut cell = view()
                .px(px(4.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.0));
            if right {
                cell = cell.justify_end();
            }
            if width > 0.0 {
                cell = cell.w(px(width)).flex_shrink_0();
            } else {
                cell = cell.flex_1().min_w(px(130.0));
            }
            if let Some(col) = sort_opt {
                cell = cell
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .on_press(move || store.toggle_universe_sort(col));
            }

            let is_sorted =
                move || sort_opt.is_some_and(|col| store.universe_state.with(|s| s.sort_by == col));

            cell.child(
                text(move || {
                    let base = store.lang.get().t(zh, en);
                    if let Some(col) = sort_opt {
                        let arrow = store.universe_state.with(|s| {
                            if s.sort_by == col {
                                if s.sort_asc { " ↑" } else { " ↓" }
                            } else {
                                ""
                            }
                        });
                        format!("{base}{arrow}")
                    } else {
                        base.to_owned()
                    }
                })
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || rgb(if is_sorted() { INK_PRIMARY } else { INK_MUTED }))
                .truncate()
                .number_of_lines(1),
            )
        }))
}

/// Renders one virtualized table cell.
/// IMPORTANT: Every dynamic closure reads `pos.index()` at evaluation time so recycled cells
/// never display stale captured row state.
fn render_universe_virtual_row(store: AppStore, pos: Position) -> View {
    view()
        .h(px(TABLE_ROW_HEIGHT))
        .px(px(12.0))
        .flex()
        .flex_row()
        .items_center()
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .cursor_pointer()
        .bg(move || {
            let idx = pos.index();
            let sel = store.universe_selected_cik.get();
            let is_selected = store.universe_rows.with(|r| {
                r.get(idx)
                    .is_some_and(|x| sel.as_deref() == Some(x.cik.as_str()))
            });
            if is_selected {
                rgb(BG_SELECTED_ROW)
            } else if idx.is_multiple_of(2) {
                rgb(BG_VIEWPORT)
            } else {
                rgb(BG_ROW_ALT)
            }
        })
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .active(|s| s.bg(rgb(BG_ACTIVE)))
        .on_press(move || {
            let idx = pos.index();
            if let Some(row) = store.universe_rows.with_untracked(|r| r.get(idx).cloned()) {
                store.select_universe_row(&row);
            }
        })
        // Col 1: Ticker, Issuer Name, Circle / Strike / FIN / SIC badges, Exchange · SIC subline
        .child(
            view()
                .flex_1()
                .min_w(px(130.0))
                .px(px(4.0))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(2.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .min_w(px(0.0))
                        .child(
                            text(move || {
                                let idx = pos.index();
                                store.universe_rows.with(|r| {
                                    r.get(idx).map(|x| x.ticker.clone()).unwrap_or_default()
                                })
                            })
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(INK_HERO))
                            .number_of_lines(1),
                        )
                        .child(
                            view().flex_1().min_w(px(0.0)).child(
                                text(move || {
                                    let idx = pos.index();
                                    store.universe_rows.with(|r| {
                                        r.get(idx).map(|x| x.name.clone()).unwrap_or_default()
                                    })
                                })
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .text_color(rgb(INK_PRIMARY))
                                .truncate()
                                .number_of_lines(1),
                            ),
                        )
                        .child(when(
                            move || row_live_bucket_at(store, pos.index()).is_some(),
                            move || {
                                view()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded_xs()
                                    .border_1()
                                    .bg(move || {
                                        let (_, bg, _) = row_live_bucket_at(store, pos.index())
                                            .map(bucket_colors)
                                            .unwrap_or((SLATE_FG, SLATE_BG, SLATE_BORDER));
                                        rgba(bg)
                                    })
                                    .border_color(move || {
                                        let (_, _, br) = row_live_bucket_at(store, pos.index())
                                            .map(bucket_colors)
                                            .unwrap_or((SLATE_FG, SLATE_BG, SLATE_BORDER));
                                        rgba(br)
                                    })
                                    .child(
                                        text(move || {
                                            row_live_bucket_at(store, pos.index())
                                                .map(|b| b.code().to_owned())
                                                .unwrap_or_default()
                                        })
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_2XS))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || {
                                            let (fg, _, _) = row_live_bucket_at(store, pos.index())
                                                .map(bucket_colors)
                                                .unwrap_or((SLATE_FG, SLATE_BG, SLATE_BORDER));
                                            rgb(fg)
                                        })
                                        .number_of_lines(1),
                                    )
                            },
                        ))
                        .child(when(
                            move || row_strike_badge_at(store, pos.index()).is_some(),
                            move || {
                                view()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded_xs()
                                    .border_1()
                                    .bg(move || match row_strike_badge_at(store, pos.index()) {
                                        Some(StrikeBadgeKind::CircleStrike) => rgba(EMERALD_BG),
                                        Some(StrikeBadgeKind::WatchDiscount) => rgba(GOLD_BG),
                                        _ => rgba(SLATE_BG),
                                    })
                                    .border_color(move || {
                                        match row_strike_badge_at(store, pos.index()) {
                                            Some(StrikeBadgeKind::CircleStrike) => {
                                                rgba(EMERALD_BORDER)
                                            }
                                            Some(StrikeBadgeKind::WatchDiscount) => {
                                                rgba(GOLD_BORDER)
                                            }
                                            _ => rgba(SLATE_BORDER),
                                        }
                                    })
                                    .child(
                                        text(move || {
                                            let l = store.lang.get();
                                            match row_strike_badge_at(store, pos.index()) {
                                                Some(StrikeBadgeKind::CircleStrike) => {
                                                    l.t("击球区", "Strike").to_owned()
                                                }
                                                Some(StrikeBadgeKind::WatchDiscount) => {
                                                    l.t("观察池折价", "Watch Disc.").to_owned()
                                                }
                                                Some(StrikeBadgeKind::NonCircleDiscount) => {
                                                    l.t("≤18x 折价", "≤18x Ref").to_owned()
                                                }
                                                None => String::new(),
                                            }
                                        })
                                        .font_family(FONT_MONO_TERM)
                                        .text_size(px(TEXT_2XS))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || {
                                            rgb(match row_strike_badge_at(store, pos.index()) {
                                                Some(StrikeBadgeKind::CircleStrike) => EMERALD_FG,
                                                Some(StrikeBadgeKind::WatchDiscount) => GOLD_FG,
                                                _ => SLATE_FG,
                                            })
                                        })
                                        .number_of_lines(1),
                                    )
                            },
                        ))
                        .child(when(
                            move || {
                                let idx = pos.index();
                                store
                                    .universe_rows
                                    .with(|r| r.get(idx).is_some_and(|x| x.is_financial))
                            },
                            move || badge_pill("FIN", ORANGE_FG, ORANGE_BG, ORANGE_BORDER),
                        ))
                        .child(when(
                            move || {
                                let idx = pos.index();
                                store
                                    .universe_rows
                                    .with(|r| r.get(idx).is_some_and(|x| x.sic.is_none()))
                            },
                            move || {
                                badge_pill(
                                    move || store.lang.get().t("未分类", "Unclassified").to_owned(),
                                    SLATE_FG,
                                    SLATE_BG,
                                    SLATE_BORDER,
                                )
                            },
                        )),
                )
                .child(
                    text(move || {
                        let idx = pos.index();
                        let l = store.lang.get();
                        store.universe_rows.with(|r| {
                            r.get(idx)
                                .map(|x| format_sic_line(x, l))
                                .unwrap_or_default()
                        })
                    })
                    .font_family(FONT_MONO_TERM)
                    .text_size(px(TEXT_2XS))
                    .text_color(rgb(INK_MUTED))
                    .truncate()
                    .number_of_lines(1),
                ),
        )
        // Col 2: 5Y ROIC
        .child(virtual_num_cell(
            COL_ROIC_W,
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    r.get(idx)
                        .map(|x| fmt_pct_clean(x.roic_5y_avg_pct, false).0)
                        .unwrap_or_default()
                })
            },
            move || {
                let idx = pos.index();
                store
                    .universe_rows
                    .with(|r| match r.get(idx).and_then(|x| x.roic_5y_avg_pct) {
                        Some(v) if v >= Decimal::from(20) => EMERALD_FG,
                        Some(v) if v >= Decimal::from(15) => INK_PRIMARY,
                        Some(_) => GOLD_FG,
                        None => INK_MUTED,
                    })
            },
        ))
        // Col 3: Strict FCF Yield
        .child(virtual_num_cell(
            COL_FCF_W,
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    r.get(idx)
                        .map(|x| fmt_pct_clean(x.strict_fcf_yield_pct, false).0)
                        .unwrap_or_default()
                })
            },
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    let val = r.get(idx).and_then(|x| x.strict_fcf_yield_pct);
                    let (_, pol) = fmt_pct_clean(val, false);
                    match val {
                        Some(_) if pol < 0 => CORAL_FG,
                        Some(v) if v >= Decimal::from(5) => EMERALD_FG,
                        Some(_) => INK_PRIMARY,
                        None => INK_MUTED,
                    }
                })
            },
        ))
        // Col 4: 3Y Share Change
        .child(virtual_num_cell(
            COL_SHRS_W,
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    r.get(idx)
                        .map(|x| fmt_pct_clean(x.share_change_3y_pct, true).0)
                        .unwrap_or_default()
                })
            },
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    let val = r.get(idx).and_then(|x| x.share_change_3y_pct);
                    let (_, pol) = fmt_pct_clean(val, true);
                    share_delta_color(val, pol)
                })
            },
        ))
        // Col 5: SBC / OCF
        .child(virtual_num_cell(
            COL_SBC_W,
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    r.get(idx)
                        .map(|x| fmt_pct_clean(x.sbc_to_ocf_pct, false).0)
                        .unwrap_or_default()
                })
            },
            move || {
                let idx = pos.index();
                store
                    .universe_rows
                    .with(|r| match r.get(idx).and_then(|x| x.sbc_to_ocf_pct) {
                        Some(v) if v > Decimal::from(25) => GOLD_FG,
                        Some(v) if v <= Decimal::from(10) => EMERALD_FG,
                        Some(_) => INK_SECONDARY,
                        None => INK_MUTED,
                    })
            },
        ))
        // Col 6: Leverage (Net Debt / Strict OE)
        .child(virtual_num_cell(
            COL_NDOE_W,
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    r.get(idx)
                        .and_then(|x| x.net_debt_to_oe)
                        .map(|v| format!("{v:.2}x"))
                        .unwrap_or_else(|| "—".to_owned())
                })
            },
            move || {
                let idx = pos.index();
                store
                    .universe_rows
                    .with(|r| match r.get(idx).and_then(|x| x.net_debt_to_oe) {
                        Some(v) if v <= Decimal::ZERO => EMERALD_FG,
                        Some(v) if v > Decimal::from(3) => GOLD_FG,
                        Some(_) => INK_SECONDARY,
                        None => INK_MUTED,
                    })
            },
        ))
        // Col 7: Price
        .child(virtual_num_cell(
            COL_PRICE_W,
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    r.get(idx)
                        .map(|x| fmt_price(x.latest_price, "USD"))
                        .unwrap_or_default()
                })
            },
            move || {
                let idx = pos.index();
                let has = store
                    .universe_rows
                    .with(|r| r.get(idx).is_some_and(|x| x.latest_price.is_some()));
                if has { INK_HERO } else { INK_MUTED }
            },
        ))
        // Col 8: Strike
        .child(virtual_num_cell(
            COL_STRIKE_W,
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    r.get(idx)
                        .map(|x| fmt_price(x.strike_price, "USD"))
                        .unwrap_or_default()
                })
            },
            move || {
                let idx = pos.index();
                let has = store
                    .universe_rows
                    .with(|r| r.get(idx).is_some_and(|x| x.strike_price.is_some()));
                if has { INK_SECONDARY } else { INK_MUTED }
            },
        ))
        // Col 9: Strike % / Gap (Circle-gated)
        .child(virtual_num_cell(
            COL_GAP_W,
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    r.get(idx)
                        .map(|x| fmt_pct_clean(x.distance_to_strike_pct, true).0)
                        .unwrap_or_default()
                })
            },
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    store.universe_strike_zone_ciks.with(|ciks| {
                        r.get(idx)
                            .map(|row| {
                                let live_bkt = live_watchlist_bucket(store, row);
                                universe_distance_color(row, live_bkt, ciks)
                            })
                            .unwrap_or(INK_MUTED)
                    })
                })
            },
        ))
        // Col 10: Warnings Count
        .child(virtual_num_cell(
            COL_WARN_W,
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    r.get(idx)
                        .map(|x| {
                            if x.warnings_count == 0 {
                                "0".to_owned()
                            } else {
                                format!("{}", x.warnings_count)
                            }
                        })
                        .unwrap_or_default()
                })
            },
            move || {
                let idx = pos.index();
                store.universe_rows.with(|r| {
                    let Some(row) = r.get(idx) else {
                        return INK_MUTED;
                    };
                    if row.warnings_count > 0 {
                        let has_red = row
                            .parsed_warnings()
                            .iter()
                            .any(|w| w.severity == WarningSeverity::Red);
                        if has_red { CORAL_FG } else { GOLD_FG }
                    } else {
                        INK_MUTED
                    }
                })
            },
        ))
}

fn virtual_num_cell(
    width: f32,
    content: impl Fn() -> String + 'static,
    color: impl Fn() -> u32 + 'static,
) -> View {
    view()
        .w(px(width))
        .flex_shrink_0()
        .px(px(4.0))
        .flex()
        .flex_row()
        .justify_end()
        .child(
            text(content)
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_XS))
                .text_color(move || rgb(color()))
                .tabular_nums()
                .truncate()
                .number_of_lines(1),
        )
}

fn row_live_bucket_at(store: AppStore, idx: usize) -> Option<Bucket> {
    store.universe_rows.with(|rows| {
        let row = rows.get(idx)?;
        live_watchlist_bucket(store, row)
    })
}

fn row_strike_badge_at(store: AppStore, idx: usize) -> Option<StrikeBadgeKind> {
    store.universe_rows.with(|rows| {
        let row = rows.get(idx)?;
        let dist = row.distance_to_strike_pct?;
        if dist > Decimal::ZERO {
            return None;
        }
        let live_bkt = live_watchlist_bucket(store, row);
        match live_bkt {
            Some(Bucket::Core) => {
                let in_circle_strike = store
                    .universe_strike_zone_ciks
                    .with(|ciks| row.in_price_pool && ciks.contains(&row.cik));
                in_circle_strike.then_some(StrikeBadgeKind::CircleStrike)
            }
            Some(Bucket::Watch) => Some(StrikeBadgeKind::WatchDiscount),
            Some(Bucket::Out | Bucket::TooHard) => None,
            None => Some(StrikeBadgeKind::NonCircleDiscount),
        }
    })
}

pub(super) fn live_watchlist_bucket(store: AppStore, row: &UniverseRow) -> Option<Bucket> {
    store
        .reports
        .with(|reps| {
            reps.iter()
                .find(|r| r.ticker.eq_ignore_ascii_case(&row.ticker))
                .map(|r| r.bucket)
        })
        .or_else(|| {
            row.in_watchlist
                .then_some(row.bucket_opt.unwrap_or(Bucket::Watch))
        })
}

pub(super) fn universe_distance_color(
    row: &UniverseRow,
    live_bkt: Option<Bucket>,
    strike_zone_ciks: &HashSet<String>,
) -> u32 {
    match row.distance_to_strike_pct {
        Some(d)
            if d <= Decimal::ZERO
                && live_bkt == Some(Bucket::Core)
                && row.in_price_pool
                && strike_zone_ciks.contains(&row.cik) =>
        {
            EMERALD_FG
        }
        Some(d) if d <= Decimal::ZERO && live_bkt == Some(Bucket::Watch) => GOLD_FG,
        Some(d) if d <= Decimal::ZERO => INK_SECONDARY,
        Some(d)
            if d <= Decimal::from(15) && matches!(live_bkt, Some(Bucket::Core | Bucket::Watch)) =>
        {
            GOLD_FG
        }
        Some(_) => INK_SECONDARY,
        None => INK_MUTED,
    }
}

pub(super) fn format_sic_line(row: &UniverseRow, lang: UiLang) -> String {
    match (
        row.sic,
        row.sic_description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        (Some(sic), Some(desc)) => format!("{} · SIC {sic} ({desc})", row.exchange),
        (Some(sic), None) => format!("{} · SIC {sic}", row.exchange),
        (None, Some(desc)) => format!(
            "{} · {desc} ({})",
            row.exchange,
            lang.t("未分类SIC", "Unclassified SIC")
        ),
        (None, None) => format!(
            "{} · {}",
            row.exchange,
            lang.t("未分类SIC", "Unclassified SIC")
        ),
    }
}

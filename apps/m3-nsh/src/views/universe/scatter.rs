use super::*;

// ── Compact ROIC × Strict FCF Yield Scatter Slot (Wave 4 Interactive Canvas) ─

fn percentile_sorted(sorted: &[f64], frac: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let idx = ((sorted.len() - 1) as f64 * frac.clamp(0.0, 1.0)).round() as usize;
    sorted.get(idx).copied()
}

/// Computes normalized 2D scatter coordinates for priced rows with valid 5Y ROIC and FCF yield.
/// Threshold reference lines mark `15% ROIC` and `4% FCF Yield`.
pub fn build_scatter_model(
    rows: &[UniverseRow],
    strike_zone_ciks: &HashSet<String>,
    live_buckets: &HashMap<String, Bucket>,
    selected_cik: Option<&str>,
) -> Option<ScatterPlotModel> {
    struct RawPt<'a> {
        row: &'a UniverseRow,
        roic: f64,
        fcf: f64,
    }

    let mut raw: Vec<RawPt<'_>> = Vec::new();
    for row in rows {
        if let (Some(roic_d), Some(fcf_d)) = (row.roic_5y_avg_pct, row.strict_fcf_yield_pct)
            && let (Some(roic), Some(fcf)) = (dec_to_f64(roic_d), dec_to_f64(fcf_d))
        {
            raw.push(RawPt { row, roic, fcf });
        }
    }
    if raw.is_empty() {
        return None;
    }

    let mut xs: Vec<f64> = raw.iter().map(|p| p.roic).collect();
    let mut ys: Vec<f64> = raw.iter().map(|p| p.fcf).collect();
    xs.sort_by(|a, b| a.total_cmp(b));
    ys.sort_by(|a, b| a.total_cmp(b));

    let x_min = if xs.first().is_some_and(|v| *v < 0.0) {
        xs.first().copied().unwrap_or(0.0).clamp(-20.0, -5.0)
    } else {
        0.0
    };
    let p90_x = percentile_sorted(&xs, 0.90).unwrap_or(45.0);
    let x_max = p90_x.clamp(35.0, 80.0);

    let y_min = if ys.first().is_some_and(|v| *v < 0.0) {
        ys.first().copied().unwrap_or(0.0).clamp(-15.0, -2.0)
    } else {
        0.0
    };
    let p90_y = percentile_sorted(&ys, 0.90).unwrap_or(12.0);
    let y_max = (p90_y * 1.15).clamp(12.0, 25.0);

    let x_span = (x_max - x_min).max(1.0);
    let y_span = (y_max - y_min).max(1.0);

    let norm_x = |v: f64| -> f32 { ((v.clamp(x_min, x_max) - x_min) / x_span) as f32 };
    let norm_y = |v: f64| -> f32 { ((v.clamp(y_min, y_max) - y_min) / y_span) as f32 };

    let mut clipped_count = 0usize;
    let mut strike_count = 0usize;
    let mut watch_count = 0usize;
    let mut discount_count = 0usize;
    let mut points: Vec<ScatterPoint> = raw
        .into_iter()
        .map(|p| {
            let clipped = p.roic < x_min || p.roic > x_max || p.fcf < y_min || p.fcf > y_max;
            if clipped {
                clipped_count += 1;
            }
            let eff_bucket = live_buckets
                .get(&p.row.ticker.to_ascii_uppercase())
                .copied()
                .or_else(|| {
                    p.row
                        .in_watchlist
                        .then_some(p.row.bucket_opt.unwrap_or(Bucket::Watch))
                });
            let in_circle = matches!(eff_bucket, Some(Bucket::Core | Bucket::Watch));
            let is_fresh_below = p.row.in_price_pool
                && strike_zone_ciks.contains(&p.row.cik)
                && p.row
                    .distance_to_strike_pct
                    .is_some_and(|d| d <= Decimal::ZERO);
            let in_strike_zone = eff_bucket == Some(Bucket::Core) && is_fresh_below;
            let in_watch_discount = eff_bucket == Some(Bucket::Watch)
                && p.row
                    .distance_to_strike_pct
                    .is_some_and(|d| d <= Decimal::ZERO);
            let in_ref_discount = eff_bucket.is_none() && is_fresh_below;
            if in_strike_zone {
                strike_count += 1;
            }
            if in_circle {
                watch_count += 1;
            }
            if in_watch_discount || in_ref_discount {
                discount_count += 1;
            }
            let is_selected = selected_cik.is_some_and(|sel| p.row.cik == sel);
            ScatterPoint {
                cik: p.row.cik.clone(),
                ticker: p.row.ticker.clone(),
                roic_pct: p.roic,
                fcf_yield_pct: p.fcf,
                x_norm: norm_x(p.roic),
                y_norm: norm_y(p.fcf),
                in_strike_zone,
                in_watch_discount,
                in_ref_discount,
                in_watchlist: in_circle,
                is_selected,
                clipped,
            }
        })
        .collect();

    // Paint screened dots first, <=18x ref discounts, Circle/watchlist, Core Strike, and selected on top.
    points.sort_by_key(|p| {
        if p.is_selected {
            4u8
        } else if p.in_strike_zone {
            3
        } else if p.in_watchlist {
            2
        } else if p.in_ref_discount {
            1
        } else {
            0
        }
    });

    let ref_roic_norm = (15.0 >= x_min && 15.0 <= x_max).then(|| norm_x(15.0));
    let ref_fcf_norm = (4.0 >= y_min && 4.0 <= y_max).then(|| norm_y(4.0));
    let zero_fcf_norm = (0.0 > y_min && 0.0 < y_max).then(|| norm_y(0.0));

    Some(ScatterPlotModel {
        points,
        x_min,
        x_max,
        y_min,
        y_max,
        ref_roic_norm,
        ref_fcf_norm,
        zero_fcf_norm,
        clipped_count,
        strike_count,
        watch_count,
        discount_count,
    })
}

/// Projects normalized `[0, 1]` scatter coordinates into local canvas pixel space.
pub fn scatter_point_px(x_norm: f32, y_norm: f32, width: f32, height: f32) -> (f32, f32) {
    let pw = (width - SCATTER_PAD_X * 2.0).max(8.0);
    let ph = (height - SCATTER_PAD_Y * 2.0).max(8.0);
    (
        SCATTER_PAD_X + x_norm * pw,
        SCATTER_PAD_Y + (1.0 - y_norm) * ph,
    )
}

/// Finds the nearest scatter point within `max_radius_px`, preferring higher-z-order dots.
pub fn hit_test_scatter_point(
    points: &[ScatterPoint],
    pos_x: f32,
    pos_y: f32,
    width: f32,
    height: f32,
    max_radius_px: f32,
) -> Option<usize> {
    if points.is_empty()
        || width <= 24.0
        || height <= 24.0
        || pos_x < 0.0
        || pos_x > width
        || pos_y < 0.0
        || pos_y > height
    {
        return None;
    }
    let limit_sq = max_radius_px * max_radius_px;
    let mut best: Option<(usize, f32)> = None;
    for (idx, pt) in points.iter().enumerate().rev() {
        let (px_x, px_y) = scatter_point_px(pt.x_norm, pt.y_norm, width, height);
        let dx = pos_x - px_x;
        let dy = pos_y - px_y;
        let d2 = dx * dx + dy * dy;
        if d2 <= limit_sq && best.is_none_or(|(_, best_d2)| d2 < best_d2) {
            best = Some((idx, d2));
        }
    }
    best.map(|(idx, _)| idx)
}

/// Interactive ROIC × Strict FCF Yield scatter summary & canvas slot (`roic_scatter_slot`).
/// Kept compact so the virtualized 6,000-row table dominates the viewport.
pub fn roic_scatter_slot(store: AppStore) -> View {
    let scatter_data = computed(move || {
        let sel = store.universe_selected_cik.get();
        let live_buckets: HashMap<String, Bucket> = store.reports.with(|reps| {
            reps.iter()
                .map(|r| (r.ticker.to_ascii_uppercase(), r.bucket))
                .collect()
        });
        store.universe_rows.with(|rows| {
            store
                .universe_strike_zone_ciks
                .with(|ciks| build_scatter_model(rows, ciks, &live_buckets, sel.as_deref()))
        })
    });
    let has_data = computed(move || scatter_data.with(|d| d.is_some()));
    let canvas_size = signal(size(px(0.0), px(0.0)));
    let hover_pt: Signal<Option<Point<Points>>> = signal(None);

    obsidian_card()
        .flex_shrink_0()
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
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
                        .gap(px(8.0))
                        .child(
                            text(move || {
                                store
                                    .lang
                                    .get()
                                    .t(
                                        "ROIC × 严苛 FCF 收益率散点矩阵",
                                        "ROIC × Strict FCF Yield Scatter Matrix",
                                    )
                                    .to_owned()
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_HERO)),
                        )
                        .child(
                            text(move || {
                                let l = store.lang.get();
                                scatter_data.with(|opt| match opt {
                                    Some(m) => {
                                        let clip = if m.clipped_count > 0 {
                                            match l {
                                                UiLang::Zh => format!(" · {} 贴边", m.clipped_count),
                                                UiLang::En => {
                                                    format!(" · {} clipped", m.clipped_count)
                                                }
                                            }
                                        } else {
                                            String::new()
                                        };
                                        match l {
                                            UiLang::Zh => format!(
                                                "{} 家含报价 · {} 核心击球 · {} 能力圈 · {} 折价{clip}",
                                                m.points.len(),
                                                m.strike_count,
                                                m.watch_count,
                                                m.discount_count
                                            ),
                                            UiLang::En => format!(
                                                "{} priced · {} strike · {} circle · {} ≤18x{clip}",
                                                m.points.len(),
                                                m.strike_count,
                                                m.watch_count,
                                                m.discount_count
                                            ),
                                        }
                                    }
                                    None => l
                                        .t("0 家同时具备 ROIC 与报价", "0 priced with 5Y ROIC")
                                        .to_owned(),
                                })
                            })
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(INK_MUTED)),
                        ),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(when(
                            move || store.universe_selected_row.with(|r| r.is_some()),
                            move || {
                                view()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded_xs()
                                    .bg(rgb(BG_WELL))
                                    .border_1()
                                    .border_color(rgb(BORDER_PILL))
                                    .child(
                                        text(move || {
                                            let l = store.lang.get();
                                            store.universe_selected_row.with(|opt| {
                                                let Some(r) = opt.as_ref() else {
                                                    return String::new();
                                                };
                                                let roic_s =
                                                    fmt_pct_clean(r.roic_5y_avg_pct, false).0;
                                                let fcf_s =
                                                    fmt_pct_clean(r.strict_fcf_yield_pct, false).0;
                                                match l {
                                                    UiLang::Zh => format!(
                                                        "选中 {} · ROIC {roic_s} · FCF% {fcf_s}",
                                                        r.ticker
                                                    ),
                                                    UiLang::En => format!(
                                                        "Selected {} · ROIC {roic_s} · FCF% {fcf_s}",
                                                        r.ticker
                                                    ),
                                                }
                                            })
                                        })
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_2XS))
                                        .text_color(rgb(INK_HERO)),
                                    )
                            },
                        ))
                        .child(scatter_legend_dot(EMERALD_FG, move || {
                            store.lang.get().t("核心击球", "Strike").to_owned()
                        }))
                        .child(scatter_legend_dot(SKY_FG, move || {
                            store.lang.get().t("能力圈", "Circle").to_owned()
                        }))
                        .child(scatter_legend_dot(GOLD_FG, move || {
                            store.lang.get().t("≤18x 折价", "≤18x Ref").to_owned()
                        }))
                        .child(scatter_legend_dot(SLATE_FG, move || {
                            store.lang.get().t("筛选池", "Screened").to_owned()
                        })),
                ),
        )
        .child(when(
            move || !has_data.get(),
            move || {
                view()
                    .h(px(56.0))
                    .rounded_md()
                    .bg(rgb(BG_VIEWPORT))
                    .border_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(12.0))
                    .child(
                        text(move || {
                            store
                                .lang
                                .get()
                                .t(
                                    "当前筛选结果暂无同时具备 5Y ROIC 与日级报价的标的（可同步 Top 400 报价池）。",
                                    "No filtered companies have both 5Y ROIC and daily quotes yet.",
                                )
                                .to_owned()
                        })
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED)),
                    )
            },
        ))
        .child(when(
            move || has_data.get(),
            move || {
                view()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        view()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .w(px(34.0))
                                    .h(px(SCATTER_CANVAS_H))
                                    .flex_shrink_0()
                                    .py(px(2.0))
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .items_end()
                                    .child(axis_tick_text(move || {
                                        scatter_data.with(|d| {
                                            d.as_ref()
                                                .map(|m| format!("{:.0}%", m.y_max))
                                                .unwrap_or_default()
                                        })
                                    }))
                                    .child(axis_tick_text(move || {
                                        scatter_data.with(|d| {
                                            d.as_ref()
                                                .map(|m| {
                                                    format!(
                                                        "{:.0}%",
                                                        m.y_min + (m.y_max - m.y_min) * 0.5
                                                    )
                                                })
                                                .unwrap_or_default()
                                        })
                                    }))
                                    .child(axis_tick_text(move || {
                                        scatter_data.with(|d| {
                                            d.as_ref()
                                                .map(|m| format!("{:.0}%", m.y_min))
                                                .unwrap_or_default()
                                        })
                                    })),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h(px(SCATTER_CANVAS_H))
                                    .rounded_md()
                                    .bg(rgb(BG_VIEWPORT))
                                    .border_1()
                                    .border_color(rgb(BORDER_HAIRLINE))
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .child(
                                        canvas(move || {
                                            let sz = canvas_size.get();
                                            let hover = hover_pt.get();
                                            let l = store.lang.get();
                                            scatter_data.with(|opt| match opt {
                                                Some(m) => paint_scatter_canvas(m, sz, hover, l),
                                                None => Painter::new(),
                                            })
                                        })
                                        .w_full()
                                        .h_full()
                                        .on_layout(move |b: &Bounds<Points>| canvas_size.set(b.size))
                                        .on_mouse_move(move |e: &MouseEvent| {
                                            hover_pt.set(Some(e.position));
                                        })
                                        .on_mouse_leave(move |_: &MouseEvent| {
                                            hover_pt.set(None);
                                        })
                                        .on_press(move |e: &PressEvent| {
                                            let sz = canvas_size.get_untracked();
                                            let hit_cik = scatter_data.with_untracked(|opt| {
                                                let m = opt.as_ref()?;
                                                let idx = hit_test_scatter_point(
                                                    &m.points,
                                                    e.position.x.0,
                                                    e.position.y.0,
                                                    sz.width.0,
                                                    sz.height.0,
                                                    14.0,
                                                )?;
                                                m.points.get(idx).map(|p| p.cik.clone())
                                            });
                                            if let Some(cik) = hit_cik
                                                && let Some(row) = store.universe_rows.with_untracked(|rows| {
                                                    rows.iter().find(|r| r.cik == cik).cloned()
                                                })
                                            {
                                                store.select_universe_row(&row);
                                            }
                                        }),
                                    ),
                            ),
                    )
                    .child(
                        view()
                            .pl(px(40.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(axis_tick_text(move || {
                                scatter_data.with(|d| {
                                    d.as_ref()
                                        .map(|m| format!("ROIC {:.0}%", m.x_min))
                                        .unwrap_or_default()
                                })
                            }))
                            .child(axis_tick_text(move || {
                                scatter_data.with(|d| {
                                    d.as_ref()
                                        .map(|m| format!("{:.0}%", (m.x_min + m.x_max) * 0.5))
                                        .unwrap_or_default()
                                })
                            }))
                            .child(axis_tick_text(move || {
                                scatter_data.with(|d| {
                                    d.as_ref()
                                        .map(|m| format!("{:.0}%", m.x_max))
                                        .unwrap_or_default()
                                })
                            })),
                    )
            },
        ))
}

fn paint_scatter_canvas(
    model: &ScatterPlotModel,
    sz: Size<Points>,
    hover: Option<Point<Points>>,
    lang: UiLang,
) -> Painter {
    let mut p = Painter::new();
    let w = sz.width.0;
    let h = sz.height.0;
    if w <= 24.0 || h <= 24.0 {
        return p;
    }

    p = p.fill_color(rgb(BG_VIEWPORT)).fill_rect(0.0, 0.0, w, h);

    // Subtle grid lines
    for frac in [0.0f32, 0.5, 1.0] {
        let (_, gy) = scatter_point_px(0.0, frac, w, h);
        p = p
            .fill_color(rgb(BORDER_HAIRLINE))
            .fill_rect(0.0, gy, w, 1.0);
        let (gx, _) = scatter_point_px(frac, 0.0, w, h);
        p = p
            .fill_color(rgb(BORDER_HAIRLINE))
            .fill_rect(gx, 0.0, 1.0, h);
    }

    // Sweet-spot quadrant: ROIC >= 15% & Strict FCF Yield >= 4%
    if let (Some(rx), Some(ry)) = (model.ref_roic_norm, model.ref_fcf_norm) {
        let (x0, y0) = scatter_point_px(rx, 1.0, w, h);
        let (x1, y1) = scatter_point_px(1.0, ry, w, h);
        p = p.fill_color(rgba(EMERALD_BAND)).fill_rect(
            x0,
            y0,
            (x1 - x0).max(1.0),
            (y1 - y0).max(1.0),
        );
    }

    // Threshold reference lines: 15% ROIC & 4% FCF Yield
    if let Some(rx) = model.ref_roic_norm {
        let (gx, _) = scatter_point_px(rx, 0.0, w, h);
        p = p
            .stroke_color(rgba(GOLD_BORDER))
            .line_width(1.0)
            .line_dash(&[px(4.0), px(4.0)])
            .begin_path()
            .move_to(gx, 0.0)
            .line_to(gx, h)
            .stroke()
            .line_dash(&[])
            .font(&format!("9px {FONT_MONO_NUM}"))
            .font_variant_numeric(FontVariant(FontVariant::TABULAR_NUMS))
            .text_align(CanvasTextAlign::Left)
            .text_baseline(CanvasTextBaseline::Bottom)
            .fill_color(rgb(GOLD_FG))
            .fill_text("15%", gx + 3.0, h - 3.0);
    }
    if let Some(ry) = model.ref_fcf_norm {
        let (_, gy) = scatter_point_px(0.0, ry, w, h);
        p = p
            .stroke_color(rgba(EMERALD_BORDER))
            .line_width(1.0)
            .line_dash(&[px(4.0), px(4.0)])
            .begin_path()
            .move_to(0.0, gy)
            .line_to(w, gy)
            .stroke()
            .line_dash(&[])
            .font(&format!("9px {FONT_MONO_NUM}"))
            .font_variant_numeric(FontVariant(FontVariant::TABULAR_NUMS))
            .text_align(CanvasTextAlign::Left)
            .text_baseline(CanvasTextBaseline::Bottom)
            .fill_color(rgb(EMERALD_FG))
            .fill_text("4%", 6.0, gy - 2.0);
    }
    if let Some(zy) = model.zero_fcf_norm {
        let (_, gy) = scatter_point_px(0.0, zy, w, h);
        p = p.fill_color(rgb(BORDER_SUBTLE)).fill_rect(0.0, gy, w, 1.0);
    }

    let hovered_idx =
        hover.and_then(|pos| hit_test_scatter_point(&model.points, pos.x.0, pos.y.0, w, h, 14.0));

    for (idx, pt) in model.points.iter().enumerate() {
        let (cx_p, cy_p) = scatter_point_px(pt.x_norm, pt.y_norm, w, h);
        let col = if pt.in_strike_zone {
            EMERALD_FG
        } else if pt.in_watchlist {
            SKY_FG
        } else if pt.in_ref_discount {
            GOLD_FG
        } else {
            SLATE_FG
        };
        let is_hovered = hovered_idx == Some(idx);

        if pt.is_selected {
            p = p
                .fill_color(rgba(0xFFFFFF22))
                .fill_rect(0.0, cy_p - 0.5, w, 1.0)
                .fill_rect(cx_p - 0.5, 0.0, 1.0, h)
                .fill_color(rgb(INK_HERO))
                .begin_path()
                .arc(cx_p, cy_p, 5.5, radians(0.0), radians(TAU))
                .fill()
                .fill_color(rgb(col))
                .begin_path()
                .arc(cx_p, cy_p, 3.5, radians(0.0), radians(TAU))
                .fill();
        } else {
            let r = if pt.in_strike_zone || pt.in_watchlist {
                3.0f32
            } else {
                2.2f32
            };
            if is_hovered {
                p = p
                    .fill_color(rgb(INK_HERO))
                    .begin_path()
                    .arc(cx_p, cy_p, r + 2.0, radians(0.0), radians(TAU))
                    .fill();
            }
            p = p
                .fill_color(rgb(col))
                .begin_path()
                .arc(cx_p, cy_p, r, radians(0.0), radians(TAU))
                .fill();
        }
    }

    // Floating hover tooltip pill
    if let Some(idx) = hovered_idx
        && let Some(pt) = model.points.get(idx)
    {
        let (cx_p, cy_p) = scatter_point_px(pt.x_norm, pt.y_norm, w, h);
        let tier_tag = if pt.in_strike_zone {
            lang.t("击球区", "Strike")
        } else if pt.in_watch_discount {
            lang.t("观察池折价", "Watch Disc.")
        } else if pt.in_watchlist {
            lang.t("能力圈", "Circle")
        } else if pt.in_ref_discount {
            lang.t("≤18x 折价", "≤18x Ref")
        } else {
            lang.t("点击选中", "Click")
        };
        let tip = format!(
            "{} · ROIC {:.1}% · FCF {:.1}% · {tier_tag}",
            pt.ticker, pt.roic_pct, pt.fcf_yield_pct
        );
        let tip_w = (tip.chars().count() as f32 * 5.9 + 16.0).clamp(150.0, w - 12.0);
        let tip_h = 20.0f32;
        let tip_x = if cx_p + 10.0 + tip_w <= w - 6.0 {
            cx_p + 10.0
        } else {
            (cx_p - tip_w - 10.0).clamp(6.0, (w - tip_w - 6.0).max(6.0))
        };
        let tip_y = if cy_p - tip_h - 8.0 >= 6.0 {
            cy_p - tip_h - 8.0
        } else {
            (cy_p + 8.0).clamp(6.0, (h - tip_h - 6.0).max(6.0))
        };
        let tip_col = if pt.in_strike_zone {
            EMERALD_FG
        } else if pt.in_watch_discount || pt.in_ref_discount {
            GOLD_FG
        } else if pt.in_watchlist {
            SKY_FG
        } else {
            INK_HERO
        };
        let tip_rect = bounds(point(px(tip_x), px(tip_y)), size(px(tip_w), px(tip_h)));
        p = p
            .fill_color(rgba(0x13131CEB))
            .stroke_color(rgb(BORDER_STRONG))
            .line_width(1.0)
            .begin_path()
            .round_rect(tip_rect, px(4.0))
            .fill()
            .stroke()
            .font(&format!("10px {FONT_MONO_NUM}"))
            .font_variant_numeric(FontVariant(FontVariant::TABULAR_NUMS))
            .text_align(CanvasTextAlign::Left)
            .text_baseline(CanvasTextBaseline::Middle)
            .fill_color(rgb(tip_col))
            .fill_text(&tip, tip_x + 8.0, tip_y + tip_h * 0.5);
    }

    p
}

fn axis_tick_text(label: impl Fn() -> String + 'static) -> Text {
    text(label)
        .font_family(FONT_MONO_NUM)
        .text_size(px(TEXT_2XS))
        .text_color(rgb(INK_MUTED))
}

fn scatter_legend_dot(color: u32, label: impl Fn() -> String + 'static) -> View {
    view()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(view().w(px(6.0)).h(px(6.0)).rounded_xs().bg(rgb(color)))
        .child(
            text(label)
                .font_family(FONT_UI)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(INK_MUTED)),
        )
}

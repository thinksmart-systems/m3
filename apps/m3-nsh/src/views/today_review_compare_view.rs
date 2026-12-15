//! Inline side-by-side evidence comparison drawer for P4 "Today" review cards (A4).
//!
//! Displays the exact bound historical judgment version, historical valuation plan version,
//! bound evidence snapshot metadata/integrity status, new facts/challenges, and explicit
//! evidence gaps without ever auto-resolving or backfilling missing history.

use crate::components::{action_button, badge_pill};
use crate::stores::{AppStore, CompanyViewTab};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::today_review::{
    BoundEvidenceSnapshotMeta, HistoricalJudgmentSnapshot, HistoricalValuationSnapshot,
    NewFactSummary, ReviewResolution, TodayEvidenceComparison,
};
use m3_core::valuation_plan::ScenarioCalculation;
use nsh_core::prelude::*;

/// Renders the inline side-by-side comparison drawer beneath the currently opened review card.
pub fn render_comparison_drawer(store: AppStore, l: UiLang) -> View {
    let loading = store.m2.today_compare_loading.get();
    let err = store.m2.today_compare_error.get();
    let data = store.m2.today_compare_data.get();

    let mut drawer = view()
        .mt(px(6.0))
        .p(px(12.0))
        .rounded(px(8.0))
        .bg(rgb(BG_WELL))
        .border_1()
        .border_color(rgb(SKY_BORDER))
        .flex()
        .flex_col()
        .gap(px(10.0));

    // Drawer header + Close button (preserves focus & keeps item unresolved)
    drawer = drawer.child(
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
                    .gap(px(8.0))
                    .child(
                        text(l.t(
                            "核对依据 · 历史判断 vs 新事实",
                            "Compare Evidence · Historical Judgment vs New Facts",
                        ))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(SKY_FG)),
                    )
                    .child(badge_pill(
                        l.t(
                            "只读核对 · 关闭不自动处理",
                            "Read-only · Close keeps pending",
                        ),
                        INK_SECONDARY,
                        BG_SURFACE,
                        BORDER_SUBTLE,
                    )),
            )
            .child(action_button(
                l.t("关闭核对", "Close Compare"),
                false,
                move || {
                    store.m2.close_today_comparison();
                },
            )),
    );

    if let Some(error_msg) = err {
        drawer = drawer.child(
            text(error_msg)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(CORAL_FG)),
        );
    }

    if loading {
        return drawer.child(
            text(l.t(
                "正在按绑定版本号加载历史判断、估价计划与原始证据快照…",
                "Loading exact bound historical judgment, valuation plan, and evidence snapshots…",
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
    }

    let Some(comparison) = data else {
        return drawer;
    };

    // Side-by-side two-column body: Left = Original Bound Basis, Right = New Facts & Gaps
    let left_col = render_original_basis_column(&comparison, l);
    let right_col = render_new_facts_and_gaps_column(&comparison, l);

    drawer = drawer.child(
        view()
            .flex()
            .flex_row()
            .gap(px(10.0))
            .child(left_col)
            .child(right_col),
    );

    // Guarded resolution actions directly from the comparison drawer
    drawer = drawer.child(render_guarded_actions(store, &comparison, l));

    drawer
}

fn render_original_basis_column(comparison: &TodayEvidenceComparison, l: UiLang) -> View {
    let mut col = view()
        .flex_1()
        .min_w(px(0.0))
        .p(px(10.0))
        .rounded(px(6.0))
        .bg(rgb(BG_SURFACE))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap(px(8.0));

    col = col.child(
        text(format!(
            "{} · {} (jv{} / pv{})",
            l.t("原判断与原假设", "Original Judgment & Plan"),
            comparison.ticker,
            comparison.bound_judgment_version,
            comparison.bound_plan_version
        ))
        .font_family(FONT_UI)
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(INK_HERO)),
    );

    match comparison.historical_judgment {
        Some(ref j) => col = col.child(render_historical_judgment(j, l)),
        None => {
            col = col.child(
                text(l.t(
                    "无绑定历史判断记录（不会用今日最新判断替代）。",
                    "No bound historical judgment record (refusing to substitute latest judgment).",
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(GOLD_FG)),
            );
        }
    }

    match comparison.historical_valuation {
        Some(ref v) => col = col.child(render_historical_valuation(v, l)),
        None => {
            col = col.child(
                text(l.t(
                    "无绑定历史估价计划（不会用今日最新估价替代）。",
                    "No bound historical valuation plan (refusing to substitute latest plan).",
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(GOLD_FG)),
            );
        }
    }

    if !comparison.evidence_snapshots.is_empty() {
        col = col.child(render_bound_snapshots(&comparison.evidence_snapshots, l));
    }

    col
}

fn render_historical_judgment(j: &HistoricalJudgmentSnapshot, l: UiLang) -> View {
    let mut box_v = view().flex().flex_col().gap(px(4.0));
    box_v = box_v.child(
        text(format!(
            "{} v{} · {:?} / {:?}",
            l.t("绑定判断版本", "Bound Judgment"),
            j.version,
            j.understanding,
            j.willing_to_own
        ))
        .font_family(FONT_MONO_NUM)
        .text_size(px(TEXT_XS))
        .text_color(rgb(INK_SECONDARY)),
    );
    for (label_zh, label_en, val) in [
        ("赚钱逻辑", "How it makes money", &j.how_it_makes_money),
        ("客户留存", "Why customers stay", &j.why_customers_stay),
        (
            "壁垒与替代难度",
            "Why competitors can't replace",
            &j.why_competitors_cant_replace,
        ),
        ("现金流向与资本配置", "Where cash goes", &j.where_cash_goes),
        ("管理层信任", "Management trust", &j.management_trust),
    ] {
        if !val.trim().is_empty() {
            box_v = box_v.child(
                text(format!("{}: {}", l.t(label_zh, label_en), val.trim()))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_PRIMARY)),
            );
        }
    }
    if let Some(ref missing) = j.missing_knowledge
        && !missing.trim().is_empty()
    {
        box_v = box_v.child(
            text(format!(
                "{}: {}",
                l.t("已知盲区", "Missing knowledge"),
                missing.trim()
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(GOLD_FG)),
        );
    }
    if !j.falsification_facts.is_empty() {
        box_v = box_v.child(
            text(format!(
                "{}: {}",
                l.t("原证伪条件", "Original falsification conditions"),
                j.falsification_facts.join("; ")
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(CORAL_FG)),
        );
    }
    box_v
}

fn render_historical_valuation(v: &HistoricalValuationSnapshot, l: UiLang) -> View {
    let mut box_v = view().flex().flex_col().gap(px(4.0));
    let willing = v
        .willing_price
        .map(|d| d.normalize().to_string())
        .unwrap_or_else(|| "—".to_owned());
    let alert = v
        .alert_price
        .map(|d| d.normalize().to_string())
        .unwrap_or_else(|| "—".to_owned());
    box_v = box_v.child(
        text(format!(
            "{} v{} · {}: {willing} · {}: {alert}",
            l.t("绑定估价计划", "Bound Plan"),
            v.version,
            l.t("愿付价", "Willing"),
            l.t("提醒价", "Alert"),
        ))
        .font_family(FONT_MONO_NUM)
        .text_size(px(TEXT_XS))
        .text_color(rgb(INK_SECONDARY)),
    );
    if !v.waiting_reason.trim().is_empty() {
        box_v = box_v.child(
            text(format!(
                "{}: {}",
                l.t("等候理由", "Waiting reason"),
                v.waiting_reason.trim()
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_PRIMARY)),
        );
    }
    for sc in &v.scenarios {
        let oe = sc
            .input
            .per_share_owner_earnings
            .map(|d| d.normalize().to_string())
            .unwrap_or_else(|| "—".to_owned());
        let mult = sc
            .input
            .multiple
            .map(|d| d.normalize().to_string())
            .unwrap_or_else(|| "—".to_owned());
        let calc = match &sc.calculation {
            ScenarioCalculation::Computed { reference_price } => {
                format!("ref {}", reference_price.normalize())
            }
            ScenarioCalculation::MissingInput { missing_fields } => {
                format!("missing: {}", missing_fields.join(", "))
            }
        };
        box_v = box_v.child(
            text(format!(
                "• {} ({}): OE {oe} × {mult}x → {calc}",
                sc.input.label, sc.input.assumptions_source
            ))
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
        );
        if let Some(ref capex_note) = sc.input.maintenance_capex_note
            && !capex_note.trim().is_empty()
        {
            box_v = box_v.child(
                text(format!(
                    "  {}: {}",
                    l.t("维护性资本开支说明", "Maintenance CapEx note"),
                    capex_note.trim()
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_SECONDARY)),
            );
        }
    }
    box_v
}

fn render_bound_snapshots(snaps: &[BoundEvidenceSnapshotMeta], l: UiLang) -> View {
    let mut box_v = view().flex().flex_col().gap(px(4.0));
    box_v = box_v.child(
        text(l.t("绑定原始证据快照", "Bound Evidence Snapshots"))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(INK_SECONDARY)),
    );
    for s in snaps {
        let status_lbl = if s.verified_integrity {
            l.t("SHA-256 已验真", "SHA-256 verified")
        } else {
            l.t("完整性异常", "Integrity failed")
        };
        let filing = s.latest_filing_end.as_deref().unwrap_or("—");
        box_v = box_v.child(
            text(format!(
                "• {} [{}] · {status_lbl} · {}: {filing}",
                s.snapshot_id,
                s.bound_by,
                l.t("财报截止", "Filing end")
            ))
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .text_color(rgb(if s.verified_integrity {
                EMERALD_FG
            } else {
                CORAL_FG
            })),
        );
    }
    box_v
}

fn render_new_facts_and_gaps_column(comparison: &TodayEvidenceComparison, l: UiLang) -> View {
    let mut col = view()
        .flex_1()
        .min_w(px(0.0))
        .p(px(10.0))
        .rounded(px(6.0))
        .bg(rgb(BG_SURFACE))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .flex()
        .flex_col()
        .gap(px(8.0));

    col = col.child(render_new_facts_section(&comparison.new_facts, l));

    if !comparison.evidence_gaps.is_empty() {
        let mut gaps_box = view()
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(rgb(GOLD_BG))
            .border_1()
            .border_color(rgb(GOLD_BORDER))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                text(l.t(
                    "明确证据缺口（不以当前数据补齐）",
                    "Explicit Evidence Gaps (Never Backfilled)",
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(GOLD_FG)),
            );
        for gap in &comparison.evidence_gaps {
            gaps_box = gaps_box.child(
                text(format!("• {gap}"))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_PRIMARY)),
            );
        }
        col = col.child(gaps_box);
    }

    col
}

fn render_new_facts_section(facts: &NewFactSummary, l: UiLang) -> View {
    let mut sec = view().flex().flex_col().gap(px(4.0));
    sec = sec.child(
        text(format!(
            "{} · {} ({})",
            l.t("新事实与触发事件", "New Facts & Trigger"),
            facts.source_id,
            facts.source_revision
        ))
        .font_family(FONT_UI)
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(INK_HERO)),
    );
    sec = sec.child(
        text(facts.headline.clone())
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(INK_PRIMARY)),
    );
    if let Some(ref ev) = facts.new_evidence
        && !ev.trim().is_empty()
    {
        sec = sec.child(
            text(format!(
                "{}: {}",
                l.t("新披露/事件", "New evidence"),
                ev.trim()
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_PRIMARY)),
        );
    }
    if let Some(ref pvw) = facts.price_vs_willing {
        sec = sec.child(
            text(format!(
                "{}: {} vs {}: {} ({})",
                l.t("现价", "Price"),
                pvw.current_price.normalize(),
                l.t("愿付价", "Willing"),
                pvw.willing_price.normalize(),
                pvw.trigger_state
            ))
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .text_color(rgb(SKY_FG)),
        );
    }
    if !facts.missing_verification_items.is_empty() {
        sec = sec.child(
            text(format!(
                "{}: {}",
                l.t("待核查", "Needs verification"),
                facts.missing_verification_items.join("; ")
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(GOLD_FG)),
        );
    }
    sec
}

fn render_guarded_actions(
    store: AppStore,
    comparison: &TodayEvidenceComparison,
    l: UiLang,
) -> View {
    let cmp_m = comparison.clone();
    let cmp_r = comparison.clone();
    let cmp_x = comparison.clone();
    let key_w = comparison.item_key.clone();
    let is_data_gap =
        crate::views::today_review_panel::shows_recheck_action(comparison.new_facts.category);
    let allow_reject =
        crate::views::today_review_panel::allows_investment_reject(comparison.new_facts.category);

    let mut bar = view().flex().flex_row().items_center().gap(px(6.0)).child(
        text(l.t("核对后决定：", "Decide after compare:"))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
    );

    if is_data_gap {
        bar = bar.child(action_button(l.t("补查", "Recheck"), false, move || {
            let paths = store.paths.get_untracked();
            store.m2.close_today_comparison();
            store.m2.refresh_today_review_guarded(
                paths,
                store.universe_syncing.get_untracked(),
                store.inbox_catching_up.get_untracked(),
            );
        }));
    } else {
        bar = bar
            .child(action_button(l.t("维持", "Maintain"), false, move || {
                let paths = store.paths.get_untracked();
                let _ = store.m2.resolve_from_today_comparison(
                    paths,
                    cmp_m.clone(),
                    ReviewResolution::Maintain,
                    String::new(),
                    store.universe_syncing,
                    store.inbox_catching_up,
                );
            }))
            .child(action_button(l.t("修订", "Revise"), false, move || {
                if let Ok(ticker) = store.m2.start_revision_from_today_comparison(&cmp_r) {
                    store.open_company(&ticker, CompanyViewTab::FinancialsMemo);
                }
            }));
    }

    if allow_reject {
        bar = bar.child(action_button(l.t("否决", "Reject"), false, move || {
            let paths = store.paths.get_untracked();
            let _ = store.m2.resolve_from_today_comparison(
                paths,
                cmp_x.clone(),
                ReviewResolution::Reject,
                String::new(),
                store.universe_syncing,
                store.inbox_catching_up,
            );
        }));
    }

    bar.child(action_button(
        l.t("等待条件…", "Wait…"),
        false,
        move || {
            let default_date = m3_core::today_review::coverage_date_for_ms(
                m3_core::store::now_ms().saturating_add(30 * 86_400_000),
            );
            store.m2.close_today_comparison();
            store.m2.open_today_wait_picker(key_w.clone(), default_date);
        },
    ))
}

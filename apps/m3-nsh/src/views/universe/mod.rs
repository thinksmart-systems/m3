//! US Universe Radar L0/L1 view (`apps/m3-nsh`), featuring:
//! - Top Lakehouse L0/L1 telemetry strip and incremental / Full-SEC sync triggers
//! - Munger screening presets, boolean filter chips, and IME-safe dual-mode search (`input()`)
//! - Compact `roic_scatter_slot` (`canvas` + `Painter`) keeping table dominance
//! - Virtualized 6,000-row screener table (`list`) with dynamic `pos.index()` bindings
//! - Right inspection drawer with Circle-gated Strike Zone status, 5Y annuals, SIC peers & actions

use crate::components::{
    action_button, animate_shell_spring, badge_pill, kv_line, obsidian_card, prop_section,
    section_header, seg_group, styled_input, v_divider, view_filter_strip, view_header_strip,
};
use crate::format::{dec_to_f64, fmt_money_compact, fmt_pct_clean, fmt_price, fmt_time_cn_for};
use crate::icons::{ICON_CLOSE, icon};
use crate::platform_desktop::{copy_text_with_notice, open_external_url};
use crate::stores::{
    AlanScope, AppStore, CompanyViewTab, ScatterPlotModel, ScatterPoint, UniversePreset,
    UniverseSearchMode, WorkspaceTab,
};
use crate::theme::*;
use m3_core::edgar;
use m3_core::i18n::UiLang;
use m3_core::lake::{LakeAnnualRow, UniverseRow, UniverseSortBy, UniverseSummary};
use m3_core::lake_l1::{SignalEvidence, SimilarCompanyHit};
use m3_core::model::{Bucket, WarningFlag, WarningSeverity};
use nsh_core::FontVariant;
use nsh_core::canvas::{CanvasTextAlign, CanvasTextBaseline};
use nsh_core::prelude::*;
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use std::f32::consts::TAU;

const TABLE_ROW_HEIGHT: f32 = 44.0;
const DRAWER_WIDTH: f32 = 312.0;
const SCATTER_CANVAS_H: f32 = 116.0;
const SCATTER_PAD_X: f32 = 10.0;
const SCATTER_PAD_Y: f32 = 8.0;
const COL_ROIC_W: f32 = 54.0;
const COL_FCF_W: f32 = 58.0;
const COL_SHRS_W: f32 = 56.0;
const COL_SBC_W: f32 = 52.0;
const COL_NDOE_W: f32 = 48.0;
const COL_PRICE_W: f32 = 68.0;
const COL_STRIKE_W: f32 = 68.0;
const COL_GAP_W: f32 = 72.0;
const COL_WARN_W: f32 = 38.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StrikeBadgeKind {
    CircleStrike,
    WatchDiscount,
    NonCircleDiscount,
}

/// Renders the US Universe Radar L0/L1 workspace tab.
pub fn universe_view(store: AppStore) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(render_universe_summary_strip(store))
        .child(render_universe_filter_strip(store))
        .child(when(
            move || store.universe_error.with(|e| e.is_some()),
            move || render_universe_error_banner(store),
        ))
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(dynamic(move || {
                    if !store.startup_hydrated.get() && !store.universe_lake_present.get() {
                        return view()
                            .flex_1()
                            .min_h(px(0.0))
                            .bg(rgb(BG_VIEWPORT))
                            .into_element();
                    }
                    let lake_empty = is_lake_empty(
                        store.universe_lake_present.get(),
                        store.universe_summary.with(|s| s.clone()).as_ref(),
                    );
                    if lake_empty {
                        return scroll()
                            .flex_1()
                            .min_h(px(0.0))
                            .p(px(24.0))
                            .child(render_universe_empty_state(store))
                            .into_element();
                    }
                    render_universe_workspace(store).into_element()
                })),
        )
}

pub(crate) fn is_lake_empty(lake_present: bool, summary: Option<&UniverseSummary>) -> bool {
    !lake_present || summary.is_none_or(|s| s.total_companies == 0)
}

fn render_universe_workspace(store: AppStore) -> View {
    let left_pane = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .overflow_hidden()
        .child(dynamic(move || {
            let mode = store.universe_state.with(|s| s.search_mode);
            if mode == UniverseSearchMode::Similar {
                return render_universe_similar_pane(store).into_element();
            }
            view()
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .overflow_hidden()
                .child(roic_scatter_slot(store))
                .child(render_universe_table_card(store))
                .into_element()
        }));

    view()
        .flex_1()
        .min_h(px(0.0))
        .flex()
        .flex_row()
        .overflow_hidden()
        .child(left_pane)
        .child(when(
            move || store.universe_selected_row.with(|r| r.is_some()),
            move || render_universe_drawer_shell(store),
        ))
}

/// Registers `Workspace` universe controls (`Universe Radar Search` and
/// `Universe Screening Preset`) as headless Parts on the active owner.
pub fn register_universe_controls(store: AppStore) {
    use nsh_ui_sdk::{
        AgentChoice, AgentScope, InputPartsConfig, SelectPartsConfig, use_input_parts,
        use_select_parts, with_agent_scope,
    };

    with_agent_scope(AgentScope::section("Workspace"), move || {
        let _ = use_input_parts(
            InputPartsConfig::search(
                crate::agent_bridge::ids::WORKSPACE_UNIVERSE_QUERY,
                "Universe Radar Search",
                move || {
                    untracked(|| store.universe_state.try_get())
                        .map(|s| s.query)
                        .unwrap_or_default()
                },
                move |next_q| {
                    if store.universe_state.with_untracked(|s| s.query != next_q) {
                        store.set_universe_query(next_q.to_owned());
                    }
                    Ok(())
                },
            )
            .component("input"),
        );

        let _ = use_select_parts(SelectPartsConfig::new(
            crate::agent_bridge::ids::WORKSPACE_UNIVERSE_PRESET,
            "Universe Screening Preset",
            UniversePreset::agent_items(),
            move || {
                Some(
                    untracked(|| store.universe_state.try_get())
                        .map(|s| s.preset.to_wire().to_owned())
                        .unwrap_or_else(|| "all-quality".to_owned()),
                )
            },
            move |raw| {
                let preset = UniversePreset::from_wire(raw)
                    .ok_or_else(|| format!("unknown universe preset `{raw}`"))?;
                store.apply_universe_preset(preset);
                Ok(())
            },
        ));
    });
}

mod drawer;
mod header;
mod scatter;
mod similar;
mod table;

pub use scatter::{
    build_scatter_model, hit_test_scatter_point, roic_scatter_slot, scatter_point_px,
};

use drawer::render_universe_drawer_shell;
use header::{
    render_universe_error_banner, render_universe_filter_strip, render_universe_summary_strip,
};
use similar::{render_universe_empty_state, render_universe_similar_pane};
use table::render_universe_table_card;

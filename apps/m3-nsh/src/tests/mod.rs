//! Unit tests & Phase 1 spike verification for `m3-nsh`.

use crate::format::{
    apply_deep_research_event_compat, budget_watermark_summary_for, civil_ym_from_ms,
    civil_ymd_from_ms, collect_circle_tags, compact_sidebar_version_label, compute_kline_domain,
    compute_today_pulse, count_inbox_filter, filter_inbox_signals, filter_palette_items,
    filter_reports_for_basket, fmt_money_compact, fmt_money_compact_opt, fmt_pct_clean,
    fmt_time_cn_for, fmt_volume_compact, format_theme_member_distance, format_theme_member_roic,
    format_update_progress, parse_research_memo, resolve_active_inbox_signal,
    resolve_sidebar_dock_notice_for, should_skip_auto_catchup, should_skip_auto_catchup_with,
    signal_kind_badge_for, signal_status_badge_for, sort_reports, step_inbox_selection,
};
use crate::icons;
use crate::palette::{
    build_palette_items_from_store, execute_palette_action, visible_palette_items_for,
};
use crate::platform_desktop::{SMOKED_GLASS_BLUR_RADIUS, build_app_menus, main_window_attributes};
use crate::stores::app_store::apply_interrogator_event;
use crate::stores::types::{
    AgentMessageRole, AgentUiMessage, PerspectiveUiStatus, SortCol, StatusQuickFilter,
    UniverseViewState, apply_ui_row_guards, default_deep_research_perspectives,
};
use crate::stores::{
    AlanCanvasTab, AlanScope, AlanStageMode, AppStore, BasketsViewMode, ChartTimeframe,
    CompanyViewTab, InboxFilter, InboxViewState, PaletteAction, PaletteItem, SettingsTab,
    UniversePreset, UniverseSearchMode, WorkspaceTab,
};
use crate::theme::{
    BG_ROW_ALT, BG_SELECTED_ROW, BG_VIEWPORT, CORAL_FG, EMERALD_FG, SKY_FG, VIOLET_FG,
    bucket_colors, industry_status_colors, journal_action_colors, share_delta_color, status_colors,
    status_dot_color,
};
use crate::views::chart::{
    compute_kline_canvas_bounds, compute_kline_valuation_overlay, kline_hover_bar_index,
    kline_price_to_y, select_kline_bars,
};
use crate::views::company::roic_unavailable_label;
use crate::views::onboarding::{is_fresh_workspace_for_onboarding, starter_pack_summary_line};
use crate::views::universe::{
    build_scatter_model, hit_test_scatter_point, is_lake_empty, scatter_point_px,
};
use m3_core::alan_interrogator::{InterrogatorEvent, TuringTapeKind};
use m3_core::budget::{BudgetConfig, ThemeClusterMember};
use m3_core::i18n::UiLang;
use m3_core::industry::IndustryStatus;
use m3_core::lake::{UniverseRow, UniverseSortBy, UniverseSummary};
use m3_core::lake_l1::{SignalEvidence, SignalInboxRow, SignalKind, SignalStatus};
use m3_core::lake_l2::{BudgetStatusReport, MonthlyBudgetUsage};
use m3_core::model::{
    Bucket, DataSource, JournalAction, MungerReport, OhlcBar, PriceHistorySnapshot, PriceSnapshot,
    StrikeZoneStatus, ValuationAssumptions, ValuationSnapshot,
};
use m3_core::research::{DeepResearchEvent, DeepResearchResult, PerspectiveOutcome};
use m3_core::store::WorkspacePaths;
use m3_core::update::ReleaseChannel;
use nsh_core::element::{Runtime, create_root};
use nsh_core::prelude::*;
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

mod agent_bridge;
mod control_ipc;
mod core_views;
mod settings_and_shell;
mod workbench_flows;

fn run_with_reactive_runtime<T>(
    setup: impl FnOnce() -> T + 'static,
    check: impl FnOnce(T) + 'static,
) {
    use nsh_core::element::{RustCall, RustOp, ToJs};
    use nsh_core::{ApproxTextEngine, Core, Op};
    use std::cell::RefCell;

    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    let payload = RefCell::new(Some((setup, check)));
    core.apply(Op::Rust(RustOp {
        call: 1,
        run: RustCall::Op(Box::new(move |_| {
            if let Some((setup_fn, check_fn)) = payload.borrow_mut().take() {
                let (owner, made) = create_root(setup_fn);
                check_fn(made);
                owner.dispose();
            }
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
}

fn temp_workspace(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("m3_nsh_test_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(dir.join("workbench"));
    dir
}

fn make_test_report(oe_per_share: Decimal, cur_price: Decimal) -> MungerReport {
    let val = ValuationSnapshot {
        basis_label: "TTM".into(),
        period_end: "2026-09-30".into(),
        strict_owner_earnings: Some(oe_per_share * Decimal::from(1_000_000)),
        shares_basis: Decimal::from(1_000_000),
        owner_earnings_per_share: Some(oe_per_share),
        market_cap: Some(cur_price * Decimal::from(1_000_000)),
        enterprise_value: Some(cur_price * Decimal::from(1_000_000)),
        strict_fcf_yield_mcap_pct: Some(Decimal::from(5)),
        strict_fcf_yield_ev_pct: Some(Decimal::from(5)),
        fair_value_low: Some(oe_per_share * Decimal::from(15)),
        fair_value_high: Some(oe_per_share * Decimal::from(19)),
        strike_price: Some(oe_per_share * Decimal::from(15)),
        distance_to_strike_pct: Some(Decimal::from(20)),
        implied_growth_for_target_pct: Some(Decimal::from(5)),
        expected_total_return_pct: Some(Decimal::from(13)),
    };
    MungerReport {
        schema_version: 1,
        computed_at_ms: 1_700_000_000_000,
        ticker: "TEST".into(),
        name: "Test Corp".into(),
        bucket: Bucket::Watch,
        status: StrikeZoneStatus::Wait,
        source: DataSource::SecEdgar,
        cik: Some("0000123456".into()),
        currency: "USD".into(),
        circle: "software".into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(19),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
        price: Some(PriceSnapshot {
            schema_version: 1,
            symbol: "TEST".into(),
            price: cur_price,
            previous_close: Some(cur_price),
            currency: "USD".into(),
            exchange: "NASDAQ".into(),
            market_time_ms: Some(1_700_000_000_000),
            fetched_at_ms: 1_700_000_000_000,
            source_url: "https://example.com".into(),
        }),
        raw_sha256: None,
        latest_filing_end: Some("2026-09-30".into()),
        annual_rows: Vec::new(),
        ttm_row: None,
        latest_ytd: None,
        roic_5y_avg_pct: Some(Decimal::from(24)),
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: None,
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: None,
        share_change_5y_pct: None,
        net_debt: None,
        net_debt_to_owner_earnings: None,
        fy_valuation: None,
        ttm_valuation: Some(val),
        warnings: Vec::new(),
        provenance_summary: Vec::new(),
    }
}

fn make_universe_row(
    cik: &str,
    ticker: &str,
    years: usize,
    roic_pct: Option<i64>,
    fcf_yield_pct: Option<i64>,
    dist_pct: Option<i64>,
    in_watchlist: bool,
) -> UniverseRow {
    UniverseRow {
        ticker: ticker.into(),
        cik: cik.into(),
        name: format!("{ticker} Corp"),
        exchange: "NASDAQ".into(),
        sic: Some(7372),
        sic_description: Some("Software".into()),
        is_financial: false,
        latest_filing_end: Some("2026-09-30".into()),
        years_of_data: years,
        quality_score: Decimal::from(80),
        in_price_pool: fcf_yield_pct.is_some(),
        in_watchlist,
        bucket_opt: in_watchlist.then_some(Bucket::Watch),
        latest_price: fcf_yield_pct.map(|_| Decimal::from(100)),
        strike_price: fcf_yield_pct.map(|_| Decimal::from(90)),
        distance_to_strike_pct: dist_pct.map(Decimal::from),
        strict_fcf_yield_pct: fcf_yield_pct.map(Decimal::from),
        roic_5y_avg_pct: roic_pct.map(Decimal::from),
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: Some(Decimal::from(65)),
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: Some(Decimal::from(-1)),
        sbc_to_ocf_pct: Some(Decimal::from(6)),
        net_debt_to_oe: Some(Decimal::ZERO),
        strict_owner_earnings: Some(Decimal::from(500_000_000)),
        warnings_count: 0,
        warnings_json: "[]".into(),
        raw_sha256: None,
    }
}

fn make_rep(
    ticker: &str,
    bucket: Bucket,
    circle: &str,
    roic: Option<Decimal>,
    margin: Option<Decimal>,
) -> MungerReport {
    MungerReport {
        schema_version: 1,
        computed_at_ms: 0,
        ticker: ticker.into(),
        name: ticker.into(),
        bucket,
        source: DataSource::Manual,
        cik: None,
        currency: "USD".into(),
        circle: circle.into(),
        too_hard_reason: None,
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(18),
            multiple_high: Decimal::from(22),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
        price: None,
        raw_sha256: None,
        latest_filing_end: None,
        annual_rows: Vec::new(),
        ttm_row: None,
        latest_ytd: None,
        roic_5y_avg_pct: roic,
        roic_5y_stddev_pct: None,
        gross_margin_5y_avg_pct: None,
        gross_margin_5y_stddev_pct: None,
        share_change_3y_pct: None,
        share_change_5y_pct: None,
        net_debt: None,
        net_debt_to_owner_earnings: None,
        fy_valuation: None,
        ttm_valuation: margin.map(|d| ValuationSnapshot {
            basis_label: "TTM".into(),
            period_end: "2026-09-30".into(),
            strict_owner_earnings: Some(Decimal::ZERO),
            shares_basis: Decimal::ONE,
            owner_earnings_per_share: None,
            market_cap: None,
            enterprise_value: None,
            strict_fcf_yield_mcap_pct: None,
            strict_fcf_yield_ev_pct: None,
            fair_value_low: None,
            fair_value_high: None,
            strike_price: None,
            distance_to_strike_pct: Some(d),
            implied_growth_for_target_pct: None,
            expected_total_return_pct: None,
        }),
        warnings: Vec::new(),
        status: if margin.is_some_and(|d| d <= Decimal::ZERO) {
            StrikeZoneStatus::InStrikeZone
        } else {
            StrikeZoneStatus::Wait
        },
        provenance_summary: Vec::new(),
    }
}

fn make_inbox_signal(
    id: &str,
    kind: SignalKind,
    status: SignalStatus,
    ticker: &str,
    score: f64,
) -> SignalInboxRow {
    SignalInboxRow {
        signal_id: id.into(),
        kind,
        score,
        primary_ticker: ticker.into(),
        tickers: vec![ticker.into()],
        title: format!("{ticker} signal {id}"),
        summary: format!("Summary for {ticker}"),
        evidence: vec![SignalEvidence {
            chunk_id: Some(format!("c-{id}")),
            ticker: ticker.into(),
            doc_type: "10-K".into(),
            section: "item_1".into(),
            filing_date: Some("2026-03-01".into()),
            title: "Business".into(),
            quote: "Recurring CAD software subscription revenue.".into(),
            source_url: "https://www.sec.gov/example".into(),
            similarity: 0.88,
        }],
        status,
        event_id: None,
        created_at_ms: 1_795_400_000_000,
        updated_at_ms: 1_795_400_000_000,
    }
}

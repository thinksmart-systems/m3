//! Semantic `nsh-agent/0.2` bridge for Project M3 (`apps/m3-nsh`).
//!
//! Provides an ambient [`AgentRegistry`] at the NSH app root via
//! [`nsh_ui_nsh::provide_agent_registry`] and registers M3's interactive workspace,
//! company, Alan, preference, and human-sovereignty governance controls bound to
//! `nsh-core`'s `Owner` lifecycle.

use std::collections::BTreeMap;

use crate::components::animate_shell_spring;
use crate::control_ipc::{
    format_alan_scope, parse_alan_canvas_tab, parse_alan_scope, parse_alan_stage_mode,
    parse_workspace_tab, set_alan_scope_preserving_closed, workspace_tab_str,
};
use crate::stores::{
    AlanCanvasTab, AlanScope, AlanStageMode, AppStore, CompanyViewTab, InboxFilter, SettingsTab,
    UniversePreset,
};
use m3_core::model::Bucket;
use nsh_core::prelude::untracked;
use nsh_ui_agent::ipc::dispatch_request;
use nsh_ui_agent::{IpcRequest, IpcResponse};
use nsh_ui_nsh::{
    ActionOutcome, AgentChangeSource, AgentItem, AgentRegistry, AgentScope, ComponentDescriptor,
    SignalControl, current_change_source, provide_agent_registry, register_control,
    register_signal_control, with_agent_scope,
};
use serde_json::{Value, json};

/// Stable semantic control identifiers registered by [`install_agent_bridge`].
pub mod ids {
    pub const WORKSPACE_TABS: &str = "m3.workspace.tabs";
    pub const WORKSPACE_SIDEBAR: &str = "m3.workspace.sidebar";
    pub const WORKSPACE_PALETTE_QUERY: &str = "m3.workspace.palette_query";
    pub const WORKSPACE_UNIVERSE_QUERY: &str = "m3.workspace.universe_query";
    pub const WORKSPACE_UNIVERSE_PRESET: &str = "m3.workspace.universe_preset";
    pub const WORKSPACE_INBOX_FILTER: &str = "m3.workspace.inbox_filter";
    pub const WORKSPACE_BASKET_FILTER: &str = "m3.workspace.basket_filter";

    pub const COMPANY_TABS: &str = "m3.company.tabs";
    pub const COMPANY_TICKER: &str = "m3.company.ticker";
    pub const COMPANY_BASIS: &str = "m3.company.basis";

    pub const ALAN_STAGE_MODE: &str = "m3.alan.stage_mode";
    pub const ALAN_CANVAS_TAB: &str = "m3.alan.canvas_tab";
    pub const ALAN_SCOPE: &str = "m3.alan.scope";
    pub const ALAN_PIN: &str = "m3.alan.pin";
    pub const ALAN_PROMPT: &str = "m3.alan.prompt";

    pub const PREFS_SETTINGS_OPEN: &str = "m3.preferences.settings_open";
    pub const PREFS_SETTINGS_TAB: &str = "m3.preferences.settings_tab";
    pub const PREFS_LANGUAGE: &str = "m3.preferences.language";
    pub const PREFS_ALAN_API_KEY: &str = "m3.preferences.alan_api_key";

    pub const GOV_CIRCLE_TIER: &str = "m3.governance.circle_tier";
    pub const GOV_DIRECT_GRADUATION: &str = "m3.governance.direct_graduation";
    pub const GOV_REMOVE_FROM_CIRCLE: &str = "m3.governance.remove_from_circle";
}

/// Provides an [`AgentRegistry`] on the current NSH root owner and registers M3's
/// semantic UI controls under `Workspace`, `Company`, `Alan`, `Preferences`, and
/// `Governance` scopes.
///
/// All control registrations are owned by `nsh-core`'s reactive `Owner` cleanup
/// lifecycle via [`with_agent_scope`], [`register_control`], and
/// [`register_signal_control`].
pub fn install_agent_bridge(store: AppStore) -> AgentRegistry {
    let registry = AgentRegistry::new();
    provide_agent_registry(registry.clone());

    register_workspace_section(store, &registry);
    register_company_section(store, &registry);
    register_alan_section(store, &registry);
    register_preferences_section(store, &registry);
    register_governance_section(store, &registry);

    registry
}

/// Dispatches an `nsh-agent/0.2` IPC request on the NSH engine thread with M3's
/// fail-closed `confirm` policy (`allow = None`).
pub fn dispatch_agent_ipc_request(registry: &AgentRegistry, req: &IpcRequest) -> IpcResponse {
    dispatch_request(registry, req, None)
}

fn emit_if_changed(
    registry: &AgentRegistry,
    id: &str,
    key: &str,
    previous: Value,
    next: Value,
    reason: &str,
) {
    if previous != next {
        let source = current_change_source().unwrap_or(AgentChangeSource::Agent);
        registry.emit_change(id, key, next, previous, reason, source);
    }
}

fn current_workspace_tab_value(store: AppStore) -> &'static str {
    if untracked(|| store.settings_open.try_get()).unwrap_or(false) {
        "settings"
    } else {
        workspace_tab_str(untracked(|| store.active_tab.try_get()).unwrap_or_default())
    }
}

fn company_view_tab_str(tab: CompanyViewTab) -> &'static str {
    match tab {
        CompanyViewTab::FinancialsMemo => "financials_memo",
        CompanyViewTab::DeepResearchAlan => "deep_research_alan",
        CompanyViewTab::XbrlInspector => "xbrl_inspector",
    }
}

fn parse_company_view_tab(raw: &str) -> Result<CompanyViewTab, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "financials_memo" | "financials" | "memo" => Ok(CompanyViewTab::FinancialsMemo),
        "deep_research_alan" | "deep_research" | "alan" => Ok(CompanyViewTab::DeepResearchAlan),
        "xbrl_inspector" | "xbrl" | "ledger" => Ok(CompanyViewTab::XbrlInspector),
        _ => Err(format!(
            "unknown company view tab `{raw}` (expected financials_memo|deep_research_alan|xbrl_inspector)"
        )),
    }
}

fn alan_stage_mode_str(mode: AlanStageMode) -> &'static str {
    match mode {
        AlanStageMode::Closed => "closed",
        AlanStageMode::Split => "split",
        AlanStageMode::Immersive => "immersive",
    }
}

fn alan_canvas_tab_str(tab: AlanCanvasTab) -> &'static str {
    match tab {
        AlanCanvasTab::Interrogate => "interrogate",
        AlanCanvasTab::Feynman => "feynman",
    }
}

fn settings_tab_str(tab: SettingsTab) -> &'static str {
    match tab {
        SettingsTab::General => "general",
        SettingsTab::Ai => "ai",
        SettingsTab::Data => "data",
    }
}

fn parse_settings_tab(raw: &str) -> Result<SettingsTab, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "general" => Ok(SettingsTab::General),
        "ai" => Ok(SettingsTab::Ai),
        "data" => Ok(SettingsTab::Data),
        _ => Err(format!(
            "unknown settings tab `{raw}` (expected general|ai|data)"
        )),
    }
}

fn inbox_filter_str(filter: InboxFilter) -> &'static str {
    match filter {
        InboxFilter::Unread => "unread",
        InboxFilter::All => "all",
        InboxFilter::Discovery => "discovery",
        InboxFilter::Ripple => "ripple",
        InboxFilter::StrikeAndRedFlag => "strike_red",
        InboxFilter::Archived => "archived",
    }
}

fn parse_inbox_filter(raw: &str) -> Result<InboxFilter, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "unread" => Ok(InboxFilter::Unread),
        "all" => Ok(InboxFilter::All),
        "discovery" => Ok(InboxFilter::Discovery),
        "ripple" => Ok(InboxFilter::Ripple),
        "strike_red" | "strike_and_red_flag" => Ok(InboxFilter::StrikeAndRedFlag),
        "archived" => Ok(InboxFilter::Archived),
        _ => Err(format!("unknown inbox filter `{raw}`")),
    }
}

fn parse_universe_preset(raw: &str) -> Result<UniversePreset, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "all-quality" | "all_quality" => Ok(UniversePreset::AllQuality),
        "high-roic" | "high_roic" => Ok(UniversePreset::HighRoicCompounders),
        "low-sbc" | "low_sbc" => Ok(UniversePreset::LowSbcCashCows),
        "strike-zone" | "strike_zone" => Ok(UniversePreset::StrikeZone),
        _ => Err(format!("unknown universe preset `{raw}`")),
    }
}

fn bucket_wire_str(bucket: Bucket) -> &'static str {
    match bucket {
        Bucket::Core => "core",
        Bucket::Watch => "watch",
        Bucket::Out => "out",
        Bucket::TooHard => "too_hard",
    }
}

fn parse_bucket(raw: &str) -> Result<Bucket, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "core" | "in" => Ok(Bucket::Core),
        "watch" => Ok(Bucket::Watch),
        "out" => Ok(Bucket::Out),
        "too_hard" | "toohard" => Ok(Bucket::TooHard),
        _ => Err(format!(
            "unknown circle bucket `{raw}` (expected core|watch|out|too_hard)"
        )),
    }
}

fn register_workspace_section(store: AppStore, registry: &AgentRegistry) {
    let reg = registry.clone();
    with_agent_scope(AgentScope::section("Workspace"), move || {
        // 1. Primary Workspace Tabs (closed + reveals)
        let reg_tabs = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("tabs")
                .id(ids::WORKSPACE_TABS)
                .label("Workspace Tabs")
                .closed(true)
                .reveals(true)
                .items(vec![
                    AgentItem::new("inbox", "Briefing Inbox"),
                    AgentItem::new("universe", "Universe Radar"),
                    AgentItem::new("industry", "Industry Research"),
                    AgentItem::new("baskets", "Circle Overview"),
                    AgentItem::new("journal", "Decision Journal"),
                    AgentItem::new("settings", "Settings"),
                ])
                .state_fn(move || {
                    BTreeMap::from([(
                        "value".to_owned(),
                        Value::String(current_workspace_tab_value(store).to_owned()),
                    )])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected workspace tab string".to_owned());
                    };
                    let tab = match parse_workspace_tab(raw) {
                        Ok(t) => t,
                        Err(err) => return ActionOutcome::Error(err),
                    };
                    let previous = Value::String(current_workspace_tab_value(store).to_owned());
                    store.open_tab(tab);
                    animate_shell_spring();
                    let next = Value::String(current_workspace_tab_value(store).to_owned());
                    emit_if_changed(
                        &reg_tabs,
                        ids::WORKSPACE_TABS,
                        "value",
                        previous,
                        next,
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 2. Navigation Sidebar open/close disclosure
        let reg_sidebar = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("disclosure")
                .id(ids::WORKSPACE_SIDEBAR)
                .label("Navigation Sidebar")
                .state_fn(move || {
                    let open = !untracked(|| store.sidebar_collapsed.try_get()).unwrap_or(false);
                    BTreeMap::from([("open".to_owned(), Value::Bool(open))])
                })
                .action("setOpen", move |args: &[Value]| {
                    let Some(open) = args.first().and_then(Value::as_bool) else {
                        return ActionOutcome::Error(
                            "expected boolean for sidebar open".to_owned(),
                        );
                    };
                    let prev_open =
                        !untracked(|| store.sidebar_collapsed.try_get()).unwrap_or(false);
                    store.alan_sidebar_auto_collapsed.set(false);
                    store.sidebar_collapsed.set(!open);
                    animate_shell_spring();
                    emit_if_changed(
                        &reg_sidebar,
                        ids::WORKSPACE_SIDEBAR,
                        "open",
                        Value::Bool(prev_open),
                        Value::Bool(open),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 3. Command Palette search query (SignalControl)
        let _ = register_signal_control(
            SignalControl::new("input", "query", store.palette_query)
                .id(ids::WORKSPACE_PALETTE_QUERY)
                .label("Command Palette Search")
                .action("clear", move |_| {
                    store.palette_query.set(String::new());
                    ActionOutcome::Ok
                }),
        );

        // 4. Universe Radar search query
        let reg_uni_q = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("input")
                .id(ids::WORKSPACE_UNIVERSE_QUERY)
                .label("Universe Radar Search")
                .state_fn(move || {
                    let query = untracked(|| store.universe_state.try_get())
                        .map(|s| s.query)
                        .unwrap_or_default();
                    BTreeMap::from([("query".to_owned(), Value::String(query))])
                })
                .action("setQuery", move |args: &[Value]| {
                    let Some(next_q) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected query string".to_owned());
                    };
                    let prev_q = untracked(|| store.universe_state.try_get())
                        .map(|s| s.query)
                        .unwrap_or_default();
                    store.set_universe_query(next_q.to_owned());
                    let cur_q = untracked(|| store.universe_state.try_get())
                        .map(|s| s.query)
                        .unwrap_or_default();
                    emit_if_changed(
                        &reg_uni_q,
                        ids::WORKSPACE_UNIVERSE_QUERY,
                        "query",
                        Value::String(prev_q),
                        Value::String(cur_q),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 5. Universe Screening Preset
        let reg_preset = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("select")
                .id(ids::WORKSPACE_UNIVERSE_PRESET)
                .label("Universe Screening Preset")
                .closed(true)
                .items(vec![
                    AgentItem::new("all-quality", "All Quality"),
                    AgentItem::new("high-roic", "High ROIC (>=20%)"),
                    AgentItem::new("low-sbc", "Low-SBC Cash Cows"),
                    AgentItem::new("strike-zone", "Strike Zone Discount"),
                ])
                .state_fn(move || {
                    let slug = untracked(|| store.universe_state.try_get())
                        .map(|s| s.preset.id_slug())
                        .unwrap_or("all-quality");
                    BTreeMap::from([("value".to_owned(), Value::String(slug.to_owned()))])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected universe preset string".to_owned());
                    };
                    let preset = match parse_universe_preset(raw) {
                        Ok(p) => p,
                        Err(err) => return ActionOutcome::Error(err),
                    };
                    let prev = untracked(|| store.universe_state.try_get())
                        .map(|s| s.preset.id_slug().to_owned())
                        .unwrap_or_else(|| "all-quality".to_owned());
                    store.apply_universe_preset(preset);
                    let next = preset.id_slug().to_owned();
                    emit_if_changed(
                        &reg_preset,
                        ids::WORKSPACE_UNIVERSE_PRESET,
                        "value",
                        Value::String(prev),
                        Value::String(next),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 6. Inbox Signal Filter
        let reg_inbox = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("tabs")
                .id(ids::WORKSPACE_INBOX_FILTER)
                .label("Inbox Signal Filter")
                .closed(true)
                .items(vec![
                    AgentItem::new("unread", "Unread"),
                    AgentItem::new("all", "All"),
                    AgentItem::new("discovery", "Quant Screen"),
                    AgentItem::new("ripple", "Ripple"),
                    AgentItem::new("strike_red", "Strike & Red"),
                    AgentItem::new("archived", "Archived"),
                ])
                .state_fn(move || {
                    let val = untracked(|| store.inbox_state.try_get())
                        .map(|s| inbox_filter_str(s.filter))
                        .unwrap_or("unread");
                    BTreeMap::from([("value".to_owned(), Value::String(val.to_owned()))])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected inbox filter string".to_owned());
                    };
                    let filter = match parse_inbox_filter(raw) {
                        Ok(f) => f,
                        Err(err) => return ActionOutcome::Error(err),
                    };
                    let prev = untracked(|| store.inbox_state.try_get())
                        .map(|s| inbox_filter_str(s.filter).to_owned())
                        .unwrap_or_else(|| "unread".to_owned());
                    store.set_inbox_filter(filter);
                    let next = inbox_filter_str(filter).to_owned();
                    emit_if_changed(
                        &reg_inbox,
                        ids::WORKSPACE_INBOX_FILTER,
                        "value",
                        Value::String(prev),
                        Value::String(next),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 7. Circle Basket Filter
        let reg_bkt = reg;
        let _ = register_control(
            ComponentDescriptor::new("select")
                .id(ids::WORKSPACE_BASKET_FILTER)
                .label("Circle Bucket Filter")
                .closed(true)
                .items(vec![
                    AgentItem::new("all", "All Buckets"),
                    AgentItem::new("core", "IN · Core Circle"),
                    AgentItem::new("watch", "WATCH · Watchlist"),
                    AgentItem::new("out", "OUT · Outside Circle"),
                    AgentItem::new("too_hard", "TOO HARD · Too Hard Pile"),
                ])
                .state_fn(move || {
                    let cur = untracked(|| store.basket_filter.try_get())
                        .flatten()
                        .map(bucket_wire_str)
                        .unwrap_or("all");
                    BTreeMap::from([("value".to_owned(), Value::String(cur.to_owned()))])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected bucket filter string".to_owned());
                    };
                    let target = if raw.trim().eq_ignore_ascii_case("all") {
                        None
                    } else {
                        match parse_bucket(raw) {
                            Ok(b) => Some(b),
                            Err(err) => return ActionOutcome::Error(err),
                        }
                    };
                    let prev = untracked(|| store.basket_filter.try_get())
                        .flatten()
                        .map(bucket_wire_str)
                        .unwrap_or("all")
                        .to_owned();
                    store.focus_basket(target);
                    let next = target.map(bucket_wire_str).unwrap_or("all").to_owned();
                    emit_if_changed(
                        &reg_bkt,
                        ids::WORKSPACE_BASKET_FILTER,
                        "value",
                        Value::String(prev),
                        Value::String(next),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );
    });
}

fn register_company_section(store: AppStore, registry: &AgentRegistry) {
    let reg = registry.clone();
    with_agent_scope(AgentScope::section("Company"), move || {
        // 1. Company View Tabs (closed + reveals + setOpen for overlay open/close synonyms)
        let reg_tabs = reg.clone();
        let reg_tabs_open = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("tabs")
                .id(ids::COMPANY_TABS)
                .label("Company View Tabs")
                .closed(true)
                .reveals(true)
                .items(vec![
                    AgentItem::new("financials_memo", "Financials & Memo"),
                    AgentItem::new("deep_research_alan", "Deep Research & Alan"),
                    AgentItem::new("xbrl_inspector", "XBRL Ledger"),
                ])
                .state_fn(move || {
                    let tab = untracked(|| store.company_view_tab.try_get()).unwrap_or_default();
                    let open = untracked(|| store.company_open.try_get()).unwrap_or(false);
                    let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    BTreeMap::from([
                        (
                            "value".to_owned(),
                            Value::String(company_view_tab_str(tab).to_owned()),
                        ),
                        ("open".to_owned(), Value::Bool(open)),
                        ("ticker".to_owned(), Value::String(ticker)),
                    ])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected company view tab string".to_owned());
                    };
                    let tab = match parse_company_view_tab(raw) {
                        Ok(t) => t,
                        Err(err) => return ActionOutcome::Error(err),
                    };
                    let prev = Value::String(
                        company_view_tab_str(
                            untracked(|| store.company_view_tab.try_get()).unwrap_or_default(),
                        )
                        .to_owned(),
                    );
                    store.company_view_tab.set(tab);
                    animate_shell_spring();
                    let next = Value::String(company_view_tab_str(tab).to_owned());
                    emit_if_changed(
                        &reg_tabs,
                        ids::COMPANY_TABS,
                        "value",
                        prev,
                        next,
                        "agent-action",
                    );
                    ActionOutcome::Ok
                })
                .action("setOpen", move |args: &[Value]| {
                    let Some(open) = args.first().and_then(Value::as_bool) else {
                        return ActionOutcome::Error(
                            "expected boolean for company open".to_owned(),
                        );
                    };
                    let prev = untracked(|| store.company_open.try_get()).unwrap_or(false);
                    if open {
                        let ticker =
                            untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                        if ticker.trim().is_empty() {
                            store.company_open.set(true);
                        } else {
                            let tab =
                                untracked(|| store.company_view_tab.try_get()).unwrap_or_default();
                            store.open_company(&ticker, tab);
                        }
                    } else {
                        store.close_company_overlay();
                    }
                    animate_shell_spring();
                    let next = untracked(|| store.company_open.try_get()).unwrap_or(false);
                    emit_if_changed(
                        &reg_tabs_open,
                        ids::COMPANY_TABS,
                        "open",
                        Value::Bool(prev),
                        Value::Bool(next),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 2. Active Company Ticker selector (opens Research Desk for a ticker)
        let reg_ticker = reg.clone();
        let reg_ticker_open = reg;
        let _ = register_control(
            ComponentDescriptor::new("combobox")
                .id(ids::COMPANY_TICKER)
                .label("Active Company Ticker")
                .items_fn(move || {
                    untracked(|| {
                        store.reports.with_untracked(|reps| {
                            reps.iter()
                                .map(|r| {
                                    AgentItem::new(
                                        r.ticker.clone(),
                                        format!("{} · {}", r.ticker, r.name),
                                    )
                                })
                                .collect()
                        })
                    })
                })
                .state_fn(move || {
                    let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    let open = untracked(|| store.company_open.try_get()).unwrap_or(false);
                    BTreeMap::from([
                        ("value".to_owned(), Value::String(ticker)),
                        ("open".to_owned(), Value::Bool(open)),
                    ])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected ticker string".to_owned());
                    };
                    let trimmed = raw.trim();
                    let prev = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    if trimmed.is_empty() {
                        store.close_company_overlay();
                    } else {
                        let tab =
                            untracked(|| store.company_view_tab.try_get()).unwrap_or_default();
                        let canonical = trimmed.to_ascii_uppercase();
                        store.open_company(&canonical, tab);
                    }
                    animate_shell_spring();
                    let next = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    emit_if_changed(
                        &reg_ticker,
                        ids::COMPANY_TICKER,
                        "value",
                        Value::String(prev),
                        Value::String(next),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                })
                .action("setOpen", move |args: &[Value]| {
                    let Some(open) = args.first().and_then(Value::as_bool) else {
                        return ActionOutcome::Error("expected boolean".to_owned());
                    };
                    let prev = untracked(|| store.company_open.try_get()).unwrap_or(false);
                    if open {
                        store.company_open.set(true);
                    } else {
                        store.close_company_overlay();
                    }
                    let next = untracked(|| store.company_open.try_get()).unwrap_or(false);
                    emit_if_changed(
                        &reg_ticker_open,
                        ids::COMPANY_TICKER,
                        "open",
                        Value::Bool(prev),
                        Value::Bool(next),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 3. TTM vs FY Valuation Basis switch (SignalControl)
        let _ = register_signal_control(
            SignalControl::new("switch", "checked", store.use_ttm_basis)
                .id(ids::COMPANY_BASIS)
                .label("Use TTM Valuation Basis"),
        );
    });
}

fn register_alan_section(store: AppStore, registry: &AgentRegistry) {
    let reg = registry.clone();
    with_agent_scope(AgentScope::section("Alan"), move || {
        // 1. Alan Stage Mode (closed + reveals + setValue + setOpen for select/open/close/toggle synonyms)
        let reg_stage_val = reg.clone();
        let reg_stage_open = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("tabs")
                .id(ids::ALAN_STAGE_MODE)
                .label("Alan Stage Mode")
                .closed(true)
                .reveals(true)
                .items(vec![
                    AgentItem::new("closed", "Closed"),
                    AgentItem::new("split", "Split"),
                    AgentItem::new("immersive", "Immersive"),
                ])
                .state_fn(move || {
                    let mode = untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default();
                    BTreeMap::from([
                        (
                            "value".to_owned(),
                            Value::String(alan_stage_mode_str(mode).to_owned()),
                        ),
                        ("open".to_owned(), Value::Bool(mode.is_open())),
                    ])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected Alan stage mode string".to_owned());
                    };
                    let mode = match parse_alan_stage_mode(raw) {
                        Ok(m) => m,
                        Err(err) => return ActionOutcome::Error(err),
                    };
                    let prev_mode =
                        untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default();
                    store.set_alan_stage_mode(mode);
                    animate_shell_spring();
                    let next_mode =
                        untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default();
                    emit_if_changed(
                        &reg_stage_val,
                        ids::ALAN_STAGE_MODE,
                        "value",
                        Value::String(alan_stage_mode_str(prev_mode).to_owned()),
                        Value::String(alan_stage_mode_str(next_mode).to_owned()),
                        "agent-action",
                    );
                    emit_if_changed(
                        &reg_stage_val,
                        ids::ALAN_STAGE_MODE,
                        "open",
                        Value::Bool(prev_mode.is_open()),
                        Value::Bool(next_mode.is_open()),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                })
                .action("setOpen", move |args: &[Value]| {
                    let Some(open) = args.first().and_then(Value::as_bool) else {
                        return ActionOutcome::Error("expected boolean for Alan open".to_owned());
                    };
                    let prev_mode =
                        untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default();
                    if open {
                        if !prev_mode.is_open() {
                            store.set_alan_stage_mode(AlanStageMode::Split);
                        }
                    } else {
                        store.close_alan_canvas();
                    }
                    animate_shell_spring();
                    let next_mode =
                        untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default();
                    emit_if_changed(
                        &reg_stage_open,
                        ids::ALAN_STAGE_MODE,
                        "open",
                        Value::Bool(prev_mode.is_open()),
                        Value::Bool(next_mode.is_open()),
                        "agent-action",
                    );
                    emit_if_changed(
                        &reg_stage_open,
                        ids::ALAN_STAGE_MODE,
                        "value",
                        Value::String(alan_stage_mode_str(prev_mode).to_owned()),
                        Value::String(alan_stage_mode_str(next_mode).to_owned()),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 2. Alan Canvas Tab (`interrogate` | `feynman`)
        let reg_canvas = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("tabs")
                .id(ids::ALAN_CANVAS_TAB)
                .label("Alan Canvas Tab")
                .closed(true)
                .reveals(true)
                .items(vec![
                    AgentItem::new("interrogate", "Interrogate"),
                    AgentItem::new("feynman", "Feynman"),
                ])
                .state_fn(move || {
                    let tab = untracked(|| store.alan_canvas_tab.try_get()).unwrap_or_default();
                    BTreeMap::from([(
                        "value".to_owned(),
                        Value::String(alan_canvas_tab_str(tab).to_owned()),
                    )])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected Alan canvas tab string".to_owned());
                    };
                    let tab = match parse_alan_canvas_tab(raw) {
                        Ok(t) => t,
                        Err(err) => return ActionOutcome::Error(err),
                    };
                    let prev = untracked(|| store.alan_canvas_tab.try_get()).unwrap_or_default();
                    store.set_alan_canvas_tab(tab);
                    animate_shell_spring();
                    let next = untracked(|| store.alan_canvas_tab.try_get()).unwrap_or_default();
                    emit_if_changed(
                        &reg_canvas,
                        ids::ALAN_CANVAS_TAB,
                        "value",
                        Value::String(alan_canvas_tab_str(prev).to_owned()),
                        Value::String(alan_canvas_tab_str(next).to_owned()),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 3. Alan Context Scope (`briefing:latest`, `portfolio`, `company:<TICKER>`, `industry:<SLUG>`)
        let reg_scope = reg;
        let _ = register_control(
            ComponentDescriptor::new("combobox")
                .id(ids::ALAN_SCOPE)
                .label("Alan Context Scope")
                .items_fn(move || {
                    let mut items = vec![
                        AgentItem::new("briefing:latest", "Briefing (Latest)"),
                        AgentItem::new("portfolio", "Portfolio"),
                    ];
                    let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    let clean_ticker = ticker.trim().to_ascii_uppercase();
                    if !clean_ticker.is_empty() {
                        items.push(AgentItem::new(
                            format!("company:{clean_ticker}"),
                            format!("Company · {clean_ticker}"),
                        ));
                    }
                    if let Some(slug) =
                        untracked(|| store.selected_industry_slug.try_get()).flatten()
                        && !slug.trim().is_empty()
                    {
                        items.push(AgentItem::new(
                            format!("industry:{}", slug.trim()),
                            format!("Industry · {}", slug.trim()),
                        ));
                    }
                    items
                })
                .state_fn(move || {
                    let scope = untracked(|| store.alan_scope.try_get())
                        .unwrap_or_else(|| AlanScope::Briefing("latest".to_owned()));
                    BTreeMap::from([("value".to_owned(), Value::String(format_alan_scope(&scope)))])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected Alan scope string".to_owned());
                    };
                    let parsed = match parse_alan_scope(raw) {
                        Ok(s) => s,
                        Err(err) => return ActionOutcome::Error(err),
                    };
                    let prev_scope = untracked(|| store.alan_scope.try_get())
                        .unwrap_or_else(|| AlanScope::Briefing("latest".to_owned()));
                    let prev_str = format_alan_scope(&prev_scope);
                    if untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default()
                        == AlanStageMode::Closed
                    {
                        set_alan_scope_preserving_closed(store, &parsed);
                    } else {
                        let tab = untracked(|| store.alan_canvas_tab.try_get()).unwrap_or_default();
                        store.open_alan_for_scope(parsed, tab);
                    }
                    let next_scope = untracked(|| store.alan_scope.try_get())
                        .unwrap_or_else(|| AlanScope::Briefing("latest".to_owned()));
                    let next_str = format_alan_scope(&next_scope);
                    emit_if_changed(
                        &reg_scope,
                        ids::ALAN_SCOPE,
                        "value",
                        Value::String(prev_str),
                        Value::String(next_str),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 4. Pin Alan Context switch (SignalControl)
        let _ = register_signal_control(
            SignalControl::new("switch", "checked", store.alan_context_pinned)
                .id(ids::ALAN_PIN)
                .label("Pin Alan Context"),
        );

        // 5. Alan Prompt Draft input (SignalControl)
        let _ = register_signal_control(
            SignalControl::new("input", "value", store.agent_input_draft)
                .id(ids::ALAN_PROMPT)
                .label("Alan Prompt Draft")
                .action("clear", move |_| {
                    store.agent_input_draft.set(String::new());
                    ActionOutcome::Ok
                }),
        );
    });
}

fn register_preferences_section(store: AppStore, registry: &AgentRegistry) {
    let reg = registry.clone();
    with_agent_scope(AgentScope::section("Preferences"), move || {
        // 1. Settings Modal open/close dialog
        let reg_open = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("dialog")
                .id(ids::PREFS_SETTINGS_OPEN)
                .label("Settings Modal")
                .reveals(true)
                .state_fn(move || {
                    let open = untracked(|| store.settings_open.try_get()).unwrap_or(false);
                    BTreeMap::from([("open".to_owned(), Value::Bool(open))])
                })
                .action("setOpen", move |args: &[Value]| {
                    let Some(open) = args.first().and_then(Value::as_bool) else {
                        return ActionOutcome::Error("expected boolean".to_owned());
                    };
                    let prev = untracked(|| store.settings_open.try_get()).unwrap_or(false);
                    if open {
                        store.open_settings();
                    } else {
                        store.close_settings();
                    }
                    let next = untracked(|| store.settings_open.try_get()).unwrap_or(false);
                    emit_if_changed(
                        &reg_open,
                        ids::PREFS_SETTINGS_OPEN,
                        "open",
                        Value::Bool(prev),
                        Value::Bool(next),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 2. Settings Category Tabs (`general` | `ai` | `data`)
        let reg_tab = reg;
        let _ = register_control(
            ComponentDescriptor::new("tabs")
                .id(ids::PREFS_SETTINGS_TAB)
                .label("Settings Tab")
                .closed(true)
                .reveals(true)
                .items(vec![
                    AgentItem::new("general", "General"),
                    AgentItem::new("ai", "AI"),
                    AgentItem::new("data", "Data"),
                ])
                .state_fn(move || {
                    let tab = untracked(|| store.settings_tab.try_get()).unwrap_or_default();
                    BTreeMap::from([(
                        "value".to_owned(),
                        Value::String(settings_tab_str(tab).to_owned()),
                    )])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected settings tab string".to_owned());
                    };
                    let tab = match parse_settings_tab(raw) {
                        Ok(t) => t,
                        Err(err) => return ActionOutcome::Error(err),
                    };
                    let prev = untracked(|| store.settings_tab.try_get()).unwrap_or_default();
                    store.set_settings_tab(tab);
                    let next = untracked(|| store.settings_tab.try_get()).unwrap_or_default();
                    emit_if_changed(
                        &reg_tab,
                        ids::PREFS_SETTINGS_TAB,
                        "value",
                        Value::String(settings_tab_str(prev).to_owned()),
                        Value::String(settings_tab_str(next).to_owned()),
                        "agent-action",
                    );
                    ActionOutcome::Ok
                }),
        );

        // 3. UI Language selector (SignalControl over UiLang)
        let _ = register_signal_control(
            SignalControl::new("select", "value", store.lang)
                .id(ids::PREFS_LANGUAGE)
                .label("UI Language")
                .closed(true)
                .items(vec![
                    AgentItem::new("zh", "中文"),
                    AgentItem::new("en", "English"),
                ]),
        );

        // 4. Alan Provider API Key input (secret-redacted SignalControl)
        let _ = register_signal_control(
            SignalControl::new("input", "value", store.alan_conn_api_key_draft)
                .id(ids::PREFS_ALAN_API_KEY)
                .label("Alan Provider API Key")
                .secret(true),
        );
    });
}

fn current_selected_bucket_value(store: AppStore) -> Value {
    let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
    if ticker.trim().is_empty() {
        return Value::Null;
    }
    untracked(|| {
        store.reports.with_untracked(|reps| {
            reps.iter()
                .find(|r| r.ticker.eq_ignore_ascii_case(ticker.trim()))
                .map(|r| Value::String(bucket_wire_str(r.bucket).to_owned()))
                .unwrap_or(Value::Null)
        })
    })
}

fn register_governance_section(store: AppStore, registry: &AgentRegistry) {
    let reg = registry.clone();
    with_agent_scope(AgentScope::section("Governance"), move || {
        // 1. Circle of Competence tier transition (confirm-gated per M3 Human Sovereignty rule)
        let reg_tier = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("select")
                .id(ids::GOV_CIRCLE_TIER)
                .label("Move Company Circle Tier")
                .closed(true)
                .confirm(
                    "Human Sovereignty: Confirm changing a company's Circle of Competence tier (IN / WATCH / OUT / TOO HARD). AI must never silently overwrite human judgment.",
                )
                .items(vec![
                    AgentItem::new("core", "IN · Core Circle"),
                    AgentItem::new("watch", "WATCH · Watchlist"),
                    AgentItem::new("out", "OUT · Outside Circle"),
                    AgentItem::new("too_hard", "TOO HARD · Too Hard Pile"),
                ])
                .state_fn(move || {
                    let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    BTreeMap::from([
                        ("value".to_owned(), current_selected_bucket_value(store)),
                        ("ticker".to_owned(), Value::String(ticker)),
                    ])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw_bucket) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected target bucket string".to_owned());
                    };
                    let target = match parse_bucket(raw_bucket) {
                        Ok(b) => b,
                        Err(err) => return ActionOutcome::Error(err),
                    };
                    let ticker = args
                        .get(1)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_ascii_uppercase)
                        .unwrap_or_else(|| {
                            untracked(|| store.selected_ticker.try_get())
                                .unwrap_or_default()
                                .trim()
                                .to_ascii_uppercase()
                        });
                    if ticker.is_empty() {
                        return ActionOutcome::Error(
                            "no target ticker selected for Circle tier transition".to_owned(),
                        );
                    }
                    let prev_bucket = untracked(|| {
                        store.reports.with_untracked(|reps| {
                            reps.iter()
                                .find(|r| r.ticker.eq_ignore_ascii_case(&ticker))
                                .map(|r| Value::String(bucket_wire_str(r.bucket).to_owned()))
                                .unwrap_or(Value::Null)
                        })
                    });
                    store.move_company_bucket(&ticker, target);
                    let actual_bucket = untracked(|| {
                        store.reports.with_untracked(|reps| {
                            reps.iter()
                                .find(|r| r.ticker.eq_ignore_ascii_case(&ticker))
                                .map(|r| r.bucket)
                        })
                    });
                    if actual_bucket != Some(target) {
                        return ActionOutcome::Error(format!(
                            "failed to move `{ticker}` to `{}` (company must exist in watchlist)",
                            bucket_wire_str(target)
                        ));
                    }
                    let next_bucket = Value::String(bucket_wire_str(target).to_owned());
                    emit_if_changed(
                        &reg_tier,
                        ids::GOV_CIRCLE_TIER,
                        "value",
                        prev_bucket,
                        next_bucket,
                        "agent-action",
                    );
                    reg_tier.emit_commit(ids::GOV_CIRCLE_TIER);
                    ActionOutcome::Ok
                }),
        );

        // 2. Confirm direct WATCH -> IN graduation bypassing 3-round Feynman Soft Gate
        let reg_grad = reg.clone();
        let _ = register_control(
            ComponentDescriptor::new("button")
                .id(ids::GOV_DIRECT_GRADUATION)
                .label("Confirm Direct WATCH -> IN Graduation")
                .confirm(
                    "Human Sovereignty: Confirm bypassing the 3-round Feynman Defense soft gate to graduate this company directly into Core Circle (IN).",
                )
                .state_fn(move || {
                    let pending = untracked(|| store.pending_graduation_ticker.try_get()).flatten();
                    let selected = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    BTreeMap::from([
                        ("pendingTicker".to_owned(), json!(pending)),
                        ("selectedTicker".to_owned(), Value::String(selected)),
                    ])
                })
                .action("press", move |args: &[Value]| {
                    let prev_pending =
                        untracked(|| store.pending_graduation_ticker.try_get()).flatten();
                    let ticker = args
                        .first()
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_ascii_uppercase)
                        .or_else(|| prev_pending.clone())
                        .or_else(|| {
                            let sel = untracked(|| store.selected_ticker.try_get())
                                .unwrap_or_default();
                            let trimmed = sel.trim();
                            (!trimmed.is_empty()).then(|| trimmed.to_ascii_uppercase())
                        });
                    let Some(ticker) = ticker else {
                        return ActionOutcome::Error(
                            "no pending or selected ticker to graduate".to_owned(),
                        );
                    };
                    store.confirm_direct_graduation(&ticker);
                    emit_if_changed(
                        &reg_grad,
                        ids::GOV_DIRECT_GRADUATION,
                        "pendingTicker",
                        json!(prev_pending),
                        Value::Null,
                        "agent-action",
                    );
                    reg_grad.emit_commit(ids::GOV_DIRECT_GRADUATION);
                    ActionOutcome::Ok
                }),
        );

        // 3. Remove company from Circle watchlist (confirm-gated)
        let reg_remove = reg;
        let _ = register_control(
            ComponentDescriptor::new("button")
                .id(ids::GOV_REMOVE_FROM_CIRCLE)
                .label("Remove Company From Circle")
                .confirm(
                    "Human Sovereignty: Confirm removing this company from your Circle watchlist (human dossiers and journal entries remain preserved on disk).",
                )
                .state_fn(move || {
                    let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    BTreeMap::from([("ticker".to_owned(), Value::String(ticker))])
                })
                .action("press", move |args: &[Value]| {
                    let ticker = args
                        .first()
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_ascii_uppercase)
                        .unwrap_or_else(|| {
                            untracked(|| store.selected_ticker.try_get())
                                .unwrap_or_default()
                                .trim()
                                .to_ascii_uppercase()
                        });
                    if ticker.is_empty() {
                        return ActionOutcome::Error(
                            "no target ticker specified to remove from Circle".to_owned(),
                        );
                    }
                    let prev = Value::String(ticker.clone());
                    store.remove_company_from_circle(&ticker);
                    let next = Value::String(
                        untracked(|| store.selected_ticker.try_get()).unwrap_or_default(),
                    );
                    emit_if_changed(
                        &reg_remove,
                        ids::GOV_REMOVE_FROM_CIRCLE,
                        "ticker",
                        prev,
                        next,
                        "agent-action",
                    );
                    reg_remove.emit_commit(ids::GOV_REMOVE_FROM_CIRCLE);
                    ActionOutcome::Ok
                }),
        );
    });
}

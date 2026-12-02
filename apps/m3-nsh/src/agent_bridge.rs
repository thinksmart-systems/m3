//! Semantic `nsh-agent/0.3` bridge for Project M3 (`apps/m3-nsh`).
//!
//! Provides an ambient [`AgentRegistry`] at the NSH app root via
//! [`nsh_ui_nsh::provide_agent_registry`] and registers M3's root workspace,
//! company, Alan, preference-modal, and human-sovereignty governance controls
//! bound to `nsh-core`'s `Owner` lifecycle (while domain subviews such as
//! `views::inbox` and `views::settings` register their own subtree controls locally).

use std::collections::BTreeMap;

use crate::components::animate_shell_spring;
use crate::control_ipc::{
    format_alan_scope, parse_alan_scope, parse_workspace_tab, set_alan_scope_preserving_closed,
    workspace_tab_str,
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
    ActOptions, ActionOutcome, AgentActionRequest, AgentChangeSource, AgentChoice, AgentItem,
    AgentRegistry, AgentScope, AllowDecision, ComponentDescriptor, MappedSignalControl,
    OffPageDescriptor, SignalControl, agent_choice, current_change_source, declare_agent_off_page,
    provide_agent_registry, register_control, register_mapped_signal_control,
    register_signal_control, with_agent_scope,
};
use serde_json::{Value, json};

agent_choice! {
    SettingsTab {
        General => ("general", "General"),
        Ai => ("ai", "AI"),
        Data => ("data", "Data"),
    }
}

agent_choice! {
    InboxFilter {
        Unread => ("unread", "Unread"),
        All => ("all", "All"),
        Discovery => ("discovery", "Quant Screen"),
        Ripple => ("ripple", "Ripple"),
        StrikeAndRedFlag => ("strike_red", "Strike & Red"),
        Archived => ("archived", "Archived"),
    }
}

agent_choice! {
    UniversePreset {
        AllQuality => ("all-quality", "All Quality"),
        HighRoicCompounders => ("high-roic", "High ROIC (>=20%)"),
        LowSbcCashCows => ("low-sbc", "Low-SBC Cash Cows"),
        StrikeZone => ("strike-zone", "Strike Zone Discount"),
    }
}

agent_choice! {
    CompanyViewTab {
        FinancialsMemo => ("financials_memo", "Financials & Memo"),
        DeepResearchAlan => ("deep_research_alan", "Deep Research & Alan"),
        XbrlInspector => ("xbrl_inspector", "XBRL Ledger"),
    }
}

agent_choice! {
    AlanStageMode {
        Closed => ("closed", "Closed"),
        Split => ("split", "Split"),
        Immersive => ("immersive", "Immersive"),
    }
}

agent_choice! {
    AlanCanvasTab {
        Interrogate => ("interrogate", "Interrogate"),
        Feynman => ("feynman", "Feynman"),
    }
}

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

/// Dispatches an `nsh-agent/0.3` IPC request on the NSH engine thread with M3's
/// fail-closed `confirm` policy, minting stateless two-phase `confirmToken`
/// challenges over IPC (`AllowDecision::RequireConfirmation`).
pub fn dispatch_agent_ipc_request(registry: &AgentRegistry, req: &IpcRequest) -> IpcResponse {
    if req.method == "act" {
        match serde_json::from_value::<nsh_ui_agent::ipc::ActParams>(req.params.clone()) {
            Ok(params) => {
                let decider = |auth_req: &AgentActionRequest| {
                    if auth_req.confirm.is_some() {
                        AllowDecision::RequireConfirmation
                    } else {
                        AllowDecision::Allow
                    }
                };
                let act_res = registry.act_batch(
                    &params.steps,
                    ActOptions {
                        allow_decision: Some(&decider),
                        continue_on_error: params.continue_on_error,
                        ..Default::default()
                    },
                );
                return match serde_json::to_value(act_res) {
                    Ok(val) => IpcResponse::ok(req.id.clone(), val),
                    Err(err) => IpcResponse::err(
                        req.id.clone(),
                        "internal-error",
                        format!("encode act result: {err}"),
                    ),
                };
            }
            Err(err) => {
                return IpcResponse::err(
                    req.id.clone(),
                    "invalid-request",
                    format!("Invalid act params: {err}"),
                );
            }
        }
    }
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

        // Cold-start `offPage` declaration for Inbox's local filter tabs before `inbox_view` mounts.
        with_agent_scope(
            AgentScope::new().reveal_by(ids::WORKSPACE_TABS, "inbox"),
            || {
                let _ = declare_agent_off_page(
                    OffPageDescriptor::new("tabs")
                        .id(ids::WORKSPACE_INBOX_FILTER)
                        .label("Inbox Signal Filter")
                        .closed(true)
                        .items(InboxFilter::agent_items()),
                );
            },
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
                .items(UniversePreset::agent_items())
                .state_fn(move || {
                    let slug = untracked(|| store.universe_state.try_get())
                        .map(|s| s.preset.to_wire())
                        .unwrap_or("all-quality");
                    BTreeMap::from([("value".to_owned(), Value::String(slug.to_owned()))])
                })
                .action("setValue", move |args: &[Value]| {
                    let Some(raw) = args.first().and_then(Value::as_str) else {
                        return ActionOutcome::Error("expected universe preset string".to_owned());
                    };
                    let Some(preset) = UniversePreset::from_wire(raw) else {
                        return ActionOutcome::Error(format!("unknown universe preset `{raw}`"));
                    };
                    let prev = untracked(|| store.universe_state.try_get())
                        .map(|s| s.preset.to_wire().to_owned())
                        .unwrap_or_else(|| "all-quality".to_owned());
                    store.apply_universe_preset(preset);
                    let next = preset.to_wire().to_owned();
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

        // 6. Circle Basket Filter (Inbox Signal Filter migrated locally to `views::inbox`)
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
        // 1. Company View Tabs (AgentChoice + MappedSignalControl + setOpen for overlay synonyms)
        let reg_tabs_open = reg.clone();
        let _ = register_mapped_signal_control(
            MappedSignalControl::from_choice("tabs", "value", store.company_view_tab)
                .id(ids::COMPANY_TABS)
                .label("Company View Tabs")
                .reveals(true)
                .extra_state_fn(move || {
                    let open = untracked(|| store.company_open.try_get()).unwrap_or(false);
                    let ticker = untracked(|| store.selected_ticker.try_get()).unwrap_or_default();
                    BTreeMap::from([
                        ("open".to_owned(), Value::Bool(open)),
                        ("ticker".to_owned(), Value::String(ticker)),
                    ])
                })
                .on_set(move |tab| {
                    store.company_view_tab.set(tab);
                    animate_shell_spring();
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
        // 1. Alan Stage Mode (AgentChoice + MappedSignalControl + setOpen for synonyms)
        let reg_stage_open = reg.clone();
        let _ = register_mapped_signal_control(
            MappedSignalControl::from_choice("tabs", "value", store.alan_stage_mode)
                .id(ids::ALAN_STAGE_MODE)
                .label("Alan Stage Mode")
                .reveals(true)
                .extra_state_fn(move || {
                    let mode = untracked(|| store.alan_stage_mode.try_get()).unwrap_or_default();
                    BTreeMap::from([("open".to_owned(), Value::Bool(mode.is_open()))])
                })
                .on_set(move |mode| {
                    store.set_alan_stage_mode(mode);
                    animate_shell_spring();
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
                    ActionOutcome::Ok
                }),
        );

        // 2. Alan Canvas Tab (`interrogate` | `feynman`) via AgentChoice
        let _ = register_mapped_signal_control(
            MappedSignalControl::from_choice("tabs", "value", store.alan_canvas_tab)
                .id(ids::ALAN_CANVAS_TAB)
                .label("Alan Canvas Tab")
                .reveals(true)
                .on_set(move |tab| {
                    store.set_alan_canvas_tab(tab);
                    animate_shell_spring();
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
    let reg_open = registry.clone();
    with_agent_scope(AgentScope::section("Preferences"), move || {
        // Settings Modal open/close dialog (inner Settings Tab, Language, API Key moved locally to `views::settings`)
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

        // Cold-start `offPage` declarations so Preferences controls are discoverable and
        // auto-revealable BEFORE the Settings modal is opened for the first time.
        with_agent_scope(
            AgentScope::new().reveal_by(ids::PREFS_SETTINGS_OPEN, true),
            || {
                let _ = declare_agent_off_page(
                    OffPageDescriptor::new("tabs")
                        .id(ids::PREFS_SETTINGS_TAB)
                        .label("Settings Tab")
                        .closed(true)
                        .reveals(true)
                        .items(SettingsTab::agent_items()),
                );
                let _ = declare_agent_off_page(
                    OffPageDescriptor::new("select")
                        .id(ids::PREFS_LANGUAGE)
                        .label("UI Language")
                        .closed(true)
                        .items(vec![
                            AgentItem::new("zh", "中文"),
                            AgentItem::new("en", "English"),
                        ]),
                );
                let _ = declare_agent_off_page(
                    OffPageDescriptor::new("input")
                        .id(ids::PREFS_ALAN_API_KEY)
                        .label("Alan Provider API Key")
                        .secret(true),
                );
            },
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

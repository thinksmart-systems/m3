//! Semantic `nsh-agent/0.3` bridge for Project M3 (`apps/m3-nsh`).
//!
//! Coordinates root registration and composable Headless Parts via `nsh-ui-sdk` v0.7.0
//! (`use_*_parts`, `auto_observe`, reactive `offPage` lifecycle), binding UI views
//! directly onto the same controller handles used by Agents.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::components::animate_shell_spring;
use crate::control_ipc::{parse_workspace_tab, workspace_tab_str};
use crate::stores::{AppStore, InboxFilter, UniversePreset};
use crate::views::baskets::{bucket_wire_str, parse_bucket};
use crate::views::settings::SettingsPreferencesParts;
use nsh_core::prelude::{provide_context, try_os, untracked, use_context};
use nsh_ui_agent::ipc::dispatch_request;
use nsh_ui_agent::{IpcRequest, IpcResponse};
use nsh_ui_nsh::{
    ActOptions, ActionOutcome, AgentActionRequest, AgentChoice, AgentItem, AgentRegistry,
    AgentScope, AgentSelectBinding, AgentTextBinding, AllowDecision, ComponentDescriptor,
    DialogParts, OffPageDescriptor, SelectParts, SelectPartsConfig, SignalControl, SwitchParts,
    TabsParts, provide_agent_registry, register_control, register_signal_control,
    use_agent_registry, use_agent_select, use_agent_tabs, use_agent_text, use_select_parts,
    with_agent_scope,
};
use serde_json::Value;

pub type SettingsSyncFn = Rc<dyn Fn(bool)>;

/// Shared headless UI/Agent parts controllers provided via `nsh-core` context.
#[derive(Clone, Default)]
pub struct M3PartsContext {
    pub workspace_basket_filter: Option<SelectParts>,
    pub company_tabs: Option<TabsParts>,
    pub company_basis: Option<SwitchParts>,
    pub alan_canvas_tabs: Option<TabsParts>,
    pub alan_pin: Option<SwitchParts>,
    pub settings_dialog: Option<DialogParts>,
    pub settings_preferences: Rc<RefCell<Option<SettingsPreferencesParts>>>,
    pub sync_settings_preferences: Option<SettingsSyncFn>,
}

/// Returns the ambient [`M3PartsContext`] installed on the root owner, if present.
pub fn use_m3_parts() -> M3PartsContext {
    use_context::<M3PartsContext>().unwrap_or_default()
}

/// Stable semantic control identifiers preserved for agents and scripts.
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

/// Provides an ambient [`AgentRegistry`] (reusing an existing harness registry
/// if already active) and [`M3PartsContext`] on the root owner, mounting M3's semantic controls.
pub fn install_agent_bridge(store: AppStore) -> AgentRegistry {
    let registry = use_agent_registry().unwrap_or_else(|| {
        let fresh = AgentRegistry::new();
        provide_agent_registry(fresh.clone());
        fresh
    });

    let settings_preferences = Rc::new(RefCell::new(None));
    let workspace_basket_filter = register_workspace_section(store);
    let (company_tabs, company_basis) = crate::views::company::register_company_controls(store);
    let (alan_canvas_tabs, alan_pin) = crate::views::agent::register_alan_controls(store);
    let (settings_dialog, sync_settings_preferences) =
        crate::views::settings::register_settings_modal_layer(
            store,
            Rc::clone(&settings_preferences),
        );
    crate::views::baskets::register_governance_controls(store);

    provide_context(M3PartsContext {
        workspace_basket_filter: Some(workspace_basket_filter),
        company_tabs: Some(company_tabs),
        company_basis: Some(company_basis),
        alan_canvas_tabs: Some(alan_canvas_tabs),
        alan_pin: Some(alan_pin),
        settings_dialog: Some(settings_dialog),
        settings_preferences,
        sync_settings_preferences: Some(sync_settings_preferences),
    });

    registry
}

/// Dispatches an IPC request with fail-closed two-phase `confirmToken` minting on guarded controls.
pub fn dispatch_agent_ipc_request(registry: &AgentRegistry, req: &IpcRequest) -> IpcResponse {
    if req.method == "act" {
        return match serde_json::from_value::<nsh_ui_agent::ipc::ActParams>(req.params.clone()) {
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
                serde_json::to_value(act_res)
                    .map(|val| IpcResponse::ok(req.id.clone(), val))
                    .unwrap_or_else(|err| {
                        IpcResponse::err(
                            req.id.clone(),
                            "internal-error",
                            format!("encode act result: {err}"),
                        )
                    })
            }
            Err(err) => IpcResponse::err(
                req.id.clone(),
                "invalid-request",
                format!("Invalid act params: {err}"),
            ),
        };
    }
    dispatch_request(registry, req, None)
}

fn current_workspace_tab_value(store: AppStore) -> &'static str {
    if untracked(|| store.settings_open.try_get()).unwrap_or(false) {
        "settings"
    } else {
        workspace_tab_str(untracked(|| store.active_tab.try_get()).unwrap_or_default())
    }
}

fn register_workspace_section(store: AppStore) -> SelectParts {
    with_agent_scope(AgentScope::section("Workspace"), move || {
        let _ = use_agent_tabs(
            AgentSelectBinding::tabs(
                ids::WORKSPACE_TABS,
                "Workspace Tabs",
                vec![
                    AgentItem::new("inbox", "Briefing Inbox"),
                    AgentItem::new("universe", "Universe Radar"),
                    AgentItem::new("industry", "Industry Research"),
                    AgentItem::new("baskets", "Circle Overview"),
                    AgentItem::new("journal", "Decision Journal"),
                    AgentItem::new("settings", "Settings"),
                ],
                move || current_workspace_tab_value(store).to_owned(),
                move |raw| {
                    let tab = parse_workspace_tab(raw)?;
                    store.open_tab(tab);
                    if try_os().is_some() {
                        animate_shell_spring();
                    }
                    Ok(())
                },
            )
            .off_page_for(
                "inbox",
                OffPageDescriptor::new("tabs")
                    .id(ids::WORKSPACE_INBOX_FILTER)
                    .label("Inbox Signal Filter")
                    .closed(true)
                    .items(InboxFilter::agent_items()),
            ),
        );

        let _ = register_control(
            ComponentDescriptor::new("disclosure")
                .id(ids::WORKSPACE_SIDEBAR)
                .label("Navigation Sidebar")
                .auto_observe(true)
                .controlled_keys(["open"])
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
                    store.alan_sidebar_auto_collapsed.set(false);
                    store.sidebar_collapsed.set(!open);
                    if try_os().is_some() {
                        animate_shell_spring();
                    }
                    ActionOutcome::Ok
                }),
        );

        let _ = register_signal_control(
            SignalControl::new("input", "query", store.palette_query)
                .id(ids::WORKSPACE_PALETTE_QUERY)
                .label("Command Palette Search")
                .action("clear", move |_| {
                    store.palette_query.set(String::new());
                    ActionOutcome::Ok
                }),
        );

        let _ = use_agent_text(
            AgentTextBinding::search(
                ids::WORKSPACE_UNIVERSE_QUERY,
                "Universe Radar Search",
                move || {
                    untracked(|| store.universe_state.try_get())
                        .map(|s| s.query)
                        .unwrap_or_default()
                },
                move |next_q| {
                    store.set_universe_query(next_q.to_owned());
                    Ok(())
                },
            )
            .component("input"),
        );

        let _ = use_agent_select(AgentSelectBinding::select(
            ids::WORKSPACE_UNIVERSE_PRESET,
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

        use_select_parts(SelectPartsConfig::new(
            ids::WORKSPACE_BASKET_FILTER,
            "Circle Bucket Filter",
            vec![
                AgentItem::new("all", "All Buckets"),
                AgentItem::new("core", "IN · Core Circle"),
                AgentItem::new("watch", "WATCH · Watchlist"),
                AgentItem::new("out", "OUT · Outside Circle"),
                AgentItem::new("too_hard", "TOO HARD · Too Hard Pile"),
            ],
            move || {
                Some(
                    untracked(|| store.basket_filter.try_get())
                        .flatten()
                        .map(bucket_wire_str)
                        .unwrap_or("all")
                        .to_owned(),
                )
            },
            move |raw| {
                let target = if raw.trim().eq_ignore_ascii_case("all") {
                    None
                } else {
                    Some(parse_bucket(raw)?)
                };
                store.focus_basket(target);
                Ok(())
            },
        ))
    })
}

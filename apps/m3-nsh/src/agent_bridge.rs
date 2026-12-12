//! Thin `nsh-agent/0.3` coordinator for Project M3 (`apps/m3-nsh`), powered by `nsh-ui-sdk`.
//!
//! All 22 semantic controls live in their owning view modules via `use_*_parts`,
//! `use_part`, and `use_revealed_scope_unit`, leaving this file as a pure
//! coordinator + IPC dispatcher with zero manual shadow registration.

use crate::stores::AppStore;
use nsh_ui_sdk::nsh_ui_agent::{IpcRequest, IpcResponse};
use nsh_ui_sdk::{AgentRegistry, dispatch_ipc_request, fail_closed_confirm_policy, use_agent_root};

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

/// Ensures an ambient [`AgentRegistry`] & [`nsh_ui_sdk::AgentLayerStack`] exist on
/// the root owner and mounts M3's declarative semantic Parts from their owning views.
pub fn install_agent_bridge(store: AppStore) -> AgentRegistry {
    let registry = use_agent_root();

    crate::app::register_shell_controls(store);
    crate::views::universe::register_universe_controls(store);
    crate::views::baskets::register_baskets_controls(store);
    crate::views::company::register_company_controls(store);
    crate::views::agent::register_alan_controls(store);
    crate::views::settings::register_settings_controls(store);

    registry
}

/// Dispatches an IPC request with fail-closed two-phase `confirmToken` minting on guarded controls.
pub fn dispatch_agent_ipc_request(registry: &AgentRegistry, req: &IpcRequest) -> IpcResponse {
    dispatch_ipc_request(registry, req, Some(&fail_closed_confirm_policy()))
}

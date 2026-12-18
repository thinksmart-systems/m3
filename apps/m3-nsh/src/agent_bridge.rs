//! Thin `nsh-agent/0.3` coordinator for Project M3 (`apps/m3-nsh`), powered by `nsh-ui-sdk`.
//!
//! All 24 semantic controls live in their owning view modules (and shell co-use helpers)
//! via `use_*_parts`, `use_part`, and `use_revealed_scope_unit`, leaving this file as a pure
//! coordinator + IPC dispatcher with zero manual shadow registration.

use crate::stores::AppStore;
use nsh_core::prelude::{provide_context, try_os, untracked, use_context};
use nsh_ui_sdk::nsh_ui_agent::{IpcRequest, IpcResponse};
use nsh_ui_sdk::{
    AgentRegistry, AgentScope, ButtonPartsConfig, DisclosurePartsConfig, LiveAgentBridge,
    dispatch_ipc_request, fail_closed_confirm_policy, use_agent_root, use_button_parts,
    use_disclosure_parts, use_live_agent_bridge, with_agent_scope,
};

/// Stable semantic control identifiers preserved for agents and scripts.
pub mod ids {
    pub const WORKSPACE_TABS: &str = "m3.workspace.tabs";
    pub const WORKSPACE_SIDEBAR: &str = "m3.workspace.sidebar";
    pub const WORKSPACE_PALETTE: &str = "m3.workspace.palette";
    pub const WORKSPACE_PALETTE_QUERY: &str = "m3.workspace.palette_query";
    pub const WORKSPACE_RELOAD: &str = "m3.workspace.reload";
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

/// Registers co-use shell controls (`Command Palette` disclosure and `Reload Workspace` button)
/// so agents can open/close the palette and refresh local workspace state over `nsh-agent/0.3`
/// without stealing OS focus, mouse cursor, or keyboard input.
fn register_co_use_shell_controls(store: AppStore) {
    with_agent_scope(AgentScope::section("Workspace"), move || {
        let _ = use_disclosure_parts(DisclosurePartsConfig::new(
            ids::WORKSPACE_PALETTE,
            "Command Palette",
            move || untracked(|| store.palette_open.try_get()).unwrap_or(false),
            move |open| {
                if open {
                    store.open_palette();
                } else {
                    store.close_palette();
                }
                if try_os().is_some() {
                    crate::components::animate_shell_spring();
                }
                Ok(())
            },
        ));

        let _ = use_button_parts(ButtonPartsConfig::new(
            ids::WORKSPACE_RELOAD,
            "Reload Workspace",
            move || {
                store.reload_all();
                Ok(())
            },
        ));
    });
}

/// Ensures an ambient [`AgentRegistry`], [`nsh_ui_sdk::AgentLayerStack`], and lifecycle-aware
/// [`LiveAgentBridge`] exist on the root owner and mounts M3's declarative semantic Parts from
/// their owning views.
///
/// The returned [`LiveAgentBridge`] automatically detaches when the root owner cleans up,
/// protecting out-of-process or embedded callers from stale/re-entrant dispatch.
pub fn install_live_agent_bridge(store: AppStore) -> (AgentRegistry, LiveAgentBridge) {
    let bridge = use_live_agent_bridge();
    let registry = use_agent_root();
    provide_context(bridge.clone());
    let _ = crate::agent_presence::install_agent_presence();

    crate::app::register_shell_controls(store);
    register_co_use_shell_controls(store);
    crate::views::universe::register_universe_controls(store);
    crate::views::baskets::register_baskets_controls(store);
    crate::views::company::register_company_controls(store);
    crate::views::agent::register_alan_controls(store);
    crate::views::settings::register_settings_controls(store);

    (registry, bridge)
}

/// Ensures an ambient [`AgentRegistry`] & [`nsh_ui_sdk::AgentLayerStack`] exist on
/// the root owner and mounts M3's declarative semantic Parts from their owning views.
pub fn install_agent_bridge(store: AppStore) -> AgentRegistry {
    install_live_agent_bridge(store).0
}

/// Returns the ambient [`LiveAgentBridge`] installed by [`install_live_agent_bridge`], if any.
pub fn live_agent_bridge_context() -> Option<LiveAgentBridge> {
    use_context::<LiveAgentBridge>()
}

/// Dispatches an IPC request with fail-closed two-phase `confirmToken` minting on guarded controls.
pub fn dispatch_agent_ipc_request(registry: &AgentRegistry, req: &IpcRequest) -> IpcResponse {
    if req.method == "act" {
        nsh_ui_sdk::with_agent_action_guard(|| {
            dispatch_ipc_request(registry, req, Some(&fail_closed_confirm_policy()))
        })
    } else {
        dispatch_ipc_request(registry, req, Some(&fail_closed_confirm_policy()))
    }
}

/// Dispatches an IPC request while enforcing [`LiveAgentBridge`] attachment when provided.
///
/// If the root owner has cleaned up and detached the bridge, fails closed with `"unavailable"`
/// instead of touching stale reactive signals.
pub fn dispatch_live_agent_ipc_request(
    registry: &AgentRegistry,
    live_bridge: Option<&LiveAgentBridge>,
    req: &IpcRequest,
) -> IpcResponse {
    if let Some(bridge) = live_bridge
        && !bridge.is_attached()
    {
        return IpcResponse::err(req.id.clone(), "unavailable", "LiveAgentBridge is detached");
    }
    dispatch_agent_ipc_request(registry, req)
}

#[cfg(test)]
mod live_bridge_tests {
    use super::{ids, install_live_agent_bridge, live_agent_bridge_context};
    use crate::stores::{AppStore, WorkspaceTab};
    use m3_core::store::WorkspacePaths;
    use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
    use nsh_core::prelude::{px, size};
    use nsh_core::{ApproxTextEngine, Core, Op};
    use nsh_ui_sdk::nsh_ui_agent::AgentStep;
    use nsh_ui_sdk::{LiveBridgeError, LiveSnapshotOptions};

    #[test]
    fn live_agent_bridge_snapshots_acts_and_detaches_on_root_cleanup() {
        let dir = std::env::temp_dir().join(format!(
            "m3_live_bridge_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let init_res = m3_core::app_config::ensure_initialized_workspace(&dir);
        assert!(init_res.is_ok(), "init workspace failed: {init_res:?}");

        let paths = WorkspacePaths::from_root(dir.clone());
        let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
        let apply_res = core.apply(Op::Rust(RustOp {
            call: 1,
            run: RustCall::Op(Box::new(move |_| {
                let (owner, (store, bridge, ctx_attached)) = create_root(move || {
                    let store = AppStore::new(paths);
                    let (_registry, bridge) = install_live_agent_bridge(store);
                    let ctx_attached = live_agent_bridge_context().is_some_and(|b| b.is_attached());
                    (store, bridge, ctx_attached)
                });

                assert!(
                    ctx_attached,
                    "LiveAgentBridge should be provided in context"
                );
                assert!(bridge.is_attached());

                let workspace_controls =
                    bridge.snapshot(LiveSnapshotOptions::default().with_section("Workspace"));
                assert!(
                    workspace_controls.as_ref().is_ok_and(|items| {
                        items
                            .iter()
                            .any(|c| c.test_id.as_deref() == Some(ids::WORKSPACE_TABS))
                    }),
                    "expected workspace tabs in Workspace snapshot: {workspace_controls:?}"
                );

                let act_res = bridge
                    .act(&[AgentStep::new(ids::WORKSPACE_TABS, "select").with_arg("journal")]);
                assert!(
                    act_res
                        .as_ref()
                        .is_ok_and(|steps| steps.len() == 1 && steps[0].ok),
                    "expected live bridge action to succeed: {act_res:?}"
                );
                assert_eq!(store.active_tab.get_untracked(), WorkspaceTab::Journal);

                // Agent opening the Command Palette must not steal human input focus.
                let open_pal_res = bridge.act(&[AgentStep::new(ids::WORKSPACE_PALETTE, "open")]);
                assert!(
                    open_pal_res
                        .as_ref()
                        .is_ok_and(|steps| steps.len() == 1 && steps[0].ok),
                    "expected live bridge palette open to succeed: {open_pal_res:?}"
                );
                assert!(store.palette_open.get_untracked());
                assert!(
                    !store.palette_auto_focus.get_untracked(),
                    "agent-opened palette must suppress auto_focus"
                );
                store.close_palette();
                store.open_palette();
                assert!(
                    store.palette_auto_focus.get_untracked(),
                    "human-opened palette should still auto_focus"
                );

                owner.dispose();
                assert!(!bridge.is_attached());
                assert_eq!(
                    bridge.snapshot(LiveSnapshotOptions::default()),
                    Err(LiveBridgeError::Detached)
                );

                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }));
        assert!(
            apply_res.is_ok(),
            "reactive runtime apply failed: {apply_res:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

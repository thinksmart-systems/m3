#![deny(unsafe_code)]

//! NSH 0.10.0 cross-platform UI crate for Project M3.

pub mod agent_bridge;
pub mod agent_presence;
pub mod app;
pub mod components;
pub mod control_ipc;
pub mod format;
pub mod frame_telemetry;
pub mod icons;
pub mod palette;
#[allow(unsafe_code)]
pub mod platform_desktop;
pub mod stores;
pub mod theme;
pub mod views;

#[cfg(test)]
mod b6_native_e2e_tests;
#[cfg(test)]
mod backup_tests;
#[cfg(test)]
mod control_ipc_tests;
#[cfg(test)]
mod discovery_tests;
#[cfg(test)]
mod m2_tests;
#[cfg(test)]
mod tests;

use nsh_core::prelude::*;

/// Registers `App` for NSH runners and app bundling (`nsh.json`).
#[native_module("m3/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

/// Application root mounted by NSH across desktop and future iOS targets.
#[component]
pub fn App() -> impl IntoElement {
    app::render_app_root()
}

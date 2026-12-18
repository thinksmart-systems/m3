//! Calm institutional Obsidian virtual cursor overlay for Human-Agent Co-use.
//!
//! Mounts `nsh-ui-sdk`'s [`AgentPresenceOverlay`] at the M3 window root with
//! strict `PointerEvents::None` and `focusable(false)` so human pointer and
//! keyboard input pass through uninterrupted while `nsh-agent/0.3` actions
//! highlight targeted controls in-process.

use crate::theme::{
    BG_COMMAND_CARD, BG_SHELL, EMERALD_BAND, EMERALD_FG, FONT_MONO_TERM, INK_PRIMARY, TEXT_2XS,
};
use nsh_core::prelude::{
    AdaptiveColor, FontWeight, Interactive, ParentElement, PointerEvents, Styled, View, px, rgb,
    rgba, text, view,
};
use nsh_ui_sdk::{
    AgentCursorShape, AgentCursorState, AgentCursorStyle, AgentFallbackCorner,
    AgentPresenceOverlay, AgentPresencePhase, AgentPresenceStore, DEFAULT_IDLE_TIMEOUT,
    use_agent_presence,
};

/// Returns M3's calm institutional Obsidian [`AgentCursorStyle`] tokens.
pub fn m3_cursor_style() -> AgentCursorStyle {
    AgentCursorStyle::default()
        .accent_hex(EMERALD_FG)
        .border_width(1.0)
        .corner_radius(6.0)
        .highlight_padding(3.0)
        .shape(AgentCursorShape::Arrow)
        .fallback_corner(AgentFallbackCorner::BottomRight)
        .idle_timeout(DEFAULT_IDLE_TIMEOUT)
}

/// Ensures the ambient [`AgentPresenceStore`] is initialized and subscribed to the
/// root `AgentRegistry`.
pub fn install_agent_presence() -> AgentPresenceStore {
    let store = use_agent_presence();
    store.set_idle_timeout(m3_cursor_style().idle_timeout);
    store
}

/// Formats a compact, redacted institutional pill caption (`M3 Agent · ...`).
pub fn format_m3_caption(cursor: &AgentCursorState) -> String {
    let raw_actor = cursor.actor.name.trim();
    let actor = if raw_actor.is_empty() || raw_actor.eq_ignore_ascii_case("agent") {
        "M3 Agent"
    } else {
        raw_actor
    };
    let label = cursor
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let detail = cursor
        .detail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let action = cursor.action.trim();

    match (label, detail, action.is_empty()) {
        (Some(lbl), Some(det), _) => format!("{actor} · {lbl} · {det}"),
        (Some(lbl), None, false) => format!("{actor} · {lbl} · {action}"),
        (Some(lbl), None, true) => format!("{actor} · {lbl}"),
        (None, Some(det), false) => format!("{actor} · {action} · {det}"),
        (None, Some(det), true) => format!("{actor} · {det}"),
        (None, None, false) => format!("{actor} · {action}"),
        (None, None, true) => actor.to_owned(),
    }
}

/// Mounts the full-window, click-through M3 [`AgentPresenceOverlay`].
pub fn render_agent_presence_overlay() -> View {
    let presence = install_agent_presence();
    let style = m3_cursor_style();
    AgentPresenceOverlay::new(presence)
        .style(style.clone())
        .render_cursor(move |cursor| render_m3_cursor(cursor, &style))
        .into_view()
}

fn parse_color_hint(hint: &str) -> Option<u32> {
    let trimmed = hint.trim();
    let hex = trimmed
        .strip_prefix('#')
        .or_else(|| trimmed.strip_prefix("0x"))
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn resolve_accent_hex(cursor: &AgentCursorState, style: &AgentCursorStyle) -> u32 {
    cursor
        .actor
        .color_hint
        .as_deref()
        .and_then(parse_color_hint)
        .unwrap_or(style.accent_hex)
}

fn render_pointer_marker(accent_hex: u32) -> View {
    view()
        .w(px(8.0))
        .h(px(8.0))
        .bg(rgb(accent_hex))
        .border(px(1.0))
        .border_color(rgb(BG_SHELL))
        .rounded(px(2.0))
        .pointer_events(PointerEvents::None)
        .focusable(false)
}

fn render_obsidian_pill(accent_hex: u32, caption: String) -> View {
    let accent = AdaptiveColor::from(rgb(accent_hex));
    view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .bg(rgba(BG_COMMAND_CARD))
        .border(px(1.0))
        .border_color(accent.opacity(0.65))
        .rounded(px(6.0))
        .px(px(7.0))
        .py(px(2.5))
        .shadow_sm()
        .pointer_events(PointerEvents::None)
        .focusable(false)
        .child(
            view()
                .w(px(5.0))
                .h(px(5.0))
                .rounded_full()
                .bg(rgb(accent_hex))
                .pointer_events(PointerEvents::None)
                .focusable(false),
        )
        .child(
            text(caption)
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_2XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(INK_PRIMARY))
                .pointer_events(PointerEvents::None),
        )
}

fn render_m3_cursor(cursor: &AgentCursorState, style: &AgentCursorStyle) -> View {
    let accent_hex = resolve_accent_hex(cursor, style);
    let accent = AdaptiveColor::from(rgb(accent_hex));
    let caption = format_m3_caption(cursor);
    let opacity = match cursor.phase {
        AgentPresencePhase::Acting => 1.0,
        AgentPresencePhase::Hovering => 0.9,
        AgentPresencePhase::Settled => 0.78,
        AgentPresencePhase::Idle => 0.0,
    };

    let Some(bounds) = cursor.bounds else {
        return view()
            .absolute()
            .right(px(14.0))
            .bottom(px(14.0))
            .opacity(opacity)
            .transition_all()
            .pointer_events(PointerEvents::None)
            .focusable(false)
            .child(render_obsidian_pill(accent_hex, caption));
    };

    let pad = style.highlight_padding;
    let ring_x = (bounds.x - pad).max(0.0);
    let ring_y = (bounds.y - pad).max(0.0);
    let ring_w = (bounds.width + pad * 2.0).max(1.0);
    let ring_h = (bounds.height + pad * 2.0).max(1.0);
    let pointer_x = (bounds.x + bounds.width - 4.0).max(0.0);
    let pointer_y = (bounds.y + bounds.height - 4.0).max(0.0);

    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::None)
        .focusable(false)
        .child(
            view()
                .absolute()
                .left(px(ring_x))
                .top(px(ring_y))
                .w(px(ring_w))
                .h(px(ring_h))
                .border(px(style.border_width))
                .border_color(accent)
                .bg(rgba(EMERALD_BAND))
                .rounded(px(style.corner_radius))
                .opacity(opacity)
                .transition_all()
                .pointer_events(PointerEvents::None)
                .focusable(false),
        )
        .child(
            view()
                .absolute()
                .left(px(pointer_x))
                .top(px(pointer_y))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .opacity(opacity)
                .transition_all()
                .pointer_events(PointerEvents::None)
                .focusable(false)
                .child(render_pointer_marker(accent_hex))
                .child(render_obsidian_pill(accent_hex, caption)),
        )
}

#[cfg(test)]
mod tests {
    use super::{format_m3_caption, m3_cursor_style};
    use crate::agent_bridge::{dispatch_live_agent_ipc_request, ids, install_live_agent_bridge};
    use crate::stores::{AppStore, WorkspaceTab};
    use m3_core::store::WorkspacePaths;
    use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
    use nsh_core::prelude::{px, size};
    use nsh_core::{ApproxTextEngine, Core, Op};
    use nsh_ui_sdk::nsh_ui_agent::IpcRequest;
    use nsh_ui_sdk::{AgentActor, AgentCursorState, AgentPresencePhase, use_agent_presence_store};
    use serde_json::json;

    #[test]
    fn use_agent_presence_receives_ipc_act_events_and_redacts_secrets() {
        let dir = std::env::temp_dir().join(format!(
            "m3_agent_presence_test_{}_{}",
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
                let (owner, (store, registry, bridge, presence)) = create_root(move || {
                    let store = AppStore::new(paths);
                    let (registry, bridge) = install_live_agent_bridge(store);
                    let presence = use_agent_presence_store();
                    (store, registry, bridge, presence)
                });

                assert!(presence.is_some(), "use_agent_presence should be installed");
                let Some(presence) = presence else {
                    return Ok(Box::new(()) as Box<dyn ToJs>);
                };
                assert!(presence.active_cursors().is_empty());

                // Dispatch a standard nsh-agent/0.3 `act` IPC request selecting Journal tab.
                let act_req = IpcRequest::new(
                    1,
                    "act",
                    json!({
                        "steps": [
                            {
                                "ref": ids::WORKSPACE_TABS,
                                "action": "select",
                                "args": ["journal"]
                            }
                        ]
                    }),
                );
                let resp = dispatch_live_agent_ipc_request(&registry, Some(&bridge), &act_req);
                assert!(resp.ok, "expected IPC act to succeed: {resp:?}");
                assert_eq!(store.active_tab.get_untracked(), WorkspaceTab::Journal);

                let active = presence.active_cursors();
                assert_eq!(active.len(), 1, "expected one active agent cursor");
                let cursor = &active[0];
                assert_eq!(cursor.action, "select");
                assert_eq!(cursor.label.as_deref(), Some("Workspace Tabs"));
                assert_eq!(cursor.detail.as_deref(), Some("journal"));
                assert_ne!(cursor.phase, AgentPresencePhase::Idle);
                assert_eq!(
                    format_m3_caption(cursor),
                    "M3 Agent · Workspace Tabs · journal"
                );

                // Secret control actions must never leak secret values into cursor detail.
                let secret_req = IpcRequest::new(
                    2,
                    "act",
                    json!({
                        "steps": [
                            {
                                "ref": ids::PREFS_ALAN_API_KEY,
                                "action": "setValue",
                                "args": ["sk-secret-do-not-display"]
                            }
                        ]
                    }),
                );
                let secret_resp =
                    dispatch_live_agent_ipc_request(&registry, Some(&bridge), &secret_req);
                assert!(
                    secret_resp.ok,
                    "expected secret IPC act to succeed: {secret_resp:?}"
                );
                let secret_cursor = presence.cursor_for(&cursor.actor.id);
                assert!(
                    secret_cursor.is_some(),
                    "cursor should update for secret control"
                );
                if let Some(secret_cursor) = secret_cursor {
                    assert!(
                        secret_cursor.detail.is_none(),
                        "secret control detail must be redacted: {secret_cursor:?}"
                    );
                    assert!(
                        !format_m3_caption(&secret_cursor).contains("sk-secret-do-not-display"),
                        "caption must never contain secret value"
                    );
                }

                owner.dispose();
                assert!(
                    presence.active_cursors().is_empty(),
                    "owner cleanup must clear presence cursors"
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

    #[test]
    fn format_m3_caption_uses_m3_agent_default_and_preserves_named_actors() {
        let style = m3_cursor_style();
        assert_eq!(style.border_width, 1.0);

        let default_cursor = AgentCursorState {
            actor: AgentActor::default(),
            target_ref: Some(ids::WORKSPACE_RELOAD.to_owned()),
            label: Some("Reload Workspace".to_owned()),
            section: Some("Workspace".to_owned()),
            action: "press".to_owned(),
            detail: None,
            phase: AgentPresencePhase::Acting,
            bounds: None,
            active: true,
            seq: 1,
        };
        assert_eq!(
            format_m3_caption(&default_cursor),
            "M3 Agent · Reload Workspace · press"
        );

        let custom_cursor = AgentCursorState {
            actor: AgentActor::new("alan-1", "Alan Research"),
            detail: Some("MSFT".to_owned()),
            ..default_cursor
        };
        assert_eq!(
            format_m3_caption(&custom_cursor),
            "Alan Research · Reload Workspace · MSFT"
        );
    }
}

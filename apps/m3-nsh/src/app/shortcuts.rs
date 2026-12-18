//! Global and single-key keyboard shortcuts for the M3 shell.

use crate::components::animate_shell_spring;
use crate::palette::{
    build_palette_items_from_store, execute_palette_action, visible_palette_items_for,
};
use crate::stores::{
    AlanCanvasTab, AlanScope, AlanStageMode, AppStore, CompanyViewTab, WorkspaceTab,
};
use m3_core::lake_l1::SignalStatus;
use nsh_core::keymap::When;
use nsh_core::prelude::*;

fn step_palette_cursor(store: AppStore, delta: isize) {
    let all = build_palette_items_from_store(store);
    let q = store.palette_query.get_untracked();
    let exp = store.palette_expanded_groups.get_untracked();
    let len = visible_palette_items_for(&all, &q, &exp).len();
    if len > 0 {
        store.palette_cursor.update(|c| {
            *c = (*c as isize + delta).rem_euclid(len as isize) as usize;
        });
    }
}

pub(super) fn register_keyboard_shortcuts(store: AppStore) {
    // Global Cmd/Mod shortcuts (safe across Input focus via When::Auto; never bind reserved keys!)
    on_key("mod+1", move |_| store.open_tab(WorkspaceTab::Inbox));
    on_key("mod+2", move |_| store.open_tab(WorkspaceTab::Universe));
    on_key("mod+3", move |_| store.open_tab(WorkspaceTab::Industry));
    on_key("mod+4", move |_| store.focus_basket(None));
    on_key("mod+5", move |_| store.open_tab(WorkspaceTab::Journal));
    on_key("mod+,", move |_| {
        animate_shell_spring();
        store.toggle_settings();
    });
    on_key("mod+b", move |_| {
        animate_shell_spring();
        store.toggle_sidebar();
    });
    on_key("mod+\\", move |_| {
        animate_shell_spring();
        store.toggle_sidebar();
    });
    on_key("mod+k", move |_| {
        animate_shell_spring();
        store.toggle_palette();
    });
    on_key("mod+l", move |_| {
        animate_shell_spring();
        store.toggle_alan_split();
    });
    on_key("mod+shift+l", move |_| {
        animate_shell_spring();
        store.toggle_alan_immersive();
    });
    on_key("mod+r", move |_| store.start_sync());
    on_key("mod+shift+r", move |_| store.trigger_l1_catchup());
    on_key("mod+[", move |_| store.close_company_overlay());

    // Escape closes palette even when its native Input has focus (IME composition still takes priority)
    on_key_with(
        "escape",
        KeyOptions {
            when: When::Always,
            repeat: false,
            pass_through: false,
            ..Default::default()
        },
        move |_| {
            store.cmd_held.set(false);
            if let Some(layers) = nsh_ui_sdk::use_layer_stack()
                && layers
                    .dismiss_top(nsh_ui_sdk::nsh_ui_behaviors::LayerDismissReason::EscapeKey)
                    .is_some()
            {
                return;
            }
            if store.pending_graduation_ticker.get_untracked().is_some() {
                animate_shell_spring();
                store.cancel_graduation_gate();
                return;
            }
            if store.alan_stage_mode.get_untracked() == AlanStageMode::Immersive {
                animate_shell_spring();
                store.set_alan_stage_mode(AlanStageMode::Split);
                return;
            }
            if store.company_open.get_untracked() {
                store.close_company_overlay();
                return;
            }
            match store.active_tab.get_untracked() {
                WorkspaceTab::Inbox => {
                    let cur = store.inbox_state.get_untracked().filter;
                    if cur != crate::stores::InboxFilter::Unread {
                        store.set_inbox_filter(crate::stores::InboxFilter::Unread);
                    }
                }
                WorkspaceTab::Baskets => {
                    if store.basket_filter.get_untracked().is_some()
                        || store.circle_filter.get_untracked().is_some()
                        || store.status_filter.get_untracked()
                            != crate::stores::StatusQuickFilter::All
                    {
                        store.basket_filter.set(None);
                        store.circle_filter.set(None);
                        store
                            .status_filter
                            .set(crate::stores::StatusQuickFilter::All);
                        store.baskets_cursor_index.set(0);
                    }
                }
                WorkspaceTab::Universe => {
                    let q = store.universe_state.get_untracked().query;
                    if !q.is_empty() {
                        store.set_universe_query(String::new());
                    } else {
                        store.open_tab(WorkspaceTab::Baskets);
                    }
                }
                WorkspaceTab::Industry | WorkspaceTab::Settings => {
                    store.open_tab(WorkspaceTab::Inbox);
                }
                WorkspaceTab::Journal => {
                    store.open_tab(WorkspaceTab::Baskets);
                }
            }
        },
    );

    // Palette arrow & Ctrl+J/K (Ctrl+N/P) navigation while palette is open
    for (key, delta) in [
        ("up", -1isize),
        ("down", 1isize),
        ("ctrl+k", -1isize),
        ("ctrl+j", 1isize),
        ("ctrl+p", -1isize),
        ("ctrl+n", 1isize),
    ] {
        on_key_with(
            key,
            KeyOptions {
                when: When::Always,
                repeat: true,
                pass_through: false,
                ..Default::default()
            },
            move |_| {
                if store.palette_open.get_untracked() {
                    step_palette_cursor(store, delta);
                    return;
                }
                if key.starts_with("ctrl+") {
                    return;
                }
                if !store.company_open.get_untracked() {
                    match store.active_tab.get_untracked() {
                        WorkspaceTab::Inbox => store.step_inbox_cursor(delta),
                        WorkspaceTab::Universe => store.step_universe_cursor(delta),
                        WorkspaceTab::Baskets => {
                            let len = store.visible_linear_tickers().len();
                            if len > 0 {
                                store.baskets_cursor_index.update(|c| {
                                    *c =
                                        (*c as isize + delta).clamp(0, (len - 1) as isize) as usize;
                                });
                            }
                        }
                        _ => {}
                    }
                }
            },
        );
    }

    // Single-key triage & navigation shortcuts strictly gated with When::NotEditing (IME-safe!)
    let not_editing = KeyOptions {
        when: When::NotEditing,
        repeat: false,
        pass_through: false,
        ..Default::default()
    };

    on_key_with("j", not_editing, move |_| {
        if store.palette_open.get_untracked() {
            step_palette_cursor(store, 1);
            return;
        }
        if store.company_open.get_untracked() {
            store.step_selected_company(1);
            return;
        }
        match store.active_tab.get_untracked() {
            WorkspaceTab::Inbox => store.step_inbox_cursor(1),
            WorkspaceTab::Universe => store.step_universe_cursor(1),
            WorkspaceTab::Baskets => {
                let len = store.visible_linear_tickers().len();
                if len > 0 {
                    store
                        .baskets_cursor_index
                        .update(|c| *c = (*c + 1).min(len - 1));
                }
            }
            _ => {}
        }
    });

    on_key_with("k", not_editing, move |_| {
        if store.palette_open.get_untracked() {
            step_palette_cursor(store, -1);
            return;
        }
        if store.company_open.get_untracked() {
            store.step_selected_company(-1);
            return;
        }
        match store.active_tab.get_untracked() {
            WorkspaceTab::Inbox => store.step_inbox_cursor(-1),
            WorkspaceTab::Universe => store.step_universe_cursor(-1),
            WorkspaceTab::Baskets => {
                store
                    .baskets_cursor_index
                    .update(|c| *c = c.saturating_sub(1));
            }
            _ => {}
        }
    });

    on_key_with("w", not_editing, move |_| {
        if !store.company_open.get_untracked()
            && store.active_tab.get_untracked() == WorkspaceTab::Inbox
            && let Some(sig) = store.active_inbox_signal()
        {
            store.triage_inbox_signal(&sig.signal_id, SignalStatus::Watch, true, false);
        }
    });

    on_key_with("x", not_editing, move |_| {
        if !store.company_open.get_untracked()
            && store.active_tab.get_untracked() == WorkspaceTab::Inbox
            && let Some(sig) = store.active_inbox_signal()
        {
            store.triage_inbox_signal(&sig.signal_id, SignalStatus::TooHard, false, false);
        }
    });

    on_key_with("e", not_editing, move |_| {
        if !store.company_open.get_untracked()
            && store.active_tab.get_untracked() == WorkspaceTab::Inbox
            && let Some(sig) = store.active_inbox_signal()
        {
            store.triage_inbox_signal(&sig.signal_id, SignalStatus::Archived, false, false);
        }
    });

    on_key_with("u", not_editing, move |_| {
        if !store.company_open.get_untracked()
            && store.active_tab.get_untracked() == WorkspaceTab::Inbox
        {
            if let Some(sig) = store.active_inbox_signal() {
                store.triage_inbox_signal(&sig.signal_id, SignalStatus::Unread, false, false);
            }
        } else {
            store.open_tab(WorkspaceTab::Universe);
        }
    });

    on_key_with("d", not_editing, move |_| {
        if store.company_open.get_untracked() {
            store.company_view_tab.set(CompanyViewTab::FinancialsMemo);
            return;
        }
        if store.active_tab.get_untracked() == WorkspaceTab::Inbox
            && let Some(sig) = store.active_inbox_signal()
        {
            store.triage_inbox_signal(&sig.signal_id, SignalStatus::Researching, false, true);
        }
    });

    on_key_with("r", not_editing, move |_| {
        if store.company_open.get_untracked() {
            return;
        }
        match store.active_tab.get_untracked() {
            WorkspaceTab::Inbox => store.start_l1_catchup(false),
            WorkspaceTab::Universe => store.reload_universe_from_lake(),
            _ => {}
        }
    });

    on_key_with("enter", not_editing, move |_| {
        if store.palette_open.get_untracked() {
            let all = build_palette_items_from_store(store);
            let q = store.palette_query.get_untracked();
            let exp = store.palette_expanded_groups.get_untracked();
            let visible = visible_palette_items_for(&all, &q, &exp);
            let idx = store
                .palette_cursor
                .get_untracked()
                .min(visible.len().saturating_sub(1));
            if let Some(item) = visible.get(idx) {
                animate_shell_spring();
                execute_palette_action(store, item.action.clone());
            }
            return;
        }
        if store.company_open.get_untracked() {
            return;
        }
        match store.active_tab.get_untracked() {
            WorkspaceTab::Inbox => {
                if let Some(sig) = store.active_inbox_signal() {
                    store.open_inbox_signal_target(&sig.primary_ticker);
                }
            }
            WorkspaceTab::Baskets => {
                let tickers = store.visible_linear_tickers();
                let idx = store.baskets_cursor_index.get_untracked();
                if let Some(t) = tickers.get(idx) {
                    store.open_company(t, CompanyViewTab::FinancialsMemo);
                }
            }
            WorkspaceTab::Universe => {
                if let Some(row) = store.universe_selected_row.get_untracked() {
                    let exists = store.reports.with_untracked(|reps| {
                        reps.iter()
                            .any(|r| r.ticker.eq_ignore_ascii_case(&row.ticker))
                    });
                    if exists {
                        store.open_company(&row.ticker, CompanyViewTab::FinancialsMemo);
                    }
                }
            }
            _ => {}
        }
    });

    on_key_with("/", not_editing, move |_| {
        animate_shell_spring();
        store.toggle_palette();
    });

    on_key_with("v", not_editing, move |_| {
        if !store.company_open.get_untracked()
            && store.active_tab.get_untracked() == WorkspaceTab::Baskets
        {
            store.toggle_baskets_view();
        }
    });

    on_key_with("s", not_editing, move |_| {
        if !store.company_open.get_untracked()
            && store.active_tab.get_untracked() == WorkspaceTab::Industry
        {
            store.start_themes_sync();
        }
    });

    on_key_with("t", not_editing, move |_| {
        if store.company_open.get_untracked() {
            store.toggle_basis();
        }
    });

    on_key_with("i", not_editing, move |_| {
        if store.company_open.get_untracked() {
            store.toggle_inspector();
        }
    });

    on_key_with("a", not_editing, move |_| {
        animate_shell_spring();
        if store.company_open.get_untracked() {
            let ticker = store
                .selected_ticker
                .get_untracked()
                .trim()
                .to_ascii_uppercase();
            let scope = if ticker.is_empty() {
                AlanScope::Portfolio
            } else {
                AlanScope::Company(ticker)
            };
            store.open_alan_for_scope(scope, AlanCanvasTab::Interrogate);
        } else if store.active_tab.get_untracked() == WorkspaceTab::Baskets {
            let tickers = store.visible_linear_tickers();
            let idx = store.baskets_cursor_index.get_untracked();
            if let Some(t) = tickers.get(idx) {
                store.open_company(t, CompanyViewTab::FinancialsMemo);
                store.open_alan_for_scope(
                    AlanScope::Company(t.trim().to_ascii_uppercase()),
                    AlanCanvasTab::Interrogate,
                );
            }
        } else {
            store.toggle_alan_split();
        }
    });
}

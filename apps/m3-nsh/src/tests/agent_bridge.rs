use super::*;

#[test]
fn agent_bridge_snapshot_and_query_expose_sections_items_and_guardrails() {
    use crate::agent_bridge::{ids, install_agent_bridge};
    use nsh_ui_sdk::{
        AgentQueryOptions, AgentSnapshotOptions, ObserveOptions, REDACTED, use_agent_registry,
    };
    use std::sync::{Arc, Mutex};

    let root = temp_workspace("agent_bridge_snapshot_query");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || {
            let store = AppStore::new(paths);
            let registry = install_agent_bridge(store);
            let _inbox = crate::views::inbox::inbox_view(store);
            (store, registry)
        },
        move |(store, registry)| {
            assert!(
                use_agent_registry().is_some(),
                "install_agent_bridge must provide ambient AgentRegistry"
            );
            store.open_settings();

            // Seed a sensitive API key draft and subscribe to verify redaction on both snapshot and observe.
            let secret_events = Arc::new(Mutex::new(Vec::new()));
            let secret_events_cb = Arc::clone(&secret_events);
            let _obs = registry.observe(
                move |ch| {
                    secret_events_cb
                        .lock()
                        .expect("secret_events")
                        .push(ch.clone());
                },
                ObserveOptions {
                    section: Some("Preferences".to_owned()),
                    ..Default::default()
                },
            );
            store
                .alan_conn_api_key_draft
                .set("sk-live-super-secret-token".to_owned());

            let snap = registry.snapshot(&AgentSnapshotOptions::default());
            assert!(
                snap.len() >= 15,
                "expected full M3 control surface in snapshot"
            );

            // All five sections are present.
            for expected_section in ["Workspace", "Company", "Alan", "Preferences", "Governance"] {
                assert!(
                    snap.iter()
                        .any(|c| c.section.as_deref() == Some(expected_section)),
                    "missing section `{expected_section}` in snapshot"
                );
            }

            // Workspace Tabs metadata & items.
            let ws_tabs = snap
                .iter()
                .find(|c| c.label.as_deref() == Some("Workspace Tabs"))
                .expect("Workspace Tabs control");
            assert_eq!(ws_tabs.component, "tabs");
            assert_eq!(ws_tabs.section.as_deref(), Some("Workspace"));
            assert_eq!(ws_tabs.reveals, Some(true));
            assert_eq!(
                ws_tabs.state.get("value"),
                Some(&serde_json::json!("inbox"))
            );
            let ws_items = ws_tabs.items.as_ref().expect("workspace tab items");
            assert_eq!(ws_items.len(), 6);
            assert!(ws_items.iter().any(|i| i.value == "universe"));

            // Company View Tabs metadata & items.
            let co_tabs = snap
                .iter()
                .find(|c| c.label.as_deref() == Some("Company View Tabs"))
                .expect("Company View Tabs control");
            assert_eq!(co_tabs.reveals, Some(true));
            assert_eq!(co_tabs.section.as_deref(), Some("Company"));
            assert_eq!(co_tabs.items.as_ref().map(Vec::len), Some(3));

            // Alan Stage Mode exposes both `setValue` and `setOpen` for synonyms.
            let alan_mode = snap
                .iter()
                .find(|c| c.label.as_deref() == Some("Alan Stage Mode"))
                .expect("Alan Stage Mode control");
            assert_eq!(alan_mode.reveals, Some(true));
            assert!(alan_mode.actions.iter().any(|a| a == "setValue"));
            assert!(alan_mode.actions.iter().any(|a| a == "setOpen"));

            // Secret redaction on Alan Provider API Key in snapshot and observe.
            let api_key = snap
                .iter()
                .find(|c| c.label.as_deref() == Some("Alan Provider API Key"))
                .expect("Alan Provider API Key control");
            assert_eq!(api_key.section.as_deref(), Some("Preferences"));
            assert_eq!(
                api_key.state.get("value"),
                Some(&serde_json::json!(REDACTED))
            );
            let act_secret = registry.act(
                &[
                    nsh_ui_sdk::AgentStep::new("Alan Provider API Key", "setValue")
                        .with_arg("sk-agent-injected-secret"),
                ],
                None,
            );
            assert!(act_secret[0].ok);
            assert_eq!(
                store.alan_conn_api_key_draft.get_untracked(),
                "sk-agent-injected-secret"
            );
            let recorded_secret = secret_events.lock().expect("secret_events");
            let key_change = recorded_secret
                .iter()
                .find(|c| c.id == ids::PREFS_ALAN_API_KEY)
                .expect("observed secret change");
            assert_eq!(key_change.value, serde_json::json!(REDACTED));
            assert_eq!(key_change.previous, serde_json::json!(REDACTED));

            // Governance controls all carry explicit Human Sovereignty `confirm` guardrails.
            let gov_controls: Vec<_> = snap
                .iter()
                .filter(|c| c.section.as_deref() == Some("Governance"))
                .collect();
            assert!(gov_controls.len() >= 3);
            for c in gov_controls {
                assert!(
                    c.confirm
                        .as_deref()
                        .is_some_and(|p| p.contains("Human Sovereignty")),
                    "Governance control {:?} must require Human Sovereignty confirmation",
                    c.label
                );
            }

            // `query()` filters by section, component, and `within` item text.
            let alan_q = registry.query(&AgentQueryOptions {
                section: Some("Alan".to_owned()),
                ..Default::default()
            });
            assert!(alan_q.components.len() >= 5);
            assert!(
                alan_q
                    .components
                    .iter()
                    .all(|c| c.section.as_deref() == Some("Alan"))
            );

            let tabs_q = registry.query(&AgentQueryOptions {
                component: Some("tabs".to_owned()),
                ..Default::default()
            });
            assert!(tabs_q.components.len() >= 5);
            assert!(tabs_q.components.iter().all(|c| c.component == "tabs"));

            let radar_items = registry.query(&AgentQueryOptions {
                within: Some("Workspace Tabs".to_owned()),
                text: Some("radar".to_owned()),
                ..Default::default()
            });
            let items = radar_items.items.expect("within item search result");
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].value, "universe");
            assert_eq!(items[0].label, "Universe Radar");

            // Verify Owner disposal tears down registered controls cleanly.
            let (temp_owner, temp_reg) = create_root(move || install_agent_bridge(store));
            assert!(
                !temp_reg
                    .snapshot(&AgentSnapshotOptions::default())
                    .is_empty()
            );
            temp_owner.dispose();
            assert!(
                temp_reg
                    .snapshot(&AgentSnapshotOptions::default())
                    .is_empty()
            );
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn agent_bridge_act_drives_tabs_and_alan_with_synonyms_and_emits_agent_changes() {
    use crate::agent_bridge::{ids, install_agent_bridge};
    use nsh_ui_sdk::{AgentChangeSource, AgentErrorCode, AgentStep, ObserveOptions};
    use std::sync::{Arc, Mutex};

    let root = temp_workspace("agent_bridge_act_synonyms");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || {
            let store = AppStore::new(paths);
            let registry = install_agent_bridge(store);
            let _inbox = crate::views::inbox::inbox_view(store);
            (store, registry)
        },
        move |(store, registry)| {
            store.open_settings();
            let changes = Arc::new(Mutex::new(Vec::new()));
            let changes_cb = Arc::clone(&changes);
            let _obs = registry.observe(
                move |ch| {
                    changes_cb.lock().expect("changes").push(ch.clone());
                },
                ObserveOptions::default(),
            );

            // 1. WorkspaceTab via `select` synonym + closed-item rejection.
            let res = registry.act(
                &[
                    AgentStep::new("Workspace Tabs", "select").with_arg("universe"),
                    AgentStep::new("Workspace Tabs", "select").with_arg("nonexistent_tab"),
                ],
                None,
            );
            assert!(res[0].ok, "select universe should succeed: {:?}", res[0]);
            assert_eq!(store.active_tab.get_untracked(), WorkspaceTab::Universe);
            assert!(!res[1].ok);
            assert_eq!(
                res[1].error,
                Some(AgentErrorCode::InvalidOption("nonexistent_tab".to_owned()))
            );

            // 2. CompanyViewTab via `open`, `select`, and `close` synonyms.
            let res_co = registry.act(
                &[
                    AgentStep::new("Company View Tabs", "open"),
                    AgentStep::new("Company View Tabs", "select").with_arg("xbrl_inspector"),
                    AgentStep::new("Company View Tabs", "close"),
                ],
                None,
            );
            assert!(res_co.iter().all(|r| r.ok), "company steps: {res_co:?}");
            assert_eq!(
                store.company_view_tab.get_untracked(),
                CompanyViewTab::XbrlInspector
            );
            assert!(!store.company_open.get_untracked());

            // 3. AlanStageMode via `open` (Closed -> Split), `select` ("immersive"), and `close`.
            let res_alan_open = registry.act(&[AgentStep::new("Alan Stage Mode", "open")], None);
            assert!(res_alan_open[0].ok);
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Split);

            let res_alan_imm = registry.act(
                &[
                    AgentStep::new("Alan Stage Mode", "select").with_arg("immersive"),
                    AgentStep::new("Alan Canvas Tab", "select").with_arg("feynman"),
                    AgentStep::new("Pin Alan Context", "toggle"),
                    AgentStep::new("Alan Prompt Draft", "setValue")
                        .with_arg("Verify ROIC durability"),
                ],
                None,
            );
            assert!(
                res_alan_imm.iter().all(|r| r.ok),
                "alan immersive steps: {res_alan_imm:?}"
            );
            assert_eq!(
                store.alan_stage_mode.get_untracked(),
                AlanStageMode::Immersive
            );
            assert_eq!(
                store.alan_canvas_tab.get_untracked(),
                AlanCanvasTab::Feynman
            );
            assert!(store.alan_context_pinned.get_untracked());
            assert_eq!(
                store.agent_input_draft.get_untracked(),
                "Verify ROIC durability"
            );

            let res_alan_close = registry.act(&[AgentStep::new("Alan Stage Mode", "close")], None);
            assert!(res_alan_close[0].ok);
            assert_eq!(store.alan_stage_mode.get_untracked(), AlanStageMode::Closed);

            // 4. Verify ObservedChange records carry `source == AgentChangeSource::Agent`.
            let recorded = changes.lock().expect("changes");
            assert!(recorded.iter().any(|c| {
                c.id == ids::WORKSPACE_TABS
                    && c.key == "value"
                    && c.previous == serde_json::json!("inbox")
                    && c.value == serde_json::json!("universe")
                    && c.source == AgentChangeSource::Agent
            }));
            assert!(recorded.iter().any(|c| {
                c.id == ids::COMPANY_TABS
                    && c.key == "value"
                    && c.value == serde_json::json!("xbrl_inspector")
                    && c.source == AgentChangeSource::Agent
            }));
            assert!(recorded.iter().any(|c| {
                c.id == ids::ALAN_STAGE_MODE
                    && c.key == "value"
                    && c.value == serde_json::json!("split")
                    && c.source == AgentChangeSource::Agent
            }));
            assert!(recorded.iter().any(|c| {
                c.id == ids::ALAN_STAGE_MODE
                    && c.key == "value"
                    && c.value == serde_json::json!("immersive")
                    && c.source == AgentChangeSource::Agent
            }));
            assert!(recorded.iter().any(|c| {
                c.id == ids::ALAN_STAGE_MODE
                    && c.key == "value"
                    && c.value == serde_json::json!("closed")
                    && c.source == AgentChangeSource::Agent
            }));
            assert!(recorded.iter().any(|c| {
                c.id == ids::ALAN_PIN
                    && c.key == "checked"
                    && c.value == serde_json::json!(true)
                    && c.source == AgentChangeSource::Agent
            }));
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn agent_bridge_confirm_gated_governance_fails_closed_and_succeeds_when_approved() {
    use crate::agent_bridge::{ids, install_agent_bridge};
    use nsh_ui_sdk::{
        AgentActionRequest, AgentChangeSource, AgentErrorCode, AgentStep, ObserveOptions,
    };
    use std::sync::{Arc, Mutex};

    let root = temp_workspace("agent_bridge_confirm_gate");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || {
            let store = AppStore::new(paths);
            store.promote_ticker_to_watch(
                "COST",
                Some("Costco Wholesale Corp."),
                Some("0000909832"),
                Some("Retail"),
            );
            store.open_company("COST", CompanyViewTab::FinancialsMemo);
            store.pending_graduation_ticker.set(Some("COST".to_owned()));
            let registry = install_agent_bridge(store);
            (store, registry)
        },
        move |(store, registry)| {
            let changes = Arc::new(Mutex::new(Vec::new()));
            let changes_cb = Arc::clone(&changes);
            let _obs = registry.observe(
                move |ch| {
                    changes_cb.lock().expect("changes").push(ch.clone());
                },
                ObserveOptions {
                    section: Some("Governance".to_owned()),
                    ..Default::default()
                },
            );

            // 1. Fail closed when `allow` is `None`.
            let step_move = AgentStep::new("Move Company Circle Tier", "setValue").with_arg("core");
            let denied_none = registry.act(std::slice::from_ref(&step_move), None);
            assert!(!denied_none[0].ok);
            assert_eq!(
                denied_none[0].error,
                Some(AgentErrorCode::ConfirmationDenied)
            );
            assert_eq!(
                store.reports.with_untracked(|r| {
                    r.iter().find(|x| x.ticker == "COST").map(|x| x.bucket)
                }),
                Some(Bucket::Watch)
            );

            // 2. Fail closed when `allow` returns `false`.
            let reject_all = |_req: &AgentActionRequest| false;
            let denied_false = registry.act(std::slice::from_ref(&step_move), Some(&reject_all));
            assert!(!denied_false[0].ok);
            assert_eq!(
                denied_false[0].error,
                Some(AgentErrorCode::ConfirmationDenied)
            );

            // 3. Direct graduation also fails closed without approval.
            let step_grad = AgentStep::new("Confirm Direct WATCH -> IN Graduation", "press");
            let grad_denied = registry.act(std::slice::from_ref(&step_grad), None);
            assert!(!grad_denied[0].ok);
            assert_eq!(
                grad_denied[0].error,
                Some(AgentErrorCode::ConfirmationDenied)
            );
            assert_eq!(
                store.pending_graduation_ticker.get_untracked().as_deref(),
                Some("COST")
            );

            // 4. Succeeds when host approval policy confirms the action.
            let approve_human_sovereignty = |req: &AgentActionRequest| {
                req.confirm
                    .as_deref()
                    .is_some_and(|p| p.contains("Human Sovereignty"))
            };
            let approved_move = registry.act(&[step_move], Some(&approve_human_sovereignty));
            assert!(approved_move[0].ok, "approved move: {:?}", approved_move[0]);
            assert_eq!(
                store.reports.with_untracked(|r| {
                    r.iter().find(|x| x.ticker == "COST").map(|x| x.bucket)
                }),
                Some(Bucket::Core)
            );
            let wl = m3_core::store::load_watchlist(&store.paths.get_untracked())
                .expect("load watchlist");
            assert!(
                wl.companies
                    .iter()
                    .any(|c| c.ticker == "COST" && c.bucket == Bucket::Core)
            );

            let approved_grad = registry.act(&[step_grad], Some(&approve_human_sovereignty));
            assert!(approved_grad[0].ok, "approved grad: {:?}", approved_grad[0]);
            assert!(store.pending_graduation_ticker.get_untracked().is_none());

            let recorded = changes.lock().expect("changes");
            assert!(recorded.iter().any(|c| {
                c.id == ids::GOV_CIRCLE_TIER
                    && c.key == "value"
                    && c.previous == serde_json::json!("watch")
                    && c.value == serde_json::json!("core")
                    && c.source == AgentChangeSource::Agent
            }));
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn agent_bridge_v03_pilot_decentralized_offpage_and_two_phase_confirm() {
    use crate::agent_bridge::install_agent_bridge;
    use nsh_ui_sdk::{
        ActOptions, AgentErrorCode, AgentSnapshotOptions, AgentStep, AllowDecision,
        nsh_ui_behaviors::LayerDismissReason, provide_layer_stack,
    };

    let root = temp_workspace("agent_bridge_v03_pilot");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    run_with_reactive_runtime(
        move || {
            let store = AppStore::new(paths);
            store.promote_ticker_to_watch(
                "COST",
                Some("Costco Wholesale Corp."),
                Some("0000909832"),
                Some("Retail"),
            );
            let layers = provide_layer_stack();
            layers.register_layer("m3.layer.palette", store.palette_open, move |_| {
                store.close_palette();
            });
            let registry = install_agent_bridge(store);
            (store, registry, layers)
        },
        move |(store, registry, layers)| {
            // 0. Cold-start BEFORE Settings/Inbox mount: declared `offPage: true` stubs are visible immediately!
            let cold_snap = registry.snapshot(&AgentSnapshotOptions::default());
            let cold_api = cold_snap
                .iter()
                .find(|c| c.label.as_deref() == Some("Alan Provider API Key"))
                .expect(
                    "cold-start Alan Provider API Key stub visible before Preferences ever opens",
                );
            assert!(cold_api.is_off_page());
            let cold_api_ref = cold_api.r#ref.clone();
            assert_eq!(
                cold_api.state.get("value"),
                Some(&serde_json::Value::String(nsh_ui_sdk::REDACTED.to_owned()))
            );
            assert!(
                cold_snap
                    .iter()
                    .any(|c| c.label.as_deref() == Some("Inbox Signal Filter") && c.is_off_page()),
                "cold-start Inbox Signal Filter stub must be visible before inbox_view mounts"
            );

            // AgentLayerStack LIFO Escape dismissal: opening settings then palette dismisses palette first.
            store.open_settings();
            store.open_palette();
            assert_eq!(
                layers
                    .dismiss_top(LayerDismissReason::EscapeKey)
                    .map(|l| l.id),
                Some("m3.layer.palette".to_owned())
            );
            assert!(!store.palette_open.get_untracked());
            assert!(store.settings_open.get_untracked());
            assert_eq!(
                layers
                    .dismiss_top(LayerDismissReason::EscapeKey)
                    .map(|l| l.id),
                Some(crate::agent_bridge::ids::PREFS_SETTINGS_OPEN.to_owned())
            );
            assert!(!store.settings_open.get_untracked());

            // 1. Open Settings -> reactive effect mounts live Preferences parts reclaiming the cold-start ref.
            store.open_settings();
            let snap_open = registry.snapshot(&AgentSnapshotOptions::default());
            let api_key_live = snap_open
                .iter()
                .find(|c| c.label.as_deref() == Some("Alan Provider API Key"))
                .expect("Alan Provider API Key mounted while Settings modal open");
            assert_eq!(api_key_live.r#ref, cold_api_ref);
            let original_api_ref = api_key_live.r#ref.clone();

            // 2. Close Settings -> effect disposes child Owner -> retained as offPage: true under PREFS_SETTINGS_OPEN!
            store.close_settings();
            let snap_closed = registry.snapshot(&AgentSnapshotOptions::default());
            let api_key_off = snap_closed
                .iter()
                .find(|c| c.r#ref == original_api_ref)
                .expect("Preferences control retained offPage after Settings closes");
            assert!(api_key_off.is_off_page());

            // 3. Act on offPage `Settings Tab` -> automatically opens `Settings Modal`, mounts parts via effect, and switches tab!
            let remount_res = registry.act_with_options(
                &[AgentStep::new("Preferences > Settings Tab", "select").with_arg("ai")],
                ActOptions::default(),
            );
            assert!(
                remount_res[0].ok,
                "auto-reveal Preferences failed: {remount_res:?}"
            );
            assert!(store.settings_open.get_untracked());
            assert_eq!(store.settings_tab.get_untracked(), SettingsTab::Ai);

            // 4. nsh-agent/0.3 `expect` assertion + stateless two-phase `confirmToken` on Governance.
            let exp_res = registry.act(
                &[AgentStep::new("Alan > Alan Stage Mode", "expect")
                    .with_arg(serde_json::json!({ "value": "closed" }))],
                None,
            );
            assert!(exp_res[0].ok, "expect failed: {exp_res:?}");

            let step_gov = AgentStep::new("Move Company Circle Tier", "setValue").with_arg("core");
            let decider = |_: &nsh_ui_sdk::AgentActionRequest| AllowDecision::RequireConfirmation;
            let req1 = registry.act_batch(
                std::slice::from_ref(&step_gov),
                ActOptions {
                    allow_decision: Some(&decider),
                    ..Default::default()
                },
            );
            assert_eq!(
                req1.results[0].error,
                Some(AgentErrorCode::ConfirmationRequired)
            );
            let token = req1.results[0]
                .confirm_token
                .clone()
                .expect("two-phase confirmToken expected");
            let req2 = registry.act_batch(
                &[step_gov.with_confirm_token(token)],
                ActOptions {
                    allow_decision: Some(&decider),
                    ..Default::default()
                },
            );
            assert!(req2.ok, "two-phase confirmToken retry failed: {req2:?}");
        },
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn agent_bridge_v07_headless_parts_core_harness_and_parity() {
    use crate::agent_bridge::{ids, install_agent_bridge};
    use crate::stores::SettingsTab;
    use nsh_core::prelude::{view, when};
    use nsh_ui_sdk::{
        AgentCoreHarness, AgentSnapshotOptions, AgentStep, DialogParts, DisclosureParts,
        InputParts, SelectParts, SwitchParts, TabsParts, assert_parts_parity, use_part_in,
    };

    let root = temp_workspace("agent_bridge_v07_parts_parity");
    let paths = WorkspacePaths::from_root(root.clone());
    m3_core::app_config::ensure_initialized_workspace(&root).expect("init workspace");

    let (mut harness, store) = AgentCoreHarness::mount_with(move || {
        let store = AppStore::new(paths);
        let _registry = install_agent_bridge(store);
        let tree = view()
            .child(crate::views::inbox::inbox_view(store))
            .child(crate::views::agent::alan_canvas_view(store))
            .child(when(
                move || store.settings_open.get(),
                move || crate::views::settings::settings_modal_overlay(store),
            ))
            .child(when(
                move || store.company_open.get(),
                move || crate::views::company::company_view(store),
            ));
        (tree, store)
    });

    harness.with_agent(move |registry| {
        let cold = registry.snapshot(&AgentSnapshotOptions {
            include_off_page: Some(true),
            ..Default::default()
        });
        assert!(
            cold.iter()
                .any(|c| c.label.as_deref() == Some("Settings Tab") && c.is_off_page()),
            "Settings Tab must start offPage: true before Settings modal opens"
        );
        assert!(use_part_in::<TabsParts>(registry, ids::PREFS_SETTINGS_TAB).is_none());

        // 0. Sidebar disclosure & Universe search InputParts parity via ambient `use_part_in`
        let sidebar = use_part_in::<DisclosureParts>(registry, ids::WORKSPACE_SIDEBAR)
            .expect("sidebar disclosure parts mounted");
        let sidebar_after_ui = !sidebar.is_open();
        assert_parts_parity(
            registry,
            ids::WORKSPACE_SIDEBAR,
            "open",
            || {
                sidebar.toggle().expect("toggle sidebar");
            },
            serde_json::json!(sidebar_after_ui),
            AgentStep::new(ids::WORKSPACE_SIDEBAR, "setOpen")
                .with_arg(serde_json::json!(!sidebar_after_ui)),
            serde_json::json!(!sidebar_after_ui),
        );

        let universe_q = use_part_in::<InputParts>(registry, ids::WORKSPACE_UNIVERSE_QUERY)
            .expect("universe search input parts mounted");
        assert_parts_parity(
            registry,
            ids::WORKSPACE_UNIVERSE_QUERY,
            "query",
            || {
                universe_q.set_value("BRK").expect("ui set query");
            },
            serde_json::json!("BRK"),
            AgentStep::new(ids::WORKSPACE_UNIVERSE_QUERY, "setQuery").with_arg("COST"),
            serde_json::json!("COST"),
        );

        // 1. Company Valuation Basis switch parity
        let basis_parts = use_part_in::<SwitchParts>(registry, ids::COMPANY_BASIS)
            .expect("company_basis parts mounted");
        let next_after_ui = !basis_parts.checked();
        assert_parts_parity(
            registry,
            ids::COMPANY_BASIS,
            "checked",
            || {
                basis_parts.toggle().expect("toggle company basis");
            },
            serde_json::json!(next_after_ui),
            AgentStep::new(ids::COMPANY_BASIS, "setChecked")
                .with_arg(serde_json::json!(!next_after_ui)),
            serde_json::json!(!next_after_ui),
        );

        // 2. Alan Pin switch parity
        let pin_parts =
            use_part_in::<SwitchParts>(registry, ids::ALAN_PIN).expect("alan_pin parts mounted");
        let pin_after_ui = !pin_parts.checked();
        assert_parts_parity(
            registry,
            ids::ALAN_PIN,
            "checked",
            || {
                pin_parts.toggle().expect("toggle alan pin");
            },
            serde_json::json!(pin_after_ui),
            AgentStep::new(ids::ALAN_PIN, "setChecked").with_arg(serde_json::json!(!pin_after_ui)),
            serde_json::json!(!pin_after_ui),
        );

        // 3. Auto-reveal Settings Modal via Settings Tab (zero manual SyncFn) -> verify use_part lookups
        let reveal_res = registry.act(
            &[AgentStep::new(ids::PREFS_SETTINGS_TAB, "select").with_arg("ai")],
            None,
        );
        assert!(
            reveal_res[0].ok,
            "auto-reveal settings tab failed: {reveal_res:?}"
        );
        assert!(store.settings_open.get_untracked());
        assert_eq!(store.settings_tab.get_untracked(), SettingsTab::Ai);

        let prefs_tabs = use_part_in::<TabsParts>(registry, ids::PREFS_SETTINGS_TAB)
            .expect("PREFS_SETTINGS_TAB mounted while modal open");
        let prefs_lang = use_part_in::<SelectParts>(registry, ids::PREFS_LANGUAGE)
            .expect("PREFS_LANGUAGE mounted while modal open");

        assert_parts_parity(
            registry,
            ids::PREFS_SETTINGS_TAB,
            "value",
            || {
                prefs_tabs.select("data").expect("select Data settings tab");
            },
            serde_json::json!("data"),
            AgentStep::new(ids::PREFS_SETTINGS_TAB, "select").with_arg("general"),
            serde_json::json!("general"),
        );

        let cur_lang = prefs_lang.value().unwrap_or_else(|| "zh".to_owned());
        let lang_after_ui = if cur_lang == "en" { "zh" } else { "en" };
        assert_parts_parity(
            registry,
            ids::PREFS_LANGUAGE,
            "value",
            || {
                prefs_lang
                    .select(lang_after_ui)
                    .expect("toggle UI language");
            },
            serde_json::json!(lang_after_ui),
            AgentStep::new(ids::PREFS_LANGUAGE, "select").with_arg(cur_lang.as_str()),
            serde_json::json!(cur_lang),
        );

        // 4. Close Settings Modal via UI DialogParts -> reactive `effect` flushes on Core commit
        let dialog = use_part_in::<DialogParts>(registry, ids::PREFS_SETTINGS_OPEN)
            .expect("settings_dialog mounted");
        dialog.close();
        assert!(!store.settings_open.get_untracked());
    });

    harness.with_agent(move |registry| {
        assert!(use_part_in::<SelectParts>(registry, ids::PREFS_LANGUAGE).is_none());
        let after_close = registry.snapshot(&AgentSnapshotOptions {
            include_off_page: Some(true),
            ..Default::default()
        });
        assert!(
            after_close
                .iter()
                .any(|c| c.label.as_deref() == Some("UI Language") && c.is_off_page()),
            "UI Language must return to offPage: true when Settings modal closes"
        );
    });

    let _ = harness.commit();
    let _ = std::fs::remove_dir_all(&root);
}

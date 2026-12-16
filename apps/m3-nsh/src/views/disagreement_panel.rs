//! Company-only disagreement history, with independent source text and inference labels.
use crate::{
    components::{action_button, card_title, obsidian_card, prose_block, styled_input},
    stores::{
        AppStore,
        disagreement_store::{DisagreementStore, PanelData},
    },
};
use m3_core::{
    UiLang,
    alan_disagreement::{Comparison, DisagreementDisposition as Disposition, QuarterFollowUp},
};
use nsh_core::prelude::*;

pub fn disagreement_panel(app: AppStore) -> View {
    view().child(dynamic(move || {
        let ticker = app.selected_ticker.get();
        if ticker.trim().is_empty() {
            return view().into_element();
        }
        // Scope all inputs and worker callbacks to this company and sign-off.
        app.m2.understanding_record.with(|_| ());
        let state = DisagreementStore::mount(app.paths.get(), ticker.clone());
        panel(state, &ticker, app.lang.get()).into_element()
    }))
}

fn panel(state: DisagreementStore, ticker: &str, l: UiLang) -> View {
    obsidian_card()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(card_title(
            l.t("本人判断与 Alan 的分歧", "My judgment vs Alan"),
            ticker,
        ))
        .child(dynamic(move || {
            state
                .data
                .with(|data| data.as_ref().map_or_else(view, |d| body(state, d, l)))
                .into_element()
        }))
        .child(dynamic(move || {
            let mut row = view().flex().flex_row().items_center().gap(px(8.0));
            if let Some(message) = state.error.get() {
                row = row.child(prose_block(l.t("未能完成", "Could not complete"), &message));
            }
            row.child(action_button(
                if state.busy.get() {
                    l.t("处理中…", "Working…")
                } else {
                    l.t("刷新分歧", "Refresh disagreements")
                },
                false,
                move || state.refresh(),
            ))
            .into_element()
        }))
}

fn disposition_label(l: UiLang, choice: Disposition) -> &'static str {
    match choice {
        Disposition::MaintainedOwnView => l.t(
            "维持本人观点但保留分歧",
            "Maintain View & Keep Disagreement",
        ),
        Disposition::NeedsMoreEvidence => l.t("还需要证据", "Needs more evidence"),
        Disposition::RevisedJudgment => l.t("本人已修正判断", "I revised my judgment"),
    }
}

fn body(state: DisagreementStore, data: &PanelData, l: UiLang) -> View {
    let mut list = view().flex().flex_col().gap(px(16.0));
    for r in data.history.iter().rev() {
        let mut entry = comparison(&r.comparison, l).child(prose_block(
            l.t("本人取舍", "My disposition"),
            disposition_label(l, r.human_disposition),
        ));
        for update in &r.subsequent_quarter_updates {
            entry = entry.child(prose_block(
                &format!("{} · {}", update.quarter, update.source_ref),
                &update.business_evidence,
            ));
        }
        list = list.child(entry.child(follow_up_form(state, r.id.clone(), l)));
    }
    let choices = match &data.choices {
        Ok(choices) => choices,
        Err(message) => {
            return list.child(prose_block(
                l.t("无法载入新反例", "Cannot load new counterexamples"),
                message,
            ));
        }
    };
    if choices.is_empty() && data.history.is_empty() {
        return list.child(prose_block(
            l.t("暂无分歧", "No disagreements yet"),
            l.t(
                "有本人确认的判断和 Alan 反例后，可在这里对照并保留分歧。",
                "Confirm a judgment and save an Alan counterexample to compare them here.",
            ),
        ));
    }
    for (id, c) in choices {
        let mut actions = view().flex().flex_row().flex_wrap().gap(px(8.0));
        for choice in [
            Disposition::MaintainedOwnView,
            Disposition::NeedsMoreEvidence,
            Disposition::RevisedJudgment,
        ] {
            let id = id.clone();
            actions = actions.child(action_button(
                disposition_label(l, choice),
                false,
                move || state.record(id.clone(), choice),
            ));
        }
        list = list.child(
            comparison(c, l)
                .child(prose_block(
                    l.t(
                        "选为最强反例并记录本人取舍",
                        "Keep as strongest counterexample and record my disposition",
                    ),
                    l.t(
                        "仅保存分歧，原判断保持不变。",
                        "The original judgment stays unchanged.",
                    ),
                ))
                .child(actions),
        );
    }
    list
}

fn comparison(c: &Comparison, l: UiLang) -> View {
    let column = || {
        view()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
    };
    let human = column()
        .child(prose_block(
            &format!(
                "{} · v{}",
                l.t("本人原话", "My original wording"),
                c.bound_judgment_version
            ),
            &c.human_wording,
        ))
        .child(prose_block(
            l.t("本人依据", "My evidence"),
            &lines(&c.human_evidence_refs, l),
        ));
    let mut alan = column().child(prose_block(
        l.t(
            "Alan 反例 · 推论待核",
            "Alan counterexample · unverified inference",
        ),
        &c.alan_strongest_counterexample,
    ));
    for checked in &c.alan_verified_citations {
        if let Some(source) = &checked.source {
            alan = alan.child(prose_block(
                &format!(
                    "{} · {} · {}",
                    l.t("已逐字核对原文", "Verbatim verified text"),
                    source.period,
                    source.source_ref
                ),
                &checked.citation.quote,
            ));
        }
    }
    if c.alan_verified_citations.is_empty() {
        alan = alan.child(prose_block(l.t("引文待核", "No verified quotes"), "—"));
    }
    view()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex()
                .flex_row()
                .gap(px(16.0))
                .child(human)
                .child(alan),
        )
        .child(prose_block(
            l.t("还缺哪条事实", "Missing facts"),
            &lines(&c.missing_facts, l),
        ))
}

fn lines(values: &[String], l: UiLang) -> String {
    if values.is_empty() {
        l.t("未记录", "Not recorded").into()
    } else {
        values.join("\n")
    }
}

fn follow_up_form(state: DisagreementStore, id: String, l: UiLang) -> View {
    let quarter = signal(String::new());
    let evidence = signal(String::new());
    let source = signal(String::new());
    let mut form = view().flex().flex_col().gap(px(6.0));
    for (field, hint) in [
        (quarter, l.t("季度 · 2026-Q1", "Quarter · 2026-Q1")),
        (evidence, l.t("后续经营证据", "Operating evidence")),
        (source, l.t("出处与段落", "Source and section")),
    ] {
        form = form.child(
            styled_input(move || field.get(), hint.to_owned(), false)
                .w_full()
                .on_change(move |s: &str| field.set(s.into())),
        );
    }
    form.child(view().flex().flex_row().child(action_button(
        l.t("追加后续季度证据", "Append quarterly evidence"),
        false,
        move || {
            state.append(
                id.clone(),
                QuarterFollowUp {
                    quarter: quarter.get_untracked().trim().to_ascii_uppercase(),
                    business_evidence: evidence.get_untracked(),
                    source_ref: source.get_untracked(),
                },
            )
        },
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::understanding_evidence_view::confirm_with_viewed_excerpts;
    use anyhow::{Context, Result};
    use m3_core::{
        WorkspacePaths, alan_companion::*, alan_disagreement::load_disagreements,
        latent::sha256_hex, store, understanding::*,
    };
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, element::Root,
    };
    use serde_json::json;
    use std::{
        collections::HashMap,
        time::{Duration, Instant},
    };

    #[derive(Clone, PartialEq, Props)]
    struct CompanyProps {
        path: Prop<SharedString>,
    }

    #[component]
    fn Company(props: CompanyProps) -> impl IntoElement {
        let app = AppStore::new(WorkspacePaths::from_root(
            props.path.get().to_string().into(),
        ));
        app.lang.set(UiLang::En);
        app.selected_ticker.set("QHMS".into());
        crate::views::company::company_view(app)
    }

    fn mount(paths: &WorkspacePaths) -> Core<ApproxTextEngine> {
        let mut core = Core::new(ApproxTextEngine, size(px(1380.0), px(1200.0)));
        let path = paths.repo_root.display().to_string();
        core.mount_root(&Root::new::<Company>(move || CompanyProps {
            path: path.clone().into(),
        }));
        core
    }

    // Wait for the worker, then address actual buttons by their rendered text.
    fn wait_for(core: &mut Core<ApproxTextEngine>, label: &str) -> HashMap<String, NodeId> {
        let start = Instant::now();
        let mut nodes = HashMap::new();
        let mut parents = HashMap::new();
        loop {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Text { id, text, .. } => {
                            nodes.insert(text.text.clone(), id);
                        }
                        MountItem::Input { id, config } => {
                            nodes.insert(config.placeholder, id);
                        }
                        MountItem::Insert { parent, child, .. } => {
                            parents.insert(child, parent);
                        }
                        _ => {}
                    }
                }
            }
            if let Some(id) = nodes.get_mut(label) {
                *id = parents.get(id).copied().unwrap_or(*id);
                return nodes;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "missing {label} in {nodes:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn company_keeps_excerpt_only_disagreement_and_appends_business_evidence() -> Result<()> {
        let root = store::atomic_temp_path(&std::env::temp_dir().join("c4-panel"));
        let paths =
            WorkspacePaths::from_root(m3_core::app_config::ensure_initialized_workspace(&root)?);
        let passage = "Members renewed despite lower introductory discounts.";
        let confirmed = confirm_with_viewed_excerpts(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::No,
                notes: SixQuestionNotes {
                    why_customers_stay: "Low prices retain members".into(),
                    ..Default::default()
                },
                change_summary: String::new(),
                evidence_snapshot_id: None,
            },
            &[BoundPrimaryExcerpt {
                ticker: "QHMS".into(),
                filing_period: "FY2025".into(),
                form_type: "10-K".into(),
                section_label: "Membership".into(),
                excerpt_text: passage.into(),
                surrounding_context: String::new(),
                source_url: None,
                source_sha256: None,
                captured_at_ms: store::now_ms(),
                verification_status:
                    m3_core::understanding_evidence::ExcerptVerificationStatus::HumanEnteredExcerpt,
            }],
        )
        .map_err(anyhow::Error::msg)?;
        assert!(confirmed.history[0].evidence_snapshot_id.is_none());
        let text = "New stores opened.";
        let scope = serde_json::from_value(json!({
            "ticker":"QHMS","question":"Why?",
            "approved_excerpts":[{"ticker":"QHMS","excerpt_id":"s","period":"FY2025",
                "source_ref":"10-K","text":text,"sha256":sha256_hex(text.as_bytes())}],
            "connection_policy":{"selected_profile":"offline"}
        }))?;
        let raw = json!({"supporting_points":[],"counterevidence":["Expansion masks churn"],
            "unknowns":["Old store renewals"],"next_question":"Are members leaving?",
            "citations":[{"ticker":"QHMS","excerpt_id":"s","period":"FY2025","quote":text}]});
        verify_and_save_companion(&paths, &scope, raw.to_string())?;
        let mut core = mount(&paths);
        let keep = "Maintain View & Keep Disagreement";
        let button = wait_for(&mut core, keep)[keep];
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        let append = "Append quarterly evidence";
        let fields = wait_for(&mut core, append);
        for (hint, value) in [
            ("Quarter · 2026-Q1", "2026-Q1"),
            ("Operating evidence", "Renewals fell"),
            ("Source and section", "10-Q §2"),
        ] {
            let id = fields[hint];
            core.input_changed(id, value, 1);
            assert!(core.component_event(
                id,
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: value.into(),
                    count: 1
                }
            ));
        }
        assert!(core.component_event(fields[append], EventKind::Press, &EventPayload::None));
        wait_for(&mut core, "Renewals fell");
        drop(core);
        clear_companion_chat_history(&paths, "QHMS")?;
        let records = load_disagreements(&paths, "QHMS")?;
        let saved = records.first().context("missing saved disagreement")?;
        let refs = &saved.comparison.human_evidence_refs;
        assert!(
            refs.iter()
                .any(|r| r.contains(passage) && r.contains("Membership"))
        );
        assert_eq!(saved.human_disposition, Disposition::MaintainedOwnView);
        assert_eq!(saved.subsequent_quarter_updates.len(), 1);
        let reopened = wait_for(&mut mount(&paths), "Renewals fell");
        assert!(reopened.contains_key(&refs.join("\n")));
        assert!(!reopened.contains_key("Not recorded"));
        for expected in [
            keep,
            "Low prices retain members",
            "Expansion masks churn",
            "Old store renewals",
            text,
            "Verbatim verified text · FY2025 · 10-K",
            "2026-Q1 · 10-Q §2",
        ] {
            assert!(
                reopened.contains_key(expected),
                "missing {expected} in {reopened:?}"
            );
        }
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}

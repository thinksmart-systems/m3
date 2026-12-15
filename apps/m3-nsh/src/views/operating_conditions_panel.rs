//! Operating conditions sit below the judgment and plan, even without a financial report.
use crate::{
    components::{action_button, obsidian_card, prose_block, seg_group, seg_tab, styled_input},
    stores::{
        AppStore,
        monitor_store::{MonitorStore, Trigger},
    },
    theme::*,
};
use ConditionCheckMode::*;
use m3_core::{UiLang, operating_monitor::*};
use nsh_core::prelude::*;

pub(super) fn with_conditions(app: AppStore, body: View) -> View {
    let editor = MonitorStore::new(app);
    let panel = obsidian_card().p(px(16.0)).flex().flex_col().gap(px(10.0))
        .child(text(move || app.lang.get().t("经营疑点与复查条件", "Operating conditions").to_owned())
            .font_family(FONT_UI).text_color(rgb(INK_HERO)).font_weight(FontWeight::SEMIBOLD))
        .child(dynamic(move || {
            let l = app.lang.get();
            let mut col = column();
            for c in editor.saved.get() {
                col = col.child(summary(&c, l));
            }
            if let Some(error) = editor.error.get() {
                col = col.child(text(error).text_color(rgb(CORAL_FG)));
            }
            if editor.busy.get() {
                return col.child(hint(l.t("处理中…", "Working…")));
            }
            if !editor.eligible() {
                return col.child(hint(l.t(
                    "本人确认看懂且愿意长期拥有后，才能添加复查条件。",
                    "To add a condition, first confirm you understand the business and would own it.",
                )));
            }
            if !editor.editing() {
                return col.child(action_button(l.t("记下疑点", "Add a doubt"), false, move || editor.open()));
            }
            let mut actions = view().flex().flex_row().flex_wrap().gap(px(8.0));
            if let Some(c) = editor.reviewed.get() {
                col = col.child(summary(&c, l));
                actions = actions
                    .child(action_button(l.t("本人确认并保存", "Confirm and save"), true, move || editor.save()))
                    .child(action_button(l.t("撤回确认并编辑", "Back to editing"), false, move || editor.withdraw()));
            } else {
                col = col.child(form(editor, l));
                actions = actions.child(action_button(l.t("核对条件", "Review condition"), true, move || editor.review()));
            }
            col.child(actions.child(action_button(l.t("放弃编辑", "Discard"), false, move || editor.close())))
        }));
    column().child(body).child(view().px(px(20.0)).child(panel))
}

fn column() -> View {
    view().flex().flex_col().gap(px(8.0))
}

fn hint(label: &str) -> View {
    view().child(
        text(label.to_owned())
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .text_color(rgb(INK_SECONDARY)),
    )
}

fn mode_label(mode: ConditionCheckMode, l: UiLang) -> &'static str {
    match mode {
        RecordOnly => l.t("仅记录", "Record only"),
        ManualFilingRead => l.t("等原文 / 人工阅读", "Read filing manually"),
        AutoCheckable => l.t("可自动检查", "Auto-checkable"),
    }
}

fn metric_label(metric: &OperatingMetricKind, l: UiLang) -> String {
    use OperatingMetricKind::*;
    match metric {
        OwnerEarningsPerShare => l.t("每股股东盈余", "Owner earnings per share").into(),
        Roic => "ROIC".into(),
        CustomDisclosedMetric { name } => name.clone(),
        other => format!("{other:?}"),
    }
}

fn summary(c: &OperatingCondition, l: UiLang) -> View {
    let mut label = format!("{} · {}", c.ticker, mode_label(c.check_mode, l));
    if let Some(version) = c.linked_judgment_version {
        label.push_str(&format!(" · v{version}"));
    }
    if c.check_mode == AutoCheckable {
        use ComparisonOp::*;
        let rule = match c.op {
            DropsConsecutivePeriods { periods } => format!(
                "{} {periods} {}",
                l.t("连续下降", "drops for"),
                l.t("期", "periods")
            ),
            op => {
                let symbol = match op {
                    LessThan => "<",
                    GreaterThan => ">",
                    GreaterThanOrEqual => "≥",
                    LessThanOrEqual => "≤",
                    _ => "",
                };
                format!(
                    "{symbol} {}",
                    c.threshold.map(|v| v.to_string()).unwrap_or_default()
                )
            }
        };
        label.push_str(&format!(" · {} {rule}", metric_label(&c.metric, l)));
    }
    prose_block(
        &label,
        c.source_wording.as_deref().unwrap_or(&c.description),
    )
}

fn choices<T: Clone + PartialEq + 'static>(
    target: Signal<T>,
    options: impl IntoIterator<Item = (T, String)>,
) -> View {
    let mut row = seg_group().flex_wrap();
    for (value, label) in options {
        row = row.child(seg_tab(
            &label,
            target.get() == value,
            None,
            false,
            move || target.set(value.clone()),
        ));
    }
    row
}

fn form(editor: MonitorStore, l: UiLang) -> View {
    column()
        .child(
            styled_input(
                move || editor.wording.get(),
                l.t("用自己的话写下疑点", "Describe the doubt in your own words")
                    .to_owned(),
                false,
            )
            .w_full()
            .on_change(move |s: &str| editor.wording.set(s.into())),
        )
        .child(dynamic(move || {
            let mut fields = column().child(choices(
                editor.mode,
                [RecordOnly, ManualFilingRead, AutoCheckable]
                    .map(|m| (m, mode_label(m, l).to_owned())),
            ));
            if editor.mode.get() == AutoCheckable {
                use OperatingMetricKind::*;
                use Trigger::*;
                let drops = editor.trigger.get() == Drops;
                fields = fields
                    .child(choices(
                        editor.metric,
                        [OwnerEarningsPerShare, Roic].map(|m| (m.clone(), metric_label(&m, l))),
                    ))
                    .child(choices(
                        editor.trigger,
                        [
                            (Below, l.t("低于", "Below").into()),
                            (Above, l.t("高于", "Above").into()),
                            (Drops, l.t("连续下降", "Consecutive drops").into()),
                        ],
                    ))
                    .child(
                        styled_input(
                            move || editor.value.get(),
                            if drops {
                                l.t("连续下降期数（1–255）", "Number of drops (1–255)")
                            } else {
                                l.t("阈值（与披露值同单位）", "Threshold in disclosure units")
                            }
                            .to_owned(),
                            true,
                        )
                        .w_full()
                        .on_change(move |s: &str| editor.value.set(s.into())),
                    )
                    .child(hint(l.t(
                        "提供可核验的同口径数据后才能检查。",
                        "Checks require verified, comparable observations.",
                    )));
            }
            fields
        }))
}

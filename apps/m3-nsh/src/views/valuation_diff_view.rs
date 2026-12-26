//! P3 Valuation Revision Diff Explanation (`v{prev} -> v{curr}`).
//!
//! When a company has at least two saved [`m3_core::valuation_plan::ValuationPlanVersion`]s, renders a side-by-side
//! deterministic `Decimal` explanation of:
//! 1. Prior version's reference price & inputs (e.g. `3 × 15 = 45` + bound snapshot/judgment)
//! 2. What assumption/fact changed (`3 -> 2` + revision source/reason)
//! 3. Revised reference price (`2 × 15 = 30` and delta `-15`)
//! 4. Original `willing_price` (`40`) with an explicit warning whenever `willing_price` exceeds
//!    the revised conservative reference price (`40 > 30`) — never auto-mutating `willing_price`.

#![deny(clippy::float_arithmetic)]

use crate::components::badge_pill;
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::valuation_plan::{
    CompanyValuationHistory, ScenarioCalculation, ValuationScenarioResult,
};
use nsh_core::prelude::*;
use rust_decimal::Decimal;

/// Deterministic `Decimal` comparison for one valuation scenario between prior and revised plans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioDiffRow {
    pub label: String,
    pub prior_oe: Option<Decimal>,
    pub prior_multiple: Option<Decimal>,
    pub prior_ref_price: Option<Decimal>,
    pub revised_oe: Option<Decimal>,
    pub revised_multiple: Option<Decimal>,
    pub revised_ref_price: Option<Decimal>,
    pub delta_ref_price: Option<Decimal>,
    pub prior_source: String,
    pub revised_source: String,
}

/// Side-by-side deterministic explanation comparing the two latest valuation plan versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValuationRevisionDiff {
    pub prior_version: u64,
    pub revised_version: u64,
    pub prior_snapshot_id: Option<String>,
    pub revised_snapshot_id: Option<String>,
    pub prior_judgment_version: Option<u64>,
    pub revised_judgment_version: Option<u64>,
    pub prior_waiting_reason: String,
    pub revised_waiting_reason: String,
    pub prior_willing_price: Option<Decimal>,
    pub revised_willing_price: Option<Decimal>,
    pub scenarios: Vec<ScenarioDiffRow>,
    /// `Some((willing_price, revised_conservative_ref))` when `willing_price > revised_conservative_ref`.
    pub willing_exceeds_conservative_warning: Option<(Decimal, Decimal)>,
}

fn computed_ref(sc: &ValuationScenarioResult) -> Option<Decimal> {
    match sc.calculation {
        ScenarioCalculation::Computed { reference_price } => Some(reference_price),
        ScenarioCalculation::MissingInput { .. } => None,
    }
}

fn is_conservative_label(label: &str) -> bool {
    let lower = label.trim().to_ascii_lowercase();
    lower.contains("conservative") || label.contains("保守")
}

/// Builds a deterministic [`ValuationRevisionDiff`] from the two latest versions of `history`.
/// Returns `None` when fewer than two versions exist.
pub fn build_valuation_revision_diff(
    history: &CompanyValuationHistory,
) -> Option<ValuationRevisionDiff> {
    let len = history.versions.len();
    if len < 2 {
        return None;
    }
    let prior = &history.versions[len - 2];
    let revised = &history.versions[len - 1];

    let mut scenarios = Vec::new();
    let mut matched_prior_indices = Vec::new();

    for rev_sc in &revised.scenarios {
        let rev_key = rev_sc.input.label.trim().to_ascii_lowercase();
        let prior_match = prior
            .scenarios
            .iter()
            .enumerate()
            .find(|(_, p)| p.input.label.trim().to_ascii_lowercase() == rev_key);
        let prior_sc = prior_match.map(|(idx, p)| {
            matched_prior_indices.push(idx);
            p
        });
        let prior_ref = prior_sc.and_then(computed_ref);
        let revised_ref = computed_ref(rev_sc);
        let delta_ref_price = match (revised_ref, prior_ref) {
            (Some(r), Some(p)) => r.checked_sub(p),
            _ => None,
        };
        scenarios.push(ScenarioDiffRow {
            label: rev_sc.input.label.clone(),
            prior_oe: prior_sc.and_then(|p| p.input.per_share_owner_earnings),
            prior_multiple: prior_sc.and_then(|p| p.input.multiple),
            prior_ref_price: prior_ref,
            revised_oe: rev_sc.input.per_share_owner_earnings,
            revised_multiple: rev_sc.input.multiple,
            revised_ref_price: revised_ref,
            delta_ref_price,
            prior_source: prior_sc
                .map(|p| p.input.assumptions_source.clone())
                .unwrap_or_default(),
            revised_source: rev_sc.input.assumptions_source.clone(),
        });
    }

    for (idx, prior_sc) in prior.scenarios.iter().enumerate() {
        if matched_prior_indices.contains(&idx) {
            continue;
        }
        scenarios.push(ScenarioDiffRow {
            label: prior_sc.input.label.clone(),
            prior_oe: prior_sc.input.per_share_owner_earnings,
            prior_multiple: prior_sc.input.multiple,
            prior_ref_price: computed_ref(prior_sc),
            revised_oe: None,
            revised_multiple: None,
            revised_ref_price: None,
            delta_ref_price: None,
            prior_source: prior_sc.input.assumptions_source.clone(),
            revised_source: String::new(),
        });
    }

    let revised_conservative_ref = revised
        .scenarios
        .iter()
        .find(|s| is_conservative_label(&s.input.label))
        .and_then(computed_ref)
        .or_else(|| revised.scenarios.iter().filter_map(computed_ref).min());

    let willing_exceeds_conservative_warning =
        match (revised.waiting_plan.willing_price, revised_conservative_ref) {
            (Some(willing), Some(cons_ref)) if willing > cons_ref => Some((willing, cons_ref)),
            _ => None,
        };

    Some(ValuationRevisionDiff {
        prior_version: prior.version,
        revised_version: revised.version,
        prior_snapshot_id: prior.waiting_plan.evidence_snapshot_id.clone(),
        revised_snapshot_id: revised.waiting_plan.evidence_snapshot_id.clone(),
        prior_judgment_version: prior.waiting_plan.linked_judgment_version,
        revised_judgment_version: revised.waiting_plan.linked_judgment_version,
        prior_waiting_reason: prior.waiting_plan.waiting_reason.clone(),
        revised_waiting_reason: revised.waiting_plan.waiting_reason.clone(),
        prior_willing_price: prior.waiting_plan.willing_price,
        revised_willing_price: revised.waiting_plan.willing_price,
        scenarios,
        willing_exceeds_conservative_warning,
    })
}

fn fmt_dec(val: Option<Decimal>) -> String {
    val.map(|d| d.normalize().to_string())
        .unwrap_or_else(|| "—".to_owned())
}

fn fmt_formula(oe: Option<Decimal>, mult: Option<Decimal>, ref_price: Option<Decimal>) -> String {
    match (oe, mult, ref_price) {
        (Some(e), Some(m), Some(r)) => {
            format!("{} × {} = ${}", e.normalize(), m.normalize(), r.normalize())
        }
        _ => "—".to_owned(),
    }
}

/// Appends the P3 Valuation Revision Diff card onto `parent` when at least two versions exist.
pub fn append_valuation_revision_diff(
    parent: View,
    history: &CompanyValuationHistory,
    l: UiLang,
) -> View {
    match render_valuation_revision_diff(history, l) {
        Some(diff_view) => parent.child(diff_view),
        None => parent,
    }
}

/// Renders the P3 Valuation Revision Diff card when at least two versions exist.
pub fn render_valuation_revision_diff(
    history: &CompanyValuationHistory,
    l: UiLang,
) -> Option<View> {
    let diff = build_valuation_revision_diff(history)?;

    let mut card = view()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(12.0))
        .bg(rgb(BG_SURFACE))
        .border_1()
        .border_color(rgb(BORDER_SUBTLE))
        .rounded(px(8.0))
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .justify_between()
                .items_center()
                .child(
                    text(format!(
                        "{} (v{} -> v{})",
                        l.t("估价修订对照", "Valuation Revision Diff"),
                        diff.prior_version,
                        diff.revised_version
                    ))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_PRIMARY)),
                )
                .child(badge_pill(
                    l.t("前版 vs 修订版", "Prior vs Revised"),
                    GOLD_FG,
                    GOLD_BG,
                    GOLD_BORDER,
                )),
        );

    let binding_line = format!(
        "{}: P2 {} -> {}  |  {}: {} -> {}",
        l.t("绑定理解版本", "Bound P2"),
        diff.prior_judgment_version
            .map(|v| format!("v{v}"))
            .unwrap_or_else(|| "—".to_owned()),
        diff.revised_judgment_version
            .map(|v| format!("v{v}"))
            .unwrap_or_else(|| "—".to_owned()),
        l.t("计算快照", "Snapshot"),
        diff.prior_snapshot_id.as_deref().unwrap_or("—"),
        diff.revised_snapshot_id.as_deref().unwrap_or("—"),
    );
    card = card.child(
        text(binding_line)
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_MUTED)),
    );

    for row in &diff.scenarios {
        let delta_txt = match row.delta_ref_price {
            Some(d) if d.is_sign_positive() && !d.is_zero() => format!("+{}", d.normalize()),
            Some(d) => d.normalize().to_string(),
            None => "—".to_owned(),
        };
        let mut change_parts = Vec::new();
        if row.prior_oe != row.revised_oe {
            change_parts.push(format!(
                "{}: {} -> {}",
                l.t("每股所有者盈余", "OE/sh"),
                fmt_dec(row.prior_oe),
                fmt_dec(row.revised_oe)
            ));
        }
        if row.prior_multiple != row.revised_multiple {
            change_parts.push(format!(
                "{}: {} -> {}",
                l.t("倍数", "Multiple"),
                fmt_dec(row.prior_multiple),
                fmt_dec(row.revised_multiple)
            ));
        }
        if change_parts.is_empty() {
            change_parts.push(l.t("假设输入未变", "Inputs unchanged").to_owned());
        }
        if !row.revised_source.trim().is_empty() && row.revised_source != row.prior_source {
            change_parts.push(format!(
                "{}: {}",
                l.t("来源", "Source"),
                row.revised_source.trim()
            ));
        }

        let sc_box = view()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .p(px(8.0))
            .bg(rgb(BG_WELL))
            .border_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .rounded(px(6.0))
            .child(
                view()
                    .w_full()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .child(
                        text(row.label.clone())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_PRIMARY)),
                    )
                    .child(
                        text(format!("Δ {delta_txt}"))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_SECONDARY)),
                    ),
            )
            .child(
                text(format!(
                    "{}: {}   ->   {}: {}",
                    l.t("前版", "Prior"),
                    fmt_formula(row.prior_oe, row.prior_multiple, row.prior_ref_price),
                    l.t("修订后", "Revised"),
                    fmt_formula(row.revised_oe, row.revised_multiple, row.revised_ref_price),
                ))
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_PRIMARY)),
            )
            .child(
                text(format!(
                    "{}: {}",
                    l.t("变动假设", "Changed"),
                    change_parts.join(" · ")
                ))
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_SECONDARY)),
            );
        card = card.child(sc_box);
    }

    if !diff.revised_waiting_reason.trim().is_empty() {
        card = card.child(
            text(format!(
                "{}: {}",
                l.t("修订说明", "Revision note"),
                diff.revised_waiting_reason.trim()
            ))
            .font_family(FONT_UI)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_SECONDARY)),
        );
    }

    let willing_line = format!(
        "{}: {} -> {}",
        l.t("本人愿付价", "Owner willing price"),
        diff.prior_willing_price
            .map(|d| format!("${}", d.normalize()))
            .unwrap_or_else(|| "—".to_owned()),
        diff.revised_willing_price
            .map(|d| format!("${}", d.normalize()))
            .unwrap_or_else(|| "—".to_owned()),
    );
    card = card.child(
        text(willing_line)
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_XS))
            .text_color(rgb(INK_PRIMARY)),
    );

    if let Some((willing, cons_ref)) = diff.willing_exceeds_conservative_warning {
        let warn_msg = if l == UiLang::Zh {
            format!(
                "警示：本人原愿付价 ${} 已高于修订后保守参考价 ${}，请亲自重新评估安全边际（系统绝不自动改写你的愿付价）。",
                willing.normalize(),
                cons_ref.normalize()
            )
        } else {
            format!(
                "Warning: Your willing price ${} now exceeds the revised conservative reference ${}. Re-evaluate your margin of safety (M3 never auto-changes your willing price).",
                willing.normalize(),
                cons_ref.normalize()
            )
        };
        card = card.child(
            view()
                .w_full()
                .p(px(8.0))
                .bg(rgb(CORAL_BG))
                .border_1()
                .border_color(rgb(CORAL_BORDER))
                .rounded(px(6.0))
                .child(
                    text(warn_msg)
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(CORAL_FG)),
                ),
        );
    }

    Some(card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use m3_core::valuation_plan::{OwnerWaitingPlan, ValuationPlanVersion, ValuationScenarioInput};

    fn make_version(
        version: u64,
        oe: i64,
        multiple: i64,
        source: &str,
        willing: i64,
        reason: &str,
        snapshot: &str,
    ) -> ValuationPlanVersion {
        let oe_d = Decimal::from(oe);
        let mult_d = Decimal::from(multiple);
        ValuationPlanVersion {
            version,
            created_at_ms: version * 1_000,
            formula_description: "reference_price = per_share_owner_earnings * multiple".to_owned(),
            scenarios: vec![ValuationScenarioResult {
                input: ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: Some(oe_d),
                    multiple: Some(mult_d),
                    assumptions_source: source.to_owned(),
                    maintenance_capex_note: None,
                },
                calculation: ScenarioCalculation::Computed {
                    reference_price: oe_d * mult_d,
                },
            }],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(willing)),
                alert_price: None,
                waiting_reason: reason.to_owned(),
                expires_at_ms: None,
                linked_judgment_version: Some(version),
                evidence_snapshot_id: Some(snapshot.to_owned()),
                needs_review: false,
            },
            bound_evidence: None,
        }
    }

    #[test]
    fn single_version_returns_no_diff() {
        let history = CompanyValuationHistory {
            schema_version: 1,
            ticker: "QHMS".to_owned(),
            current_version: 1,
            versions: vec![make_version(
                1,
                3,
                15,
                "FY2024 10-K",
                40,
                "Initial plan",
                "snap-v1",
            )],
        };
        assert!(build_valuation_revision_diff(&history).is_none());
    }

    #[test]
    fn h4_valuation_revision_diff_explains_45_to_30_and_flags_willing_40_above_30() {
        let history = CompanyValuationHistory {
            schema_version: 1,
            ticker: "QHMS".to_owned(),
            current_version: 2,
            versions: vec![
                make_version(
                    1,
                    3,
                    15,
                    "FY2024 10-K baseline",
                    40,
                    "Wait for $40",
                    "snap-fy2024",
                ),
                make_version(
                    2,
                    2,
                    15,
                    "FY2025 10-K margin compression",
                    40,
                    "Owner earnings fell from $3 to $2; re-checking $40 willing price",
                    "snap-fy2025",
                ),
            ],
        };

        let diff = build_valuation_revision_diff(&history).expect("two versions produce diff");
        assert_eq!(diff.prior_version, 1);
        assert_eq!(diff.revised_version, 2);
        assert_eq!(diff.prior_snapshot_id.as_deref(), Some("snap-fy2024"));
        assert_eq!(diff.revised_snapshot_id.as_deref(), Some("snap-fy2025"));
        assert_eq!(diff.prior_judgment_version, Some(1));
        assert_eq!(diff.revised_judgment_version, Some(2));
        assert_eq!(diff.scenarios.len(), 1);
        let row = &diff.scenarios[0];
        assert_eq!(row.prior_oe, Some(Decimal::from(3)));
        assert_eq!(row.prior_multiple, Some(Decimal::from(15)));
        assert_eq!(row.prior_ref_price, Some(Decimal::from(45)));
        assert_eq!(row.revised_oe, Some(Decimal::from(2)));
        assert_eq!(row.revised_multiple, Some(Decimal::from(15)));
        assert_eq!(row.revised_ref_price, Some(Decimal::from(30)));
        assert_eq!(row.delta_ref_price, Some(Decimal::from(-15)));
        assert_eq!(
            diff.willing_exceeds_conservative_warning,
            Some((Decimal::from(40), Decimal::from(30)))
        );
    }
}

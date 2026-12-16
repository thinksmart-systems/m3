//! B2 helper view & sign-off bridge for immutable primary-source excerpts and evidence-gap
//! display inside `understanding_panel.rs`.

use crate::components::badge_pill;
use crate::stores::AppStore;
use crate::theme::*;
use m3_core::discovery_excerpts::ExcerptLookup;
use m3_core::i18n::UiLang;
use m3_core::store::{WorkspacePaths, now_ms};
use m3_core::understanding::{
    self, BoundPrimaryExcerpt, CompanyUnderstandingRecord, ConfirmUnderstandingRequest,
    ExcerptVerificationStatus, UnderstandingVersion,
};
use nsh_core::prelude::*;

/// Collects any non-demo primary-source excerpt currently viewed for `ticker` in `DiscoveryStore`
/// so human P2 sign-off binds the exact paragraph the owner inspected.
pub fn viewed_excerpts_for_signoff(store: AppStore, ticker: &str) -> Vec<BoundPrimaryExcerpt> {
    if store.discovery.selected_demo_mode.get_untracked() {
        return Vec::new();
    }
    let Some(ExcerptLookup::Available(ex)) = store.discovery.excerpt_result.get_untracked() else {
        return Vec::new();
    };
    if !ex.ticker.eq_ignore_ascii_case(ticker) {
        return Vec::new();
    }
    BoundPrimaryExcerpt::from_primary_excerpt(&ex, now_ms())
        .map(|b| vec![b])
        .unwrap_or_default()
}

/// Persists a full-form human-confirmed P2 understanding version with any viewed primary excerpts.
pub fn confirm_with_viewed_excerpts(
    paths: &WorkspacePaths,
    req: &ConfirmUnderstandingRequest,
    excerpts: &[BoundPrimaryExcerpt],
) -> Result<CompanyUnderstandingRecord, String> {
    understanding::confirm_understanding_replacing_with_excerpts(paths, req, excerpts)
        .map_err(|e| format!("{e:#}"))
}

/// Renders the immutable evidence status, bound primary-source excerpts, and explicit pure-opinion
/// gap note for a recorded P2 [`UnderstandingVersion`].
pub fn render_version_evidence_section(ver: &UnderstandingVersion, l: UiLang) -> View {
    let summary = understanding::summarize_version_evidence(ver);
    let mut box_view = view()
        .w_full()
        .mt(px(4.0))
        .pt(px(6.0))
        .border_t_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_col()
        .gap(px(4.0));

    let badge = if summary.has_primary_evidence && summary.evidence_gap_note.is_none() {
        badge_pill(
            l.t("一手原文与快照已绑定", "Primary Excerpt & Snapshot Bound"),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        )
    } else if summary.has_primary_evidence {
        badge_pill(
            l.t("部分证据已绑定", "Partial Primary Evidence"),
            GOLD_FG,
            GOLD_BG,
            GOLD_BORDER,
        )
    } else {
        badge_pill(
            l.t(
                "纯主观判断·无一手证据",
                "Pure Opinion · No Primary Evidence",
            ),
            GOLD_FG,
            GOLD_BG,
            GOLD_BORDER,
        )
    };

    let mut header = view()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(badge);

    if let Some(ref snap_id) = ver.evidence_snapshot_id {
        header = header.child(
            text(format!("snapshot:{snap_id}"))
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(INK_MUTED)),
        );
    }
    box_view = box_view.child(header);

    if let Some(gap) = summary.evidence_gap_note {
        box_view = box_view.child(
            text(gap)
                .font_family(FONT_UI)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(GOLD_FG)),
        );
    }

    for ex in &ver.bound_excerpts {
        let sha_short = ex
            .source_sha256
            .as_deref()
            .map(|s| s.chars().take(12).collect::<String>())
            .unwrap_or_else(|| "—".to_owned());
        let provenance_badge = match ex.verification_status {
            ExcerptVerificationStatus::VerifiedPrimarySource => badge_pill(
                l.t("已核验原文", "Verified Primary"),
                EMERALD_FG,
                EMERALD_BG,
                EMERALD_BORDER,
            ),
            ExcerptVerificationStatus::HumanEnteredExcerpt => badge_pill(
                l.t("本人摘录", "Human Excerpt"),
                GOLD_FG,
                GOLD_BG,
                GOLD_BORDER,
            ),
        };
        box_view = box_view.child(
            view()
                .w_full()
                .p(px(6.0))
                .rounded_sm()
                .bg(rgb(BG_SURFACE))
                .border_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    view()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(format!(
                                "{} · {} · {} · sha256:{sha_short}",
                                ex.form_type, ex.filing_period, ex.section_label
                            ))
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(INK_MUTED)),
                        )
                        .child(provenance_badge),
                )
                .child(
                    text(ex.excerpt_text.clone())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_PRIMARY)),
                ),
        );
    }

    box_view
}

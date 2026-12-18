//! Industry Research Studio view (`apps/m3-nsh/src/views/industry.rs`):
//! - Left rail: Topic composer, Quick Bind Company composer, status filter bar,
//!   scrollable industry cards (status badge, peer count, Feynman progress), and
//!   SIC / Archetype Theme promotion rail.
//! - Main Industry Studio: Header & Human Graduation control, Human Sovereignty
//!   panel (valuation multiple presets + low/high inputs, clickable peer chips,
//!   Feynman mastery checklist, protected `## Human Notes` editor), L0 Peer Matrix
//!   with 10-K batch fetch, Living Industry Primer with strict `SEC 10-K` vs `Web`
//!   source separation, async 4-Lens artifact trigger, and unified Alan Canvas handoff.

mod left_rail;
mod peer_matrix;
mod primer;
mod sovereignty;

use left_rail::{render_industry_empty_guide, render_left_rail};
use peer_matrix::render_peer_matrix_card;
use primer::{render_4lens_research_card, render_primer_card};
use sovereignty::{render_header_card, render_sovereignty_card};

use crate::components::{badge_pill, v_divider, view_header_strip};
use crate::icons::{ICON_LAYERS, icon};
use crate::stores::AppStore;
use crate::theme::*;
use m3_core::industry::{IndustryProfile, IndustryStatus};
use nsh_core::prelude::*;

/// Primary Industry Research Studio view mounted under the `⌘3` Industry tab.
pub fn industry_view(store: AppStore) -> impl IntoElement {
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(render_industry_header_strip(store))
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex()
                .flex_row()
                .overflow_hidden()
                .child(render_left_rail(store))
                .child(
                    scroll().flex_1().min_w(px(0.0)).h_full().child(
                        view()
                            .w_full()
                            .p(px(20.0))
                            .flex()
                            .flex_col()
                            .gap(px(16.0))
                            .child(dynamic(move || {
                                let slug = store.selected_industry_slug.get();
                                let profile_opt = slug.as_deref().and_then(|s| {
                                    store
                                        .industries
                                        .with(|list| list.iter().find(|p| p.slug == s).cloned())
                                });
                                match profile_opt {
                                    Some(profile) => {
                                        render_industry_workspace(store, profile).into_element()
                                    }
                                    None => render_industry_empty_guide(store).into_element(),
                                }
                            })),
                    ),
                ),
        )
}

fn render_industry_header_strip(store: AppStore) -> View {
    view_header_strip().child(dynamic(move || {
        let l = store.lang.get();
        let (total, graduated, studying, selected_meta) = store.industries.with(|list| {
            let total = list.len();
            let graduated = list
                .iter()
                .filter(|p| p.status == IndustryStatus::InsideCircle)
                .count();
            let studying = list
                .iter()
                .filter(|p| p.status == IndustryStatus::Studying)
                .count();
            let slug = store.selected_industry_slug.get();
            let selected = slug
                .as_deref()
                .and_then(|s| list.iter().find(|p| p.slug == s))
                .map(|p| (p.title.clone(), p.status));
            (total, graduated, studying, selected)
        });

        let left = view()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .min_w(px(0.0))
            .child(icon(ICON_LAYERS, 13.0).text_color(rgb(INK_MUTED)))
            .child(
                text(l.t("行业研究工作室", "Industry Studio"))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_HERO))
                    .number_of_lines(1),
            )
            .child(v_divider())
            .child(industry_stat_inline(
                l.t("研究", "Studies"),
                total,
                INK_HERO,
            ))
            .child(v_divider())
            .child(industry_stat_inline(
                l.t("已毕业", "Graduated"),
                graduated,
                if graduated > 0 { EMERALD_FG } else { INK_MUTED },
            ))
            .child(v_divider())
            .child(industry_stat_inline(
                l.t("进行中", "Active"),
                studying,
                if studying > 0 { SKY_FG } else { INK_MUTED },
            ));

        let right = match selected_meta {
            Some((title, status)) => {
                let (fg, bg, br) = industry_status_colors(status);
                view()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(0.0))
                    .child(
                        text(title)
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_SECONDARY))
                            .truncate()
                            .number_of_lines(1),
                    )
                    .child(badge_pill(status.label_for(l).to_owned(), fg, bg, br))
            }
            None => view().child(
                text(l.t("选择或新建行业主题", "Select or create a study"))
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED))
                    .number_of_lines(1),
            ),
        };

        view()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(left)
            .child(right)
    }))
}

fn industry_stat_inline(label: &str, value: usize, color: u32) -> View {
    view()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(5.0))
        .child(
            text(label.to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED))
                .number_of_lines(1),
        )
        .child(
            text(format!("{value}"))
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .number_of_lines(1),
        )
}

// ── Main Industry Workspace ──────────────────────────────────────────────────

fn render_industry_workspace(store: AppStore, profile: IndustryProfile) -> View {
    view()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(render_header_card(store, &profile))
        .child(render_sovereignty_card(store, &profile))
        .child(render_peer_matrix_card(store, &profile))
        .child(render_primer_card(store, &profile))
        .child(render_4lens_research_card(store, &profile))
}

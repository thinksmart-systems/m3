//! Signal stream list and selected-signal detail pane for the L1 Inbox view.

use super::detail_cards::{
    render_evidence_card, render_inbox_business_profile_card, render_inbox_financial_snapshot_card,
    render_stream_triage_card,
};
use super::{
    inbox_action_button, render_inbox_empty_filter_state, render_inbox_empty_lake_state,
    render_inbox_no_selection,
};
use crate::components::{action_button, badge_pill, obsidian_card, section_header};
use crate::format::{
    filter_inbox_signals, fmt_time_cn_for, signal_kind_badge_for, signal_status_badge_for,
};
use crate::platform_desktop::open_external_url;
use crate::stores::{AppStore, InboxFilter, SignalTriageRecord, TriageQuote, TriageVerdict};
use crate::theme::*;
use crate::views::onboarding::onboarding_card;
use m3_core::alan_companion::TextStatus;
use m3_core::i18n::UiLang;
use m3_core::industry::{self, IndustryStatus};
use m3_core::lake_l1::{SignalInboxRow, SignalStatus};
use nsh_core::prelude::*;
use std::collections::HashMap;

pub(super) fn render_stream_view(
    store: AppStore,
    active_filter: Memo<InboxFilter>,
    l: UiLang,
) -> View {
    let show_onboarding = store.should_show_onboarding();
    let lake_present = store.universe_lake_present.get();
    let lake_summary = store.universe_summary.get();
    let lake_empty = !lake_present
        || lake_summary
            .as_ref()
            .is_some_and(|s| s.total_companies == 0);
    let signals = store.inbox_signals.get();
    let filter = active_filter.get();
    let triages = store.signal_triages.get();
    let noise_expanded = store.inbox_noise_expanded.get();
    if !store.startup_hydrated.get() && signals.is_empty() {
        return view().flex_1().min_h(px(0.0)).bg(rgb(BG_VIEWPORT));
    }

    if lake_empty && signals.is_empty() {
        let mut content = view().p(px(20.0)).flex().flex_col().gap(px(16.0));
        if show_onboarding {
            content = content.child(onboarding_card(store));
        }
        content = content
            .child(crate::views::discovery_panel::discovery_panel(store))
            .child(render_inbox_empty_lake_state(store, l));
        return view()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .child(scroll().flex_1().min_h(px(0.0)).child(content));
    }
    let triage_map: HashMap<&str, &SignalTriageRecord> = triages
        .iter()
        .map(|tr| (tr.signal_id.as_str(), tr))
        .collect();
    let visible = filter_inbox_signals(&signals, filter);
    let visible_ids: Vec<String> = visible.iter().map(|s| s.signal_id.clone()).collect();
    let active_id = computed(move || {
        let st = store.inbox_state.get();
        st.selected_signal_id
            .filter(|id| visible_ids.iter().any(|v| v == id))
            .or_else(|| {
                visible_ids
                    .get(st.cursor_index.min(visible_ids.len().saturating_sub(1)))
                    .cloned()
            })
    });

    let list_inner = if visible.is_empty() {
        let empty_view = render_inbox_empty_filter_state(store, filter, l);
        crate::views::today_review_panel::today_with_discovery_and_empty_filter(store, empty_view)
    } else {
        let mut alerts_material: Vec<(usize, &SignalInboxRow, &SignalTriageRecord)> = Vec::new();
        let mut discovery_rows: Vec<(usize, &SignalInboxRow)> = Vec::new();
        let mut noise_rows: Vec<(usize, &SignalInboxRow, &SignalTriageRecord)> = Vec::new();
        for (idx, sig) in visible.iter().enumerate() {
            match triage_map.get(sig.signal_id.as_str()).copied() {
                Some(tr) if tr.verdict == TriageVerdict::Noise => noise_rows.push((idx, sig, tr)),
                Some(tr) if tr.verdict != TriageVerdict::NeedsVerification => {
                    alerts_material.push((idx, sig, tr))
                }
                _ => discovery_rows.push((idx, sig)),
            }
        }
        alerts_material.sort_by_key(|(_, _, tr)| std::cmp::Reverse(tr.verdict.priority()));
        let mut list_col = view().flex().flex_col();
        if !alerts_material.is_empty() {
            let hdr = l.t(
                "证伪警报 & 能力圈实质异动",
                "Falsification Alerts & Material Circle Deltas",
            );
            list_col = list_col.child(stream_group_header(hdr, alerts_material.len(), CORAL_FG));
            for (idx, sig, tr) in alerts_material {
                list_col = list_col.child(render_inbox_row(
                    store,
                    sig,
                    Some(tr.verdict),
                    idx,
                    active_id,
                    l,
                ));
            }
        }
        if !discovery_rows.is_empty() {
            let hdr = l.t("击球与发现", "Pitches & Discovery");
            list_col = list_col.child(stream_group_header(hdr, discovery_rows.len(), SKY_FG));
            for (idx, sig) in discovery_rows {
                let v = triage_map.get(sig.signal_id.as_str()).map(|tr| tr.verdict);
                list_col = list_col.child(render_inbox_row(store, sig, v, idx, active_id, l));
            }
        }
        if !noise_rows.is_empty() {
            let noise_cnt = noise_rows.len();
            let header_label = match l {
                UiLang::Zh => format!("常规低噪 ({noise_cnt}) · 点击展开/收起"),
                UiLang::En => format!("Routine Noise ({noise_cnt}) · Click to expand/collapse"),
            };
            list_col = list_col.child(
                view()
                    .px(px(14.0))
                    .py(px(8.0))
                    .bg(rgb(BG_WELL))
                    .border_b_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .hover(|s| s.bg(rgb(BG_HOVER)))
                    .cursor_pointer()
                    .on_press(move || store.toggle_inbox_noise_expanded())
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(header_label)
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_2XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_MUTED)),
                    )
                    .child(
                        text(if noise_expanded { "▾" } else { "▸" })
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_MUTED)),
                    ),
            );
            if noise_expanded {
                for (idx, sig, tr) in noise_rows {
                    list_col = list_col.child(render_inbox_row(
                        store,
                        sig,
                        Some(tr.verdict),
                        idx,
                        active_id,
                        l,
                    ));
                }
            }
        }
        list_col
    };

    let detail_pane = scroll()
        .flex_1()
        .min_h(px(0.0))
        .child(view().p(px(20.0)).child(dynamic(move || {
            let sig_id = active_id.get();
            let sigs = store.inbox_signals.get_untracked();
            let tris = store.signal_triages.get_untracked();
            let found = sig_id
                .as_deref()
                .and_then(|id| sigs.iter().find(|s| s.signal_id == id));
            found.map_or_else(
                || render_inbox_no_selection(l),
                |sig| {
                    let tr = tris.iter().find(|t| t.signal_id == sig.signal_id);
                    render_inbox_detail(store, sig, tr, l)
                },
            )
        })));
    let split = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex()
        .flex_row()
        .overflow_hidden()
        .child(
            view()
                .w(px(430.0))
                .flex_shrink_0()
                .h_full()
                .border_r_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .bg(rgb(BG_VIEWPORT))
                .flex()
                .flex_col()
                .child(scroll().flex_1().min_h(px(0.0)).child(list_inner)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex()
                .flex_col()
                .child(detail_pane),
        );

    if show_onboarding {
        view()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                view()
                    .px(px(20.0))
                    .pt(px(14.0))
                    .pb(px(10.0))
                    .border_b_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .child(onboarding_card(store)),
            )
            .child(split)
    } else {
        split
    }
}

fn stream_group_header(title: &str, count: usize, dot_color: u32) -> View {
    view()
        .px(px(14.0))
        .py(px(7.0))
        .bg(rgb(BG_ROW_ALT))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .w(px(5.0))
                        .h(px(5.0))
                        .rounded_full()
                        .bg(rgb(dot_color)),
                )
                .child(
                    text(title.to_owned())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_2XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_SECONDARY)),
                ),
        )
        .child(
            text(format!("{count}"))
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(INK_MUTED)),
        )
}

pub(super) fn triage_inference(l: UiLang, rationale: &str) -> String {
    let label = l.t("推论未核验", "Unverified inference");
    format!("{label} · {rationale}")
}

pub(super) fn triage_verdict_badge(
    verdict: TriageVerdict,
    l: UiLang,
) -> (&'static str, u32, u32, u32) {
    let alert = l.t("证伪警报", "Falsification Alert");
    let pending = l.t("待核查", "Needs verification");
    match verdict {
        TriageVerdict::FalsificationAlert => (alert, CORAL_FG, CORAL_BG, CORAL_BORDER),
        TriageVerdict::Material => (l.t("实质异动", "Material"), SKY_FG, SKY_BG, SKY_BORDER),
        TriageVerdict::NeedsVerification => (pending, GOLD_FG, GOLD_BG, GOLD_BORDER),
        TriageVerdict::Noise => (l.t("常规低噪", "Noise"), SLATE_FG, SLATE_BG, SLATE_BORDER),
    }
}

pub(super) fn render_triage_quotes_list(quotes: &[TriageQuote], l: UiLang) -> View {
    let mut col = view().flex().flex_col().gap(px(6.0));
    for q in quotes {
        let open_url = q.source_url.clone();
        let has_url = q.status == TextStatus::VerbatimVerified && !open_url.trim().is_empty();
        let label = match q.status {
            TextStatus::VerbatimVerified => l.t("逐字核验", "Verbatim verified"),
            TextStatus::Paraphrase => l.t("转述", "Paraphrase"),
            TextStatus::NeedsVerification => l.t("待核查", "Needs verification"),
        };
        let date = q.filing_date.as_deref().unwrap_or("—");
        col = col.child(
            view()
                .p(px(10.0))
                .rounded_sm()
                .bg(rgb(BG_SHELL))
                .border_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(format!("{label} · {} · {date}", q.section))
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(SKY_FG)),
                        )
                        .child(if has_url {
                            action_button(l.t("原文 ↗", "Source ↗"), false, move || {
                                open_external_url(&open_url)
                            })
                        } else {
                            view()
                        }),
                )
                .child(
                    text(q.quote.clone())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .line_height(px(18.0))
                        .text_color(rgb(INK_PRIMARY)),
                ),
        );
    }
    col
}

fn render_inbox_row(
    store: AppStore,
    sig: &SignalInboxRow,
    verdict_opt: Option<TriageVerdict>,
    idx: usize,
    active_id: Memo<Option<String>>,
    l: UiLang,
) -> View {
    let (kind_label, kind_fg, kind_bg, kind_br) = signal_kind_badge_for(sig.kind, l);
    let (st_label, st_fg, st_bg, st_br) = signal_status_badge_for(sig.status, l);
    let sig_id = sig.signal_id.clone();
    let sig_id_bg = sig.signal_id.clone();
    let secondary_tickers: Vec<&str> = sig
        .tickers
        .iter()
        .filter(|t| !t.eq_ignore_ascii_case(&sig.primary_ticker))
        .take(3)
        .map(String::as_str)
        .collect();
    let date_label = fmt_time_cn_for(Some(sig.updated_at_ms), l);
    let base_bg = [BG_VIEWPORT, BG_ROW_ALT][idx % 2];
    let is_sel = computed(move || active_id.with(|id| id.as_deref() == Some(sig_id_bg.as_str())));
    let row = view()
        .px(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .bg(move || {
            rgb(if is_sel.get() {
                BG_SELECTED_ROW
            } else {
                base_bg
            })
        })
        .hover(|s| s.bg(rgb(BG_HOVER)))
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .on_press(move || store.select_inbox_signal(&sig_id, idx));

    let mut top_left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0));
    if sig.status == SignalStatus::Unread {
        top_left = top_left.child(view().w(px(6.0)).h(px(6.0)).rounded_full().bg(rgb(kind_fg)));
    }
    top_left = top_left
        .child(badge_pill(kind_label, kind_fg, kind_bg, kind_br))
        .child(
            text(sig.primary_ticker.clone())
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(INK_HERO))
                .number_of_lines(1),
        );
    if !secondary_tickers.is_empty() {
        top_left = top_left.child(
            text(format!("← {}", secondary_tickers.join(", ")))
                .font_family(FONT_MONO_NUM)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(INK_MUTED))
                .truncate()
                .number_of_lines(1),
        );
    }

    let mut top_right = view()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0));
    if let Some(v) = verdict_opt {
        let (v_lbl, v_fg, v_bg, v_br) = triage_verdict_badge(v, l);
        top_right = top_right.child(badge_pill(v_lbl, v_fg, v_bg, v_br));
    }
    if sig.status != SignalStatus::Unread {
        top_right = top_right.child(badge_pill(st_label, st_fg, st_bg, st_br));
    }
    top_right = top_right.child(
        text(format!("{:.2}", sig.score))
            .font_family(FONT_MONO_NUM)
            .text_size(px(TEXT_2XS))
            .text_color(rgb(INK_MUTED)),
    );

    row.child(
        view()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(top_left)
            .child(top_right),
    )
    .child(
        text(sig.title.clone())
            .font_family(FONT_UI)
            .text_size(px(TEXT_SM))
            .font_weight(if sig.status == SignalStatus::Unread {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(move || rgb(if is_sel.get() { INK_HERO } else { INK_PRIMARY }))
            .truncate()
            .number_of_lines(1),
    )
    .child(
        view()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                view().flex_1().min_w(px(0.0)).child(
                    text(sig.summary.clone())
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED))
                        .truncate()
                        .number_of_lines(1),
                ),
            )
            .child(
                text(format!(
                    "{} {} · {}",
                    sig.evidence.len(),
                    l.t("条证据", "ev"),
                    date_label
                ))
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(INK_MUTED))
                .number_of_lines(1),
            ),
    )
}

fn render_inbox_detail(
    store: AppStore,
    sig: &SignalInboxRow,
    triage_opt: Option<&SignalTriageRecord>,
    l: UiLang,
) -> View {
    let (kind_label, kind_fg, kind_bg, kind_br) = signal_kind_badge_for(sig.kind, l);
    let (st_label, st_fg, st_bg, st_br) = signal_status_badge_for(sig.status, l);
    let ticker_open = sig.primary_ticker.clone();
    let id_watch = sig.signal_id.clone();
    let id_alan = sig.signal_id.clone();
    let id_toohard = sig.signal_id.clone();
    let id_archive = sig.signal_id.clone();
    let id_unread = sig.signal_id.clone();

    let reports = store.reports.get();
    let report_opt = reports
        .iter()
        .find(|r| r.ticker.eq_ignore_ascii_case(&sig.primary_ticker));
    let in_watchlist = report_opt.is_some();

    let details_snap = store.inbox_selected_details.get();
    let details_opt = details_snap
        .as_ref()
        .filter(|d| d.row.ticker.eq_ignore_ascii_case(&sig.primary_ticker));

    let industries = store.industries.get();
    let matched_ind = industry::find_industry_for_company(
        &industries,
        &sig.primary_ticker,
        details_opt.and_then(|d| d.row.sic),
    );
    let (circle_badge_label, cb_fg, cb_bg, cb_br) = if let Some(rep) = report_opt {
        let (fg, bg, br) = bucket_colors(rep.bucket);
        (
            match l {
                UiLang::Zh => format!("能力圈 · {}", rep.bucket.code()),
                UiLang::En => format!("Circle · {}", rep.bucket.code()),
            },
            fg,
            bg,
            br,
        )
    } else if let Some(ind) = matched_ind {
        let (fg, bg, br) = industry_status_colors(ind.status);
        let lbl = match (ind.status, l) {
            (IndustryStatus::InsideCircle, UiLang::Zh) => format!("能力圈行业 · {}", ind.title),
            (IndustryStatus::InsideCircle, UiLang::En) => format!("Circle Ind. · {}", ind.title),
            (IndustryStatus::Studying, UiLang::Zh) => format!("行业学习中 · {}", ind.title),
            (IndustryStatus::Studying, UiLang::En) => format!("Studying · {}", ind.title),
            (IndustryStatus::TooHard, UiLang::Zh) => format!("行业 Too Hard · {}", ind.title),
            (IndustryStatus::TooHard, UiLang::En) => format!("Ind. Too Hard · {}", ind.title),
        };
        (lbl, fg, bg, br)
    } else if let Some(det) = details_opt {
        let lbl = match (l, det.row.sic) {
            (UiLang::Zh, Some(sic)) => format!("未研究行业 · SIC {sic}"),
            (UiLang::En, Some(sic)) => format!("Unstudied · SIC {sic}"),
            (UiLang::Zh, None) => "未研究行业".into(),
            (UiLang::En, None) => "Unstudied Industry".into(),
        };
        (lbl, SLATE_FG, SLATE_BG, SLATE_BORDER)
    } else {
        (
            l.t("未入能力圈", "Outside Circle").to_owned(),
            SLATE_FG,
            SLATE_BG,
            SLATE_BORDER,
        )
    };

    let ind_ticker = sig.primary_ticker.clone();
    let ind_name = details_opt
        .map(|d| d.row.name.clone())
        .or_else(|| report_opt.map(|r| r.name.clone()))
        .unwrap_or_else(|| sig.primary_ticker.clone());
    let ind_sic = details_opt.and_then(|d| d.row.sic);
    let ind_sic_desc = details_opt.and_then(|d| d.row.sic_description.clone());

    let mut actions = view()
        .pt(px(8.0))
        .border_t_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(inbox_action_button(
            store,
            if in_watchlist {
                l.t("打开研报 Dossier", "Open Dossier")
            } else {
                l.t("在全市场雷达查看", "Open in Radar")
            },
            "↵",
            true,
            (CTA_INK, CTA_BG, CTA_BG),
            move || store.open_inbox_signal_target(&ticker_open),
        ))
        .child(inbox_action_button(
            store,
            l.t("研究所在行业", "Research Industry"),
            "⌘3",
            false,
            (SKY_FG, SKY_BG, SKY_BORDER),
            move || {
                store.open_or_create_industry_for_company(
                    &ind_ticker,
                    &ind_name,
                    ind_sic,
                    ind_sic_desc.as_deref(),
                );
            },
        ))
        .child(inbox_action_button(
            store,
            l.t("入观察池 WATCH", "Watch"),
            "w",
            false,
            (EMERALD_FG, EMERALD_BG, EMERALD_BORDER),
            move || store.triage_inbox_signal(&id_watch, SignalStatus::Watch, true, false),
        ))
        .child(inbox_action_button(
            store,
            l.t("Deep Research · Alan", "Deep Research"),
            "d",
            false,
            (VIOLET_FG, VIOLET_BG, VIOLET_BORDER),
            move || store.triage_inbox_signal(&id_alan, SignalStatus::Researching, false, true),
        ))
        .child(inbox_action_button(
            store,
            "Too Hard",
            "x",
            false,
            (SLATE_FG, SLATE_BG, SLATE_BORDER),
            move || store.triage_inbox_signal(&id_toohard, SignalStatus::TooHard, false, false),
        ))
        .child(inbox_action_button(
            store,
            l.t("归档", "Archive"),
            "e",
            false,
            (INK_SECONDARY, BG_WELL, BORDER_SUBTLE),
            move || store.triage_inbox_signal(&id_archive, SignalStatus::Archived, false, false),
        ));

    if sig.status != SignalStatus::Unread {
        actions = actions.child(inbox_action_button(
            store,
            l.t("标为未读", "Unread"),
            "u",
            false,
            (SKY_FG, SKY_BG, SKY_BORDER),
            move || store.triage_inbox_signal(&id_unread, SignalStatus::Unread, false, false),
        ));
    }

    let header_card = obsidian_card()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(badge_pill(kind_label, kind_fg, kind_bg, kind_br))
                        .child(badge_pill(st_label, st_fg, st_bg, st_br))
                        .child(badge_pill(circle_badge_label, cb_fg, cb_bg, cb_br))
                        .child(
                            text(sig.primary_ticker.clone())
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_LG))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .children(sig.tickers.iter().map(|t| {
                            let tk = t.clone();
                            view()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded_xs()
                                .bg(rgb(BG_WELL))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .cursor_pointer()
                                .on_press(move || store.open_inbox_signal_target(&tk))
                                .child(
                                    text(t.clone())
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_2XS))
                                        .text_color(rgb(INK_SECONDARY)),
                                )
                        })),
                )
                .child(
                    text(format!(
                        "Score {:.2} · {}",
                        sig.score,
                        fmt_time_cn_for(Some(sig.updated_at_ms), l)
                    ))
                    .font_family(FONT_MONO_NUM)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_MUTED))
                    .number_of_lines(1),
                ),
        )
        .child(
            text(sig.title.clone())
                .font_family(FONT_UI)
                .text_size(px(TEXT_LG))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        )
        .child(
            text(sig.summary.clone())
                .font_family(FONT_UI)
                .text_size(px(TEXT_BASE))
                .line_height(px(21.0))
                .text_color(rgb(INK_PRIMARY)),
        )
        .child(actions);

    let mut root = view().flex().flex_col().gap(px(16.0)).child(header_card);

    if let Some(tr) = triage_opt {
        root = root.child(render_stream_triage_card(store, sig, tr, l));
    }

    root = root.child(render_inbox_business_profile_card(
        store,
        sig,
        details_opt,
        l,
    ));

    if let Some(det) = details_opt {
        root = root.child(render_inbox_financial_snapshot_card(
            store,
            det,
            in_watchlist,
            l,
        ));
    }

    let mut ev_section = view().flex().flex_col().gap(px(10.0)).child(section_header(
        l.t("一手原文出处证据", "PRIMARY SOURCE EVIDENCE"),
        format!(
            "{} {} · 0 Flagship Token",
            sig.evidence.len(),
            l.t("条检索片段", "retrieved chunks")
        ),
    ));

    if sig.evidence.is_empty() {
        ev_section = ev_section.child(
            obsidian_card().p(px(16.0)).child(
                text(
                    l.t(
                        "该信号暂无附带原文引用片段。",
                        "No source excerpts attached to this signal.",
                    )
                    .to_owned(),
                )
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .text_color(rgb(INK_MUTED)),
            ),
        );
    } else {
        ev_section = ev_section.children(
            sig.evidence
                .iter()
                .map(|ev| render_evidence_card(store, ev, l)),
        );
    }

    root.child(ev_section)
}

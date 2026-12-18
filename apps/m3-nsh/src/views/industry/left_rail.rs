//! Left rail composers, filters, industry cards, theme promotion rail, and empty guide.

use crate::components::{action_button, badge_pill, obsidian_card, styled_input};
use crate::icons::{ICON_PLUS, icon};
use crate::stores::AppStore;
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::industry::{IndustryProfile, IndustryStatus};
use m3_core::lake::LakeDb;
use nsh_core::prelude::*;

// ── Left Rail ────────────────────────────────────────────────────────────────

pub(super) fn render_left_rail(store: AppStore) -> View {
    view()
        .w(px(320.0))
        .flex_shrink_0()
        .h_full()
        .border_r_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .bg(rgb(BG_SURFACE))
        .flex()
        .flex_col()
        .child(
            scroll().flex_1().min_h(px(0.0)).w_full().child(
                view()
                    .w_full()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(render_topic_composer(store))
                    .child(render_company_bind_composer(store))
                    .child(render_status_filter_bar(store))
                    .child(render_industry_cards_list(store))
                    .child(render_themes_promotion_rail(store)),
            ),
        )
}

fn render_topic_composer(store: AppStore) -> View {
    obsidian_card()
        .w_full()
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(icon(ICON_PLUS, 12.0).text_color(rgb(SKY_FG)))
                .child(
                    text(move || {
                        store
                            .lang
                            .get()
                            .t("新建行业研究（自由主题）", "New Industry Study (Topic)")
                            .to_owned()
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_HERO)),
                ),
        )
        .child(
            styled_input(
                move || store.industry_new_topic_input.get(),
                move || {
                    store
                        .lang
                        .get()
                        .t(
                            "输入行业/主题（如 EDA软件、血透诊所）…",
                            "Industry topic (e.g. EDA, Dialysis)…",
                        )
                        .to_owned()
                },
                false,
            )
            .w_full()
            .on_change(move |val: &str| store.industry_new_topic_input.set(val.to_owned()))
            .on_submit(move |val: &str| store.open_or_create_industry_from_topic(val)),
        )
        .child(action_button(
            move || {
                store
                    .lang
                    .get()
                    .t("自动匹配代表公司并创建", "Match Peers & Start Study")
                    .to_owned()
            },
            true,
            move || {
                let topic = store.industry_new_topic_input.get_untracked();
                store.open_or_create_industry_from_topic(&topic);
            },
        ))
}

fn render_company_bind_composer(store: AppStore) -> View {
    let company_input = signal(String::new());
    obsidian_card()
        .w_full()
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(icon(ICON_PLUS, 12.0).text_color(rgb(SKY_FG)))
                .child(
                    text(move || {
                        store
                            .lang
                            .get()
                            .t("按标的快速定位/建组", "Quick Bind by Company Ticker")
                            .to_owned()
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_HERO)),
                ),
        )
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    styled_input(
                        move || company_input.get(),
                        move || {
                            store
                                .lang
                                .get()
                                .t("代码如 NVDA / MSFT…", "Ticker e.g. NVDA…")
                                .to_owned()
                        },
                        true,
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .on_change(move |val: &str| company_input.set(val.to_owned()))
                    .on_submit(move |val: &str| {
                        trigger_quick_company_industry(store, company_input, val);
                    }),
                )
                .child(action_button(
                    move || store.lang.get().t("建组", "Bind").to_owned(),
                    false,
                    move || {
                        let raw = company_input.get_untracked();
                        trigger_quick_company_industry(store, company_input, &raw);
                    },
                )),
        )
}

fn trigger_quick_company_industry(store: AppStore, input_sig: Signal<String>, raw: &str) {
    let upper = raw.trim().to_ascii_uppercase();
    let l = store.lang.get_untracked();
    if upper.is_empty() {
        store.set_info_notice(
            l.t("请输入公司代码后再关联行业", "Enter a company ticker first")
                .to_owned(),
        );
        return;
    }

    let mut company_name = store.reports.with_untracked(|reps| {
        reps.iter()
            .find(|r| r.ticker.eq_ignore_ascii_case(&upper))
            .map(|r| r.name.clone())
            .unwrap_or_default()
    });
    let mut sic: Option<u32> = None;
    let mut sic_desc: Option<String> = None;

    if !store.universe_syncing.get_untracked() && !store.inbox_catching_up.get_untracked() {
        let paths = store.paths.get_untracked();
        if let Ok(Some(db)) = LakeDb::open_read_only_if_exists(&paths)
            && let Ok(rows) = db.load_universe_rows_by_tickers(std::slice::from_ref(&upper))
            && let Some(row) = rows.into_iter().next()
        {
            if company_name.is_empty() {
                company_name = row.name;
            }
            sic = row.sic;
            sic_desc = row.sic_description;
        }
    }

    store.open_or_create_industry_for_company(&upper, &company_name, sic, sic_desc.as_deref());
    input_sig.set(String::new());
}

fn render_status_filter_bar(store: AppStore) -> View {
    let filters: [Option<IndustryStatus>; 4] = [
        None,
        Some(IndustryStatus::Studying),
        Some(IndustryStatus::InsideCircle),
        Some(IndustryStatus::TooHard),
    ];

    view()
        .w_full()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .children(filters.into_iter().map(|st_opt| {
            let active = computed(move || store.industry_status_filter.get() == st_opt);
            view()
                .px(px(8.0))
                .py(px(4.0))
                .rounded_sm()
                .cursor_pointer()
                .bg(move || rgb(if active.get() { BG_ACTIVE } else { BG_WELL }))
                .border_1()
                .border_color(move || {
                    rgb(if active.get() {
                        BORDER_PILL
                    } else {
                        BORDER_HAIRLINE
                    })
                })
                .hover(|s| s.bg(rgb(BG_HOVER)))
                .on_press(move || store.industry_status_filter.set(st_opt))
                .child(
                    text(move || {
                        let l = store.lang.get();
                        match st_opt {
                            None => l.t("全部", "All").to_owned(),
                            Some(st) => st.label_for(l).to_owned(),
                        }
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        rgb(if active.get() {
                            INK_HERO
                        } else {
                            INK_SECONDARY
                        })
                    }),
                )
        }))
}

fn render_industry_cards_list(store: AppStore) -> View {
    view()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(dynamic(move || {
            let l = store.lang.get();
            let filter = store.industry_status_filter.get();
            let selected_slug = store.selected_industry_slug.get();
            let filtered: Vec<IndustryProfile> = store.industries.with(|list| {
                list.iter()
                    .filter(|p| filter.is_none_or(|st| p.status == st))
                    .cloned()
                    .collect()
            });

            if filtered.is_empty() {
                return view()
                    .w_full()
                    .p(px(12.0))
                    .rounded_md()
                    .bg(rgb(BG_WELL))
                    .border_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .child(
                        text(
                            l.t(
                                "暂无匹配行业研究。请在上方输入主题/代码，或从下方 SIC 主题聚类一键发起。",
                                "No matching industry studies. Enter a topic/ticker above or promote a cluster below.",
                            )
                            .to_owned(),
                        )
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .line_height(px(18.0))
                        .text_color(rgb(INK_MUTED)),
                    )
                    .into_element();
            }

            view()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(filtered.into_iter().map(|ind| {
                    let is_selected = selected_slug.as_deref() == Some(ind.slug.as_str());
                    let (st_fg, st_bg, st_br) = industry_status_colors(ind.status);
                    let slug = ind.slug.clone();
                    let anchor = ind.valuation_anchor_label();
                    let total_fq = ind.feynman_questions.len();
                    let done_fq = ind.feynman_checked.iter().filter(|b| **b).count();
                    let peer_label = match l {
                        UiLang::Zh => format!("{} 家代表公司", ind.bound_tickers.len()),
                        UiLang::En => format!("{} peers", ind.bound_tickers.len()),
                    };

                    let mut meta_row = view()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(peer_label)
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                        );

                    let mut right_meta = view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0));
                    if total_fq > 0 {
                        let fq_color = if done_fq == total_fq {
                            EMERALD_FG
                        } else if done_fq > 0 {
                            GOLD_FG
                        } else {
                            INK_MUTED
                        };
                        let fq_txt = match l {
                            UiLang::Zh => format!("费曼 {done_fq}/{total_fq}"),
                            UiLang::En => format!("Feynman {done_fq}/{total_fq}"),
                        };
                        right_meta = right_meta.child(
                            text(fq_txt)
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(fq_color)),
                        );
                    }
                    if let Some(a) = anchor {
                        right_meta = right_meta.child(
                            text(a)
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(EMERALD_FG)),
                        );
                    }
                    meta_row = meta_row.child(right_meta);

                    view()
                        .w_full()
                        .p(px(10.0))
                        .rounded_md()
                        .cursor_pointer()
                        .bg(rgb(if is_selected {
                            BG_SELECTED_ROW
                        } else {
                            BG_VIEWPORT
                        }))
                        .border_1()
                        .border_color(rgb(if is_selected {
                            BORDER_PILL
                        } else {
                            BORDER_HAIRLINE
                        }))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .on_press(move || store.select_industry(&slug))
                        .child(
                            view()
                                .w_full()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    view().flex_1().min_w(px(0.0)).child(
                                        text(ind.title)
                                            .font_family(FONT_UI)
                                            .text_size(px(TEXT_XS))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(INK_HERO))
                                            .truncate()
                                            .number_of_lines(1),
                                    ),
                                )
                                .child(badge_pill(
                                    ind.status.label_for(l).to_owned(),
                                    st_fg,
                                    st_bg,
                                    st_br,
                                )),
                        )
                        .child(meta_row)
                }))
                .into_element()
        }))
}

fn render_themes_promotion_rail(store: AppStore) -> View {
    view()
        .w_full()
        .pt(px(10.0))
        .border_t_1()
        .border_color(rgb(BORDER_HAIRLINE))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view().flex_1().min_w(px(0.0)).child(
                        text(move || {
                            store
                                .lang
                                .get()
                                .t("SIC / 主题聚类快速发起", "Promote SIC / Theme Clusters")
                                .to_owned()
                        })
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK_SECONDARY))
                        .truncate()
                        .number_of_lines(1),
                    ),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded_xs()
                        .cursor_pointer()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .on_press(move || store.start_themes_sync())
                        .child(
                            text(move || {
                                let l = store.lang.get();
                                if store.themes_syncing.get() {
                                    l.t("同步中…", "Syncing…").to_owned()
                                } else {
                                    l.t("同步聚类", "Sync").to_owned()
                                }
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(SKY_FG)),
                        ),
                ),
        )
        .child(when(
            move || store.themes_error.with(|e| e.is_some()),
            move || {
                view()
                    .w_full()
                    .p(px(8.0))
                    .rounded_sm()
                    .bg(rgba(CORAL_BG))
                    .border_1()
                    .border_color(rgba(CORAL_BORDER))
                    .child(
                        text(move || store.themes_error.get().unwrap_or_default())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_2XS))
                            .text_color(rgb(CORAL_FG)),
                    )
            },
        ))
        .child(dynamic(move || {
            let l = store.lang.get();
            let clusters = store
                .themes_file
                .with(|tf| tf.clusters.iter().take(8).cloned().collect::<Vec<_>>());
            if clusters.is_empty() {
                return view()
                    .w_full()
                    .p(px(10.0))
                    .rounded_sm()
                    .bg(rgb(BG_WELL))
                    .border_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .child(
                        text(
                            l.t(
                                "点击「同步聚类」从 DuckDB L0 生成商业原型簇。",
                                "Click Sync to cluster US companies by SIC & archetype.",
                            )
                            .to_owned(),
                        )
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_2XS))
                        .text_color(rgb(INK_MUTED)),
                    )
                    .into_element();
            }

            view()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .children(clusters.into_iter().map(|cluster| {
                    let count = cluster.tickers.len().max(cluster.members.len());
                    let title = cluster.title.clone();
                    let cluster_for_click = cluster.clone();
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .hover(|s| s.bg(rgb(BG_HOVER)))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_press(move || {
                            store.open_or_create_industry_from_theme(&cluster_for_click);
                        })
                        .child(
                            view().flex_1().min_w(px(0.0)).child(
                                text(format!("{title} ({count})"))
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_PRIMARY))
                                    .truncate()
                                    .number_of_lines(1),
                            ),
                        )
                        .child(
                            text(l.t("研究 →", "Study →").to_owned())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(SKY_FG)),
                        )
                }))
                .into_element()
        }))
}

// ── Main Studio Empty Guide ──────────────────────────────────────────────────

pub(super) fn render_industry_empty_guide(store: AppStore) -> View {
    obsidian_card()
        .w_full()
        .p(px(24.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(badge_pill(
                    move || store.lang.get().t("行业研究", "INDUSTRY STUDIO").to_owned(),
                    VIOLET_FG,
                    VIOLET_BG,
                    VIOLET_BORDER,
                ))
                .child(badge_pill(
                    move || store.lang.get().t("人类主权", "HUMAN SOVEREIGNTY").to_owned(),
                    GOLD_FG,
                    GOLD_BG,
                    GOLD_BORDER,
                )),
        )
        .child(
            text(move || {
                store
                    .lang
                    .get()
                    .t(
                        "行业研究工作台 · 从 Too Hard 扩展你的能力圈",
                        "Industry Research Studio · Expand Your Circle Beyond Too Hard",
                    )
                    .to_owned()
            })
            .font_family(FONT_UI)
            .text_size(px(TEXT_LG))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(INK_HERO)),
        )
        .child(
            text(move || {
                store
                    .lang
                    .get()
                    .t(
                        "未研究过的行业不应盲目给出机械击球价。你可以通过三种方式启动行业研究：(1) 在左侧输入自由主题；(2) 输入任意公司代码快速按 SIC 建组（或在收件箱/雷达中点击「发起 / 查看行业研究」）；(3) 从左下角的商业原型聚类一键发起。\n\nAlan 会自动结合代表公司 SEC 10-K 原文、本地 5 年财务矩阵与公开网页资料完成 4 视角研究并生成费曼自测题。唯有当你通过费曼自检、手动设好估值锚并亲手点击「毕业进能力圈」，且具体标的纳入 IN 核心池后，才会触发正式击球区提醒。",
                        "Unknown industries never receive blind mechanical Strike alerts. Start an Industry Study in 3 ways: (1) enter a free-form topic on the left, (2) bind a company ticker by SIC (or click 'Study Industry' in Inbox/Radar), or (3) promote an archetype cluster below.\n\nAlan combines representative SEC 10-Ks, the local 5Y Peer Matrix, and bounded public web search with strict source separation. Formal Strike Zone alerts trigger only after you graduate the industry, pass Feynman checks, and promote a company into IN (Core Circle).",
                    )
                    .to_owned()
            })
            .font_family(FONT_UI)
            .text_size(px(TEXT_BASE))
            .line_height(px(21.0))
            .text_color(rgb(INK_SECONDARY)),
        )
}

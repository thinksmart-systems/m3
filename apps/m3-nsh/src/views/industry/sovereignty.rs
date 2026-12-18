//! Industry header card and human sovereignty card (valuation anchors, Feynman checklist, notes).

use crate::components::{
    action_button, animate_shell_spring, badge_pill, concept_hint, obsidian_card, seg_group,
    styled_input,
};
use crate::icons::{ICON_CHECK, ICON_CLOSE, icon};
use crate::stores::{AlanCanvasTab, AlanScope, AppStore, INDUSTRY_VALUATION_PRESETS};
use crate::theme::*;
use m3_core::i18n::UiLang;
use m3_core::industry::{IndustryProfile, IndustryStatus};
use nsh_core::prelude::*;
use rust_decimal::Decimal;

pub(super) fn render_header_card(store: AppStore, profile: &IndustryProfile) -> View {
    let status = profile.status;
    let title = profile.title.clone();
    let slug = profile.slug.clone();
    let slug_for_progress = slug.clone();
    let slug_for_btn = slug.clone();
    let slug_for_alan = slug.clone();
    let slug_for_feynman = slug.clone();
    let sic_codes = profile.sic_codes.clone();
    let (st_fg, st_bg, st_br) = industry_status_colors(status);

    let status_options: [IndustryStatus; 3] = [
        IndustryStatus::Studying,
        IndustryStatus::InsideCircle,
        IndustryStatus::TooHard,
    ];

    obsidian_card()
        .w_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge_pill(
                            move || status.label_for(store.lang.get()).to_owned(),
                            st_fg,
                            st_bg,
                            st_br,
                        ))
                        .child(
                            text(title)
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_LG))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(INK_HERO)),
                        )
                        .child(badge_pill(slug.clone(), SLATE_FG, SLATE_BG, SLATE_BORDER))
                        .child(
                            text(move || {
                                let l = store.lang.get();
                                if sic_codes.is_empty() {
                                    l.t("自定义主题池", "Custom Archetype Pool").to_owned()
                                } else {
                                    format!(
                                        "SIC {}",
                                        sic_codes
                                            .iter()
                                            .map(u32::to_string)
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    )
                                }
                            })
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_MUTED)),
                        ),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(action_button(
                            move || {
                                store
                                    .lang
                                    .get()
                                    .t("打开 Alan 讨论", "Open Alan Discussion")
                                    .to_owned()
                            },
                            false,
                            move || {
                                animate_shell_spring();
                                store.open_alan_for_scope(
                                    AlanScope::Industry(slug_for_alan.clone()),
                                    AlanCanvasTab::Interrogate,
                                );
                            },
                        ))
                        .child(action_button(
                            move || {
                                store
                                    .lang
                                    .get()
                                    .t("开启费曼答辩", "Start Feynman Defense")
                                    .to_owned()
                            },
                            false,
                            move || {
                                animate_shell_spring();
                                store.open_alan_for_scope(
                                    AlanScope::Industry(slug_for_feynman.clone()),
                                    AlanCanvasTab::Feynman,
                                );
                            },
                        ))
                        .child(
                            view()
                                .flex_shrink_0()
                                .px(px(14.0))
                                .py(px(8.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgba(VIOLET_BG))
                                .border_1()
                                .border_color(rgba(VIOLET_BORDER))
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .active(|s| s.bg(rgb(BG_ACTIVE)))
                                .on_press(move || store.start_industry_deep_research())
                                .child(
                                    text(move || {
                                        let l = store.lang.get();
                                        let running = store.industry_research_running.get()
                                            && store.industry_research_slug.get().as_deref()
                                                == Some(slug_for_btn.as_str());
                                        if running {
                                            l.t("行业 4 视角深研中…", "Industry 4-Lens Running…")
                                                .to_owned()
                                        } else {
                                            l.t(
                                                "生成 / 刷新行业 4 视角深研",
                                                "Generate / Refresh Industry 4-Lens",
                                            )
                                            .to_owned()
                                        }
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(VIOLET_FG))
                                    .number_of_lines(1),
                                ),
                        ),
                ),
        )
        .child(when(
            move || {
                store.industry_research_running.get()
                    && store.industry_research_slug.get().as_deref()
                        == Some(slug_for_progress.as_str())
                    && store.industry_research_progress.with(|p| p.is_some())
            },
            move || {
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded_sm()
                    .bg(rgba(VIOLET_BG))
                    .border_1()
                    .border_color(rgba(VIOLET_BORDER))
                    .child(
                        text(move || store.industry_research_progress.get().unwrap_or_default())
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(VIOLET_FG)),
                    )
            },
        ))
        .child(
            view()
                .w_full()
                .pt(px(10.0))
                .border_t_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(move || {
                                store
                                    .lang
                                    .get()
                                    .t("能力圈裁决", "Circle Graduation")
                                    .to_owned()
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(concept_hint(move || {
                            store
                                .lang
                                .get()
                                .t(
                                    "仅人类可将行业毕业进能力圈；毕业后按估值锚解锁击球区信号。",
                                    "Only human judgment graduates an industry into your Circle, unlocking Circle-gated Strike alerts at your multiple anchor.",
                                )
                                .to_owned()
                        })),
                )
                .child(
                    view()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .children(status_options.into_iter().map(|opt| {
                            let active = status == opt;
                            let (fg, bg, br) = industry_status_colors(opt);
                            view()
                                .flex_shrink_0()
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(if active { rgba(bg) } else { rgb(BG_WELL) })
                                .border_1()
                                .border_color(if active {
                                    rgba(br)
                                } else {
                                    rgb(BORDER_SUBTLE)
                                })
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .on_press(move || store.set_selected_industry_status(opt))
                                .child(
                                    text(move || {
                                        let l = store.lang.get();
                                        match opt {
                                            IndustryStatus::Studying => {
                                                l.t("学习中", "Studying").to_owned()
                                            }
                                            IndustryStatus::InsideCircle => {
                                                l.t("毕业进能力圈 ✓", "Graduate to Circle ✓")
                                                    .to_owned()
                                            }
                                            IndustryStatus::TooHard => {
                                                l.t("标为 Too Hard", "Mark Too Hard").to_owned()
                                            }
                                        }
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if active { fg } else { INK_SECONDARY }))
                                    .number_of_lines(1),
                                )
                        }))
                        .child({
                            let slug_confirm = slug.clone();
                            let slug_delete = slug.clone();
                            view().ml(px(6.0)).child(dynamic(move || {
                                let l = store.lang.get();
                                let confirming = store
                                    .industry_delete_confirm_slug
                                    .get()
                                    .as_deref()
                                    == Some(slug_confirm.as_str());
                                if confirming {
                                    let del_slug = slug_delete.clone();
                                    view()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            view()
                                                .px(px(10.0))
                                                .py(px(5.0))
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .bg(rgba(CORAL_BG))
                                                .border_1()
                                                .border_color(rgba(CORAL_BORDER))
                                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                                .on_press(move || store.delete_industry(&del_slug))
                                                .child(
                                                    text(l.t("确认删除", "Confirm Delete"))
                                                        .font_family(FONT_UI)
                                                        .text_size(px(TEXT_XS))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(CORAL_FG))
                                                        .number_of_lines(1),
                                                ),
                                        )
                                        .child(
                                            view()
                                                .px(px(8.0))
                                                .py(px(5.0))
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .bg(rgb(BG_WELL))
                                                .border_1()
                                                .border_color(rgb(BORDER_SUBTLE))
                                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                                .on_press(move || {
                                                    store.industry_delete_confirm_slug.set(None)
                                                })
                                                .child(
                                                    text(l.t("取消", "Cancel"))
                                                        .font_family(FONT_UI)
                                                        .text_size(px(TEXT_XS))
                                                        .text_color(rgb(INK_SECONDARY))
                                                        .number_of_lines(1),
                                                ),
                                        )
                                        .into_element()
                                } else {
                                    let arm_slug = slug_confirm.clone();
                                    view()
                                        .px(px(10.0))
                                        .py(px(5.0))
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .bg(rgb(BG_WELL))
                                        .border_1()
                                        .border_color(rgb(BORDER_SUBTLE))
                                        .hover(|s| s.bg(rgba(CORAL_BG)))
                                        .on_press(move || {
                                            store
                                                .industry_delete_confirm_slug
                                                .set(Some(arm_slug.clone()));
                                        })
                                        .child(
                                            text(l.t("删除研究", "Delete"))
                                                .font_family(FONT_UI)
                                                .text_size(px(TEXT_XS))
                                                .text_color(rgb(INK_MUTED))
                                                .number_of_lines(1),
                                        )
                                        .into_element()
                                }
                            }))
                        }),
                ),
        )
}

pub(super) fn render_sovereignty_card(store: AppStore, profile: &IndustryProfile) -> View {
    let metric_basis = signal(0u8); // 0 = EV/EBIT, 1 = P/E, 2 = EV/FCF (informational lens)
    let anchor_label_opt = profile.valuation_anchor_label();
    let mult_low = profile.multiple_low;
    let mult_high = profile.multiple_high;
    let bound_tickers = profile.bound_tickers.clone();
    let feynman_questions = profile.feynman_questions.clone();
    let feynman_checked = profile.feynman_checked.clone();
    let checked_count = feynman_checked.iter().filter(|b| **b).count();
    let total_fq = feynman_questions.len();
    let slug_fq = profile.slug.clone();

    let metric_lenses: [(u8, &str); 3] = [(0, "EV/EBIT"), (1, "P/E"), (2, "EV/FCF")];

    obsidian_card()
        .w_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        // Card header
        .child(
            view()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(move || {
                        store
                            .lang
                            .get()
                            .t("人类主权区", "Human Sovereignty")
                            .to_owned()
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_MD))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_HERO)),
                )
                .child(badge_pill(
                    move || store.lang.get().t("仅人类可编辑", "HUMAN ONLY").to_owned(),
                    GOLD_FG,
                    GOLD_BG,
                    GOLD_BORDER,
                )),
        )
        // 1. Valuation Multiple Anchor
        .child(
            view()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    view()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(move || {
                                let l = store.lang.get();
                                match (l, anchor_label_opt.as_deref()) {
                                    (UiLang::Zh, Some(lbl)) => format!(
                                        "行业合理倍数锚：{lbl}（毕业进能力圈后，按倍数下沿折算击球价）"
                                    ),
                                    (UiLang::En, Some(lbl)) => format!(
                                        "Valuation Multiple Anchor: {lbl} (low end drives Circle Strike Price)"
                                    ),
                                    (UiLang::Zh, None) => {
                                        "行业合理倍数锚：尚未设定（默认 18x，可点选预设或输入区间）"
                                            .to_owned()
                                    }
                                    (UiLang::En, None) => {
                                        "Valuation Multiple Anchor: Unset (defaults to 18x; pick a preset or enter custom band)"
                                            .to_owned()
                                    }
                                }
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(
                            seg_group().children(metric_lenses.into_iter().map(|(id, name)| {
                                let is_active = computed(move || metric_basis.get() == id);
                                view()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded_xs()
                                    .cursor_pointer()
                                    .bg(move || {
                                        if is_active.get() {
                                            rgba(SKY_BG)
                                        } else {
                                            rgba(0x00000000)
                                        }
                                    })
                                    .on_press(move || metric_basis.set(id))
                                    .child(
                                        text(name)
                                            .font_family(FONT_MONO_TERM)
                                            .text_size(px(TEXT_2XS))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                rgb(if is_active.get() {
                                                    SKY_FG
                                                } else {
                                                    INK_MUTED
                                                })
                                            }),
                                    )
                            })),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .children(INDUSTRY_VALUATION_PRESETS.iter().map(|preset| {
                            let lo_d = Decimal::from(preset.low);
                            let hi_d = Decimal::from(preset.high);
                            let active = mult_low == Some(lo_d) && mult_high == Some(hi_d);
                            let zh = preset.label_zh;
                            let en = preset.label_en;
                            view()
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(if active {
                                    rgba(EMERALD_BG)
                                } else {
                                    rgb(BG_WELL)
                                })
                                .border_1()
                                .border_color(if active {
                                    rgba(EMERALD_BORDER)
                                } else {
                                    rgb(BORDER_SUBTLE)
                                })
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .on_press(move || {
                                    store.set_selected_industry_anchor(Some(lo_d), Some(hi_d));
                                })
                                .child(
                                    text(move || store.lang.get().t(zh, en).to_owned())
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(if active {
                                            EMERALD_FG
                                        } else {
                                            INK_PRIMARY
                                        })),
                                )
                        })),
                )
                .child(
                    view()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(move || {
                                let l = store.lang.get();
                                let basis = match metric_basis.get() {
                                    0 => "EV/EBIT",
                                    1 => "P/E",
                                    _ => "EV/FCF",
                                };
                                match l {
                                    UiLang::Zh => format!("自定义区间 ({basis}):"),
                                    UiLang::En => format!("Custom Band ({basis}):"),
                                }
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_MUTED)),
                        )
                        .child(
                            styled_input(
                                move || store.industry_anchor_low_draft.get(),
                                move || store.lang.get().t("下沿 x", "Low x").to_owned(),
                                true,
                            )
                            .w(px(78.0))
                            .on_change(move |val: &str| {
                                store.industry_anchor_low_draft.set(val.to_owned())
                            })
                            .on_submit(move |_: &str| apply_anchor_drafts(store)),
                        )
                        .child(
                            text("–")
                                .font_family(FONT_MONO_NUM)
                                .text_size(px(TEXT_SM))
                                .text_color(rgb(INK_MUTED)),
                        )
                        .child(
                            styled_input(
                                move || store.industry_anchor_high_draft.get(),
                                move || store.lang.get().t("上沿 x", "High x").to_owned(),
                                true,
                            )
                            .w(px(78.0))
                            .on_change(move |val: &str| {
                                store.industry_anchor_high_draft.set(val.to_owned())
                            })
                            .on_submit(move |_: &str| apply_anchor_drafts(store)),
                        )
                        .child(action_button(
                            move || store.lang.get().t("应用区间", "Apply Band").to_owned(),
                            false,
                            move || apply_anchor_drafts(store),
                        ))
                        .child(action_button(
                            move || store.lang.get().t("清除", "Clear").to_owned(),
                            false,
                            move || store.set_selected_industry_anchor(None, None),
                        )),
                ),
        )
        // 2. Bound Peer Tickers Chips
        .child(
            view()
                .w_full()
                .pt(px(10.0))
                .border_t_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    text(move || {
                        store
                            .lang
                            .get()
                            .t("代表公司池", "Bound Peers")
                            .to_owned()
                    })
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .text_color(rgb(INK_SECONDARY)),
                )
                .child(
                    view()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .children(bound_tickers.into_iter().map(|tk| {
                            let tk_open = tk.clone();
                            let tk_rm = tk.clone();
                            view()
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded_xs()
                                .bg(rgb(BG_WELL))
                                .border_1()
                                .border_color(rgb(BORDER_SUBTLE))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    view()
                                        .cursor_pointer()
                                        .hover(|s| s.opacity(0.85))
                                        .on_press(move || store.open_company_contextual(&tk_open))
                                        .child(
                                            text(tk)
                                                .font_family(FONT_MONO_NUM)
                                                .text_size(px(TEXT_XS))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(SKY_FG)),
                                        ),
                                )
                                .child(
                                    view()
                                        .cursor_pointer()
                                        .px(px(2.0))
                                        .hover(|s| s.opacity(0.8))
                                        .on_press(move || {
                                            store.remove_ticker_from_selected_industry(&tk_rm);
                                        })
                                        .child(icon(ICON_CLOSE, 10.0).text_color(rgb(INK_MUTED))),
                                )
                        }))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    styled_input(
                                        move || store.industry_add_ticker_input.get(),
                                        move || {
                                            store
                                                .lang
                                                .get()
                                                .t("+ 代码回车", "+ Ticker ↵")
                                                .to_owned()
                                        },
                                        true,
                                    )
                                    .w(px(120.0))
                                    .on_change(move |val: &str| {
                                        store.industry_add_ticker_input.set(val.to_owned())
                                    })
                                    .on_submit(move |val: &str| {
                                        store.add_ticker_to_selected_industry(val);
                                    }),
                                )
                                .child(action_button(
                                    move || store.lang.get().t("添加", "Add").to_owned(),
                                    false,
                                    move || {
                                        let tk = store.industry_add_ticker_input.get_untracked();
                                        store.add_ticker_to_selected_industry(&tk);
                                    },
                                )),
                        ),
                ),
        )
        // 3. Feynman 4-Criterion Checklist
        .child(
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
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(move || {
                                        store
                                            .lang
                                            .get()
                                            .t("费曼通关自检", "Feynman Check")
                                            .to_owned()
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(INK_SECONDARY)),
                                )
                                .child(concept_hint(move || {
                                    store
                                        .lang
                                        .get()
                                        .t(
                                            "用自己的语言讲清商业本质与死法后，再将行业毕业进能力圈。",
                                            "Confirm you can explain the economics and failure modes simply before graduating this industry.",
                                        )
                                        .to_owned()
                                })),
                        )
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(action_button(
                                    move || {
                                        store
                                            .lang
                                            .get()
                                            .t("开启费曼答辩", "Start Feynman Defense")
                                            .to_owned()
                                    },
                                    false,
                                    move || {
                                        animate_shell_spring();
                                        store.open_alan_for_scope(
                                            AlanScope::Industry(slug_fq.clone()),
                                            AlanCanvasTab::Feynman,
                                        );
                                    },
                                ))
                                .child(badge_pill(
                                    format!("{checked_count}/{total_fq}"),
                                    if total_fq > 0 && checked_count == total_fq {
                                        EMERALD_FG
                                    } else {
                                        GOLD_FG
                                    },
                                    if total_fq > 0 && checked_count == total_fq {
                                        EMERALD_BG
                                    } else {
                                        GOLD_BG
                                    },
                                    if total_fq > 0 && checked_count == total_fq {
                                        EMERALD_BORDER
                                    } else {
                                        GOLD_BORDER
                                    },
                                )),
                        ),
                )
                .child(if feynman_questions.is_empty() {
                    view()
                        .w_full()
                        .p(px(10.0))
                        .rounded_sm()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .child(
                            text(move || {
                                store
                                    .lang
                                    .get()
                                    .t(
                                        "尚未生成费曼自检清单。点击右上角「生成 / 刷新行业 4 视角深研」后将自动提炼 4 道检验题。",
                                        "No Feynman criteria yet. Click 'Generate / Refresh Industry 4-Lens' to generate the 4 mastery checks.",
                                    )
                                    .to_owned()
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_MUTED)),
                        )
                } else {
                    view().w_full().flex().flex_col().gap(px(6.0)).children(
                        feynman_questions.into_iter().enumerate().map(|(idx, q)| {
                            let checked = feynman_checked.get(idx).copied().unwrap_or(false);
                            view()
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgb(BG_WELL))
                                .border_1()
                                .border_color(if checked {
                                    rgba(EMERALD_BORDER)
                                } else {
                                    rgb(BORDER_HAIRLINE)
                                })
                                .hover(|s| s.bg(rgb(BG_HOVER)))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .on_press(move || store.toggle_selected_industry_feynman(idx))
                                .child({
                                    let mut box_el = view()
                                        .w(px(15.0))
                                        .h(px(15.0))
                                        .flex_shrink_0()
                                        .rounded_xs()
                                        .border_1()
                                        .flex()
                                        .items_center()
                                        .justify_center();
                                    if checked {
                                        box_el = box_el
                                            .bg(rgba(EMERALD_BG))
                                            .border_color(rgba(EMERALD_BORDER))
                                            .child(
                                                icon(ICON_CHECK, 10.0).text_color(rgb(EMERALD_FG)),
                                            );
                                    } else {
                                        box_el = box_el
                                            .bg(rgb(BG_SURFACE))
                                            .border_color(rgb(BORDER_PILL));
                                    }
                                    box_el
                                })
                                .child(
                                    view().flex_1().min_w(px(0.0)).child(
                                        text(q)
                                            .font_family(FONT_UI)
                                            .text_size(px(TEXT_XS))
                                            .line_height(px(18.0))
                                            .text_color(rgb(INK_PRIMARY)),
                                    ),
                                )
                        }),
                    )
                }),
        )
        // 4. Protected ## Human Notes Editor
        .child(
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
                            text(move || {
                                store
                                    .lang
                                    .get()
                                    .t(
                                        "人类行业研判笔记（Alan 永不覆盖）：",
                                        "Human Industry Notes (## Human Notes · Protected from Alan):",
                                    )
                                    .to_owned()
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(action_button(
                            move || store.lang.get().t("保存笔记", "Save Notes").to_owned(),
                            true,
                            move || {
                                let note = store.industry_human_note_draft.get_untracked();
                                store.save_selected_industry_human_notes(&note);
                            },
                        )),
                )
                .child(
                    styled_input(
                        move || store.industry_human_note_draft.get(),
                        move || {
                            store
                                .lang
                                .get()
                                .t(
                                    "记录护城河边界、竞争格局变化或你的反驳思考…",
                                    "Write your moat boundaries, unit economics notes, or pre-mortem thoughts…",
                                )
                                .to_owned()
                        },
                        false,
                    )
                    .w_full()
                    .multiline(true)
                    .min_h(px(88.0))
                    .on_change(move |val: &str| {
                        store.industry_human_note_draft.set(val.to_owned())
                    }),
                ),
        )
}

fn apply_anchor_drafts(store: AppStore) {
    let low_raw = store.industry_anchor_low_draft.get_untracked();
    let high_raw = store.industry_anchor_high_draft.get_untracked();
    let l = store.lang.get_untracked();

    let parse_opt = |s: &str| -> Result<Option<Decimal>, String> {
        let t = s.trim();
        if t.is_empty() {
            Ok(None)
        } else {
            t.parse::<Decimal>().map(Some).map_err(|_| {
                l.t(
                    "估值倍数区间必须是有效数字（如 14 或 18.5）",
                    "Valuation multiple must be a valid number (e.g. 14 or 18.5)",
                )
                .to_owned()
            })
        }
    };

    let low = match parse_opt(&low_raw) {
        Ok(v) => v,
        Err(msg) => {
            store.set_error_notice(msg);
            return;
        }
    };
    let high = match parse_opt(&high_raw) {
        Ok(v) => v,
        Err(msg) => {
            store.set_error_notice(msg);
            return;
        }
    };
    if let (Some(lo), Some(hi)) = (low, high)
        && lo > hi
    {
        store.set_error_notice(
            l.t(
                "倍数下沿不能大于上沿",
                "Multiple low bound cannot exceed high bound",
            )
            .to_owned(),
        );
        return;
    }
    store.set_selected_industry_anchor(low, high);
}

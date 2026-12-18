//! AI settings tab cards for proactive Alan patrols and LLM budget guardrails.

use super::{section_block, setting_chip, setting_row_static};
use crate::components::{action_button, obsidian_card, seg_group, seg_tab, styled_input};
use crate::stores::AppStore;
use crate::theme::*;
use m3_core::budget::BudgetConfig;
use nsh_core::prelude::*;
use rust_decimal::Decimal;

pub(super) fn render_proactive_alan_card(store: AppStore) -> View {
    let triage_quotas: [usize; 4] = [0, 5, 10, 20];
    let summary_quotas: [usize; 3] = [0, 1, 2];
    let refresh_hours: [u64; 4] = [2, 4, 6, 12];

    section_block(
        move || {
            store
                .lang
                .get()
                .t(
                    "Proactive Alan · 主动巡检与简报",
                    "Proactive Alan · Watchdog & Briefings",
                )
                .to_owned()
        },
        Some(Box::new(move || {
            store
                .lang
                .get()
                .t(
                    "L1.5 仅盯防 WATCH + IN 能力圈公告；所有主动巡检与简报均受下方月度美元/Token 硬上限约束，静默期保持 0 Token。",
                    "L1.5 watches Circle WATCH + IN filings only. All proactive runs remain governed by your monthly USD/token hard ceilings, with 0 tokens in quiet periods.",
                )
                .to_owned()
        })),
        None,
        obsidian_card()
            .child(dynamic(move || {
                let l = store.lang.get();
                let cfg = store.budget_config.get();
                let enabled = cfg.proactive_triage_enabled;
                let daily_triage = cfg.daily_triage_quota;
                let daily_summary = cfg.daily_briefing_summary_quota;
                let refresh_h = cfg.background_refresh_hours;

                setting_row_static(
                    l.t("启用后台主动巡检与简报", "Enable Proactive Watchdog & Briefings"),
                    Some(l.t(
                        "仅对 WATCH + IN 标的做 L1.5 初筛，绝不自动归档噪声或自动触发深研。",
                        "Runs L1.5 triage on WATCH + IN only; never auto-archives noise or triggers Deep Research.",
                    )),
                    None,
                    false,
                    true,
                )
                .child(
                    view().flex_shrink_0().child(
                        seg_group()
                            .child(seg_tab(
                                l.t("关闭", "Off"),
                                !enabled,
                                None,
                                false,
                                move || {
                                    store.save_proactive_settings(
                                        false,
                                        daily_triage,
                                        daily_summary,
                                        refresh_h,
                                    );
                                },
                            ))
                            .child(seg_tab(
                                l.t("开启", "On"),
                                enabled,
                                Some((EMERALD_FG, EMERALD_BG)),
                                false,
                                move || {
                                    store.save_proactive_settings(
                                        true,
                                        daily_triage,
                                        daily_summary,
                                        refresh_h,
                                    );
                                },
                            )),
                    ),
                )
            }))
            .child(dynamic(move || {
                let l = store.lang.get();
                let cfg = store.budget_config.get();
                let enabled = cfg.proactive_triage_enabled;
                let daily_triage = cfg.daily_triage_quota;
                let daily_summary = cfg.daily_briefing_summary_quota;
                let refresh_h = cfg.background_refresh_hours;

                setting_row_static(
                    l.t("每日 L1.5 公告初筛配额", "Daily L1.5 Triage Quota"),
                    Some(l.t(
                        "超出配额或月度硬上限时自动停止调用模型",
                        "Stops LLM triage once daily quota or monthly ceiling is reached",
                    )),
                    None,
                    false,
                    true,
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .children(triage_quotas.into_iter().map(|q| {
                            let active = daily_triage == q;
                            setting_chip(
                                &format!("{q}/d"),
                                active,
                                true,
                                Some((SKY_FG, SKY_BG, SKY_BORDER)),
                                move || {
                                    store.save_proactive_settings(
                                        enabled,
                                        q,
                                        daily_summary,
                                        refresh_h,
                                    );
                                },
                            )
                        })),
                )
            }))
            .child(dynamic(move || {
                let l = store.lang.get();
                let cfg = store.budget_config.get();
                let enabled = cfg.proactive_triage_enabled;
                let daily_triage = cfg.daily_triage_quota;
                let daily_summary = cfg.daily_briefing_summary_quota;
                let refresh_h = cfg.background_refresh_hours;

                setting_row_static(
                    l.t("每日简报摘要配额", "Daily Briefing Summary Quota"),
                    Some(l.t(
                        "静默无异动日强制 0 Token；有实质异动时最多消耗 1 次轻量摘要",
                        "Quiet periods always use 0 tokens; material updates use at most 1 lightweight summary",
                    )),
                    None,
                    false,
                    true,
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .children(summary_quotas.into_iter().map(|q| {
                            let active = daily_summary == q;
                            setting_chip(
                                &format!("{q}/d"),
                                active,
                                true,
                                Some((VIOLET_FG, VIOLET_BG, VIOLET_BORDER)),
                                move || {
                                    store.save_proactive_settings(
                                        enabled,
                                        daily_triage,
                                        q,
                                        refresh_h,
                                    );
                                },
                            )
                        })),
                )
            }))
            .child(dynamic(move || {
                let l = store.lang.get();
                let cfg = store.budget_config.get();
                let enabled = cfg.proactive_triage_enabled;
                let daily_triage = cfg.daily_triage_quota;
                let daily_summary = cfg.daily_briefing_summary_quota;
                let refresh_h = cfg.background_refresh_hours;

                setting_row_static(
                    l.t("后台巡检周期", "Background Refresh Interval"),
                    Some(l.t(
                        "受月度 USD / Token 硬上限与菜单栏保活调度双重约束",
                        "Governed by monthly USD/token hard ceilings and menu-bar keep-alive loop",
                    )),
                    None,
                    false,
                    false,
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .children(refresh_hours.into_iter().map(|h| {
                            let active = refresh_h == h;
                            setting_chip(
                                &format!("{h}h"),
                                active,
                                true,
                                Some((EMERALD_FG, EMERALD_BG, EMERALD_BORDER)),
                                move || {
                                    store.save_proactive_settings(
                                        enabled,
                                        daily_triage,
                                        daily_summary,
                                        h,
                                    );
                                },
                            )
                        })),
                )
            })),
    )
}

pub(super) fn render_budget_card(store: AppStore) -> View {
    let monthly_presets: [(&str, Decimal); 5] = [
        ("$5", Decimal::from(5)),
        ("$10", Decimal::from(10)),
        ("$25", Decimal::from(25)),
        ("$50", Decimal::from(50)),
        ("$100", Decimal::from(100)),
    ];
    let per_run_presets: [(&str, Decimal); 4] = [
        ("$0.50", Decimal::new(50, 2)),
        ("$0.75", Decimal::new(75, 2)),
        ("$1.50", Decimal::new(150, 2)),
        ("$3.00", Decimal::new(300, 2)),
    ];
    let weekly_quotas: [usize; 5] = [0, 1, 3, 5, 10];

    section_block(
        move || {
            store
                .lang
                .get()
                .t("AI 深研预算与护栏", "AI Budget & Guardrails")
                .to_owned()
        },
        Some(Box::new(move || {
            store
                .lang
                .get()
                .t(
                    "L0/L1 全程零 LLM；到达月度或单次硬上限后禁止启动 Alan。",
                    "L0/L1 stay Zero-LLM. Hard ceilings block Alan L2 runs before spending.",
                )
                .to_owned()
        })),
        None,
        obsidian_card()
            // Monthly Usage / Cap + Presets
            .child(dynamic(move || {
                let l = store.lang.get();
                let cfg = store.budget_config.get();
                let rep = store.budget_report.get();
                let monthly_used = rep
                    .as_ref()
                    .map(|r| r.usage.total_cost_usd.round_dp(4).normalize().to_string())
                    .unwrap_or_else(|| "0".into());
                let monthly_cap = cfg.monthly_budget_usd.round_dp(2).normalize();
                let tokens_used = rep
                    .as_ref()
                    .map(|r| {
                        r.usage
                            .total_input_tokens
                            .saturating_add(r.usage.total_output_tokens)
                    })
                    .unwrap_or(0);
                let hint = format!(
                    "${monthly_used} / ${monthly_cap} · {tokens_used} / {} tokens",
                    cfg.monthly_token_limit
                );

                setting_row_static(
                    l.t("本月已用 / 月度上限", "Monthly Usage / Cap"),
                    Some(&hint),
                    None,
                    true,
                    true,
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .children(monthly_presets.into_iter().map(|(label, val)| {
                            let active = cfg.monthly_budget_usd == val;
                            setting_chip(label, active, true, None, move || {
                                store.update_budget_config(|c| c.monthly_budget_usd = val);
                            })
                        })),
                )
            }))
            // Custom Monthly USD & Token Gate inputs (kept static outside dynamic so IME & focus stay intact!)
            .child(
                view()
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        view().flex_1().min_w(px(0.0)).child(
                            text(move || {
                                store
                                    .lang
                                    .get()
                                    .t("自定义月度硬上限", "Custom Monthly Gate")
                                    .to_owned()
                            })
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(INK_PRIMARY)),
                        ),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                view()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        text("$")
                                            .font_family(FONT_MONO_NUM)
                                            .text_size(px(TEXT_SM))
                                            .text_color(rgb(INK_MUTED)),
                                    )
                                    .child(
                                        styled_input(
                                            move || store.settings_monthly_budget_draft.get(),
                                            move || {
                                                store.lang.get().t("美元上限", "USD cap").to_owned()
                                            },
                                            true,
                                        )
                                        .w(px(84.0))
                                        .on_change(move |val: &str| {
                                            store.settings_monthly_budget_draft.set(val.to_owned());
                                        })
                                        .on_submit(move |_: &str| store.apply_budget_drafts()),
                                    ),
                            )
                            .child(
                                styled_input(
                                    move || store.settings_monthly_tokens_draft.get(),
                                    move || {
                                        store.lang.get().t("Token 上限", "Token limit").to_owned()
                                    },
                                    true,
                                )
                                .w(px(116.0))
                                .on_change(move |val: &str| {
                                    store.settings_monthly_tokens_draft.set(val.to_owned());
                                })
                                .on_submit(move |_: &str| store.apply_budget_drafts()),
                            )
                            .child(action_button(
                                move || store.lang.get().t("保存", "Save").to_owned(),
                                true,
                                move || store.apply_budget_drafts(),
                            )),
                    ),
            )
            // Per-Run Cost Ceiling
            .child(dynamic(move || {
                let l = store.lang.get();
                let cfg = store.budget_config.get();
                setting_row_static(
                    l.t("单次 Deep Research 预算上限", "Per-Run Cost Ceiling"),
                    None,
                    None,
                    false,
                    true,
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .children(per_run_presets.into_iter().map(|(label, val)| {
                            let active = cfg.per_run_budget_usd == val;
                            setting_chip(
                                label,
                                active,
                                true,
                                Some((SKY_FG, SKY_BG, SKY_BORDER)),
                                move || {
                                    store.update_budget_config(|c| c.per_run_budget_usd = val);
                                },
                            )
                        })),
                )
            }))
            // Auto-Trigger Deep Research
            .child(dynamic(move || {
                let l = store.lang.get();
                let cfg = store.budget_config.get();
                setting_row_static(
                    l.t("自动触发深研", "Auto-Trigger Deep Research"),
                    None,
                    Some(l.t(
                        "开启后仅在每周配额内于后台自动运行 L2 深研。",
                        "When enabled, background L2 runs stay capped by your weekly quota.",
                    )),
                    false,
                    true,
                )
                .child(
                    view().flex_shrink_0().child(
                        seg_group()
                            .child(seg_tab(
                                l.t("关闭", "Off"),
                                !cfg.auto_trigger_enabled,
                                None,
                                false,
                                move || {
                                    store.update_budget_config(|c| c.auto_trigger_enabled = false);
                                },
                            ))
                            .child(seg_tab(
                                l.t("开启", "On"),
                                cfg.auto_trigger_enabled,
                                Some((EMERALD_FG, EMERALD_BG)),
                                false,
                                move || {
                                    store.update_budget_config(|c| c.auto_trigger_enabled = true);
                                },
                            )),
                    ),
                )
            }))
            // Weekly Auto Quota
            .child(dynamic(move || {
                let l = store.lang.get();
                let cfg = store.budget_config.get();
                setting_row_static(
                    l.t("每周自动深研配额", "Weekly Auto Quota"),
                    None,
                    None,
                    false,
                    false,
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .children(weekly_quotas.into_iter().map(|q| {
                            let active = cfg.weekly_auto_quota == q;
                            setting_chip(&format!("{q}/wk"), active, true, None, move || {
                                store.update_budget_config(|c| c.weekly_auto_quota = q);
                            })
                        }))
                        .child(setting_chip(
                            l.t("恢复默认", "Reset"),
                            false,
                            false,
                            None,
                            move || store.update_budget_config(|c| *c = BudgetConfig::default()),
                        )),
                )
            })),
    )
}

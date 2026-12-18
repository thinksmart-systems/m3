//! Alan companion connection and onboarding guide cards.

use super::{section_block, setting_chip, setting_row_static};
use crate::components::{
    action_button, badge_pill, obsidian_card, seg_group, seg_tab, styled_input,
};
use crate::stores::AppStore;
use crate::theme::*;
use m3_core::alan_connection::AlanConnectionProvider;
use m3_core::i18n::UiLang;
use nsh_core::prelude::*;

fn alan_provider_accent(provider: AlanConnectionProvider) -> (u32, u32) {
    match provider {
        AlanConnectionProvider::OpenRouter => (EMERALD_FG, EMERALD_BG),
        AlanConnectionProvider::OpenAiResponses => (SKY_FG, SKY_BG),
        AlanConnectionProvider::Chatgpt => (VIOLET_FG, VIOLET_BG),
        AlanConnectionProvider::GoogleVertex => (GOLD_FG, GOLD_BG),
        AlanConnectionProvider::Magpie => (EMERALD_FG, EMERALD_BG),
    }
}

pub(super) fn render_onboarding_guide_card(store: AppStore) -> View {
    section_block(
        move || {
            store
                .lang
                .get()
                .t("新手引导与核心概念", "Welcome & Setup Guide")
                .to_owned()
        },
        None,
        None,
        obsidian_card().child(dynamic(move || {
            let l = store.lang.get();
            setting_row_static(
                l.t("首次使用引导向导", "First-Run Setup & Concepts Guide"),
                Some(l.t(
                    "重新打开核心概念介绍、语言/工作区向导、Alan 模型连接及精选经典能力圈导入。",
                    "Reopen the walkthrough for core concepts, workspace setup, Alan connection, and starter classics.",
                )),
                None,
                false,
                false,
            )
            .child(setting_chip(
                l.t("打开引导向导", "Open Welcome Guide"),
                true,
                false,
                None,
                move || store.open_landing_onboarding(),
            ))
        })),
    )
}

pub(crate) fn render_alan_connection_card(store: AppStore) -> View {
    section_block(
        move || {
            store
                .lang
                .get()
                .t("Alan 模型连接", "Alan Connection")
                .to_owned()
        },
        Some(Box::new(move || {
            store
                .lang
                .get()
                .t(
                    "凭据写入 Alan 本地连接库，直接驱动 Deep Research 与 Alan 审讯台。",
                    "Credentials are saved in Alan's local connection store for Deep Research and Alan.",
                )
                .to_owned()
        })),
        None,
        obsidian_card()
            // 1. Active Status Badge Row
            .child(dynamic(move || {
                let l = store.lang.get();
                let status_opt = store.alan_conn_status.get();
                let active = status_opt.as_ref().and_then(|st| st.active_profile());

                let (hint, badge_el) = if let Some(prof) = active {
                    let parsed_prov = AlanConnectionProvider::parse(&prof.provider).ok();
                    let prov_label = parsed_prov
                        .map(|p| p.display_name())
                        .unwrap_or(prof.provider.as_str());
                    let model_label = prof.model.as_deref().unwrap_or("default");
                    let summary = format!("{} · {} · {}", prof.id, prov_label, model_label);
                    let mut badges = view()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(badge_pill(
                            summary,
                            if prof.has_secret { EMERALD_FG } else { GOLD_FG },
                            if prof.has_secret { EMERALD_BG } else { GOLD_BG },
                            if prof.has_secret {
                                EMERALD_BORDER
                            } else {
                                GOLD_BORDER
                            },
                        ));
                    if let Some(masked) = prof.masked_hint.as_deref() {
                        badges = badges.child(badge_pill(
                            masked.to_owned(),
                            INK_SECONDARY,
                            SLATE_BG,
                            SLATE_BORDER,
                        ));
                    } else if parsed_prov == Some(AlanConnectionProvider::Chatgpt) {
                        badges = badges.child(badge_pill(
                            l.t("需要登录", "Sign-In Required").to_owned(),
                            GOLD_FG,
                            GOLD_BG,
                            GOLD_BORDER,
                        ));
                    } else {
                        badges = badges.child(badge_pill(
                            l.t("缺少密钥", "Missing Key").to_owned(),
                            GOLD_FG,
                            GOLD_BG,
                            GOLD_BORDER,
                        ));
                    }
                    let row_hint = prof.base_url.clone().or_else(|| {
                        prof.project_id.as_deref().map(|pid| {
                            let loc = prof.location.as_deref().unwrap_or("global");
                            format!("{pid} · {loc}")
                        })
                    });
                    (row_hint, badges)
                } else {
                    (
                        None,
                        view().flex_shrink_0().child(badge_pill(
                            l.t("未配置", "Not Configured").to_owned(),
                            SLATE_FG,
                            SLATE_BG,
                            SLATE_BORDER,
                        )),
                    )
                };

                setting_row_static(
                    l.t("当前默认连接", "Active Connection"),
                    hint.as_deref(),
                    None,
                    true,
                    true,
                )
                .child(badge_el)
            }))
            // 2. All 5 First-Party Alan Providers Segmented Toggle
            .child(dynamic(move || {
                let l = store.lang.get();
                let provider = store.alan_conn_provider.get();
                let mut group = seg_group();
                for cand in AlanConnectionProvider::ALL {
                    group = group.child(seg_tab(
                        cand.display_name(),
                        provider == cand,
                        Some(alan_provider_accent(cand)),
                        false,
                        move || store.select_alan_conn_provider(cand),
                    ));
                }
                setting_row_static(l.t("模型服务商", "Provider"), None, None, false, true)
                    .child(view().flex_shrink_0().child(group))
            }))
            // 3. Profile ID & Model Inputs (static outside dynamic so IME & focus stay intact)
            .child(
                view()
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(rgb(BORDER_HAIRLINE))
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                text(move || {
                                    store
                                        .lang
                                        .get()
                                        .t("配置名 (Profile ID)", "Profile ID")
                                        .to_owned()
                                })
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                            )
                            .child(
                                styled_input(
                                    move || store.alan_conn_profile_id_draft.get(),
                                    move || {
                                        store
                                            .alan_conn_provider
                                            .get()
                                            .default_profile_id()
                                            .to_owned()
                                    },
                                    true,
                                )
                                .w_full()
                                .on_change(move |val: &str| {
                                    store.alan_conn_profile_id_draft.set(val.to_owned());
                                }),
                            ),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                text(move || {
                                    store.lang.get().t("默认模型 (Model)", "Model").to_owned()
                                })
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
                            )
                            .child(
                                styled_input(
                                    move || store.alan_conn_model_draft.get(),
                                    move || {
                                        store.alan_conn_provider.get().default_model().to_owned()
                                    },
                                    true,
                                )
                                .w_full()
                                .on_change(move |val: &str| {
                                    store.alan_conn_model_draft.set(val.to_owned());
                                }),
                            ),
                    ),
            )
            // 4. Contextual Credential / Cloud Project / Endpoint Row (rebuilds only on provider switch)
            .child(dynamic(move || {
                let provider = store.alan_conn_provider.get();
                match provider {
                    AlanConnectionProvider::OpenRouter
                    | AlanConnectionProvider::OpenAiResponses
                    | AlanConnectionProvider::Magpie => {
                        let key_optional = provider == AlanConnectionProvider::Magpie;
                        view()
                            .w_full()
                            .px(px(16.0))
                            .py(px(12.0))
                            .border_b_1()
                            .border_color(rgb(BORDER_HAIRLINE))
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(12.0))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        text(move || {
                                            let l = store.lang.get();
                                            if key_optional {
                                                l.t("API 密钥 (可选)", "API Key (Optional)")
                                                    .to_owned()
                                            } else {
                                                l.t("API 密钥 (掩码保护)", "API Key (Masked)")
                                                    .to_owned()
                                            }
                                        })
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_2XS))
                                        .text_color(rgb(INK_MUTED)),
                                    )
                                    .child({
                                        let key_input = styled_input(
                                            move || store.alan_conn_api_key_draft.get(),
                                            move || {
                                                let l = store.lang.get();
                                                let draft_id =
                                                    store.alan_conn_profile_id_draft.get();
                                                let existing_hint =
                                                    store.alan_conn_status.with(|st| {
                                                        st.as_ref().and_then(|s| {
                                                            s.profiles
                                                                .iter()
                                                                .find(|p| p.id == draft_id.trim())
                                                                .filter(|p| p.has_secret)
                                                                .and_then(|p| {
                                                                    p.masked_hint.clone()
                                                                })
                                                        })
                                                    });
                                                if let Some(hint) = existing_hint {
                                                    match l {
                                                        UiLang::Zh => {
                                                            format!("已保存 ({hint})，留空不变")
                                                        }
                                                        UiLang::En => {
                                                            format!("Saved ({hint}) — leave blank to keep")
                                                        }
                                                    }
                                                } else if key_optional {
                                                    l.t(
                                                        "本地无需密钥可留空",
                                                        "Leave blank if router has no auth",
                                                    )
                                                    .to_owned()
                                                } else {
                                                    l.t("输入 sk-... 密钥", "Enter API key (sk-...)")
                                                        .to_owned()
                                                }
                                            },
                                            true,
                                        )
                                        .masked(true)
                                        .w_full();
                                        let bound_key = if let Some(ref ip) = nsh_ui_sdk::use_part::<
                                            nsh_ui_sdk::InputParts,
                                        >(
                                            crate::agent_bridge::ids::PREFS_ALAN_API_KEY,
                                        ) {
                                            ip.bind_text_input(key_input)
                                        } else {
                                            key_input.on_change(move |val: &str| {
                                                store.alan_conn_api_key_draft.set(val.to_owned());
                                            })
                                        };
                                        bound_key.on_submit(move |_: &str| store.save_alan_connection())
                                    }),
                            )
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        text(move || {
                                            store
                                                .lang
                                                .get()
                                                .t("自定义端点 (可选)", "Base URL (Optional)")
                                                .to_owned()
                                        })
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_2XS))
                                        .text_color(rgb(INK_MUTED)),
                                    )
                                    .child(
                                        styled_input(
                                            move || store.alan_conn_base_url_draft.get(),
                                            move || provider.default_base_url().to_owned(),
                                            true,
                                        )
                                        .w_full()
                                        .on_change(move |val: &str| {
                                            store.alan_conn_base_url_draft.set(val.to_owned());
                                        })
                                        .on_submit(move |_: &str| store.save_alan_connection()),
                                    ),
                            )
                    }
                    AlanConnectionProvider::Chatgpt => view()
                        .w_full()
                        .px(px(16.0))
                        .py(px(12.0))
                        .border_b_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    text(move || {
                                        store
                                            .lang
                                            .get()
                                            .t("OAuth 授权状态", "Managed OAuth")
                                            .to_owned()
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED)),
                                )
                                .child(dynamic(move || {
                                    let l = store.lang.get();
                                    let cg_prof = store.alan_conn_status.with(|st| {
                                        st.as_ref().and_then(|s| {
                                            s.profiles
                                                .iter()
                                                .find(|p| {
                                                    p.provider
                                                        == AlanConnectionProvider::Chatgpt.as_str()
                                                })
                                                .cloned()
                                        })
                                    });
                                    let signed_hint = cg_prof
                                        .as_ref()
                                        .filter(|p| p.has_secret)
                                        .and_then(|p| p.masked_hint.clone());
                                    view()
                                        .w_full()
                                        .h(px(32.0))
                                        .px(px(10.0))
                                        .rounded_md()
                                        .bg(rgb(BG_WELL))
                                        .border_1()
                                        .border_color(rgb(BORDER_HAIRLINE))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .child(
                                            text(match signed_hint {
                                                Some(email) => match l {
                                                    UiLang::Zh => format!("已授权 · {email}"),
                                                    UiLang::En => format!("Signed in · {email}"),
                                                },
                                                None => l
                                                    .t(
                                                        "点击下方「浏览器登录 ChatGPT」授权",
                                                        "Click Sign in with ChatGPT below",
                                                    )
                                                    .to_owned(),
                                            })
                                            .font_family(FONT_UI)
                                            .text_size(px(TEXT_XS))
                                            .text_color(rgb(INK_SECONDARY))
                                            .truncate()
                                            .number_of_lines(1),
                                        )
                                })),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    text(move || {
                                        store
                                            .lang
                                            .get()
                                            .t("自定义端点 (可选)", "Base URL (Optional)")
                                            .to_owned()
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED)),
                                )
                                .child(
                                    styled_input(
                                        move || store.alan_conn_base_url_draft.get(),
                                        move || provider.default_base_url().to_owned(),
                                        true,
                                    )
                                    .w_full()
                                    .on_change(move |val: &str| {
                                        store.alan_conn_base_url_draft.set(val.to_owned());
                                    })
                                    .on_submit(move |_: &str| store.save_alan_connection()),
                                ),
                        ),
                    AlanConnectionProvider::GoogleVertex => view()
                        .w_full()
                        .px(px(16.0))
                        .py(px(12.0))
                        .border_b_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(10.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    text(move || {
                                        store
                                            .lang
                                            .get()
                                            .t("GCP Project ID (ADC / OAuth)", "GCP Project ID")
                                            .to_owned()
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED)),
                                )
                                .child(
                                    styled_input(
                                        move || store.alan_conn_project_id_draft.get(),
                                        move || {
                                            store
                                                .lang
                                                .get()
                                                .t("例如 my-gcp-project", "e.g. my-gcp-project")
                                                .to_owned()
                                        },
                                        true,
                                    )
                                    .w_full()
                                    .on_change(move |val: &str| {
                                        store.alan_conn_project_id_draft.set(val.to_owned());
                                    })
                                    .on_submit(move |_: &str| store.save_alan_connection()),
                                ),
                        )
                        .child(
                            view()
                                .w(px(110.0))
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    text(move || {
                                        store.lang.get().t("区域 (Location)", "Location").to_owned()
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED)),
                                )
                                .child(
                                    styled_input(
                                        move || store.alan_conn_location_draft.get(),
                                        || "global".to_owned(),
                                        true,
                                    )
                                    .w_full()
                                    .on_change(move |val: &str| {
                                        store.alan_conn_location_draft.set(val.to_owned());
                                    })
                                    .on_submit(move |_: &str| store.save_alan_connection()),
                                ),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    text(move || {
                                        store
                                            .lang
                                            .get()
                                            .t(
                                                "Express API Key (可选)",
                                                "Express API Key (Optional)",
                                            )
                                            .to_owned()
                                    })
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED)),
                                )
                                .child({
                                    let express_input = styled_input(
                                        move || store.alan_conn_api_key_draft.get(),
                                        move || {
                                            store
                                                .lang
                                                .get()
                                                .t("ADC 模式可留空", "Leave blank for ADC")
                                                .to_owned()
                                        },
                                        true,
                                    )
                                    .masked(true)
                                    .w_full();
                                    let bound_express = if let Some(ref ip) = nsh_ui_sdk::use_part::<
                                        nsh_ui_sdk::InputParts,
                                    >(
                                        crate::agent_bridge::ids::PREFS_ALAN_API_KEY,
                                    ) {
                                        ip.bind_text_input(express_input)
                                    } else {
                                        express_input.on_change(move |val: &str| {
                                            store.alan_conn_api_key_draft.set(val.to_owned());
                                        })
                                    };
                                    bound_express
                                        .on_submit(move |_: &str| store.save_alan_connection())
                                }),
                        ),
                }
            }))
            // 5. Save, Browser Login & Test Actions + Inline Feedback
            .child(dynamic(move || {
                let l = store.lang.get();
                let provider = store.alan_conn_provider.get();
                let saving = store.alan_conn_saving.get();
                let logging_in = store.alan_conn_logging_in.get();
                let testing = store.alan_conn_testing.get();
                let feedback = store.alan_conn_feedback.get();

                let mut actions = view()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(action_button(
                        if saving {
                            l.t("保存中…", "Saving…").to_owned()
                        } else {
                            l.t("保存并设为默认", "Save & Set Default").to_owned()
                        },
                        true,
                        move || store.save_alan_connection(),
                    ));

                if provider.supports_browser_login() {
                    let login_lbl = if logging_in {
                        l.t("等待浏览器授权…", "Waiting for Browser…")
                    } else {
                        match provider {
                            AlanConnectionProvider::Chatgpt => {
                                l.t("浏览器登录 ChatGPT", "Sign in with ChatGPT")
                            }
                            AlanConnectionProvider::OpenRouter => {
                                l.t("OpenRouter 浏览器授权", "OpenRouter OAuth")
                            }
                            AlanConnectionProvider::GoogleVertex => {
                                l.t("Google Cloud 登录", "Google Cloud Sign-In")
                            }
                            _ => l.t("浏览器登录", "Browser Sign-In"),
                        }
                    };
                    actions = actions.child(setting_chip(
                        login_lbl,
                        logging_in,
                        false,
                        Some((VIOLET_FG, VIOLET_BG, VIOLET_BORDER)),
                        move || store.start_alan_browser_login(),
                    ));
                }

                actions = actions.child(setting_chip(
                    if testing {
                        l.t("测试中…", "Testing…")
                    } else {
                        l.t("测试连接", "Test Connection")
                    },
                    testing,
                    false,
                    Some((SKY_FG, SKY_BG, SKY_BORDER)),
                    move || store.test_alan_connection(),
                ));

                let mut row = view()
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(actions);

                if let Some((msg, is_err)) = feedback {
                    row = row.child(
                        text(msg)
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(if is_err { CORAL_FG } else { EMERALD_FG })),
                    );
                }

                row
            })),
    )
}

//! General settings tab cards (language, workspace, updates).

use super::{action_strip, section_block, setting_chip, setting_row_reactive, setting_row_static};
use crate::components::{
    badge_pill, obsidian_card, progress_bar, seg_group, seg_tab, seg_tab_view,
};
use crate::platform_desktop::{
    M3_GITHUB_URL, M3_RELEASES_URL, M3_WEBSITE_URL, open_external_url, prompt_choose_workspace,
    restart_after_update, reveal_workspace_dir,
};
use crate::stores::AppStore;
use crate::theme::*;
use m3_core::app_config;
use m3_core::i18n::UiLang;
use m3_core::update::ReleaseChannel;
use nsh_core::prelude::*;

pub(super) fn render_language_card(store: AppStore) -> View {
    let lang_parts =
        nsh_ui_sdk::use_part::<nsh_ui_sdk::SelectParts>(crate::agent_bridge::ids::PREFS_LANGUAGE);
    section_block(
        move || {
            store
                .lang
                .get()
                .t("界面与语言", "Interface & Language")
                .to_owned()
        },
        None,
        None,
        obsidian_card().child(
            setting_row_reactive(
                move || {
                    store
                        .lang
                        .get()
                        .t("显示语言", "Display Language")
                        .to_owned()
                },
                false,
            )
            .child(dynamic(move || {
                let lang = store.lang.get();
                let group = if let Some(ref lp) = lang_parts {
                    lp.bind_group(seg_group())
                        .child(lp.bind_option(
                            seg_tab_view(
                                "中文",
                                lang == UiLang::Zh,
                                Some((EMERALD_FG, EMERALD_BG)),
                                false,
                            ),
                            "zh",
                            "中文",
                        ))
                        .child(lp.bind_option(
                            seg_tab_view(
                                "English",
                                lang == UiLang::En,
                                Some((SKY_FG, SKY_BG)),
                                false,
                            ),
                            "en",
                            "English",
                        ))
                } else {
                    seg_group()
                        .child(seg_tab(
                            "中文",
                            lang == UiLang::Zh,
                            Some((EMERALD_FG, EMERALD_BG)),
                            false,
                            move || store.set_language(UiLang::Zh),
                        ))
                        .child(seg_tab(
                            "English",
                            lang == UiLang::En,
                            Some((SKY_FG, SKY_BG)),
                            false,
                            move || store.set_language(UiLang::En),
                        ))
                };
                view().flex_shrink_0().child(group)
            })),
        ),
    )
}

pub(crate) fn render_workspace_card(store: AppStore) -> View {
    section_block(
        move || store.lang.get().t("本地工作区", "Workspace").to_owned(),
        None,
        None,
        obsidian_card()
            .child(dynamic(move || {
                let l = store.lang.get();
                let workspace_path = store.paths.with(|p| p.repo_root.display().to_string());
                let has_custom = app_config::read_configured_workspace_root().is_some();
                let holdings_cnt = store.reports.with(|r| r.len());

                setting_row_static(
                    l.t("当前工作区目录", "Active Workspace Root"),
                    Some(&workspace_path),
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
                        .gap(px(8.0))
                        .child(badge_pill(
                            if has_custom {
                                l.t("自定义工作区", "Custom Folder").to_owned()
                            } else {
                                l.t("独立空白工作区", "Standalone Default").to_owned()
                            },
                            if has_custom { SKY_FG } else { EMERALD_FG },
                            if has_custom { SKY_BG } else { EMERALD_BG },
                            if has_custom {
                                SKY_BORDER
                            } else {
                                EMERALD_BORDER
                            },
                        ))
                        .child(badge_pill(
                            format!("{holdings_cnt} {}", l.t("家标的", "holdings")),
                            INK_SECONDARY,
                            SLATE_BG,
                            SLATE_BORDER,
                        )),
                )
            }))
            .child(dynamic(move || {
                let l = store.lang.get();
                let has_custom = app_config::read_configured_workspace_root().is_some();
                let mut strip = action_strip()
                    .child(setting_chip(
                        l.t("在 Finder 中打开", "Reveal in Finder"),
                        false,
                        false,
                        None,
                        move || {
                            let root = store.paths.get_untracked().repo_root;
                            reveal_workspace_dir(&root);
                        },
                    ))
                    .child(setting_chip(
                        l.t("切换或新建目录…", "Choose Folder…"),
                        false,
                        false,
                        None,
                        move || prompt_choose_workspace(store),
                    ));
                if has_custom {
                    strip = strip.child(setting_chip(
                        l.t("恢复默认空白工作区", "Reset to Default"),
                        false,
                        false,
                        None,
                        move || store.reset_workspace_to_default(),
                    ));
                }
                strip.child(setting_chip(
                    l.t("重新加载磁盘数据", "Reload from Disk"),
                    false,
                    false,
                    None,
                    move || {
                        store.reload_all();
                        let cur = store.lang.get_untracked();
                        store.set_info_notice(
                            cur.t("已重新加载工作区数据", "Reloaded workspace from disk")
                                .to_owned(),
                        );
                    },
                ))
            })),
    )
}

pub(super) fn render_updates_card(store: AppStore, ver_text: &str) -> View {
    let ver_owned = ver_text.to_owned();
    section_block(
        move || {
            store
                .lang
                .get()
                .t("软件更新与通道", "Updates & Release Channel")
                .to_owned()
        },
        None,
        None,
        obsidian_card()
            .child(dynamic(move || {
                let l = store.lang.get();
                let ch = store.update_channel.get();
                let applied = store.update_applied_version.get();
                let applying = store.update_applying.get();
                let checking = store.update_checking.get();
                let notice = store.update_notice.get();
                let progress = store.update_progress.get();
                let prog_detail = store.update_progress_detail.get();

                let action_el = if let Some(ver) = applied {
                    setting_chip(
                        &format!("{} v{ver}", l.t("重启以生效", "Restart to Apply")),
                        true,
                        false,
                        Some((EMERALD_FG, EMERALD_BG, EMERALD_BORDER)),
                        move || restart_after_update(store),
                    )
                } else if applying {
                    setting_chip(
                        l.t("正在安装更新…", "Installing…"),
                        false,
                        false,
                        None,
                        || {},
                    )
                } else if checking {
                    setting_chip(l.t("检查中…", "Checking…"), false, false, None, || {})
                } else if let Some(n) = notice {
                    setting_chip(
                        &format!("{} v{}", l.t("安装更新", "Install"), n.latest_version),
                        true,
                        false,
                        Some((SKY_FG, SKY_BG, SKY_BORDER)),
                        move || store.start_update_apply(),
                    )
                } else {
                    setting_chip(
                        l.t("检查更新", "Check for Updates"),
                        false,
                        false,
                        None,
                        move || store.start_update_check(true),
                    )
                };

                let mut col = view().flex().flex_col().child(
                    setting_row_static(
                        l.t("当前版本", "Installed Version"),
                        Some(&ver_owned),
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
                            .gap(px(8.0))
                            .child(
                                seg_group()
                                    .child(seg_tab(
                                        "stable",
                                        ch == ReleaseChannel::Stable,
                                        Some((EMERALD_FG, EMERALD_BG)),
                                        true,
                                        move || store.switch_update_channel(ReleaseChannel::Stable),
                                    ))
                                    .child(seg_tab(
                                        "beta",
                                        ch == ReleaseChannel::Beta,
                                        Some((SKY_FG, SKY_BG)),
                                        true,
                                        move || store.switch_update_channel(ReleaseChannel::Beta),
                                    )),
                            )
                            .child(action_el),
                    ),
                );

                if let Some(prog) = progress {
                    let frac = prog_detail.as_ref().map(|d| d.fraction).unwrap_or(0.15);
                    let pct_lbl = prog_detail
                        .as_ref()
                        .map(|d| format!("{}%", (d.fraction * 100.0).round() as u32))
                        .unwrap_or_default();
                    col = col.child(
                        view()
                            .px(px(16.0))
                            .py(px(10.0))
                            .bg(rgba(SKY_BG))
                            .border_b_1()
                            .border_color(rgb(BORDER_HAIRLINE))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        text(prog)
                                            .font_family(FONT_MONO_TERM)
                                            .text_size(px(TEXT_XS))
                                            .text_color(rgb(SKY_FG)),
                                    )
                                    .child(
                                        text(pct_lbl)
                                            .font_family(FONT_MONO_NUM)
                                            .text_size(px(TEXT_XS))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(SKY_FG)),
                                    ),
                            )
                            .child(progress_bar(frac, SKY_FG)),
                    );
                }

                col
            }))
            .child(dynamic(move || {
                let l = store.lang.get();
                action_strip()
                    .child(setting_chip(
                        l.t("Project M3 官网 ↗", "Website ↗"),
                        false,
                        false,
                        None,
                        || open_external_url(M3_WEBSITE_URL),
                    ))
                    .child(setting_chip("GitHub ↗", false, false, None, || {
                        open_external_url(M3_GITHUB_URL)
                    }))
                    .child(setting_chip("Releases ↗", false, false, None, || {
                        open_external_url(M3_RELEASES_URL)
                    }))
            })),
    )
}

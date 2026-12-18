//! Data settings tab cards (MCP bridge, data lake, local storage).

use super::{action_strip, section_block, setting_chip};
use crate::components::{badge_pill, concept_hint_static, obsidian_card, seg_group, seg_tab};
use crate::format::{McpClientTarget, build_mcp_config_snippet, fmt_time_cn_for};
use crate::platform_desktop::{copy_text_with_notice, reveal_workspace_dir};
use crate::stores::AppStore;
use crate::theme::*;
use crate::views::backup_restore_panel;
use m3_core::app_config;
use m3_core::i18n::UiLang;
use m3_core::storage::{self, CleanupPolicy, StorageCategory};
use nsh_core::prelude::*;

pub(super) fn render_mcp_card(store: AppStore) -> View {
    section_block(
        move || {
            store
                .lang
                .get()
                .t("MCP 接口与外部 Agent", "MCP Server & External Agents")
                .to_owned()
        },
        None,
        Some(Box::new(move || {
            store
                .lang
                .get()
                .t(
                    "只读 stdio MCP 服务（17 个确定性工具），供 Claude Code、Codex 与 Cursor 接入当前工作区。",
                    "Read-only stdio MCP server (17 deterministic tools) for Claude Code, Codex, and Cursor.",
                )
                .to_owned()
        })),
        obsidian_card()
            .child(dynamic(move || {
                let l = store.lang.get();
                let target = store.settings_mcp_target.get();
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
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(
                        seg_group()
                            .child(seg_tab(
                                "Claude Code",
                                target == McpClientTarget::ClaudeCode,
                                Some((EMERALD_FG, EMERALD_BG)),
                                false,
                                move || store.settings_mcp_target.set(McpClientTarget::ClaudeCode),
                            ))
                            .child(seg_tab(
                                "Codex",
                                target == McpClientTarget::Codex,
                                Some((SKY_FG, SKY_BG)),
                                false,
                                move || store.settings_mcp_target.set(McpClientTarget::Codex),
                            ))
                            .child(seg_tab(
                                "Cursor / JSON",
                                target == McpClientTarget::JsonClients,
                                Some((VIOLET_FG, VIOLET_BG)),
                                false,
                                move || store.settings_mcp_target.set(McpClientTarget::JsonClients),
                            )),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(badge_pill(
                                l.t("只读 · 17 Tools", "Read-Only · 17 Tools").to_owned(),
                                INK_SECONDARY,
                                SLATE_BG,
                                SLATE_BORDER,
                            ))
                            .child(setting_chip(
                                l.t("一键复制配置", "Copy Config"),
                                true,
                                false,
                                Some((SKY_FG, SKY_BG, SKY_BORDER)),
                                move || {
                                    let root = store.paths.get_untracked().repo_root;
                                    let custom =
                                        app_config::read_configured_workspace_root().is_some();
                                    let tgt = store.settings_mcp_target.get_untracked();
                                    let snippet = build_mcp_config_snippet(tgt, &root, custom);
                                    let lbl =
                                        store.lang.get_untracked().t("MCP 配置", "MCP config");
                                    copy_text_with_notice(store, snippet, lbl);
                                },
                            )),
                    )
            }))
            .child(dynamic(move || {
                let target = store.settings_mcp_target.get();
                let root = store.paths.with(|p| p.repo_root.clone());
                let custom = app_config::read_configured_workspace_root().is_some();
                let snippet = build_mcp_config_snippet(target, &root, custom);
                view()
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .bg(rgb(BG_WELL))
                    .child(
                        text(snippet)
                            .font_family(FONT_MONO_TERM)
                            .text_size(px(TEXT_XS))
                            .line_height(px(18.0))
                            .text_color(rgb(INK_PRIMARY)),
                    )
            })),
    )
}

pub(super) fn render_datalake_card(store: AppStore) -> View {
    section_block(
        move || {
            store
                .lang
                .get()
                .t("数据湖与日常维护", "Data Lake & Maintenance")
                .to_owned()
        },
        None,
        Some(Box::new(move || {
            let l = store.lang.get();
            let lake_companies = store
                .universe_summary
                .with(|s| s.as_ref().map(|x| x.total_companies).unwrap_or(0));
            let (unread_signals, semantic_chunks) = store.inbox_summary.with(|s| {
                s.as_ref()
                    .map(|x| (x.unread_signals, x.doc_chunks_count))
                    .unwrap_or((0, 0))
            });
            let last_sync = store
                .sync_status
                .with(|s| s.as_ref().map(|x| fmt_time_cn_for(Some(x.synced_at_ms), l)))
                .unwrap_or_else(|| l.t("未同步", "Never").to_owned());

            format!(
                "L0: {lake_companies} {} · L1: {unread_signals} {} / {semantic_chunks} {} · {} {last_sync}",
                l.t("家公司", "issuers"),
                l.t("未读信号", "unread"),
                l.t("语义片段", "chunks"),
                l.t("上次自选同步", "Last Circle sync"),
            )
        })),
        obsidian_card().child(dynamic(move || {
            let l = store.lang.get();
            let syncing = store.sync_running.get();
            let catching = store.inbox_catching_up.get();
            let u_syncing = store.universe_syncing.get();
            let t_syncing = store.themes_syncing.get();

            action_strip()
                .child(setting_chip(
                    if syncing {
                        l.t("能力圈同步中…", "Syncing Circle…")
                    } else {
                        l.t("同步能力圈财报与股价", "Sync Circle Financials")
                    },
                    syncing,
                    false,
                    None,
                    move || store.start_sync(),
                ))
                .child(setting_chip(
                    if catching {
                        l.t("追平事件流中…", "Catching Up L1…")
                    } else {
                        l.t("追平 L1 SEC 与新闻流", "Catch Up L1 Events")
                    },
                    catching,
                    false,
                    Some((SKY_FG, SKY_BG, SKY_BORDER)),
                    move || store.trigger_l1_catchup(),
                ))
                .child(setting_chip(
                    if u_syncing {
                        l.t("全美股 L0 同步中…", "Syncing US L0…")
                    } else {
                        l.t("同步全美股 L0 湖仓", "Sync US L0 Lakehouse")
                    },
                    u_syncing,
                    false,
                    Some((SKY_FG, SKY_BG, SKY_BORDER)),
                    move || store.trigger_universe_sync(),
                ))
                .child(setting_chip(
                    if t_syncing {
                        l.t("主题图谱生成中…", "Syncing Themes…")
                    } else {
                        l.t("同步商业原型主题图谱", "Sync Theme Graph")
                    },
                    t_syncing,
                    false,
                    None,
                    move || store.trigger_themes_sync(),
                ))
        })),
    )
}

fn storage_category_meta(
    category: StorageCategory,
    l: UiLang,
) -> (&'static str, u32, Option<&'static str>) {
    match category {
        StorageCategory::SecBulkArchives => (
            l.t("SEC 批量归档", "SEC Bulk Archives"),
            SKY_FG,
            Some(l.t(
                "全美股 XBRL / Submissions 压缩包；清理保留 preserved/ 原件快照与现有 DuckDB，下次同步重新下载。",
                "Bulk SEC XBRL & submissions archives. Cleaning keeps preserved/ snapshots and existing DuckDB tables; re-downloaded on next sync.",
            )),
        ),
        StorageCategory::SecFilingsCache => (
            l.t("10-K / 8-K 原文缓存", "SEC Filings Cache"),
            VIOLET_FG,
            Some(l.t(
                "本地缓存的财报正文文件，可随时按需重新拉取。",
                "Cached raw 10-K/8-K filing files; re-fetched on demand.",
            )),
        ),
        StorageCategory::DuckDbLakehouse => (
            l.t("DuckDB 湖仓与索引", "DuckDB & Parquet"),
            EMERALD_FG,
            Some(l.t(
                "全市场 L0/L1 可重建索引；研究记录、分拣历史与简报用量已独立保存在受保护工作台，清理前自动迁移遗留数据。",
                "Rebuildable L0/L1 DuckDB & Parquet index; research runs, triages, and briefings are stored in protected workbench/research_store/ and migrated before cleanup.",
            )),
        ),
        StorageCategory::QuotesAndCache => (
            l.t("行情与计算缓存", "Quotes & Cache"),
            GOLD_FG,
            None,
        ),
        StorageCategory::PersonalWorkbench => (
            l.t("个人工作台", "Personal Workbench"),
            INK_SECONDARY,
            Some(l.t(
                "能力圈、决策账本、研报与行业笔记，受保护不会被清理。",
                "Your Circle, Decision Journal, Dossiers, and Industry notes. Protected from cleanup.",
            )),
        ),
    }
}

pub(super) fn render_storage_card(store: AppStore) -> View {
    section_block(
        move || store.lang.get().t("本地存储", "Storage").to_owned(),
        None,
        None,
        obsidian_card().child(dynamic(move || {
            let l = store.lang.get();
            let scanning = store.storage_scanning.get();
            let cleaning = store.storage_cleaning.get();
            let report_opt = store.storage_report.get();
            let repo_root = store.paths.with(|p| p.repo_root.clone());

            let total_txt = report_opt
                .as_ref()
                .map(|r| storage::format_bytes(r.total_bytes))
                .unwrap_or_else(|| "—".to_owned());
            let purgeable_txt = report_opt
                .as_ref()
                .map(|r| storage::format_bytes(r.cleanable_bytes))
                .unwrap_or_else(|| "0 B".to_owned());

            let mut segs: Vec<View> = Vec::new();
            if let Some(ref rep) = report_opt
                && rep.total_bytes > 0
            {
                for cat in &rep.categories {
                    if cat.bytes == 0 {
                        continue;
                    }
                    let (_, col, _) = storage_category_meta(cat.category, l);
                    segs.push(
                        view()
                            .w(px(0.0))
                            .flex_grow((cat.bytes as f32).max(1.0))
                            .min_w(px(4.0))
                            .h_full()
                            .bg(rgb(col)),
                    );
                }
            }

            let top_block = view()
                .w_full()
                .px(px(16.0))
                .py(px(14.0))
                .border_b_1()
                .border_color(rgb(BORDER_HAIRLINE))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex()
                                .flex_row()
                                .items_baseline()
                                .gap(px(10.0))
                                .child(
                                    text(total_txt)
                                        .font_family(FONT_MONO_NUM)
                                        .text_size(px(TEXT_MD))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK_HERO)),
                                )
                                .child(
                                    text(l.t("已占用", "used").to_owned())
                                        .font_family(FONT_UI)
                                        .text_size(px(TEXT_XS))
                                        .text_color(rgb(INK_MUTED)),
                                )
                                .child(
                                    text(format!(
                                        "· {} {purgeable_txt}",
                                        l.t("可清理", "purgeable")
                                    ))
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                                ),
                        )
                        .child(setting_chip(
                            if scanning {
                                l.t("计算中…", "Scanning…")
                            } else {
                                l.t("重新计算", "Recalculate")
                            },
                            scanning,
                            false,
                            None,
                            move || store.refresh_storage_report(),
                        )),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(10.0))
                        .rounded_full()
                        .bg(rgb(BG_WELL))
                        .border_1()
                        .border_color(rgb(BORDER_HAIRLINE))
                        .overflow_hidden()
                        .flex()
                        .flex_row()
                        .gap(px(1.5))
                        .children(segs),
                );

            let Some(rep) = report_opt else {
                return view()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(top_block)
                    .into_element();
            };

            let len = rep.categories.len();
            let rows = rep.categories.into_iter().enumerate().map(|(idx, cat)| {
                let (title, dot_col, tip_opt) = storage_category_meta(cat.category, l);
                let has_divider = idx + 1 < len;
                let reveal_target = if cat.reveal_path.exists() {
                    cat.reveal_path.clone()
                } else {
                    repo_root.clone()
                };
                let is_cleaning_this = cleaning == Some(cat.category);

                let mut label_row = view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(view().w(px(8.0)).h(px(8.0)).rounded_full().bg(rgb(dot_col)))
                    .child(
                        text(title.to_owned())
                            .font_family(FONT_UI)
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(INK_PRIMARY)),
                    );
                if let Some(tip) = tip_opt {
                    label_row = label_row.child(concept_hint_static(tip));
                }

                let action_el = if cat.cleanable {
                    let cat_kind = cat.category;
                    if cat.bytes > 0 || is_cleaning_this {
                        setting_chip(
                            backup_restore_panel::preview_cleanup_label(is_cleaning_this, l),
                            is_cleaning_this,
                            false,
                            Some((CORAL_FG, CORAL_BG, CORAL_BORDER)),
                            move || backup_restore_panel::preview_cleanup(store, cat_kind),
                        )
                    } else {
                        view().w(px(48.0))
                    }
                } else {
                    let (label, fg) = match cat.policy {
                        CleanupPolicy::BlockedMixedData => (l.t("暂禁清理", "Disabled"), GOLD_FG),
                        _ => (l.t("受保护", "Protected"), INK_MUTED),
                    };
                    badge_pill(label.to_owned(), fg, SLATE_BG, SLATE_BORDER)
                };

                let mut row = view()
                    .w_full()
                    .px(px(16.0))
                    .py(px(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(label_row)
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                text(format!("{} {}", cat.file_count, l.t("文件", "files")))
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_XS))
                                    .text_color(rgb(INK_MUTED)),
                            )
                            .child(
                                text(storage::format_bytes(cat.bytes))
                                    .font_family(FONT_MONO_NUM)
                                    .text_size(px(TEXT_SM))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(INK_PRIMARY)),
                            )
                            .child(setting_chip("Finder ↗", false, false, None, move || {
                                reveal_workspace_dir(&reveal_target);
                            }))
                            .child(action_el),
                    );
                if has_divider {
                    row = row.border_b_1().border_color(rgb(BORDER_HAIRLINE));
                }
                row
            });

            view()
                .w_full()
                .flex()
                .flex_col()
                .child(top_block)
                .children(rows)
                .into_element()
        })),
    )
}

//! Desktop Backup, Cleanup Dry-Run Preview & Restore Verification panel inside Settings -> Data.
//!
//! Keeps view logic thin: all disk/cryptographic operations live in [`crate::stores::BackupStore`]
//! (`m3_core::storage` + `m3_core::backup`). No new top-level navigation tab is added.

use crate::components::{action_button, badge_pill, obsidian_card, styled_input};
use crate::platform_desktop::{prompt_pick_folder, reveal_workspace_dir};
use crate::stores::AppStore;
use crate::stores::backup_store::{ProtectedAssetKind, RestoreCheckKind, RestoreCheckStatus};
use crate::theme::*;
use m3_core::app_config;
use m3_core::i18n::UiLang;
use m3_core::storage::{self, CleanupPolicy, StorageCategory};
use nsh_core::prelude::*;
use std::path::PathBuf;

fn protected_asset_label(kind: ProtectedAssetKind, l: UiLang) -> &'static str {
    match kind {
        ProtectedAssetKind::Understandings => l.t(
            "能力圈与理解签字 (Understandings)",
            "Understandings & Sign-offs",
        ),
        ProtectedAssetKind::ValuationPlans => {
            l.t("估值方案与等待计划 (Valuation Plans)", "Valuation Plans")
        }
        ProtectedAssetKind::RejectionsAndTooHard => {
            l.t("拒绝与 Too Hard 记录", "Rejections & Too-Hard Records")
        }
        ProtectedAssetKind::EvidenceSnapshots => {
            l.t("证据快照与 SEC 原件", "Evidence Snapshots & Preserved SEC")
        }
        ProtectedAssetKind::UsageLedger => l.t("模型用量账本 (Usage Ledger)", "Model Usage Ledger"),
        ProtectedAssetKind::CoverageLedger => {
            l.t("复查覆盖账本 (Coverage Ledger)", "Review Coverage Ledger")
        }
    }
}

fn cache_category_label(cat: StorageCategory, l: UiLang) -> &'static str {
    match cat {
        StorageCategory::SecBulkArchives => l.t("SEC 批量归档", "SEC Bulk Archives"),
        StorageCategory::SecFilingsCache => l.t("10-K / 8-K 原文缓存", "SEC Filings Cache"),
        StorageCategory::DuckDbLakehouse => l.t("DuckDB 湖仓与索引", "DuckDB Lakehouse"),
        StorageCategory::QuotesAndCache => l.t("行情与计算缓存", "Quotes & Cache"),
        StorageCategory::PersonalWorkbench => l.t("个人工作台", "Personal Workbench"),
    }
}

fn restore_check_label(kind: RestoreCheckKind, l: UiLang) -> &'static str {
    match kind {
        RestoreCheckKind::RejectionRecord => {
            l.t("1. 拒绝 / Too Hard 记录", "1. Rejection / Too-Hard Record")
        }
        RestoreCheckKind::HumanConfirmedSignOff => l.t(
            "2. 人工确认签字 (Understanding)",
            "2. Human Confirmed Sign-Off",
        ),
        RestoreCheckKind::PreservedEvidenceSnapshot => l.t(
            "3. 证据快照与原件引用 (SHA-256)",
            "3. Preserved Evidence Snapshot (SHA-256)",
        ),
        RestoreCheckKind::ModelUsageLedger => {
            l.t("4. 模型用量账本记录", "4. Model Usage Ledger Record")
        }
    }
}

fn section_title_row(title: String, subtitle: String) -> View {
    view()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            text(title)
                .font_family(FONT_UI)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_HERO)),
        )
        .child(
            text(subtitle)
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .text_color(rgb(INK_MUTED)),
        )
}

/// Returns the localized chip label for the Storage card's preview-cleanup action.
pub fn preview_cleanup_label(is_cleaning: bool, l: UiLang) -> &'static str {
    if is_cleaning {
        l.t("清理中…", "Cleaning…")
    } else {
        l.t("预演清理", "Preview Clean")
    }
}

/// Triggers a read-only Cleanup Dry-Run Preview for `category` from Settings -> Storage.
pub fn preview_cleanup(store: AppStore, category: StorageCategory) {
    store.backup.run_cleanup_dry_run(
        store.paths.get_untracked(),
        app_config::updater_dir().ok(),
        Some(category),
    );
}

/// Renders the combined Cleanup Dry-Run Preview, Backup/Verify, and Restore Verification sections
/// inside `SettingsTab::Data`.
pub fn render_backup_restore_card(store: AppStore) -> View {
    view()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(render_cleanup_dry_run_card(store))
        .child(render_backup_and_restore_card(store))
}

fn render_cleanup_dry_run_card(store: AppStore) -> View {
    obsidian_card().child(dynamic(move || {
        let l = store.lang.get();
        let loading = store.backup.cleanup_preview_loading.get();
        let preview_opt = store.backup.cleanup_preview.get();
        let pending_cat = store.backup.pending_cleanup_category.get();
        let cleaning = store.storage_cleaning.get();

        let header = view()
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
            .child(section_title_row(
                l.t("清理预演与资产隔离", "Cleanup Dry-Run Preview").to_owned(),
                l.t(
                    "清理前先核对受保护研究资产与可重建缓存，确认后才执行删除。",
                    "Preview Protected Research Assets vs Rebuildable Caches before confirming any deletion.",
                )
                .to_owned(),
            ))
            .child(action_button(
                if loading {
                    l.t("预演中…", "Auditing…").to_owned()
                } else {
                    l.t("运行清理预演", "Run Dry-Run Preview").to_owned()
                },
                false,
                move || {
                    if !store.backup.cleanup_preview_loading.get_untracked() {
                        store.backup.run_cleanup_dry_run(
                            store.paths.get_untracked(),
                            app_config::updater_dir().ok(),
                            None,
                        );
                    }
                },
            ));

        let Some(preview) = preview_opt else {
            return view()
                .w_full()
                .flex()
                .flex_col()
                .child(header)
                .child(
                    view().w_full().px(px(16.0)).py(px(12.0)).child(
                        text(
                            l.t(
                                "点击「运行清理预演」或点击上方分类的「清理」以查看受保护研究资产与可重建缓存清单（不会删除任何文件）。",
                                "Click \"Run Dry-Run Preview\" or any \"Clean\" button above to inspect protected assets vs rebuildable caches without deleting anything.",
                            )
                            .to_owned(),
                        )
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_MUTED)),
                    ),
                )
                .into_element();
        };

        let protected_rows = preview.protected_assets.iter().map(|asset| {
            view()
                .w_full()
                .px(px(12.0))
                .py(px(7.0))
                .rounded_sm()
                .bg(rgb(BG_WELL))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(protected_asset_label(asset.kind, l).to_owned())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(INK_PRIMARY)),
                        )
                        .child(
                            text(asset.relative_path.clone())
                                .font_family(FONT_MONO_TERM)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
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
                            text(format!(
                                "{} {} · {}",
                                asset.record_count,
                                l.t("项", "items"),
                                storage::format_bytes(asset.bytes)
                            ))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(badge_pill(
                            l.t("受保护", "Protected").to_owned(),
                            EMERALD_FG,
                            EMERALD_BG,
                            EMERALD_BORDER,
                        )),
                )
        });

        let cache_rows = preview.rebuildable_caches.iter().map(|cache| {
            let cat = cache.category;
            let is_staged = pending_cat == Some(cat);
            let is_cleaning = cleaning == Some(cat);
            let can_clean = matches!(cache.policy, CleanupPolicy::SafeRebuildable);
            view()
                .w_full()
                .px(px(12.0))
                .py(px(7.0))
                .rounded_sm()
                .bg(rgb(BG_WELL))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(cache_category_label(cat, l).to_owned())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(INK_PRIMARY)),
                        )
                        .child(
                            text(cache.policy_reason.clone())
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_2XS))
                                .text_color(rgb(INK_MUTED)),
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
                            text(format!(
                                "{} {} · {}",
                                cache.file_count,
                                l.t("文件", "files"),
                                storage::format_bytes(cache.bytes)
                            ))
                            .font_family(FONT_MONO_NUM)
                            .text_size(px(TEXT_XS))
                            .text_color(rgb(INK_SECONDARY)),
                        )
                        .child(if can_clean {
                            action_button(
                                if is_cleaning {
                                    l.t("清理中…", "Cleaning…").to_owned()
                                } else if is_staged {
                                    l.t("待确认", "Staged").to_owned()
                                } else {
                                    l.t("准备清理", "Stage Clean").to_owned()
                                },
                                is_staged,
                                move || {
                                    store.backup.pending_cleanup_category.set(Some(cat));
                                },
                            )
                        } else {
                            badge_pill(
                                l.t("暂禁清理", "Blocked").to_owned(),
                                GOLD_FG,
                                SLATE_BG,
                                SLATE_BORDER,
                            )
                        }),
                )
        });

        let mut body = view()
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                view()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(format!(
                            "{} · {}",
                            l.t(
                                "受保护研究资产（永不清理）",
                                "Protected Research Assets (Never Deleted)"
                            ),
                            storage::format_bytes(preview.protected_total_bytes)
                        ))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(EMERALD_FG)),
                    )
                    .children(protected_rows),
            )
            .child(
                view()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(format!(
                            "{} · {}",
                            l.t(
                                "可重建缓存（需二次确认）",
                                "Rebuildable Caches (Confirmation Required)"
                            ),
                            storage::format_bytes(preview.rebuildable_total_bytes)
                        ))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(SKY_FG)),
                    )
                    .children(cache_rows),
            );

        if let Some(staged) = pending_cat {
            let staged_bytes = preview
                .rebuildable_caches
                .iter()
                .find(|c| c.category == staged)
                .map(|c| c.bytes)
                .unwrap_or(0);
            body = body.child(
                view()
                    .w_full()
                    .p(px(12.0))
                    .rounded_md()
                    .bg(rgb(CORAL_BG))
                    .border_1()
                    .border_color(rgb(CORAL_BORDER))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        text(format!(
                            "{}「{}」（{}）。{}",
                            l.t("确认清理可重建缓存", "Confirm deleting rebuildable cache"),
                            cache_category_label(staged, l),
                            storage::format_bytes(staged_bytes),
                            l.t(
                                "受保护研究资产不会被触碰。",
                                "Protected Research Assets remain untouched."
                            )
                        ))
                        .font_family(FONT_UI)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(INK_HERO)),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(action_button(
                                l.t("取消", "Cancel").to_owned(),
                                false,
                                move || store.backup.cancel_pending_cleanup(),
                            ))
                            .child(action_button(
                                l.t("确认清理", "Confirm Cleanup").to_owned(),
                                true,
                                move || {
                                    if let Some(confirmed) =
                                        store.backup.take_confirmed_cleanup(staged)
                                    {
                                        store.clean_storage_category(confirmed);
                                    }
                                },
                            )),
                    ),
            );
        }

        view()
            .w_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_element()
    }))
}

fn render_backup_and_restore_card(store: AppStore) -> View {
    obsidian_card().child(dynamic(move || {
        let l = store.lang.get();
        let backup_busy = store.backup.backup_busy.get();
        let restore_busy = store.backup.restore_busy.get();
        let create_report = store.backup.backup_create_report.get();
        let verify_report = store.backup.backup_verify_report.get();
        let backup_err = store.backup.backup_error.get();
        let restore_checklist = store.backup.restore_checklist.get();
        let restore_err = store.backup.restore_error.get();

        let header = view()
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .border_b_1()
            .border_color(rgb(BORDER_HAIRLINE))
            .child(section_title_row(
                l.t("工作区备份、校验与空目录恢复", "Workspace Backup, Verification & Safe Restore")
                    .to_owned(),
                l.t(
                    "创建 SHA-256 清单备份、独立校验完整性，并支持恢复到空目录进行四项核对；损坏备份自动中止且不触碰原工作区。",
                    "Create SHA-256 manifest backups, verify integrity, and restore into an empty directory with a 4-item checklist. Corrupt archives fail closed without touching the active workspace.",
                )
                .to_owned(),
            ));

        // 1. Create backup row
        let create_row = view()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                text(l.t("1. 创建备份目录", "1. Create Backup Bundle").to_owned())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_PRIMARY)),
            )
            .child(
                view()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        styled_input(
                            move || store.backup.backup_dest_input.get(),
                            l.t(
                                "/path/to/new-backup-bundle",
                                "/path/to/new-backup-bundle",
                            )
                            .to_owned(),
                            true,
                        )
                        .flex_1()
                        .on_change(move |val: &str| {
                            store.backup.backup_dest_input.set(val.to_owned());
                        }),
                    )
                    .child(action_button(
                        l.t("选择目录…", "Browse…").to_owned(),
                        false,
                        move || {
                            let title = l.t("选择备份输出目录", "Choose Backup Destination");
                            let btn = l.t("选择", "Select");
                            prompt_pick_folder(title, btn, move |dir| {
                                store
                                    .backup
                                    .backup_dest_input
                                    .set(dir.to_string_lossy().into_owned());
                            });
                        },
                    ))
                    .child(action_button(
                        if backup_busy {
                            l.t("备份中…", "Backing up…").to_owned()
                        } else {
                            l.t("创建并校验", "Backup & Verify").to_owned()
                        },
                        true,
                        move || {
                            if !store.backup.backup_busy.get_untracked() {
                                let dest = PathBuf::from(
                                    store.backup.backup_dest_input.get_untracked().trim(),
                                );
                                store
                                    .backup
                                    .create_backup(store.paths.get_untracked(), dest);
                            }
                        },
                    )),
            );

        // 2. Verify backup row
        let verify_row = view()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                text(l.t("2. 校验备份完整性 (SHA-256)", "2. Verify Backup Integrity (SHA-256)").to_owned())
                    .font_family(FONT_UI)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK_PRIMARY)),
            )
            .child(
                view()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        styled_input(
                            move || store.backup.backup_verify_path_input.get(),
                            l.t("/path/to/existing-backup", "/path/to/existing-backup").to_owned(),
                            true,
                        )
                        .flex_1()
                        .on_change(move |val: &str| {
                            store.backup.backup_verify_path_input.set(val.to_owned());
                        }),
                    )
                    .child(action_button(
                        l.t("选择备份…", "Browse…").to_owned(),
                        false,
                        move || {
                            let title = l.t("选择要校验的备份目录", "Choose Backup Bundle");
                            let btn = l.t("选择", "Select");
                            prompt_pick_folder(title, btn, move |dir| {
                                store
                                    .backup
                                    .backup_verify_path_input
                                    .set(dir.to_string_lossy().into_owned());
                            });
                        },
                    ))
                    .child(action_button(
                        if backup_busy {
                            l.t("校验中…", "Verifying…").to_owned()
                        } else {
                            l.t("校验完整性", "Verify Integrity").to_owned()
                        },
                        false,
                        move || {
                            if !store.backup.backup_busy.get_untracked() {
                                let dir = PathBuf::from(
                                    store.backup.backup_verify_path_input.get_untracked().trim(),
                                );
                                store.backup.verify_backup(dir);
                            }
                        },
                    )),
            );

        // 3. Restore to empty dir row
        let restore_row = view()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                text(
                    l.t(
                        "3. 恢复到空目录并执行四项核对",
                        "3. Restore to Empty Directory & Run 4-Item Checklist",
                    )
                    .to_owned(),
                )
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(INK_PRIMARY)),
            )
            .child(
                view()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        styled_input(
                            move || store.backup.restore_target_input.get(),
                            l.t(
                                "/path/to/empty-restore-target",
                                "/path/to/empty-restore-target",
                            )
                            .to_owned(),
                            true,
                        )
                        .flex_1()
                        .on_change(move |val: &str| {
                            store.backup.restore_target_input.set(val.to_owned());
                        }),
                    )
                    .child(action_button(
                        l.t("选择空目录…", "Browse…").to_owned(),
                        false,
                        move || {
                            let title = l.t("选择恢复目标空目录", "Choose Empty Restore Directory");
                            let btn = l.t("选择", "Select");
                            prompt_pick_folder(title, btn, move |dir| {
                                store
                                    .backup
                                    .restore_target_input
                                    .set(dir.to_string_lossy().into_owned());
                            });
                        },
                    ))
                    .child(action_button(
                        if restore_busy {
                            l.t("恢复核对中…", "Restoring…").to_owned()
                        } else {
                            l.t("恢复并核对", "Restore & Verify").to_owned()
                        },
                        true,
                        move || {
                            if !store.backup.restore_busy.get_untracked() {
                                let backup_dir = PathBuf::from(
                                    store.backup.backup_verify_path_input.get_untracked().trim(),
                                );
                                let target_dir = PathBuf::from(
                                    store.backup.restore_target_input.get_untracked().trim(),
                                );
                                store.backup.restore_to_empty_dir(
                                    store.paths.get_untracked(),
                                    backup_dir,
                                    target_dir,
                                );
                            }
                        },
                    )),
            );

        let mut body = view()
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(create_row)
            .child(verify_row);

        if let Some(ref rep) = verify_report {
            let reveal_dir = rep.backup_dir.clone();
            body = body.child(
                view()
                    .w_full()
                    .p(px(10.0))
                    .rounded_md()
                    .bg(rgb(EMERALD_BG))
                    .border_1()
                    .border_color(rgb(EMERALD_BORDER))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        text(format!(
                            "SHA-256 {} · {} {} · {} · schema v{}",
                            l.t("清单校验通过", "Manifest Verified"),
                            rep.verified_files,
                            l.t("个文件", "files"),
                            storage::format_bytes(rep.total_bytes),
                            rep.schema_version,
                        ))
                        .font_family(FONT_MONO_TERM)
                        .text_size(px(TEXT_XS))
                        .text_color(rgb(EMERALD_FG)),
                    )
                    .child(action_button("Finder ↗", false, move || {
                        reveal_workspace_dir(&reveal_dir);
                    })),
            );
        }

        if let Some(ref created) = create_report
            && created.skipped_symlinks > 0
        {
            body = body.child(render_fail_closed_banner(
                l.t(
                    "备份不完整提示：已跳过符号链接",
                    "Incomplete Backup Warning: Symlinks Skipped",
                ),
                &format!(
                    "{} {} {}",
                    l.t("备份过程跳过了", "Backup skipped"),
                    created.skipped_symlinks,
                    l.t(
                        "个符号链接；这些链接指向的内容未包含在备份中，恢复时不会还原。",
                        "symlink(s) under protected paths; linked targets are not included in this bundle and will not be restored."
                    )
                ),
            ));
        }

        if let Some(ref err) = backup_err {
            body = body.child(render_fail_closed_banner(
                l.t("备份/校验已中止（原工作区未受影响）", "Backup/Verify Aborted (Original Workspace Untouched)"),
                err,
            ));
        }

        body = body.child(restore_row);

        if let Some(ref err) = restore_err {
            body = body.child(render_fail_closed_banner(
                l.t("恢复已拒绝（原工作区完好无损）", "Restore Rejected (Original Workspace Untouched)"),
                err,
            ));
        }

        if let Some(ref checklist) = restore_checklist {
            let reveal_restored = checklist.restored_root.clone();
            let check_rows = checklist.items.iter().map(|item| {
                let (badge_txt, fg, bg, border) = match item.status {
                    RestoreCheckStatus::Matched => (
                        l.t("一致", "Matched"),
                        EMERALD_FG,
                        EMERALD_BG,
                        EMERALD_BORDER,
                    ),
                    RestoreCheckStatus::EmptyInBoth => {
                        (l.t("均为空", "Empty"), INK_MUTED, SLATE_BG, SLATE_BORDER)
                    }
                    RestoreCheckStatus::Mismatch => (
                        l.t("不一致", "Mismatch"),
                        CORAL_FG,
                        CORAL_BG,
                        CORAL_BORDER,
                    ),
                };
                let subtitle = match &item.sample_label {
                    Some(sample) => format!("{} · {}", item.detail, sample),
                    None => item.detail.clone(),
                };
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded_sm()
                    .bg(rgb(BG_WELL))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                text(restore_check_label(item.kind, l).to_owned())
                                    .font_family(FONT_UI)
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(INK_PRIMARY)),
                            )
                            .child(
                                text(subtitle)
                                    .font_family(FONT_MONO_TERM)
                                    .text_size(px(TEXT_2XS))
                                    .text_color(rgb(INK_MUTED)),
                            ),
                    )
                    .child(badge_pill(badge_txt.to_owned(), fg, bg, border))
            });

            body = body.child(
                view()
                    .w_full()
                    .p(px(12.0))
                    .rounded_md()
                    .bg(rgb(BG_SURFACE))
                    .border_1()
                    .border_color(rgb(if checklist.all_passed {
                        EMERALD_BORDER
                    } else {
                        CORAL_BORDER
                    }))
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
                            .gap(px(10.0))
                            .child(
                                text(format!(
                                    "{} · {} {} ({})",
                                    if checklist.all_passed {
                                        l.t("恢复后四项核对通过", "Post-Restore 4-Item Checklist Passed")
                                    } else {
                                        l.t("恢复后核对发现差异", "Post-Restore Checklist Found Mismatch")
                                    },
                                    checklist.restored_files,
                                    l.t("个文件", "files"),
                                    storage::format_bytes(checklist.restored_bytes),
                                ))
                                .font_family(FONT_UI)
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(if checklist.all_passed {
                                    EMERALD_FG
                                } else {
                                    CORAL_FG
                                })),
                            )
                            .child(action_button("Finder ↗", false, move || {
                                reveal_workspace_dir(&reveal_restored);
                            })),
                    )
                    .children(check_rows),
            );
        }

        view()
            .w_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_element()
    }))
}

fn render_fail_closed_banner(title: &str, detail: &str) -> View {
    view()
        .w_full()
        .p(px(10.0))
        .rounded_md()
        .bg(rgb(CORAL_BG))
        .border_1()
        .border_color(rgb(CORAL_BORDER))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            text(title.to_owned())
                .font_family(FONT_UI)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(CORAL_FG)),
        )
        .child(
            text(detail.to_owned())
                .font_family(FONT_MONO_TERM)
                .text_size(px(TEXT_2XS))
                .text_color(rgb(INK_PRIMARY)),
        )
}

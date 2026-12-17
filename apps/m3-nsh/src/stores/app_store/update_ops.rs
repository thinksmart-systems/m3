//! Software update checking, application, and release channel switching for `AppStore`.

use super::*;

impl AppStore {
    // ── Software Updates ─────────────────────────────────────────────────────

    pub fn start_update_check(self, notify_when_up_to_date: bool) {
        let l = self.lang.get_untracked();
        if self.update_applying.get_untracked() {
            if notify_when_up_to_date {
                self.set_info_notice(
                    l.t(
                        "正在安装更新，请稍候…",
                        "Update install already in progress…",
                    )
                    .to_owned(),
                );
            }
            return;
        }
        let target_channel = self.update_channel.get_untracked();
        if self.update_checking.get_untracked()
            && self.update_check_channel.get_untracked() == Some(target_channel)
        {
            if notify_when_up_to_date {
                self.set_info_notice(
                    l.t("正在检查更新，请稍候…", "Update check already in progress…")
                        .to_owned(),
                );
            }
            return;
        }
        let req_seq = self.update_check_seq.get_untracked().wrapping_add(1);
        self.update_check_seq.set(req_seq);
        self.update_check_channel.set(Some(target_channel));
        self.update_checking.set(true);
        if notify_when_up_to_date {
            self.set_info_notice(match l {
                UiLang::Zh => format!("正在检查 {} 通道更新…", target_channel.as_str()),
                UiLang::En => format!("Checking {} channel for updates…", target_channel.as_str()),
            });
        }
        run_blocking_or_err(
            move || {
                update::run_update(&UpdateOptions {
                    check_only: true,
                    channel: Some(target_channel),
                    ..Default::default()
                })
                .map_err(|e| format!("{e:#}"))
            },
            move |outcome: Result<Result<UpdateReport, String>, String>| {
                self.apply_update_check_outcome(
                    req_seq,
                    target_channel,
                    notify_when_up_to_date,
                    outcome,
                );
            },
        );
    }

    pub(crate) fn apply_update_check_outcome(
        self,
        req_seq: u64,
        target_channel: ReleaseChannel,
        notify_when_up_to_date: bool,
        outcome: Result<Result<UpdateReport, String>, String>,
    ) {
        if self.update_check_seq.get_untracked() != req_seq {
            return;
        }
        self.update_checking.set(false);
        self.update_check_channel.set(None);
        let res = match outcome {
            Ok(inner) => inner,
            Err(worker_err) => Err(worker_err),
        };
        let l = self.lang.get_untracked();
        match res {
            Ok(report) => {
                if self.update_channel.get_untracked() != target_channel {
                    return;
                }
                if let Ok(ch) = ReleaseChannel::parse(&report.channel) {
                    self.update_channel.set(ch);
                }
                if report.update_available {
                    let ch = ReleaseChannel::parse(&report.channel)
                        .unwrap_or_else(|_| self.update_channel.get_untracked());
                    self.update_notice.set(Some(PassiveUpdateNotice {
                        latest_version: report.target_version.clone(),
                        channel: ch,
                        tag: report.tag.clone(),
                        is_channel_switch: report.previous_channel.is_some(),
                        release_url: report.release_url.clone(),
                    }));
                    self.set_info_notice(match l {
                        UiLang::Zh => format!(
                            "发现可用更新 v{}（{}），点击更新按钮立即安装",
                            report.target_version, report.channel
                        ),
                        UiLang::En => format!(
                            "Update available: v{} ({}) — click Update to install",
                            report.target_version, report.channel
                        ),
                    });
                } else {
                    self.update_notice.set(None);
                    if notify_when_up_to_date {
                        self.set_info_notice(match l {
                            UiLang::Zh => format!(
                                "当前已是 {} 通道最新版本 (v{})",
                                report.channel, report.current_version
                            ),
                            UiLang::En => format!(
                                "Up to date on {} channel (v{})",
                                report.channel, report.current_version
                            ),
                        });
                    }
                }
            }
            Err(err) => {
                if notify_when_up_to_date {
                    self.set_error_notice(format!(
                        "{}: {err}",
                        l.t("检查更新失败", "Update check failed")
                    ));
                }
            }
        }
    }

    pub fn start_update_apply(self) {
        let l = self.lang.get_untracked();
        if self.update_applying.get_untracked() {
            return;
        }
        if self.update_checking.get_untracked() {
            self.set_info_notice(
                l.t("正在检查更新，请稍候…", "Checking for updates…")
                    .to_owned(),
            );
            return;
        }
        let next_seq = self.update_check_seq.get_untracked().wrapping_add(1);
        self.update_check_seq.set(next_seq);
        let target_channel = self.update_channel.get_untracked();
        let initial = update::UpdateProgress::for_stage(update::UpdateStage::Resolving, 0, None);
        self.update_applying.set(true);
        self.update_progress
            .set(Some(crate::format::format_update_progress(&initial, l)));
        self.update_progress_detail.set(Some(initial));
        if self
            .notice
            .with_untracked(|n| n.as_ref().is_some_and(|(_, err)| !*err))
        {
            self.clear_notice();
        }

        enum UpdateApplyEvent {
            Progress(update::UpdateProgress),
            Finished(Box<Result<UpdateReport, String>>),
        }

        run_streamed_blocking(
            move |tx| {
                let res = update::run_update_with_progress(
                    &UpdateOptions {
                        check_only: false,
                        channel: Some(target_channel),
                        ..Default::default()
                    },
                    |progress| {
                        let _ = tx.send(UpdateApplyEvent::Progress(progress));
                    },
                )
                .map_err(|e| format!("{e:#}"));
                let _ = tx.send(UpdateApplyEvent::Finished(Box::new(res)));
            },
            move |ev| match ev {
                UpdateApplyEvent::Progress(p) => {
                    let cur_lang = self.lang.get_untracked();
                    self.update_progress
                        .set(Some(crate::format::format_update_progress(&p, cur_lang)));
                    self.update_progress_detail.set(Some(p));
                }
                UpdateApplyEvent::Finished(res) => {
                    let res = *res;
                    self.update_applying.set(false);
                    self.update_progress.set(None);
                    self.update_progress_detail.set(None);
                    let l = self.lang.get_untracked();
                    match res {
                        Ok(report) => {
                            if let Ok(ch) = ReleaseChannel::parse(&report.channel) {
                                self.update_channel.set(ch);
                            }
                            self.update_notice.set(None);
                            if report.updated {
                                self.update_applied_version
                                    .set(Some(report.target_version.clone()));
                                self.set_info_notice(match l {
                                    UiLang::Zh => format!(
                                        "已安装 M3 v{}（{}），点击「重启」以生效",
                                        report.target_version, report.channel
                                    ),
                                    UiLang::En => format!(
                                        "Installed M3 v{} ({}) — click Restart to apply",
                                        report.target_version, report.channel
                                    ),
                                });
                            } else {
                                self.set_info_notice(match l {
                                    UiLang::Zh => {
                                        format!("当前已是最新版本 (v{})", report.current_version)
                                    }
                                    UiLang::En => format!(
                                        "Already running the latest version (v{})",
                                        report.current_version
                                    ),
                                });
                            }
                        }
                        Err(err) => {
                            self.set_error_notice(format!(
                                "{}: {err}",
                                l.t("安装更新失败", "Update install failed")
                            ));
                        }
                    }
                }
            },
            move || {
                if self.update_applying.get_untracked() {
                    self.update_applying.set(false);
                    self.update_progress.set(None);
                    self.update_progress_detail.set(None);
                }
            },
        );
    }

    pub fn switch_update_channel(self, channel: ReleaseChannel) {
        let l = self.lang.get_untracked();
        if self.update_applying.get_untracked() {
            self.set_info_notice(
                l.t(
                    "正在安装更新，请等待完成后再切换通道…",
                    "Update install in progress — please wait before switching channels…",
                )
                .to_owned(),
            );
            return;
        }
        match update::channel::write_configured_channel(channel) {
            Ok(()) => {
                let next_seq = self.update_check_seq.get_untracked().wrapping_add(1);
                self.update_check_seq.set(next_seq);
                self.update_checking.set(false);
                self.update_check_channel.set(None);
                self.update_channel.set(channel);
                self.update_notice.set(None);
                self.start_update_check(true);
            }
            Err(err) => {
                self.set_error_notice(format!(
                    "{}: {err:#}",
                    l.t("切换更新通道失败", "Failed to switch channel")
                ));
            }
        }
    }
}

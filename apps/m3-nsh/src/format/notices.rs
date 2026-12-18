//! Sidebar dock notices and unified Topbar Message Box synthesis.

use crate::stores::types::{
    SidebarDockNotice, StoredAppMessage, TopbarMessage, TopbarMessageAction, TopbarMessageStatus,
};
use crate::theme::{
    CORAL_BORDER, CORAL_FG, EMERALD_BORDER, EMERALD_FG, SKY_BORDER, SKY_FG, VIOLET_BORDER,
    VIOLET_FG,
};
use m3_core::i18n::UiLang;
use m3_core::update::PassiveUpdateNotice;

#[allow(clippy::too_many_arguments)]
pub fn resolve_sidebar_dock_notice_for(
    banner: Option<&(String, bool)>,
    universe_syncing: bool,
    universe_progress: Option<&str>,
    inbox_catching_up: bool,
    inbox_progress: Option<&str>,
    deep_research_running: bool,
    industry_research_running: bool,
    industry_progress: Option<&str>,
    syncing: bool,
    themes_syncing: bool,
    update_checking: bool,
    update_applying: bool,
    lang: UiLang,
) -> Option<SidebarDockNotice> {
    if let Some((msg, true)) = banner {
        return Some(SidebarDockNotice {
            tag: "ERROR",
            message: msg.clone(),
            dot_color: CORAL_FG,
            border_color: CORAL_BORDER,
            dismissible: true,
        });
    }
    if update_applying {
        return Some(SidebarDockNotice {
            tag: "UPDATING",
            message: lang
                .t(
                    "正在下载并校验新版 M3.app…",
                    "Downloading and verifying M3.app update…",
                )
                .to_owned(),
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            dismissible: false,
        });
    }
    if update_checking {
        let message = match banner {
            Some((msg, false)) => msg.clone(),
            _ => lang
                .t("正在检查新版本…", "Checking for updates…")
                .to_owned(),
        };
        return Some(SidebarDockNotice {
            tag: "UPDATE",
            message,
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            dismissible: false,
        });
    }
    if universe_syncing {
        return Some(SidebarDockNotice {
            tag: "LAKE SYNC",
            message: universe_progress
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    lang.t(
                        "正在后台同步全美股 L0 确定性湖仓…",
                        "Syncing US L0 deterministic lakehouse…",
                    )
                })
                .to_owned(),
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            dismissible: false,
        });
    }
    if inbox_catching_up {
        return Some(SidebarDockNotice {
            tag: "CATCH-UP",
            message: inbox_progress
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| lang.t("正在追平 SEC 事件流…", "Catching up L1 SEC event feed…"))
                .to_owned(),
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            dismissible: false,
        });
    }
    if industry_research_running {
        return Some(SidebarDockNotice {
            tag: "INDUSTRY L2",
            message: industry_progress
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    lang.t(
                        "Alan 4 视角行业深研运行中…",
                        "Running 4-perspective industry research…",
                    )
                })
                .to_owned(),
            dot_color: VIOLET_FG,
            border_color: VIOLET_BORDER,
            dismissible: false,
        });
    }
    if deep_research_running {
        return Some(SidebarDockNotice {
            tag: "ALAN L2",
            message: lang
                .t(
                    "4 视角并行深研运行中…",
                    "Running 4-perspective Deep Research…",
                )
                .to_owned(),
            dot_color: VIOLET_FG,
            border_color: VIOLET_BORDER,
            dismissible: false,
        });
    }
    if syncing {
        return Some(SidebarDockNotice {
            tag: "SYNCING",
            message: lang
                .t(
                    "正在同步核心池行情与财务档案…",
                    "Syncing Circle quotes and SEC financials…",
                )
                .to_owned(),
            dot_color: EMERALD_FG,
            border_color: EMERALD_BORDER,
            dismissible: false,
        });
    }
    if themes_syncing {
        return Some(SidebarDockNotice {
            tag: "THEMES",
            message: lang
                .t(
                    "正在同步商业原型主题图谱…",
                    "Syncing business archetype graph…",
                )
                .to_owned(),
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            dismissible: false,
        });
    }
    if let Some((msg, false)) = banner {
        return Some(SidebarDockNotice {
            tag: "NOTICE",
            message: msg.clone(),
            dot_color: EMERALD_FG,
            border_color: EMERALD_BORDER,
            dismissible: true,
        });
    }
    None
}

/// Snapshot of store signals synthesized into unified [`TopbarMessage`] entries.
pub struct TopbarMessageInputs<'a> {
    pub lang: UiLang,
    pub update_applied_version: Option<&'a str>,
    pub update_applying: bool,
    pub update_progress: Option<&'a str>,
    pub update_progress_fraction: Option<f32>,
    pub update_checking: bool,
    pub update_notice: Option<&'a PassiveUpdateNotice>,
    pub universe_syncing: bool,
    pub universe_progress: Option<&'a str>,
    pub universe_progress_fraction: Option<f32>,
    pub inbox_catching_up: bool,
    pub inbox_progress: Option<&'a str>,
    pub deep_research_running: bool,
    pub deep_research_ticker: Option<&'a str>,
    pub industry_research_running: bool,
    pub industry_progress: Option<&'a str>,
    pub syncing: bool,
    pub sync_stage: Option<&'a str>,
    pub sync_progress: Option<f32>,
    pub themes_syncing: bool,
    pub storage_scanning: bool,
    pub messages: &'a [StoredAppMessage],
}

/// Builds the ordered unified list of active tasks, update prompts, errors, and notices
/// shown inside the Topbar Message Box pill and popover.
pub fn build_topbar_messages(inputs: &TopbarMessageInputs<'_>) -> Vec<TopbarMessage> {
    let l = inputs.lang;
    let mut out = Vec::new();

    if let Some(ver) = inputs.update_applied_version {
        out.push(TopbarMessage {
            id: None,
            tag: "UPDATE",
            title: match l {
                UiLang::Zh => format!("M3 v{ver} 已就绪，重启以生效"),
                UiLang::En => format!("M3 v{ver} ready — restart to apply"),
            },
            detail: None,
            status: TopbarMessageStatus::ActionRequired,
            progress: Some(1.0),
            dot_color: EMERALD_FG,
            border_color: EMERALD_BORDER,
            action: Some(TopbarMessageAction::RestartAfterUpdate),
            dismissible: false,
        });
    } else if inputs.update_applying {
        out.push(TopbarMessage {
            id: None,
            tag: "UPDATING",
            title: inputs
                .update_progress
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    l.t(
                        "正在下载并校验新版 M3.app…",
                        "Downloading and verifying M3.app update…",
                    )
                })
                .to_owned(),
            detail: None,
            status: TopbarMessageStatus::Running,
            progress: inputs.update_progress_fraction,
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            action: None,
            dismissible: false,
        });
    } else if inputs.update_checking {
        out.push(TopbarMessage {
            id: None,
            tag: "UPDATE",
            title: l.t("正在检查软件更新…", "Checking for updates…").to_owned(),
            detail: None,
            status: TopbarMessageStatus::Running,
            progress: None,
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            action: None,
            dismissible: false,
        });
    } else if let Some(notice) = inputs.update_notice {
        out.push(TopbarMessage {
            id: None,
            tag: "UPDATE",
            title: match l {
                UiLang::Zh => format!(
                    "发现新版本 v{}（{}）",
                    notice.latest_version,
                    notice.channel.as_str()
                ),
                UiLang::En => format!(
                    "Update v{} available ({})",
                    notice.latest_version,
                    notice.channel.as_str()
                ),
            },
            detail: None,
            status: TopbarMessageStatus::ActionRequired,
            progress: None,
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            action: Some(TopbarMessageAction::ApplyUpdate),
            dismissible: false,
        });
    }

    if inputs.universe_syncing {
        out.push(TopbarMessage {
            id: None,
            tag: "LAKE SYNC",
            title: inputs
                .universe_progress
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    l.t(
                        "正在后台同步全美股 L0 确定性湖仓…",
                        "Syncing US L0 deterministic lakehouse…",
                    )
                })
                .to_owned(),
            detail: None,
            status: TopbarMessageStatus::Running,
            progress: inputs.universe_progress_fraction.map(|p| p.clamp(0.0, 1.0)),
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            action: None,
            dismissible: false,
        });
    }
    if inputs.inbox_catching_up {
        out.push(TopbarMessage {
            id: None,
            tag: "CATCH-UP",
            title: inputs
                .inbox_progress
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| l.t("正在追平 SEC 事件流…", "Catching up L1 SEC event feed…"))
                .to_owned(),
            detail: None,
            status: TopbarMessageStatus::Running,
            progress: None,
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            action: None,
            dismissible: false,
        });
    }
    if inputs.deep_research_running {
        let title = match (
            l,
            inputs.deep_research_ticker.filter(|t| !t.trim().is_empty()),
        ) {
            (UiLang::Zh, Some(t)) => format!("Alan 4 视角深研 {t} 运行中…"),
            (UiLang::En, Some(t)) => format!("Running 4-lens Deep Research on {t}…"),
            (UiLang::Zh, None) => "4 视角并行深研运行中…".to_owned(),
            (UiLang::En, None) => "Running 4-perspective Deep Research…".to_owned(),
        };
        out.push(TopbarMessage {
            id: None,
            tag: "ALAN L2",
            title,
            detail: None,
            status: TopbarMessageStatus::Running,
            progress: None,
            dot_color: VIOLET_FG,
            border_color: VIOLET_BORDER,
            action: None,
            dismissible: false,
        });
    }
    if inputs.industry_research_running {
        out.push(TopbarMessage {
            id: None,
            tag: "INDUSTRY L2",
            title: inputs
                .industry_progress
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    l.t(
                        "Alan 4 视角行业深研运行中…",
                        "Running 4-perspective industry research…",
                    )
                })
                .to_owned(),
            detail: None,
            status: TopbarMessageStatus::Running,
            progress: None,
            dot_color: VIOLET_FG,
            border_color: VIOLET_BORDER,
            action: None,
            dismissible: false,
        });
    }
    if inputs.syncing {
        out.push(TopbarMessage {
            id: None,
            tag: "SYNCING",
            title: inputs
                .sync_stage
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    l.t(
                        "正在同步核心池行情与财务档案…",
                        "Syncing Circle quotes and SEC financials…",
                    )
                })
                .to_owned(),
            detail: None,
            status: TopbarMessageStatus::Running,
            progress: inputs.sync_progress.map(|p| p.clamp(0.0, 1.0)),
            dot_color: EMERALD_FG,
            border_color: EMERALD_BORDER,
            action: None,
            dismissible: false,
        });
    }
    if inputs.themes_syncing {
        out.push(TopbarMessage {
            id: None,
            tag: "THEMES",
            title: l
                .t(
                    "正在同步商业原型主题图谱…",
                    "Syncing business archetype graph…",
                )
                .to_owned(),
            detail: None,
            status: TopbarMessageStatus::Running,
            progress: None,
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            action: None,
            dismissible: false,
        });
    }
    if inputs.storage_scanning {
        out.push(TopbarMessage {
            id: None,
            tag: "STORAGE",
            title: l
                .t("正在扫描本地存储占用…", "Scanning local storage usage…")
                .to_owned(),
            detail: None,
            status: TopbarMessageStatus::Running,
            progress: None,
            dot_color: SKY_FG,
            border_color: SKY_BORDER,
            action: Some(TopbarMessageAction::OpenSettings),
            dismissible: false,
        });
    }

    for msg in inputs.messages {
        let (tag, status, dot_color, border_color) = if msg.is_error {
            ("ERROR", TopbarMessageStatus::Error, CORAL_FG, CORAL_BORDER)
        } else {
            (
                "NOTICE",
                TopbarMessageStatus::Info,
                EMERALD_FG,
                EMERALD_BORDER,
            )
        };
        out.push(TopbarMessage {
            id: Some(msg.id),
            tag,
            title: msg.message.clone(),
            detail: None,
            status,
            progress: None,
            dot_color,
            border_color,
            action: None,
            dismissible: true,
        });
    }

    out
}

//! Living Research Memo parsing and Deep Research event reducer helpers.

use crate::stores::types::{
    DeepResearchPerspectiveUi, MemoSection, ParsedResearchMemo, PerspectiveUiStatus,
};
use m3_core::alan_interrogator::{TuringTapeEntry, TuringTapeKind};
use m3_core::i18n::UiLang;
use m3_core::research::{DeepResearchEvent, DeepResearchResult};

pub fn parse_research_memo(raw: &str) -> ParsedResearchMemo {
    let mut parsed = ParsedResearchMemo::default();
    let mut current_heading: Option<String> = None;
    let mut current_lines: Vec<String> = Vec::new();
    let mut in_preamble = true;

    let flush_section = |parsed: &mut ParsedResearchMemo, heading: String, lines: Vec<String>| {
        let body = lines.join("\n").trim().to_owned();
        let lower = heading.to_ascii_lowercase();
        if lower.contains("evidence & citations") || lower == "citations" {
            let mut cites = Vec::new();
            for line in body.lines() {
                let t = line.trim();
                if t.is_empty() || (t.starts_with('_') && t.ends_with('_')) {
                    continue;
                }
                cites.push(t.to_owned());
            }
            parsed.citations = cites;
        } else if lower.starts_with("human notes") {
            let cleaned: Vec<&str> = body
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with("<!--"))
                .collect();
            if !cleaned.is_empty() {
                parsed.human_notes = Some(cleaned.join("\n"));
            }
        }

        let id = if lower.contains("(moat)") {
            "moat".to_owned()
        } else if lower.contains("(accounting)") {
            "accounting".to_owned()
        } else if lower.contains("(latent_peers)") {
            "latent_peers".to_owned()
        } else if lower.contains("(premortem)") {
            "premortem".to_owned()
        } else if lower.contains("deterministic financial snapshot") {
            "snapshot".to_owned()
        } else if lower.contains("evidence & citations") {
            "citations".to_owned()
        } else if lower.starts_with("human notes") {
            "human_notes".to_owned()
        } else {
            lower.replace(' ', "_")
        };

        parsed.sections.push(MemoSection { id, heading, body });
    };

    for line in raw.lines() {
        let trimmed = line.trim_end();
        if in_preamble && parsed.title.is_empty() && trimmed.starts_with("# ") {
            parsed.title = trimmed.trim_start_matches("# ").trim().to_owned();
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("## ") {
            in_preamble = false;
            if let Some(prev) = current_heading.replace(heading.trim().to_owned()) {
                let lines = std::mem::take(&mut current_lines);
                flush_section(&mut parsed, prev, lines);
            }
            continue;
        }
        if in_preamble {
            if let Some(rest) = trimmed.trim().strip_prefix("- **")
                && let Some((k, v)) = rest.split_once("**:")
            {
                parsed
                    .metadata
                    .push((k.trim().to_owned(), v.trim().trim_matches('`').to_owned()));
            }
        } else {
            current_lines.push(trimmed.to_owned());
        }
    }

    if let Some(last) = current_heading {
        flush_section(&mut parsed, last, current_lines);
    }

    parsed
}

fn perspective_title_for(id: &str, fallback_cn: &str, lang: UiLang) -> String {
    match (lang, id) {
        (UiLang::En, "moat") => "Moat".to_owned(),
        (UiLang::En, "accounting") => "Accounting".to_owned(),
        (UiLang::En, "latent_peers") => "Latent Peers".to_owned(),
        (UiLang::En, "premortem") => "5Y Pre-Mortem".to_owned(),
        _ => fallback_cn.to_owned(),
    }
}

/// Applies one `DeepResearchEvent` onto store-backed UI state, returning `(reload_context, banner)`.
#[allow(clippy::too_many_arguments)]
pub fn apply_deep_research_event_compat(
    running: &mut bool,
    run_id: &mut Option<String>,
    status_note: &mut Option<String>,
    budget_blocked: &mut Option<String>,
    perspectives: &mut [DeepResearchPerspectiveUi],
    last_result: &mut Option<DeepResearchResult>,
    tape: &mut Vec<TuringTapeEntry>,
    ev: &DeepResearchEvent,
    lang: UiLang,
) -> (bool, Option<(String, bool)>) {
    match ev {
        DeepResearchEvent::Started {
            run_id: rid,
            ticker,
        } => {
            *running = true;
            *run_id = Some(rid.clone());
            *budget_blocked = None;
            *status_note = Some(match lang {
                UiLang::Zh => format!("正在启动 4 视角并行深研 ({ticker})…"),
                UiLang::En => format!("Starting 4-perspective parallel Deep Research ({ticker})…"),
            });
            let seq = tape.len() + 1;
            tape.push(TuringTapeEntry {
                seq,
                call_id: Some(rid.clone()),
                kind: TuringTapeKind::Input,
                summary: match lang {
                    UiLang::Zh => format!("Deep Research 启动 · {ticker} ({rid})"),
                    UiLang::En => format!("Deep Research started · {ticker} ({rid})"),
                },
                detail: Some(
                    lang.t(
                        "4 并行视角：护城河 / 会计排雷 / 隐空间同行 / 5年逆向验尸",
                        "4 parallel lenses: Moat / Accounting / Latent Peers / 5Y Pre-Mortem",
                    )
                    .to_owned(),
                ),
                status: "started".to_owned(),
            });
            (false, None)
        }
        DeepResearchEvent::BudgetBlocked {
            run_id: rid,
            ticker,
            reason,
        } => {
            *running = false;
            *run_id = Some(rid.clone());
            *budget_blocked = Some(reason.clone());
            *status_note = Some(match lang {
                UiLang::Zh => format!("预算闸门硬拦截：{reason}"),
                UiLang::En => format!("Budget gate blocked: {reason}"),
            });
            for p in perspectives.iter_mut() {
                if p.status == PerspectiveUiStatus::Pending {
                    p.status = PerspectiveUiStatus::Failed;
                }
            }
            let seq = tape.len() + 1;
            tape.push(TuringTapeEntry {
                seq,
                call_id: Some(rid.clone()),
                kind: TuringTapeKind::Policy,
                summary: match lang {
                    UiLang::Zh => format!("预算硬拦截 · {ticker}（0 LLM Token）"),
                    UiLang::En => format!("Budget blocked · {ticker} (0 LLM tokens)"),
                },
                detail: Some(reason.clone()),
                status: "blocked_budget".to_owned(),
            });
            (
                true,
                Some((
                    match lang {
                        UiLang::Zh => format!("{ticker} Deep Research 已被预算闸门拦截：{reason}"),
                        UiLang::En => {
                            format!("{ticker} Deep Research blocked by budget gate: {reason}")
                        }
                    },
                    true,
                )),
            )
        }
        DeepResearchEvent::PerspectiveStarted { perspective, label } => {
            let localized_label = perspective_title_for(perspective, label, lang);
            *status_note = Some(match lang {
                UiLang::Zh => format!("4 视角并行推进中 · {localized_label}…"),
                UiLang::En => format!("4-perspective run in progress · {localized_label}…"),
            });
            if let Some(p) = perspectives.iter_mut().find(|item| item.id == *perspective) {
                p.status = PerspectiveUiStatus::Running;
            }
            (false, None)
        }
        DeepResearchEvent::ToolStarted {
            perspective,
            name,
            title,
        } => {
            if let Some(p) = perspectives.iter_mut().find(|item| item.id == *perspective)
                && !p.tools_used.iter().any(|t| t == name)
            {
                p.tools_used.push(name.clone());
            }
            let seq = tape.len() + 1;
            tape.push(TuringTapeEntry {
                seq,
                call_id: Some(format!("dr-{perspective}-{name}-{seq}")),
                kind: TuringTapeKind::Tool,
                summary: if title.is_empty() || title == name {
                    format!("[{perspective}] {name}")
                } else {
                    format!("[{perspective}] {name} · {title}")
                },
                detail: None,
                status: "running".to_owned(),
            });
            (false, None)
        }
        DeepResearchEvent::ToolFinished {
            perspective,
            name,
            status,
        } => {
            let is_denied = status.contains("denied") || status.contains("blocked");
            let prefix = format!("[{perspective}] {name}");
            if let Some(row) = tape
                .iter_mut()
                .rev()
                .find(|r| r.summary.starts_with(&prefix) && r.status == "running")
            {
                row.status = status.clone();
                if is_denied {
                    row.kind = TuringTapeKind::Policy;
                }
            } else {
                let seq = tape.len() + 1;
                tape.push(TuringTapeEntry {
                    seq,
                    call_id: None,
                    kind: if is_denied {
                        TuringTapeKind::Policy
                    } else {
                        TuringTapeKind::Tool
                    },
                    summary: prefix,
                    detail: None,
                    status: status.clone(),
                });
            }
            (false, None)
        }
        DeepResearchEvent::PerspectiveDelta { perspective, chunk } => {
            if let Some(p) = perspectives.iter_mut().find(|item| item.id == *perspective) {
                p.status = PerspectiveUiStatus::Running;
                p.stream_text.push_str(chunk);
            }
            (false, None)
        }
        DeepResearchEvent::PerspectiveFinished {
            perspective,
            summary_chars,
        } => {
            if let Some(p) = perspectives.iter_mut().find(|item| item.id == *perspective) {
                p.status = PerspectiveUiStatus::Completed;
                p.summary_chars = *summary_chars;
            }
            (false, None)
        }
        DeepResearchEvent::Synthesizing { ticker } => {
            *status_note = Some(match lang {
                UiLang::Zh => {
                    format!("正在合成 {ticker} Living Research Memo（保留 ## Human Notes）…")
                }
                UiLang::En => {
                    format!(
                        "Synthesizing {ticker} Living Research Memo (preserving ## Human Notes)…"
                    )
                }
            });
            (false, None)
        }
        DeepResearchEvent::Completed { result } => {
            *running = false;
            *run_id = Some(result.run_id.clone());
            *last_result = Some((**result).clone());
            for outcome in &result.perspectives {
                if let Some(p) = perspectives
                    .iter_mut()
                    .find(|item| item.id == outcome.perspective)
                {
                    p.status = PerspectiveUiStatus::Completed;
                    p.tools_used = outcome.tools_used.clone();
                    if p.stream_text.is_empty() {
                        p.stream_text = outcome.content.clone();
                    }
                    p.summary_chars = outcome.content.chars().count();
                    p.input_tokens = outcome.input_tokens;
                    p.output_tokens = outcome.output_tokens;
                }
            }
            let cost_str = result.cost_usd.round_dp(4).normalize();
            let memo_label = result.memo_path.as_deref().unwrap_or("workbench/memos");
            *status_note = Some(match lang {
                UiLang::Zh => format!(
                    "完成 · {} in / {} out · ${cost_str} · {memo_label}",
                    result.input_tokens, result.output_tokens
                ),
                UiLang::En => format!(
                    "Completed · {} in / {} out · ${cost_str} · {memo_label}",
                    result.input_tokens, result.output_tokens
                ),
            });
            let seq = tape.len() + 1;
            tape.push(TuringTapeEntry {
                seq,
                call_id: Some(result.run_id.clone()),
                kind: TuringTapeKind::Out,
                summary: match lang {
                    UiLang::Zh => format!(
                        "Deep Research 完成 · {} (${cost_str} · {} 引用)",
                        result.ticker,
                        result.citations.len()
                    ),
                    UiLang::En => format!(
                        "Deep Research completed · {} (${cost_str} · {} citations)",
                        result.ticker,
                        result.citations.len()
                    ),
                },
                detail: Some(memo_label.to_owned()),
                status: "completed".to_owned(),
            });
            (
                true,
                Some((
                    match lang {
                        UiLang::Zh => format!(
                            "{} Deep Research 完成（{} in / {} out · ${cost_str}）· 已写入 {memo_label}",
                            result.ticker, result.input_tokens, result.output_tokens
                        ),
                        UiLang::En => format!(
                            "{} Deep Research complete ({} in / {} out · ${cost_str}) · wrote {memo_label}",
                            result.ticker, result.input_tokens, result.output_tokens
                        ),
                    },
                    false,
                )),
            )
        }
        DeepResearchEvent::Failed {
            run_id: rid,
            ticker,
            error,
        } => {
            *running = false;
            if !rid.is_empty() {
                *run_id = Some(rid.clone());
            }
            *status_note = Some(match lang {
                UiLang::Zh => format!("Deep Research 未完成：{error}"),
                UiLang::En => format!("Deep Research incomplete: {error}"),
            });
            for p in perspectives.iter_mut() {
                if matches!(
                    p.status,
                    PerspectiveUiStatus::Pending | PerspectiveUiStatus::Running
                ) {
                    p.status = PerspectiveUiStatus::Failed;
                }
            }
            let seq = tape.len() + 1;
            tape.push(TuringTapeEntry {
                seq,
                call_id: (!rid.is_empty()).then(|| rid.clone()),
                kind: TuringTapeKind::Error,
                summary: match lang {
                    UiLang::Zh => format!("Deep Research 失败 · {ticker}"),
                    UiLang::En => format!("Deep Research failed · {ticker}"),
                },
                detail: Some(error.clone()),
                status: "failed".to_owned(),
            });
            (
                true,
                Some((
                    match lang {
                        UiLang::Zh => format!("{ticker} Deep Research 失败：{error}"),
                        UiLang::En => format!("{ticker} Deep Research failed: {error}"),
                    },
                    true,
                )),
            )
        }
    }
}

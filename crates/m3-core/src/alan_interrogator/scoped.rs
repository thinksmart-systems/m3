use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::alan_client::M3AlanBackend;
use crate::alan_connection;
use crate::alan_session::{self, AlanMessageRole, PersistedAlanMessage};
use crate::i18n::UiLang;
use crate::model::Dossier;
use crate::store::{self, WorkspacePaths};

use super::context::friendly_m3_credentials_error;
use super::evidence::{
    parse_acme_evidence_tokens, parse_bracket_token, resolve_inline_evidence_cards,
};
use super::{
    AcmeEvidenceToken, AlanScope, InlineEvidenceCard, InterrogatorEvent, M3InterrogatorHandle,
    TuringTapeEntry, TuringTapeKind, truncate_chars,
};

/// Complete reply returned by [`ask_scoped_blocking`] for CLI/MCP consumers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedAlanReply {
    pub scope: AlanScope,
    pub scope_key: String,
    pub prose: String,
    pub turing_tape: Vec<TuringTapeEntry>,
    pub evidence_tokens: Vec<AcmeEvidenceToken>,
    pub evidence_cards: Vec<InlineEvidenceCard>,
    pub session_path: PathBuf,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub elapsed_ms: u64,
}

/// Executes one synchronous scoped Alan interrogation turn using the configured
/// shared Alan connection profile (`M3AlanBackend::Live`),
/// loading and persisting the scope's [`alan_session`] file.
pub fn ask_scoped_blocking(
    paths: &WorkspacePaths,
    scope: &AlanScope,
    lang: UiLang,
    question: &str,
    timeout: Duration,
) -> Result<ScopedAlanReply> {
    match alan_connection::list_alan_connection_status() {
        Ok(status) if status.active_profile().is_none() => {
            anyhow::bail!(
                "{}",
                friendly_m3_credentials_error("no connection service profile configured")
            );
        }
        Ok(_) => {}
        Err(err) => {
            anyhow::bail!("{}", friendly_m3_credentials_error(&format!("{err:#}")));
        }
    }
    ask_scoped_blocking_with_backend(paths, scope, lang, question, timeout, M3AlanBackend::Live)
}

/// Executes one synchronous scoped Alan interrogation turn with an explicit [`M3AlanBackend`].
pub fn ask_scoped_blocking_with_backend(
    paths: &WorkspacePaths,
    scope: &AlanScope,
    lang: UiLang,
    question: &str,
    timeout: Duration,
    backend: M3AlanBackend,
) -> Result<ScopedAlanReply> {
    let trimmed_q = question.trim();
    anyhow::ensure!(
        !trimmed_q.is_empty(),
        "{}",
        lang.t("提问内容不能为空。", "Question cannot be empty.")
    );

    let started = Instant::now();
    let norm_scope = scope.normalized();
    let scope_key = norm_scope.scope_key();
    let _span = tracing::info_span!("alan_ask_scoped", scope = %scope_key).entered();
    let default_ticker = match &norm_scope {
        AlanScope::Company(t) => t.as_str(),
        _ => "",
    };
    let effective_timeout = if timeout.is_zero() {
        Duration::from_secs(120)
    } else {
        timeout
    };

    let mut session = alan_session::load_alan_session(paths, &norm_scope);
    let session_path = alan_session::alan_session_path(paths, &norm_scope);
    let full_prompt =
        compose_scoped_prompt_with_history(paths, &norm_scope, lang, &session.messages, trimmed_q);
    let handle = M3InterrogatorHandle::start_with_backend(paths.clone(), backend);
    handle.submit_prompt(trimmed_q, full_prompt);
    let mut active_submission_id: Option<String> = None;
    let mut raw_prose = String::new();
    let mut turing_tape: Vec<TuringTapeEntry> = Vec::new();
    let deadline = started + effective_timeout;

    let loop_res: Result<()> = 'wait: loop {
        for ev in handle.drain_events() {
            match ev {
                InterrogatorEvent::Ready | InterrogatorEvent::ResetDone => {}
                InterrogatorEvent::UserSubmitted {
                    submission_id,
                    prompt,
                } => {
                    if active_submission_id.is_none() {
                        active_submission_id = Some(submission_id);
                        let seq = turing_tape.len() + 1;
                        turing_tape.push(TuringTapeEntry {
                            seq,
                            call_id: None,
                            kind: TuringTapeKind::Input,
                            summary: truncate_chars(prompt.trim(), 120),
                            detail: None,
                            status: "submitted".to_owned(),
                        });
                    }
                }
                InterrogatorEvent::ToolStarted {
                    call_id,
                    name,
                    title,
                } => {
                    if active_submission_id.is_some() {
                        let seq = turing_tape.len() + 1;
                        let summary = if title.is_empty() || title == name {
                            name
                        } else {
                            format!("{name} · {title}")
                        };
                        turing_tape.push(TuringTapeEntry {
                            seq,
                            call_id: Some(call_id),
                            kind: TuringTapeKind::Tool,
                            summary,
                            detail: None,
                            status: "running".to_owned(),
                        });
                    }
                }
                InterrogatorEvent::ToolProgress { call_id, preview } => {
                    if active_submission_id.is_some()
                        && let Some(row) = turing_tape
                            .iter_mut()
                            .rev()
                            .find(|r| r.call_id.as_deref() == Some(call_id.as_str()))
                    {
                        row.detail = Some(preview);
                    }
                }
                InterrogatorEvent::ToolFinished {
                    call_id,
                    name,
                    status,
                    preview,
                } => {
                    if active_submission_id.is_some() {
                        let blocked_by_redline = preview.contains("红线拦截")
                            || preview.to_ascii_lowercase().contains("redline");
                        let final_status = if blocked_by_redline {
                            "denied".to_owned()
                        } else {
                            status
                        };
                        if let Some(row) = turing_tape
                            .iter_mut()
                            .rev()
                            .find(|r| r.call_id.as_deref() == Some(call_id.as_str()))
                        {
                            row.status = final_status;
                            if blocked_by_redline {
                                row.kind = TuringTapeKind::Policy;
                            }
                            if !preview.is_empty() {
                                row.detail = Some(preview);
                            }
                        } else {
                            let seq = turing_tape.len() + 1;
                            turing_tape.push(TuringTapeEntry {
                                seq,
                                call_id: Some(call_id),
                                kind: if blocked_by_redline {
                                    TuringTapeKind::Policy
                                } else {
                                    TuringTapeKind::Tool
                                },
                                summary: name,
                                detail: (!preview.is_empty()).then_some(preview),
                                status: final_status,
                            });
                        }
                    }
                }
                InterrogatorEvent::TextDelta {
                    submission_id,
                    chunk,
                    is_final: _,
                } => {
                    let matches_active = match (&active_submission_id, submission_id.as_deref()) {
                        (Some(active), Some(sid)) => active == sid,
                        (Some(_), None) => true,
                        (None, _) => false,
                    };
                    if matches_active && !chunk.is_empty() {
                        raw_prose.push_str(&chunk);
                    }
                }
                InterrogatorEvent::TurnDone {
                    submission_id,
                    completed,
                    error,
                } => {
                    if active_submission_id.as_deref() == Some(submission_id.as_str()) {
                        if let Some(err) = error {
                            let seq = turing_tape.len() + 1;
                            turing_tape.push(TuringTapeEntry {
                                seq,
                                call_id: None,
                                kind: TuringTapeKind::Error,
                                summary: lang
                                    .t("审讯未能完成", "Interrogation did not complete")
                                    .to_owned(),
                                detail: Some(err.clone()),
                                status: "error".to_owned(),
                            });
                            break 'wait Err(anyhow::anyhow!("{err}"));
                        }
                        if !completed {
                            break 'wait Err(anyhow::anyhow!(
                                "{}",
                                lang.t(
                                    "Alan 审讯未正常完成。",
                                    "Alan interrogation did not complete."
                                )
                            ));
                        }
                        break 'wait Ok(());
                    }
                }
                InterrogatorEvent::Error { message } => {
                    let seq = turing_tape.len() + 1;
                    turing_tape.push(TuringTapeEntry {
                        seq,
                        call_id: None,
                        kind: TuringTapeKind::Error,
                        summary: lang.t("Alan 状态提示", "Alan status notice").to_owned(),
                        detail: Some(message.clone()),
                        status: "error".to_owned(),
                    });
                    break 'wait Err(anyhow::anyhow!("{message}"));
                }
            }
        }

        if Instant::now() >= deadline {
            handle.interrupt();
            break 'wait Err(anyhow::anyhow!(
                "{} ({}s)",
                lang.t("Alan 审讯超时", "Alan interrogation timed out"),
                effective_timeout.as_secs(),
            ));
        }
        std::thread::sleep(Duration::from_millis(15));
    };

    if let Err(err) = loop_res {
        handle.shutdown();
        return Err(err);
    }

    let (input_tokens, output_tokens) = handle.session_usage();
    handle.shutdown();

    let reports = store::load_or_compute_reports(paths).unwrap_or_default();
    let mut dossiers: HashMap<String, Option<Dossier>> = HashMap::new();
    for rep in &reports {
        let up = rep.ticker.to_ascii_uppercase();
        dossiers
            .entry(up.clone())
            .or_insert_with(|| store::load_dossier(paths, &up).ok().flatten());
    }
    if !default_ticker.is_empty() {
        let up = default_ticker.to_ascii_uppercase();
        dossiers
            .entry(up.clone())
            .or_insert_with(|| store::load_dossier(paths, &up).ok().flatten());
    }
    for cited in extract_bracket_tickers(&raw_prose) {
        dossiers
            .entry(cited.clone())
            .or_insert_with(|| store::load_dossier(paths, &cited).ok().flatten());
    }

    let (prose, evidence_tokens) =
        parse_acme_evidence_tokens(raw_prose.trim(), default_ticker, &reports, &dossiers);
    let evidence_cards = resolve_inline_evidence_cards(paths, &evidence_tokens);

    let seq = turing_tape.len() + 1;
    turing_tape.push(TuringTapeEntry {
        seq,
        call_id: None,
        kind: TuringTapeKind::Out,
        summary: match lang {
            UiLang::Zh => format!("回答完成 · 引用 Acme 证据 {} 项", evidence_tokens.len()),
            UiLang::En => format!(
                "Answer complete · {} Acme evidence citations",
                evidence_tokens.len()
            ),
        },
        detail: None,
        status: "done".to_owned(),
    });

    let now_ms = store::now_ms();
    let msg_idx = session.messages.len();
    session.messages.push(PersistedAlanMessage {
        id: format!("u-{now_ms}-{msg_idx}"),
        role: AlanMessageRole::User,
        text: trimmed_q.to_owned(),
        raw_text: trimmed_q.to_owned(),
        created_at_ms: now_ms,
    });
    session.messages.push(PersistedAlanMessage {
        id: format!("a-{now_ms}-{}", msg_idx + 1),
        role: AlanMessageRole::Assistant,
        text: prose.clone(),
        raw_text: raw_prose.trim().to_owned(),
        created_at_ms: now_ms.saturating_add(1),
    });
    session.updated_at_ms = now_ms.saturating_add(1);
    alan_session::save_alan_session(paths, &session)?;

    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(ScopedAlanReply {
        scope: norm_scope,
        scope_key,
        prose,
        turing_tape,
        evidence_tokens,
        evidence_cards,
        session_path,
        input_tokens,
        output_tokens,
        elapsed_ms,
    })
}

fn compose_scoped_prompt_with_history(
    paths: &WorkspacePaths,
    scope: &AlanScope,
    lang: UiLang,
    prior_messages: &[PersistedAlanMessage],
    question: &str,
) -> String {
    let base = scope.compose_interrogation_turn(paths, lang, question);
    let recent: Vec<&PersistedAlanMessage> = prior_messages
        .iter()
        .filter(|m| matches!(m.role, AlanMessageRole::User | AlanMessageRole::Assistant))
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if recent.is_empty() {
        return base;
    }

    let preamble = scope.context_preamble(paths, lang);
    let mut history_lines = Vec::with_capacity(recent.len() + 1);
    history_lines.push(
        lang.t(
            "[历史会话上下文（最近轮次摘要）]",
            "[Prior Session Context (recent turns)]",
        )
        .to_owned(),
    );
    for msg in recent {
        let role_label = match msg.role {
            AlanMessageRole::User => lang.t("人类", "Human"),
            AlanMessageRole::Assistant => "Alan",
            AlanMessageRole::SystemNote => "System",
        };
        history_lines.push(format!(
            "{role_label}: {}",
            truncate_chars(msg.text.trim(), 500)
        ));
    }

    format!(
        "{preamble}\n\n{}\n\n{}",
        history_lines.join("\n"),
        question.trim()
    )
}

fn extract_bracket_tickers(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find('[') {
        let after = &rest[start + 1..];
        let Some(end) = after.find(']') else {
            break;
        };
        if let Some((_, sym)) = parse_bracket_token(after[..end].trim(), "") {
            out.push(sym);
        }
        rest = &after[end + 1..];
    }
    out
}

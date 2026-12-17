use crate::stores::types::{AgentMessageRole, AgentUiMessage, InlineEvidenceCard};
use m3_core::alan_interrogator::{
    InterrogatorEvent, TuringTapeEntry, TuringTapeKind, parse_acme_evidence_tokens,
    resolve_inline_evidence_cards,
};
use m3_core::i18n::UiLang;
use m3_core::model::{Dossier, MungerReport};
use m3_core::store::{self, WorkspacePaths};
use std::collections::HashMap;

impl super::AppStore {
    pub(super) fn flush_pending_agent_stream(self) {
        let mut pending = self.agent_streaming_text.get_untracked();
        if !pending.is_empty() {
            self.agent_streaming_text.set(String::new());
        }
        if pending.trim().is_empty() {
            return;
        }
        let mut seq = self.agent_seq.get();
        let paths = self.paths.get_untracked();
        let reports = self.reports.get_untracked();
        let selected_ticker = self.selected_ticker.get_untracked();
        let focus_ticker = self
            .agent_session_ticker
            .get_untracked()
            .or_else(|| match self.alan_scope.get_untracked().normalized() {
                crate::stores::types::AlanScope::Company(t) => Some(t),
                _ => None,
            })
            .unwrap_or_else(|| selected_ticker.clone());
        let mut dossiers = HashMap::new();
        if !focus_ticker.is_empty() {
            if focus_ticker == selected_ticker {
                dossiers.insert(focus_ticker.clone(), self.selected_dossier.get_untracked());
            } else if let Ok(d) = store::load_dossier(&paths, &focus_ticker) {
                dossiers.insert(focus_ticker.clone(), d);
            }
        }
        self.agent_messages.update(|msgs| {
            let start = msgs.len();
            flush_streaming_buffer(
                &mut pending,
                msgs,
                &mut seq,
                &focus_ticker,
                &reports,
                &dossiers,
            );
            enrich_cross_ticker_tokens(
                &mut msgs[start..],
                &focus_ticker,
                &paths,
                &reports,
                &mut dossiers,
            );
        });
        self.agent_seq.replace(seq);
    }
}

/// Returns `true` when every event in the batch is a non-final `TextDelta`.
pub(crate) fn is_pure_streaming_delta_batch(events: &[InterrogatorEvent]) -> bool {
    events.iter().all(|e| {
        matches!(
            e,
            InterrogatorEvent::TextDelta {
                is_final: false,
                ..
            }
        )
    })
}

/// Appends all `TextDelta` chunks in `events` to `buf`.
pub(crate) fn append_text_deltas(buf: &mut String, events: &[InterrogatorEvent]) {
    for ev in events {
        if let InterrogatorEvent::TextDelta { chunk, .. } = ev {
            buf.push_str(chunk);
        }
    }
}

/// Re-parses finalized assistant messages when cross-ticker evidence tokens are referenced.
pub(crate) fn enrich_cross_ticker_tokens(
    messages: &mut [AgentUiMessage],
    focus_ticker: &str,
    paths: &WorkspacePaths,
    reports: &[MungerReport],
    dossier_map: &mut HashMap<String, Option<Dossier>>,
) {
    for msg in messages
        .iter_mut()
        .filter(|m| m.role == AgentMessageRole::Assistant && !m.streaming)
    {
        if !msg
            .tokens
            .iter()
            .any(|t| !dossier_map.contains_key(&t.ticker))
        {
            continue;
        }
        for tok in &msg.tokens {
            if !dossier_map.contains_key(&tok.ticker)
                && let Ok(d) = store::load_dossier(paths, &tok.ticker)
            {
                dossier_map.insert(tok.ticker.clone(), d);
            }
        }
        let (cleaned, tokens) =
            parse_acme_evidence_tokens(&msg.raw_text, focus_ticker, reports, dossier_map);
        msg.text = cleaned;
        msg.tokens = tokens;
    }
}

/// Refreshes inline evidence cards for assistant messages with evidence tokens.
pub(crate) fn refresh_evidence_cards_map(
    cards_map: &mut HashMap<String, Vec<InlineEvidenceCard>>,
    messages: &[AgentUiMessage],
    paths: &WorkspacePaths,
    turn_finished: bool,
) -> bool {
    let mut cards_changed = false;
    for msg in messages {
        if msg.role == AgentMessageRole::Assistant
            && !msg.tokens.is_empty()
            && (!cards_map.contains_key(&msg.id) || msg.streaming || turn_finished)
        {
            let resolved = resolve_inline_evidence_cards(paths, &msg.tokens);
            if cards_map.get(&msg.id) != Some(&resolved) {
                cards_map.insert(msg.id.clone(), resolved);
                cards_changed = true;
            }
        }
    }
    cards_changed
}

/// Commits accumulated streaming text into `messages` as a finalized Assistant message.
#[allow(clippy::too_many_arguments)]
pub(crate) fn flush_streaming_buffer(
    streaming_buf: &mut String,
    messages: &mut Vec<AgentUiMessage>,
    seq_counter: &mut usize,
    focus_ticker: &str,
    reports: &[MungerReport],
    dossiers: &HashMap<String, Option<Dossier>>,
) -> bool {
    if streaming_buf.is_empty() {
        return false;
    }
    let raw = std::mem::take(streaming_buf);
    if raw.trim().is_empty() {
        return false;
    }
    let (cleaned, tokens) = parse_acme_evidence_tokens(&raw, focus_ticker, reports, dossiers);
    let id = *seq_counter;
    *seq_counter += 1;
    messages.push(AgentUiMessage {
        id: format!("assistant-{id}"),
        role: AgentMessageRole::Assistant,
        raw_text: raw,
        text: cleaned,
        tokens,
        streaming: false,
    });
    true
}

/// Applies an [`InterrogatorEvent`] using a dedicated `streaming_buf` so mid-turn
/// `TextDelta` chunks update O(1) without mutating `messages` until the turn finishes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_interrogator_event_buffered(
    streaming: &mut bool,
    status_hint: &mut Option<String>,
    streaming_buf: &mut String,
    messages: &mut Vec<AgentUiMessage>,
    tape: &mut Vec<TuringTapeEntry>,
    seq_counter: &mut usize,
    ev: &InterrogatorEvent,
    focus_ticker: &str,
    reports: &[MungerReport],
    dossiers: &HashMap<String, Option<Dossier>>,
    lang: UiLang,
) -> bool {
    match ev {
        InterrogatorEvent::TextDelta {
            chunk, is_final, ..
        } => {
            *status_hint = None;
            streaming_buf.push_str(chunk);
            if *is_final {
                flush_streaming_buffer(
                    streaming_buf,
                    messages,
                    seq_counter,
                    focus_ticker,
                    reports,
                    dossiers,
                );
            }
            false
        }
        InterrogatorEvent::TurnDone { .. } => {
            flush_streaming_buffer(
                streaming_buf,
                messages,
                seq_counter,
                focus_ticker,
                reports,
                dossiers,
            );
            apply_interrogator_event(
                streaming,
                status_hint,
                messages,
                tape,
                seq_counter,
                ev,
                focus_ticker,
                reports,
                dossiers,
                lang,
            )
        }
        InterrogatorEvent::ResetDone => {
            streaming_buf.clear();
            apply_interrogator_event(
                streaming,
                status_hint,
                messages,
                tape,
                seq_counter,
                ev,
                focus_ticker,
                reports,
                dossiers,
                lang,
            )
        }
        InterrogatorEvent::Error { .. } => {
            flush_streaming_buffer(
                streaming_buf,
                messages,
                seq_counter,
                focus_ticker,
                reports,
                dossiers,
            );
            apply_interrogator_event(
                streaming,
                status_hint,
                messages,
                tape,
                seq_counter,
                ev,
                focus_ticker,
                reports,
                dossiers,
                lang,
            )
        }
        _ => apply_interrogator_event(
            streaming,
            status_hint,
            messages,
            tape,
            seq_counter,
            ev,
            focus_ticker,
            reports,
            dossiers,
            lang,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_interrogator_event(
    streaming: &mut bool,
    status_hint: &mut Option<String>,
    messages: &mut Vec<AgentUiMessage>,
    tape: &mut Vec<TuringTapeEntry>,
    seq_counter: &mut usize,
    ev: &InterrogatorEvent,
    focus_ticker: &str,
    reports: &[MungerReport],
    dossiers: &HashMap<String, Option<Dossier>>,
    lang: UiLang,
) -> bool {
    match ev {
        InterrogatorEvent::Ready | InterrogatorEvent::UserSubmitted { .. } => {
            if status_hint
                .as_deref()
                .is_some_and(|h| h.contains("正在连接") || h.contains("Connecting"))
            {
                *status_hint = None;
            }
            false
        }
        InterrogatorEvent::ToolStarted {
            call_id,
            name,
            title,
        } => {
            *status_hint = Some(match lang {
                UiLang::Zh => format!("正在执行 {name}…"),
                UiLang::En => format!("Running {name}…"),
            });
            let seq = tape.len() + 1;
            tape.push(TuringTapeEntry {
                seq,
                call_id: Some(call_id.clone()),
                kind: TuringTapeKind::Tool,
                summary: if title.is_empty() || title == name {
                    format!("{name} {focus_ticker}")
                } else {
                    format!("{name} · {title}")
                },
                detail: None,
                status: "running".to_owned(),
            });
            false
        }
        InterrogatorEvent::ToolProgress { call_id, preview } => {
            if let Some(row) = tape
                .iter_mut()
                .rev()
                .find(|r| r.call_id.as_deref() == Some(call_id.as_str()))
            {
                row.detail = Some(preview.clone());
            }
            false
        }
        InterrogatorEvent::ToolFinished {
            call_id,
            name,
            status,
            preview,
        } => {
            let blocked_by_redline =
                preview.contains("红线拦截") || preview.to_ascii_lowercase().contains("redline");
            if let Some(row) = tape
                .iter_mut()
                .rev()
                .find(|r| r.call_id.as_deref() == Some(call_id.as_str()))
            {
                row.status = if blocked_by_redline {
                    "denied".to_owned()
                } else {
                    status.clone()
                };
                if blocked_by_redline {
                    row.kind = TuringTapeKind::Policy;
                }
                if !preview.is_empty() {
                    row.detail = Some(preview.clone());
                }
            } else {
                let seq = tape.len() + 1;
                tape.push(TuringTapeEntry {
                    seq,
                    call_id: Some(call_id.clone()),
                    kind: if blocked_by_redline {
                        TuringTapeKind::Policy
                    } else {
                        TuringTapeKind::Tool
                    },
                    summary: format!("{name} {focus_ticker}"),
                    detail: (!preview.is_empty()).then(|| preview.clone()),
                    status: if blocked_by_redline {
                        "denied".to_owned()
                    } else {
                        status.clone()
                    },
                });
            }
            name == "m3_update_draft" && status == "completed" && !blocked_by_redline
        }
        InterrogatorEvent::TextDelta {
            chunk, is_final, ..
        } => {
            *status_hint = None;
            if let Some(last) = messages
                .iter_mut()
                .rev()
                .find(|m| m.role == AgentMessageRole::Assistant && m.streaming)
            {
                last.raw_text.push_str(chunk);
                let (cleaned, tokens) =
                    parse_acme_evidence_tokens(&last.raw_text, focus_ticker, reports, dossiers);
                last.text = cleaned;
                last.tokens = tokens;
                if *is_final {
                    last.streaming = false;
                }
            } else {
                let id = *seq_counter;
                *seq_counter += 1;
                let (cleaned, tokens) =
                    parse_acme_evidence_tokens(chunk, focus_ticker, reports, dossiers);
                messages.push(AgentUiMessage {
                    id: format!("assistant-{id}"),
                    role: AgentMessageRole::Assistant,
                    raw_text: chunk.clone(),
                    text: cleaned,
                    tokens,
                    streaming: !is_final,
                });
            }
            false
        }
        InterrogatorEvent::TurnDone { error, .. } => {
            *streaming = false;
            *status_hint = None;
            let mut token_count = 0usize;
            if let Some(last) = messages
                .iter_mut()
                .rev()
                .find(|m| m.role == AgentMessageRole::Assistant)
            {
                last.streaming = false;
                token_count = last.tokens.len();
            }
            if let Some(err) = error {
                if messages
                    .last()
                    .is_some_and(|m| m.role == AgentMessageRole::Assistant && m.text.is_empty())
                {
                    messages.pop();
                }
                let seq = tape.len() + 1;
                tape.push(TuringTapeEntry {
                    seq,
                    call_id: None,
                    kind: TuringTapeKind::Error,
                    summary: lang
                        .t("审讯未能完成", "Interrogation did not complete")
                        .to_owned(),
                    detail: Some(err.clone()),
                    status: "error".to_owned(),
                });
                let id = *seq_counter;
                *seq_counter += 1;
                messages.push(AgentUiMessage {
                    id: format!("note-{id}"),
                    role: AgentMessageRole::SystemNote,
                    raw_text: err.clone(),
                    text: err.clone(),
                    tokens: Vec::new(),
                    streaming: false,
                });
                false
            } else {
                if messages
                    .last()
                    .is_some_and(|m| m.role == AgentMessageRole::Assistant && m.text.is_empty())
                {
                    messages.pop();
                }
                let seq = tape.len() + 1;
                tape.push(TuringTapeEntry {
                    seq,
                    call_id: None,
                    kind: TuringTapeKind::Out,
                    summary: match lang {
                        UiLang::Zh => format!("回答完成 · 引用 Acme 证据 {token_count} 项"),
                        UiLang::En => {
                            format!("Answer complete · {token_count} Acme evidence citations")
                        }
                    },
                    detail: None,
                    status: "done".to_owned(),
                });
                true
            }
        }
        InterrogatorEvent::ResetDone => {
            *streaming = false;
            *status_hint = None;
            messages.clear();
            tape.clear();
            false
        }
        InterrogatorEvent::Error { message } => {
            *streaming = false;
            *status_hint = None;
            if messages
                .last()
                .is_some_and(|m| m.role == AgentMessageRole::Assistant && m.text.is_empty())
            {
                messages.pop();
            }
            let seq = tape.len() + 1;
            tape.push(TuringTapeEntry {
                seq,
                call_id: None,
                kind: TuringTapeKind::Error,
                summary: lang.t("Alan 状态提示", "Alan status notice").to_owned(),
                detail: Some(message.clone()),
                status: "error".to_owned(),
            });
            let id = *seq_counter;
            *seq_counter += 1;
            messages.push(AgentUiMessage {
                id: format!("err-{id}"),
                role: AgentMessageRole::SystemNote,
                raw_text: message.clone(),
                text: message.clone(),
                tokens: Vec::new(),
                streaming: false,
            });
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffered_text_deltas_keep_messages_untouched_until_turn_done() {
        let mut streaming = true;
        let mut status_hint = Some("正在连接…".to_owned());
        let mut streaming_buf = String::new();
        let mut messages = vec![AgentUiMessage {
            id: "u1".into(),
            role: AgentMessageRole::User,
            raw_text: "Analyze AAPL".into(),
            text: "Analyze AAPL".into(),
            tokens: Vec::new(),
            streaming: false,
        }];
        let mut tape = Vec::new();
        let mut seq = 1usize;
        let reports = Vec::new();
        let dossiers = HashMap::new();

        let delta1 = InterrogatorEvent::TextDelta {
            submission_id: Some("s1".into()),
            chunk: "已核对 ".into(),
            is_final: false,
        };
        let delta2 = InterrogatorEvent::TextDelta {
            submission_id: Some("s1".into()),
            chunk: "[report:AAPL]。".into(),
            is_final: false,
        };
        assert!(is_pure_streaming_delta_batch(&[
            delta1.clone(),
            delta2.clone()
        ]));

        apply_interrogator_event_buffered(
            &mut streaming,
            &mut status_hint,
            &mut streaming_buf,
            &mut messages,
            &mut tape,
            &mut seq,
            &delta1,
            "AAPL",
            &reports,
            &dossiers,
            UiLang::Zh,
        );
        apply_interrogator_event_buffered(
            &mut streaming,
            &mut status_hint,
            &mut streaming_buf,
            &mut messages,
            &mut tape,
            &mut seq,
            &delta2,
            "AAPL",
            &reports,
            &dossiers,
            UiLang::Zh,
        );

        // History vector MUST NOT have been mutated during streaming.
        assert_eq!(messages.len(), 1);
        assert_eq!(streaming_buf, "已核对 [report:AAPL]。");
        assert!(streaming);
        assert!(status_hint.is_none());

        let done = InterrogatorEvent::TurnDone {
            submission_id: "s1".into(),
            completed: true,
            error: None,
        };
        assert!(!is_pure_streaming_delta_batch(&[delta1, done.clone()]));

        let reload = apply_interrogator_event_buffered(
            &mut streaming,
            &mut status_hint,
            &mut streaming_buf,
            &mut messages,
            &mut tape,
            &mut seq,
            &done,
            "AAPL",
            &reports,
            &dossiers,
            UiLang::Zh,
        );
        assert!(reload);
        assert!(!streaming);
        assert!(streaming_buf.is_empty());
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].role, AgentMessageRole::Assistant);
        assert!(!messages[1].streaming);
        assert_eq!(messages[1].tokens.len(), 1);
        assert_eq!(messages[1].tokens[0].id, "report:AAPL");
    }
}

use super::parse_usize_flag;
use anyhow::{Context, Result, ensure};
use m3_core::{
    UiLang, alan_connection,
    alan_interrogator::{self, AlanScope},
    alan_session, app_config,
    app_control::{self, AppControlRequest},
    industry, research,
    store::{self, WorkspacePaths},
};
use serde_json::json;
use std::{path::Path, time::Duration};

pub(crate) const MAX_ALAN_TIMEOUT_SECS: usize = 600;
pub(crate) const DEFAULT_ALAN_TIMEOUT_SECS: u64 = 120;
pub(crate) const MAX_APP_TIMEOUT_SECS: usize = 120;

pub(crate) fn parse_alan_scope(raw: &str) -> Result<AlanScope> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty(),
        "scope cannot be empty; expected company:TICKER | industry:SLUG | briefing:latest | portfolio"
    );
    if trimmed.eq_ignore_ascii_case("portfolio") {
        return Ok(AlanScope::Portfolio);
    }
    if trimmed.eq_ignore_ascii_case("briefing") {
        return Ok(AlanScope::Briefing("latest".to_owned()));
    }
    let Some((prefix, rest)) = trimmed.split_once(':') else {
        anyhow::bail!(
            "invalid scope `{trimmed}`; expected company:TICKER | industry:SLUG | briefing:latest | portfolio"
        );
    };
    let val = rest.trim();
    match prefix.trim().to_ascii_lowercase().as_str() {
        "company" => {
            ensure!(
                !val.is_empty(),
                "company scope requires a non-empty ticker (e.g. company:COST)"
            );
            Ok(AlanScope::Company(val.to_ascii_uppercase()))
        }
        "industry" => {
            ensure!(
                !val.is_empty(),
                "industry scope requires a non-empty slug (e.g. industry:retail)"
            );
            Ok(AlanScope::Industry(val.to_owned()))
        }
        "briefing" => {
            let id = if val.is_empty() { "latest" } else { val };
            Ok(AlanScope::Briefing(id.to_owned()))
        }
        _ => anyhow::bail!(
            "invalid scope `{trimmed}`; expected company:TICKER | industry:SLUG | briefing:latest | portfolio"
        ),
    }
}

pub(crate) fn format_alan_scope_token(scope: &AlanScope) -> String {
    match scope.normalized() {
        AlanScope::Company(t) => format!("company:{t}"),
        AlanScope::Industry(s) => format!("industry:{s}"),
        AlanScope::Briefing(id) => format!("briefing:{id}"),
        AlanScope::Portfolio => "portfolio".to_owned(),
    }
}

pub(crate) fn parse_ui_lang(raw: &str) -> Result<UiLang> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "zh" | "zh-cn" | "cn" => Ok(UiLang::Zh),
        "en" | "en-us" => Ok(UiLang::En),
        _ => anyhow::bail!("invalid language `{raw}`; expected `zh` or `en`"),
    }
}

pub(super) fn cmd_alan_standalone(args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "status" => {
            if let Some(unexpected) = rest.first() {
                anyhow::bail!("unknown alan status argument: {unexpected}");
            }
            execute_alan_status()
        }
        "test" => cmd_alan_test(rest),
        _ => anyhow::bail!(
            "usage: m3 alan <status|test [--profile ID]|ask --scope SCOPE \"QUESTION\" [--lang zh|en] [--timeout SECS]|session <show|clear> --scope SCOPE>"
        ),
    }
}

pub(super) fn cmd_alan(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "status" | "test" => cmd_alan_standalone(args),
        "ask" => cmd_alan_ask(paths, rest),
        "session" => cmd_alan_session(paths, rest),
        _ => anyhow::bail!(
            "usage: m3 alan <status|test [--profile ID]|ask --scope SCOPE \"QUESTION\" [--lang zh|en] [--timeout SECS]|session <show|clear> --scope SCOPE>"
        ),
    }
}

fn cmd_alan_test(args: &[String]) -> Result<serde_json::Value> {
    let mut profile_id: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--profile" => {
                i += 1;
                let raw = args.get(i).context("--profile requires profile ID")?.trim();
                ensure!(!raw.is_empty(), "--profile cannot be empty");
                profile_id = Some(raw.to_owned());
            }
            other => anyhow::bail!("unknown alan test flag: {other}"),
        }
        i += 1;
    }
    execute_alan_test(profile_id.as_deref())
}

fn cmd_alan_ask(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut scope: Option<AlanScope> = None;
    let mut question: Option<String> = None;
    let mut lang: Option<UiLang> = None;
    let mut timeout_secs: u64 = DEFAULT_ALAN_TIMEOUT_SECS;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scope" => {
                i += 1;
                let raw = args.get(i).context("--scope requires scope value")?;
                scope = Some(parse_alan_scope(raw)?);
            }
            "--lang" => {
                i += 1;
                let raw = args.get(i).context("--lang requires `zh` or `en`")?;
                lang = Some(parse_ui_lang(raw)?);
            }
            "--timeout" => {
                timeout_secs =
                    parse_usize_flag(args, &mut i, "--timeout", 1, MAX_ALAN_TIMEOUT_SECS)? as u64;
            }
            other if other.starts_with('-') => {
                anyhow::bail!("unknown alan ask flag: {other}");
            }
            text => {
                ensure!(
                    question.is_none(),
                    "unexpected extra argument `{text}`; quote multi-word questions"
                );
                let trimmed = text.trim();
                ensure!(!trimmed.is_empty(), "question cannot be empty");
                question = Some(trimmed.to_owned());
            }
        }
        i += 1;
    }

    let scope = scope.context(
        "usage: m3 alan ask --scope <company:TICKER|industry:SLUG|briefing:latest|portfolio> \"<QUESTION>\" [--lang zh|en] [--timeout SECS]",
    )?;
    let question = question.context(
        "usage: m3 alan ask --scope <company:TICKER|industry:SLUG|briefing:latest|portfolio> \"<QUESTION>\" [--lang zh|en] [--timeout SECS]",
    )?;
    let resolved_lang = lang.unwrap_or_else(app_config::read_ui_language);
    execute_alan_ask(paths, &scope, resolved_lang, &question, timeout_secs)
}

fn cmd_alan_session(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let (sub, rest) = match args.first().map(String::as_str) {
        Some(first) if !first.starts_with('-') => (first, &args[1..]),
        _ => ("show", args),
    };
    let mut scope: Option<AlanScope> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--scope" => {
                i += 1;
                let raw = rest.get(i).context("--scope requires scope value")?;
                scope = Some(parse_alan_scope(raw)?);
            }
            other => anyhow::bail!("unknown alan session flag: {other}"),
        }
        i += 1;
    }
    let scope = scope.context("usage: m3 alan session <show|clear> --scope <SCOPE>")?;
    match sub {
        "show" => execute_alan_session_show(paths, &scope),
        "clear" => execute_alan_session_clear(paths, &scope),
        _ => anyhow::bail!("usage: m3 alan session <show|clear> --scope <SCOPE>"),
    }
}

pub(crate) fn execute_alan_status() -> Result<serde_json::Value> {
    let status = alan_connection::list_alan_connection_status()?;
    Ok(alan_status_payload(&status))
}

pub(crate) fn alan_status_payload(
    status: &alan_connection::AlanConnectionStatus,
) -> serde_json::Value {
    let active = status.active_profile().cloned();
    json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "default_profile": status.default_profile,
            "active_profile": active,
            "profiles": status.profiles,
        }
    })
}

pub(crate) fn execute_alan_test(profile_id: Option<&str>) -> Result<serde_json::Value> {
    let result = alan_connection::test_alan_connection(profile_id)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": result,
    }))
}

pub(crate) fn execute_alan_ask(
    paths: &WorkspacePaths,
    scope: &AlanScope,
    lang: UiLang,
    question: &str,
    timeout_secs: u64,
) -> Result<serde_json::Value> {
    let reply = alan_interrogator::ask_scoped_blocking(
        paths,
        scope,
        lang,
        question,
        Duration::from_secs(timeout_secs),
    )?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": reply,
    }))
}

pub(crate) fn execute_alan_session_show(
    paths: &WorkspacePaths,
    scope: &AlanScope,
) -> Result<serde_json::Value> {
    let norm = scope.normalized();
    let path = alan_session::alan_session_path(paths, &norm);
    let session = alan_session::load_alan_session(paths, &norm);
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "session_path": path.display().to_string(),
            "exists": path.exists(),
            "message_count": session.messages.len(),
            "session": session,
        }
    }))
}

pub(crate) fn execute_alan_session_clear(
    paths: &WorkspacePaths,
    scope: &AlanScope,
) -> Result<serde_json::Value> {
    let norm = scope.normalized();
    let path = alan_session::alan_session_path(paths, &norm);
    let cleared = alan_session::clear_alan_session(paths, &norm)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "scope": norm,
            "scope_key": norm.scope_key(),
            "session_path": path.display().to_string(),
            "cleared": cleared,
        }
    }))
}

pub(crate) fn parse_workspace_tab(raw: &str) -> Result<String> {
    let normalized = raw.trim().to_ascii_lowercase();
    ensure!(
        matches!(
            normalized.as_str(),
            "inbox" | "universe" | "industry" | "baskets" | "journal" | "settings"
        ),
        "invalid tab `{raw}`; expected inbox|universe|industry|baskets|journal|settings"
    );
    Ok(normalized)
}

pub(crate) fn parse_alan_stage_mode(raw: &str) -> Result<String> {
    let normalized = raw.trim().to_ascii_lowercase();
    ensure!(
        matches!(normalized.as_str(), "closed" | "split" | "immersive"),
        "invalid mode `{raw}`; expected closed|split|immersive"
    );
    Ok(normalized)
}

pub(crate) fn parse_alan_canvas_tab(raw: &str) -> Result<String> {
    let normalized = raw.trim().to_ascii_lowercase();
    ensure!(
        matches!(normalized.as_str(), "interrogate" | "feynman"),
        "invalid Alan tab `{raw}`; expected interrogate|feynman"
    );
    Ok(normalized)
}

fn parse_bool_token(raw: &str, flag: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => anyhow::bail!("invalid {flag} boolean `{raw}`; expected true|false"),
    }
}

pub(super) fn cmd_app(args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("state");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "ping" => {
            let timeout_secs = parse_app_timeout_only(rest, "ping")?;
            execute_app_control(&AppControlRequest::Ping, timeout_secs)
        }
        "state" => {
            let timeout_secs = parse_app_timeout_only(rest, "state")?;
            execute_app_control(&AppControlRequest::GetState, timeout_secs)
        }
        "navigate" => cmd_app_navigate(rest),
        "alan" => cmd_app_alan(rest),
        "action" => cmd_app_action(rest),
        "screenshot" => cmd_app_screenshot(rest),
        "snapshot" => cmd_app_snapshot(rest),
        "query" => cmd_app_query(rest),
        "act" => cmd_app_act(rest),
        _ => anyhow::bail!(
            "usage: m3 app <ping|state|navigate|alan|action|screenshot|snapshot|query|act> [OPTIONS]"
        ),
    }
}

fn cmd_app_snapshot(args: &[String]) -> Result<serde_json::Value> {
    let timeout_secs = parse_app_timeout_only(args, "snapshot")?;
    execute_app_nsh_agent("snapshot", json!({}), timeout_secs)
}

fn cmd_app_query(args: &[String]) -> Result<serde_json::Value> {
    let mut within: Option<String> = None;
    let mut text: Option<String> = None;
    let mut role: Option<String> = None;
    let mut section: Option<String> = None;
    let mut timeout_secs = app_control::DEFAULT_APP_CONTROL_TIMEOUT.as_secs();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--within" => {
                i += 1;
                within = Some(args.get(i).context("--within requires value")?.clone());
            }
            "--text" => {
                i += 1;
                text = Some(args.get(i).context("--text requires value")?.clone());
            }
            "--role" => {
                i += 1;
                role = Some(args.get(i).context("--role requires value")?.clone());
            }
            "--section" => {
                i += 1;
                section = Some(args.get(i).context("--section requires value")?.clone());
            }
            "--timeout" => {
                timeout_secs =
                    parse_usize_flag(args, &mut i, "--timeout", 1, MAX_APP_TIMEOUT_SECS)? as u64;
            }
            other => anyhow::bail!("unknown app query flag: {other}"),
        }
        i += 1;
    }
    let mut params = serde_json::Map::new();
    if let Some(w) = within {
        params.insert("within".into(), json!(w));
    }
    if let Some(t) = text {
        params.insert("text".into(), json!(t));
    }
    if let Some(r) = role {
        params.insert("role".into(), json!(r));
    }
    if let Some(s) = section {
        params.insert("section".into(), json!(s));
    }
    execute_app_nsh_agent("query", serde_json::Value::Object(params), timeout_secs)
}

fn cmd_app_act(args: &[String]) -> Result<serde_json::Value> {
    let mut target_ref: Option<String> = None;
    let mut action: Option<String> = None;
    let mut step_args: Option<Vec<serde_json::Value>> = None;
    let mut confirm_token: Option<String> = None;
    let mut timeout_secs = app_control::DEFAULT_APP_CONTROL_TIMEOUT.as_secs();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ref" | "--id" => {
                i += 1;
                target_ref = Some(
                    args.get(i)
                        .context("--ref requires control id or label")?
                        .clone(),
                );
            }
            "--action" => {
                i += 1;
                action = Some(
                    args.get(i)
                        .context("--action requires action name")?
                        .clone(),
                );
            }
            "--args" => {
                i += 1;
                let raw = args.get(i).context("--args requires JSON array")?;
                let parsed: serde_json::Value = serde_json::from_str(raw)
                    .with_context(|| format!("invalid --args JSON: {raw}"))?;
                let arr = match parsed {
                    serde_json::Value::Array(items) => items,
                    other => vec![other],
                };
                step_args = Some(arr);
            }
            "--arg" => {
                i += 1;
                let val = args.get(i).context("--arg requires value")?.clone();
                step_args.get_or_insert_with(Vec::new).push(json!(val));
            }
            "--confirm-token" => {
                i += 1;
                confirm_token = Some(
                    args.get(i)
                        .context("--confirm-token requires token")?
                        .clone(),
                );
            }
            "--timeout" => {
                timeout_secs =
                    parse_usize_flag(args, &mut i, "--timeout", 1, MAX_APP_TIMEOUT_SECS)? as u64;
            }
            other => anyhow::bail!("unknown app act flag: {other}"),
        }
        i += 1;
    }
    let ref_val = target_ref.context(
        "usage: m3 app act --ref <ID_OR_LABEL> --action <ACTION> [--args '<JSON_ARRAY>' | --arg <VAL>...] [--confirm-token <TOK>]",
    )?;
    let action_name = action.context(
        "usage: m3 app act --ref <ID_OR_LABEL> --action <ACTION> [--args '<JSON_ARRAY>' | --arg <VAL>...] [--confirm-token <TOK>]",
    )?;
    let mut step = serde_json::Map::new();
    step.insert("ref".into(), json!(ref_val));
    step.insert("action".into(), json!(action_name));
    if let Some(a) = step_args {
        step.insert("args".into(), serde_json::Value::Array(a));
    }
    if let Some(tok) = confirm_token {
        step.insert("confirmToken".into(), json!(tok));
    }
    execute_app_nsh_agent(
        "act",
        json!({ "steps": [serde_json::Value::Object(step)] }),
        timeout_secs,
    )
}

fn execute_app_nsh_agent(
    method: &str,
    params: serde_json::Value,
    timeout_secs: u64,
) -> Result<serde_json::Value> {
    execute_app_nsh_agent_opt(None, method, params, timeout_secs)
}

pub(crate) fn execute_app_nsh_agent_opt(
    socket_override: Option<&Path>,
    method: &str,
    params: serde_json::Value,
    timeout_secs: u64,
) -> Result<serde_json::Value> {
    let default_sock;
    let sock = match socket_override {
        Some(path) => path,
        None => {
            default_sock = app_control::control_socket_path()?;
            default_sock.as_path()
        }
    };
    execute_app_nsh_agent_at(sock, method, params, timeout_secs)
}

pub(crate) fn execute_app_nsh_agent_at(
    socket_path: &Path,
    method: &str,
    params: serde_json::Value,
    timeout_secs: u64,
) -> Result<serde_json::Value> {
    let resp = app_control::send_nsh_agent_request_at(
        socket_path,
        method,
        params,
        Duration::from_secs(timeout_secs),
    )?;
    let failed = resp.get("ok").and_then(serde_json::Value::as_bool) == Some(false)
        || resp.get("error").is_some_and(|v| !v.is_null());
    if failed {
        let msg = resp
            .get("error")
            .and_then(|err| {
                err.get("message")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| err.as_str().map(str::to_owned))
                    .or_else(|| Some(err.to_string()))
            })
            .unwrap_or_else(|| resp.to_string());
        anyhow::bail!("nsh-agent {method} failed: {msg}");
    }
    let data = resp.get("result").cloned().unwrap_or(resp);
    if method == "act"
        && let Some(first_failed) = data
            .get("results")
            .and_then(serde_json::Value::as_array)
            .and_then(|steps| {
                steps
                    .iter()
                    .find(|s| s.get("ok").and_then(serde_json::Value::as_bool) == Some(false))
            })
    {
        let err_code = first_failed
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("ACTION_FAILED");
        let err_msg = first_failed
            .get("message")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("nsh-agent act step failed: {err_code}"));
        return Ok(json!({
            "schema_version": 1,
            "ok": false,
            "error_code": err_code,
            "error": err_msg,
            "data": data,
        }));
    }
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": data,
    }))
}

pub(super) fn cmd_memo(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "read" => {
            let ticker = args.get(1).context("usage: m3 memo read <TICKER>")?;
            ensure!(args.len() == 2, "usage: m3 memo read <TICKER>");
            execute_memo_read(paths, ticker)
        }
        _ => anyhow::bail!("usage: m3 memo read <TICKER>"),
    }
}

pub(crate) fn cmd_watchlist(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "remove" => {
            let ticker = args.get(1).context("usage: m3 watchlist remove <TICKER>")?;
            ensure!(args.len() == 2, "usage: m3 watchlist remove <TICKER>");
            let lake_db = if paths.lake_db_path().exists() {
                Some(m3_core::lake::LakeDb::open(paths).context(
                    "failed to open m3.duckdb before removing from watchlist; watchlist.json was not modified",
                )?)
            } else {
                None
            };
            let removed = store::remove_company_from_watchlist(paths, ticker)?;
            if let Some(db) = lake_db {
                db.refresh_watchlist_flags(paths)?;
            }
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": {
                    "ticker": ticker.trim().to_ascii_uppercase(),
                    "removed": removed,
                }
            }))
        }
        _ => anyhow::bail!("usage: m3 watchlist remove <TICKER>"),
    }
}

pub(super) fn cmd_feynman(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    ensure!(
        sub == "round",
        "usage: m3 feynman round [<TICKER> | --scope company:TICKER|industry:SLUG] --round <1|2|3> --answer <TEXT> [--lang zh|en] [--metric <TEXT>...]"
    );
    let rest = &args[1..];
    let mut scope: Option<m3_core::feynman::FeynmanScope> = None;
    let mut round_num: Option<u8> = None;
    let mut answer: Option<String> = None;
    let mut lang: Option<UiLang> = None;
    let mut metrics: Vec<String> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--scope" => {
                i += 1;
                let raw = rest.get(i).context("--scope requires value")?;
                let parsed = parse_alan_scope(raw)?;
                scope = Some(match parsed {
                    AlanScope::Company(ticker) => {
                        m3_core::feynman::FeynmanScope::Company { ticker }
                    }
                    AlanScope::Industry(slug) => m3_core::feynman::FeynmanScope::Industry { slug },
                    _ => anyhow::bail!(
                        "feynman round requires company:TICKER or industry:SLUG scope"
                    ),
                });
            }
            "--round" => {
                round_num = Some(parse_usize_flag(rest, &mut i, "--round", 1, 3)? as u8);
            }
            "--answer" => {
                i += 1;
                answer = Some(rest.get(i).context("--answer requires text")?.clone());
            }
            "--lang" => {
                i += 1;
                let raw = rest.get(i).context("--lang requires zh|en")?;
                lang = Some(parse_ui_lang(raw)?);
            }
            "--metric" => {
                i += 1;
                metrics.push(rest.get(i).context("--metric requires text")?.clone());
            }
            other if !other.starts_with('-') && scope.is_none() => {
                scope = Some(m3_core::feynman::FeynmanScope::Company {
                    ticker: other.trim().to_ascii_uppercase(),
                });
            }
            other => anyhow::bail!("unknown feynman round flag: {other}"),
        }
        i += 1;
    }
    let scope = scope.context("feynman round requires <TICKER> or --scope")?;
    let round = match round_num.context("--round <1|2|3> is required")? {
        1 => m3_core::feynman::FeynmanRound::MoatAndEconomics,
        2 => m3_core::feynman::FeynmanRound::FailureModesAndFalsification,
        3 => m3_core::feynman::FeynmanRound::ValuationAndDiscipline,
        _ => anyhow::bail!("--round must be 1, 2, or 3"),
    };
    let answer = answer.context("--answer <TEXT> is required")?;
    let resolved_lang = lang.unwrap_or_else(app_config::read_ui_language);
    execute_feynman_round(paths, &scope, round, &answer, resolved_lang, &metrics)
}

fn parse_app_timeout_only(args: &[String], sub: &str) -> Result<u64> {
    let mut timeout_secs = app_control::DEFAULT_APP_CONTROL_TIMEOUT.as_secs();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--timeout" => {
                timeout_secs =
                    parse_usize_flag(args, &mut i, "--timeout", 1, MAX_APP_TIMEOUT_SECS)? as u64;
            }
            other => anyhow::bail!("unknown app {sub} flag: {other}"),
        }
        i += 1;
    }
    Ok(timeout_secs)
}

fn cmd_app_navigate(args: &[String]) -> Result<serde_json::Value> {
    let mut tab: Option<String> = None;
    let mut ticker: Option<String> = None;
    let mut industry: Option<String> = None;
    let mut timeout_secs = app_control::DEFAULT_APP_CONTROL_TIMEOUT.as_secs();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--tab" => {
                i += 1;
                let raw = args.get(i).context("--tab requires workspace tab name")?;
                tab = Some(parse_workspace_tab(raw)?);
            }
            "--ticker" => {
                i += 1;
                let raw = args.get(i).context("--ticker requires symbol or \"\"")?;
                let trimmed = raw.trim();
                ticker = Some(if trimmed.is_empty() {
                    String::new()
                } else {
                    trimmed.to_ascii_uppercase()
                });
            }
            "--industry" => {
                i += 1;
                let raw = args.get(i).context("--industry requires slug")?.trim();
                ensure!(!raw.is_empty(), "--industry cannot be empty");
                industry = Some(raw.to_owned());
            }
            "--timeout" => {
                timeout_secs =
                    parse_usize_flag(args, &mut i, "--timeout", 1, MAX_APP_TIMEOUT_SECS)? as u64;
            }
            other => anyhow::bail!("unknown app navigate flag: {other}"),
        }
        i += 1;
    }

    ensure!(
        tab.is_some() || ticker.is_some() || industry.is_some(),
        "usage: m3 app navigate [--tab inbox|universe|industry|baskets|journal|settings] [--ticker T] [--industry SLUG]"
    );

    execute_app_control(
        &AppControlRequest::Navigate {
            tab,
            ticker,
            industry,
        },
        timeout_secs,
    )
}

fn cmd_app_alan(args: &[String]) -> Result<serde_json::Value> {
    let mut mode: Option<String> = None;
    let mut tab: Option<String> = None;
    let mut scope: Option<String> = None;
    let mut pin: Option<bool> = None;
    let mut anchor_label: Option<String> = None;
    let mut prompt: Option<String> = None;
    let mut submit = false;
    let mut timeout_secs = app_control::DEFAULT_APP_CONTROL_TIMEOUT.as_secs();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--mode" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--mode requires closed|split|immersive")?;
                mode = Some(parse_alan_stage_mode(raw)?);
            }
            "--tab" => {
                i += 1;
                let raw = args.get(i).context("--tab requires interrogate|feynman")?;
                tab = Some(parse_alan_canvas_tab(raw)?);
            }
            "--scope" => {
                i += 1;
                let raw = args.get(i).context("--scope requires scope value")?;
                let parsed = parse_alan_scope(raw)?;
                scope = Some(format_alan_scope_token(&parsed));
            }
            "--pin" => {
                i += 1;
                let raw = args.get(i).context("--pin requires true|false")?;
                pin = Some(parse_bool_token(raw, "--pin")?);
            }
            "--anchor" => {
                i += 1;
                let raw = args.get(i).context("--anchor requires label text")?.trim();
                ensure!(!raw.is_empty(), "--anchor cannot be empty");
                anchor_label = Some(raw.to_owned());
            }
            "--prompt" => {
                i += 1;
                let raw = args.get(i).context("--prompt requires text")?.trim();
                ensure!(!raw.is_empty(), "--prompt cannot be empty");
                prompt = Some(raw.to_owned());
            }
            "--submit" => submit = true,
            "--timeout" => {
                timeout_secs =
                    parse_usize_flag(args, &mut i, "--timeout", 1, MAX_APP_TIMEOUT_SECS)? as u64;
            }
            other => anyhow::bail!("unknown app alan flag: {other}"),
        }
        i += 1;
    }

    ensure!(
        mode.is_some()
            || tab.is_some()
            || scope.is_some()
            || pin.is_some()
            || anchor_label.is_some()
            || prompt.is_some()
            || submit,
        "usage: m3 app alan [--mode closed|split|immersive] [--tab interrogate|feynman] [--scope ...] [--pin true|false] [--anchor LABEL] [--prompt TEXT] [--submit]"
    );

    execute_app_control(
        &AppControlRequest::SetAlan {
            mode,
            tab,
            scope,
            pin,
            anchor_label,
            prompt,
            submit,
        },
        timeout_secs,
    )
}

fn cmd_app_action(args: &[String]) -> Result<serde_json::Value> {
    let mut action: Option<String> = None;
    let mut ticker: Option<String> = None;
    let mut timeout_secs = app_control::DEFAULT_APP_CONTROL_TIMEOUT.as_secs();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ticker" => {
                i += 1;
                let raw = args.get(i).context("--ticker requires symbol")?.trim();
                ensure!(!raw.is_empty(), "--ticker cannot be empty");
                ticker = Some(raw.to_ascii_uppercase());
            }
            "--timeout" => {
                timeout_secs =
                    parse_usize_flag(args, &mut i, "--timeout", 1, MAX_APP_TIMEOUT_SECS)? as u64;
            }
            other if other.starts_with('-') => {
                anyhow::bail!("unknown app action flag: {other}");
            }
            act => {
                ensure!(
                    action.is_none(),
                    "unexpected extra argument for app action: {act}"
                );
                let normalized = act.trim().to_ascii_lowercase();
                ensure!(!normalized.is_empty(), "action cannot be empty");
                action = Some(normalized);
            }
        }
        i += 1;
    }

    let action = action.context("usage: m3 app action <ACTION> [--ticker T]")?;
    execute_app_control(
        &AppControlRequest::TriggerAction { action, ticker },
        timeout_secs,
    )
}

fn cmd_app_screenshot(args: &[String]) -> Result<serde_json::Value> {
    let mut output_path: Option<String> = None;
    let mut timeout_secs = app_control::DEFAULT_APP_CONTROL_TIMEOUT.as_secs();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--timeout" => {
                timeout_secs =
                    parse_usize_flag(args, &mut i, "--timeout", 1, MAX_APP_TIMEOUT_SECS)? as u64;
            }
            other if other.starts_with('-') => {
                anyhow::bail!("unknown app screenshot flag: {other}");
            }
            path => {
                ensure!(
                    output_path.is_none(),
                    "unexpected extra argument for app screenshot: {path}"
                );
                let trimmed = path.trim();
                ensure!(
                    !trimmed.is_empty(),
                    "screenshot output path cannot be empty"
                );
                output_path = Some(trimmed.to_owned());
            }
        }
        i += 1;
    }

    let output_path = output_path.context("usage: m3 app screenshot <PATH>")?;
    execute_app_control(&AppControlRequest::Screenshot { output_path }, timeout_secs)
}

pub(crate) fn execute_app_control(
    req: &AppControlRequest,
    timeout_secs: u64,
) -> Result<serde_json::Value> {
    execute_app_control_at(None, req, timeout_secs)
}

pub(crate) fn execute_app_control_at(
    socket_path: Option<&Path>,
    req: &AppControlRequest,
    timeout_secs: u64,
) -> Result<serde_json::Value> {
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let resp = match socket_path {
        Some(path) => app_control::send_app_control_request_at(path, req, timeout)?,
        None => app_control::send_app_control_request(req, timeout)?,
    };
    if resp.ok {
        Ok(json!({
            "schema_version": 1,
            "ok": true,
            "data": resp,
        }))
    } else {
        let err_msg = resp
            .error
            .clone()
            .unwrap_or_else(|| "M3 desktop app control request failed".to_owned());
        Ok(json!({
            "schema_version": 1,
            "ok": false,
            "error": err_msg,
            "data": resp,
        }))
    }
}

pub(crate) fn execute_memo_read(paths: &WorkspacePaths, ticker: &str) -> Result<serde_json::Value> {
    let upper = ticker.trim().to_ascii_uppercase();
    ensure!(!upper.is_empty(), "ticker cannot be empty");
    let memo_path = research::memo_path_for(paths, &upper);
    let memo_markdown = research::load_research_memo(paths, &upper);
    let feynman_scope = m3_core::feynman::FeynmanScope::Company {
        ticker: upper.clone(),
    };
    let feynman_path = m3_core::feynman::defense_archive_path(paths, &feynman_scope);
    let feynman_markdown = m3_core::feynman::load_defense_history(paths, &feynman_scope)
        .ok()
        .filter(|s| !s.trim().is_empty());

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "ticker": upper,
            "memo_path": memo_path.display().to_string(),
            "memo_exists": memo_path.exists(),
            "memo_markdown": memo_markdown,
            "feynman_path": feynman_path.display().to_string(),
            "feynman_exists": feynman_path.exists(),
            "feynman_markdown": feynman_markdown,
        }
    }))
}

pub(crate) fn execute_falsification_update(
    paths: &WorkspacePaths,
    ticker: &str,
    action: &str,
    metric: Option<&str>,
    index: Option<usize>,
    metrics: Option<Vec<String>>,
) -> Result<serde_json::Value> {
    let upper = ticker.trim().to_ascii_uppercase();
    ensure!(!upper.is_empty(), "ticker cannot be empty");
    let typed_ticker = m3_core::Ticker::parse(&upper)?;
    let existing = store::load_or_init_dossier(paths, typed_ticker.as_str())?;
    let confirmed_at = store::civil_today_iso();
    let confirmation = match action {
        "add" => {
            let text = metric
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("metric text is required for `add`")?;
            m3_core::HumanJudgmentConfirmation::add_falsification_metric(
                existing.human_judgment(),
                text,
                confirmed_at,
            )?
        }
        "remove" => {
            let idx = index.context("index is required for `remove`")?;
            let count = existing.human_judgment().falsification_metrics.len();
            ensure!(
                idx < count,
                "falsification metric index {idx} out of range (count: {count})"
            );
            m3_core::HumanJudgmentConfirmation::remove_falsification_metric(
                existing.human_judgment(),
                idx,
                confirmed_at,
            )?
        }
        "replace" => {
            let list = metrics.context("metrics array is required for `replace`")?;
            m3_core::HumanJudgmentConfirmation::with_falsification_metrics(
                existing.human_judgment(),
                list,
                confirmed_at,
            )?
        }
        other => {
            anyhow::bail!("unknown falsification action `{other}`; expected add | remove | replace")
        }
    };
    let dossier = m3_core::save_human_judgment(paths, &typed_ticker, &confirmation)?;

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "ticker": dossier.ticker,
            "name": dossier.name,
            "count": dossier.human_judgment().falsification_metrics.len(),
            "falsification_metrics": dossier.human_judgment().falsification_metrics,
        }
    }))
}

fn build_company_feynman_summary(
    ticker: &str,
    report: Option<&m3_core::model::MungerReport>,
    dossier: Option<&m3_core::model::Dossier>,
) -> String {
    let mut lines = Vec::new();
    if let Some(rep) = report {
        lines.push(format!(
            "Ticker: {} | Name: {} | Bucket: {}",
            rep.ticker,
            rep.name,
            rep.bucket.code()
        ));
        if let Some(p) = &rep.price {
            lines.push(format!("Latest Price: {} {}", rep.currency, p.price));
        }
        if let Some(v) = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref())
            && let Some(strike) = v.strike_price
        {
            lines.push(format!(
                "Strike Price ({}): {} {strike}",
                v.basis_label, rep.currency
            ));
        }
        if let Some(roic) = rep.roic_5y_avg_pct {
            lines.push(format!("5Y Avg ROIC: {}%", roic.round_dp(2).normalize()));
        }
        if let Some(gm) = rep.gross_margin_5y_avg_pct {
            lines.push(format!(
                "5Y Avg Gross Margin: {}%",
                gm.round_dp(2).normalize()
            ));
        }
    } else {
        lines.push(format!("Ticker: {ticker}"));
    }
    if let Some(dos) = dossier {
        if !dos.three_sentence_business.trim().is_empty() {
            lines.push(format!(
                "3-Sentence Business: {}",
                dos.three_sentence_business.trim()
            ));
        }
        if !dos.premortem.is_empty() {
            lines.push(format!("Premortem Risks: {}", dos.premortem.join("; ")));
        }
    }
    lines.join("\n")
}

pub(crate) fn execute_feynman_round(
    paths: &WorkspacePaths,
    scope: &m3_core::feynman::FeynmanScope,
    round: m3_core::feynman::FeynmanRound,
    answer: &str,
    lang: UiLang,
    draft_metrics: &[String],
) -> Result<serde_json::Value> {
    use m3_core::feynman::{self, FeynmanScope};

    let trimmed_answer = answer.trim();
    ensure!(!trimmed_answer.is_empty(), "answer cannot be empty");
    let norm_scope = scope.normalized();

    let (question, prompt) = match &norm_scope {
        FeynmanScope::Company { ticker } => {
            let report = store::load_or_recompute_ticker(paths, ticker).ok();
            let dossier = store::load_dossier(paths, ticker).ok().flatten();
            let subject_label = report
                .as_ref()
                .map(|r| format!("{} ({})", r.ticker, r.name))
                .unwrap_or_else(|| ticker.clone());
            let question = feynman::round_question_prompt(&norm_scope, round, &subject_label, lang);
            let report_summary =
                build_company_feynman_summary(ticker, report.as_ref(), dossier.as_ref());
            let mut metrics = draft_metrics.to_vec();
            if metrics.is_empty()
                && let Some(dos) = &dossier
            {
                metrics = dos.human_judgment().falsification_metrics.clone();
            }
            let prompt = feynman::compose_company_feynman_critique_prompt(
                ticker,
                &report_summary,
                round,
                &question,
                trimmed_answer,
                &metrics,
                lang,
            );
            (question, prompt)
        }
        FeynmanScope::Industry { slug } => {
            let profile = industry::load_industry(paths, slug)
                .with_context(|| format!("industry profile `{slug}` not found"))?;
            let primer_excerpt = industry::load_industry_primer_md(paths, slug).unwrap_or_default();
            let question = feynman::round_question_prompt(&norm_scope, round, &profile.title, lang);
            let prompt = feynman::compose_industry_feynman_critique_prompt(
                &profile,
                &primer_excerpt,
                round,
                &question,
                trimmed_answer,
                lang,
            );
            (question, prompt)
        }
    };

    let (parsed, raw_response) = feynman::evaluate_feynman_round_blocking(paths, prompt, lang)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "scope": norm_scope,
            "round": round.as_u8(),
            "round_title": round.title_for(lang),
            "question": question,
            "human_answer": trimmed_answer,
            "critique": parsed.critique,
            "blind_spots": parsed.blind_spots,
            "suggested_falsification_metrics": parsed.suggested_falsification_metrics,
            "raw_response": raw_response,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use m3_core::model::{Bucket, CompanyEntry, DataSource, ValuationAssumptions, WatchlistFile};
    use rust_decimal::Decimal;

    #[test]
    fn cli_memo_read_watchlist_remove_and_start_flag_validation_work() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-parity-test-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = WorkspacePaths::from_root(dir.clone());
        store::save_watchlist(
            &paths,
            &WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "^GSPC".into(),
                default_target_return_pct: Decimal::from(10),
                companies: vec![CompanyEntry {
                    ticker: "CSU.TO".into(),
                    name: "Constellation Software".into(),
                    bucket: Bucket::Watch,
                    source: DataSource::Manual,
                    cik: None,
                    currency: "CAD".into(),
                    circle: "VMS".into(),
                    too_hard_reason: None,
                    assumptions: ValuationAssumptions {
                        multiple_low: Decimal::from(18),
                        multiple_high: Decimal::from(22),
                        target_return_pct: Decimal::from(10),
                        expected_growth_pct: Decimal::from(8),
                        strike_price_override: None,
                    },
                }],
            },
        )
        .unwrap();

        let memos_dir = paths.workbench_dir.join("memos");
        std::fs::create_dir_all(&memos_dir).unwrap();
        std::fs::write(
            memos_dir.join("CSU.TO.md"),
            "# CSU.TO\n\n## Human Notes\nDecentralized VMS acquirer.\n",
        )
        .unwrap();

        let memo = crate::run(&paths, &["memo".into(), "read".into(), "CSU.TO".into()]).unwrap();
        assert_eq!(memo["ok"], true);
        assert_eq!(memo["data"]["memo_exists"], true);
        assert!(
            memo["data"]["memo_markdown"]
                .as_str()
                .is_some_and(|c| c.contains("Decentralized VMS"))
        );

        let removed = crate::run(
            &paths,
            &["watchlist".into(), "remove".into(), "CSU.TO".into()],
        )
        .unwrap();
        assert_eq!(removed["ok"], true);
        assert_eq!(removed["data"]["removed"], true);
        assert!(store::load_watchlist(&paths).unwrap().companies.is_empty());

        let start_err = crate::run(&paths, &["start".into(), "--bogus".into()]).unwrap_err();
        assert!(start_err.to_string().contains("--background"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn cli_app_snapshot_query_act_roundtrip_over_control_socket() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let sock = std::env::temp_dir().join(format!(
            "m3-cli-nsh-agent-{}-{}.sock",
            std::process::id(),
            store::now_ms()
        ));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            for _ in 0..5 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                let resp = match req["method"].as_str().unwrap() {
                    "snapshot" => {
                        json!({"id": 1, "ok": true, "result": {"components": [{"label": "Workspace Tabs"}]}})
                    }
                    "query" => json!({"id": 1, "ok": true, "result": {"query": req["params"]}}),
                    "act" => {
                        let steps = req["params"]["steps"].as_array().expect("steps array");
                        if steps[0].get("confirmToken").is_none()
                            && steps[0]["ref"] == "Move Company Circle Tier"
                        {
                            json!({"id": 1, "ok": true, "result": {"results": [{"ok": false, "error": "ConfirmationRequired", "confirmToken": "minted-tok"}]}})
                        } else {
                            json!({"id": 1, "ok": true, "result": {"results": [{"ok": true, "step": steps[0]}]}})
                        }
                    }
                    "fail" => json!({"id": 1, "ok": false, "error": "control not found"}),
                    other => json!({"id": 1, "ok": false, "error": format!("unexpected {other}")}),
                };
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                stream.write_all(out.as_bytes()).unwrap();
            }
        });

        let snap = execute_app_nsh_agent_at(&sock, "snapshot", json!({}), 5).unwrap();
        assert_eq!(snap["ok"], true);
        assert_eq!(snap["data"]["components"][0]["label"], "Workspace Tabs");

        let query = execute_app_nsh_agent_at(
            &sock,
            "query",
            json!({"within": "Workspace Tabs", "text": "radar", "section": "Workspace"}),
            5,
        )
        .unwrap();
        assert_eq!(query["data"]["query"]["within"], "Workspace Tabs");
        assert_eq!(query["data"]["query"]["text"], "radar");

        let act = execute_app_nsh_agent_at(
            &sock,
            "act",
            json!({
                "steps": [{
                    "ref": "Workspace Tabs",
                    "action": "select",
                    "args": ["universe"],
                    "confirmToken": "tok-1"
                }]
            }),
            5,
        )
        .unwrap();
        assert_eq!(act["ok"], true);
        assert_eq!(act["data"]["results"][0]["step"]["ref"], "Workspace Tabs");
        assert_eq!(act["data"]["results"][0]["step"]["args"][0], "universe");
        assert_eq!(act["data"]["results"][0]["step"]["confirmToken"], "tok-1");

        let gated = execute_app_nsh_agent_at(
            &sock,
            "act",
            json!({
                "steps": [{
                    "ref": "Move Company Circle Tier",
                    "action": "setValue",
                    "args": ["core"]
                }]
            }),
            5,
        )
        .unwrap();
        assert_eq!(gated["ok"], false);
        assert_eq!(gated["error_code"], "ConfirmationRequired");
        assert_eq!(gated["data"]["results"][0]["confirmToken"], "minted-tok");

        let fail = execute_app_nsh_agent_at(&sock, "fail", json!({}), 5).unwrap_err();
        assert!(fail.to_string().contains("control not found"));

        server.join().unwrap();
        let _ = std::fs::remove_file(&sock);
    }
}

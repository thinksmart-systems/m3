use crate::{
    DEFAULT_ALAN_TIMEOUT_SECS, MAX_ALAN_TIMEOUT_SECS, MAX_APP_TIMEOUT_SECS,
    MAX_BRIEFING_LIST_LIMIT, MAX_FILTER_METRIC, MAX_L1_LIST_LIMIT, MAX_MIN_YEARS, MAX_PEERS_LIMIT,
    MAX_RESEARCH_STATUS_LIMIT, MAX_SCREEN_LIMIT, MAX_SIMILAR_LIMIT, MAX_TRIAGE_LIMIT,
    MIN_FILTER_METRIC, cmd_budget_status, cmd_doctor_for_workspace, cmd_dossier, cmd_status,
    cmd_storage_with_updater, cmd_themes_list, cmd_universe_status, execute_alan_ask,
    execute_alan_session_clear, execute_alan_session_show, execute_alan_status, execute_alan_test,
    execute_app_control_at, execute_briefing_latest, execute_briefing_list,
    execute_briefing_run_with_socket, execute_events_list, execute_falsification_update,
    execute_feynman_round, execute_inbox_list, execute_inbox_triage_with_socket,
    execute_industry_list, execute_industry_show, execute_journal_list, execute_journal_record,
    execute_memo_read, execute_research_run, execute_research_status, execute_sync,
    execute_triage_list, execute_triage_run_with_socket, execute_universe_peers,
    execute_universe_screen, execute_universe_similar, execute_watchlist_add_with_socket,
    format_alan_scope_token, parse_alan_canvas_tab, parse_alan_scope, parse_alan_stage_mode,
    parse_bucket_token, parse_journal_action_token, parse_ui_lang, parse_workspace_tab,
};
use anyhow::{Context, Result, ensure};
use m3_core::{
    alan_interrogator::AlanScope,
    app_config,
    app_control::{self, AppControlRequest},
    feynman::{FeynmanRound, FeynmanScope},
    lake::{UniverseFilter, UniverseSortBy},
    lake_l1::{SignalKind, SignalStatus, SimilarSearchFilter},
    model::{Bucket, parse_decimal_token},
    proactive::{BriefingPeriod, TriageVerdict},
    store::{self, WorkspacePaths},
    update,
};
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};
use std::{
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::PathBuf,
    str::FromStr,
};

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

const JSONRPC_PARSE_ERROR: i64 = -32700;
const JSONRPC_INVALID_REQUEST: i64 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
const JSONRPC_INVALID_PARAMS: i64 = -32602;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct JsonRpcError {
    code: i64,
    message: String,
}

impl JsonRpcError {
    fn parse_error(msg: impl Into<String>) -> Self {
        Self {
            code: JSONRPC_PARSE_ERROR,
            message: msg.into(),
        }
    }

    fn invalid_request(msg: impl Into<String>) -> Self {
        Self {
            code: JSONRPC_INVALID_REQUEST,
            message: msg.into(),
        }
    }

    fn method_not_found(method: &str) -> Self {
        Self {
            code: JSONRPC_METHOD_NOT_FOUND,
            message: format!("method not found: {method}"),
        }
    }

    fn invalid_params(msg: impl Into<String>) -> Self {
        Self {
            code: JSONRPC_INVALID_PARAMS,
            message: msg.into(),
        }
    }

    fn to_value(&self) -> Value {
        json!({
            "code": self.code,
            "message": self.message,
        })
    }
}

/// JSON-RPC 2.0 MCP server for Project M3 research, Alan, and desktop control tools.
pub struct McpServer {
    workspace: std::result::Result<WorkspacePaths, String>,
    updater_dir: Option<PathBuf>,
    app_control_socket: Option<PathBuf>,
    read_only: bool,
    initialized: bool,
}

impl McpServer {
    /// Construct a full-capability server using an optional `--workspace` override or standard discovery.
    pub fn from_env(workspace_override: Option<PathBuf>) -> Result<Self> {
        Self::from_env_with_mode(workspace_override, false)
    }

    /// Construct a server with explicit `--workspace` and `--read-only` mode.
    pub fn from_env_with_mode(
        workspace_override: Option<PathBuf>,
        read_only: bool,
    ) -> Result<Self> {
        let workspace = match workspace_override {
            Some(path) => {
                ensure!(
                    path.exists(),
                    "workspace path `{}` does not exist",
                    path.display()
                );
                let resolved = path.canonicalize().unwrap_or(path);
                Ok(WorkspacePaths::from_root(resolved))
            }
            None => store::resolve_repo_root()
                .map(WorkspacePaths::from_root)
                .map_err(|err| format!("{err:#}")),
        };
        let updater_dir = app_config::M3Paths::resolve().ok().map(|p| p.updater_dir());
        Ok(Self {
            workspace,
            updater_dir,
            app_control_socket: None,
            read_only,
            initialized: false,
        })
    }

    /// Construct a full-capability server pinned to a known `WorkspacePaths` (primarily for testing).
    pub fn with_workspace(paths: WorkspacePaths) -> Self {
        Self {
            workspace: Ok(paths),
            updater_dir: None,
            app_control_socket: None,
            read_only: false,
            initialized: false,
        }
    }

    /// Override read-only filtering mode (mainly for tests).
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Override desktop app control socket path (mainly for isolated socket tests).
    pub fn with_app_control_socket(mut self, socket_path: PathBuf) -> Self {
        self.app_control_socket = Some(socket_path);
        self
    }

    /// Construct a server without a resolved workspace (for testing `m3_doctor` and workspace error paths).
    pub fn without_workspace(err_msg: impl Into<String>) -> Self {
        Self {
            workspace: Err(err_msg.into()),
            updater_dir: None,
            app_control_socket: None,
            read_only: false,
            initialized: false,
        }
    }

    /// Run the line-delimited JSON-RPC 2.0 loop over an arbitrary reader and writer.
    pub fn serve_io<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let bytes = reader
                .read_line(&mut line)
                .context("failed reading JSON-RPC line from stdin")?;
            if bytes == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(response) = self.handle_line(trimmed) {
                let encoded = serde_json::to_string(&response)
                    .context("failed serializing JSON-RPC response")?;
                writeln!(writer, "{encoded}")
                    .context("failed writing JSON-RPC response to stdout")?;
                writer
                    .flush()
                    .context("failed flushing JSON-RPC response to stdout")?;
            }
        }
        Ok(())
    }

    /// Process a single JSON-RPC 2.0 line and return `Some(response)` for requests or `None` for notifications.
    pub fn handle_line(&mut self, line: &str) -> Option<Value> {
        let parsed: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(err) => {
                return Some(error_response(
                    Value::Null,
                    JsonRpcError::parse_error(format!("parse error: {err}")),
                ));
            }
        };

        let Some(obj) = parsed.as_object() else {
            return Some(error_response(
                Value::Null,
                JsonRpcError::invalid_request("JSON-RPC request must be an object"),
            ));
        };

        let has_id = obj.contains_key("id");
        let id = match obj.get("id") {
            None => Value::Null,
            Some(v) if is_valid_jsonrpc_id(v) => v.clone(),
            Some(_) => {
                return Some(error_response(
                    Value::Null,
                    JsonRpcError::invalid_request("JSON-RPC id must be a string, number, or null"),
                ));
            }
        };

        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(error_response(
                id,
                JsonRpcError::invalid_request("jsonrpc version must be \"2.0\""),
            ));
        }

        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return Some(error_response(
                id,
                JsonRpcError::invalid_request("missing or non-string JSON-RPC method"),
            ));
        };

        let params = obj.get("params");

        if !has_id {
            self.handle_notification(method, params);
            return None;
        }

        let outcome = match method {
            "initialize" => self.handle_initialize(params),
            "ping" => handle_ping(params),
            "tools/list" => self.handle_tools_list(params),
            "tools/call" => self.handle_tools_call(params),
            other => Err(JsonRpcError::method_not_found(other)),
        };

        Some(match outcome {
            Ok(result) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            }),
            Err(err) => error_response(id, err),
        })
    }

    fn handle_notification(&mut self, method: &str, _params: Option<&Value>) {
        if method == "notifications/initialized" || method == "initialized" {
            self.initialized = true;
        }
    }

    fn handle_initialize(
        &mut self,
        params: Option<&Value>,
    ) -> std::result::Result<Value, JsonRpcError> {
        let negotiated = match params {
            None | Some(Value::Null) => DEFAULT_PROTOCOL_VERSION,
            Some(Value::Object(map)) => match map.get("protocolVersion") {
                None | Some(Value::Null) => DEFAULT_PROTOCOL_VERSION,
                Some(Value::String(requested)) => SUPPORTED_PROTOCOL_VERSIONS
                    .iter()
                    .copied()
                    .find(|v| *v == requested.as_str())
                    .unwrap_or(DEFAULT_PROTOCOL_VERSION),
                Some(_) => {
                    return Err(JsonRpcError::invalid_params(
                        "initialize.protocolVersion must be a string",
                    ));
                }
            },
            Some(_) => {
                return Err(JsonRpcError::invalid_params(
                    "initialize params must be an object",
                ));
            }
        };

        self.initialized = true;
        let instructions = if self.read_only {
            "Project M3 deterministic value-investing workbench (--read-only MCP mode). All financial arithmetic is computed deterministically in Rust using rust_decimal; never estimate or recompute financial figures in the LLM. Write/action tools are disabled in this session. Never fabricate or overwrite human_judgment, and never delete personal_workbench."
        } else {
            "Project M3 deterministic value-investing workbench (full-capability MCP tools with readOnlyHint/destructiveHint annotations). All financial arithmetic is computed deterministically in Rust using rust_decimal; never estimate or recompute financial figures in the LLM. Never fabricate or overwrite human_judgment, never auto-sign feynman_checked_at, never overwrite ## Human Notes, never delete personal_workbench, and always respect AI research budget gates."
        };
        Ok(json!({
            "protocolVersion": negotiated,
            "capabilities": {
                "tools": {
                    "listChanged": false
                }
            },
            "serverInfo": {
                "name": "m3",
                "version": update::current_binary_version(),
            },
            "instructions": instructions
        }))
    }

    fn handle_tools_list(
        &self,
        params: Option<&Value>,
    ) -> std::result::Result<Value, JsonRpcError> {
        match params {
            None | Some(Value::Null) => {}
            Some(Value::Object(_)) => {}
            Some(_) => {
                return Err(JsonRpcError::invalid_params(
                    "tools/list params must be an object or null",
                ));
            }
        }
        let tools = if self.read_only {
            read_only_tool_definitions()
        } else {
            tool_definitions()
        };
        Ok(json!({ "tools": tools }))
    }

    fn handle_tools_call(
        &self,
        params: Option<&Value>,
    ) -> std::result::Result<Value, JsonRpcError> {
        let map = params
            .and_then(Value::as_object)
            .ok_or_else(|| JsonRpcError::invalid_params("tools/call params must be an object"))?;

        let name = map
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                JsonRpcError::invalid_params("tools/call requires a non-empty string `name`")
            })?;

        if self.read_only && is_action_tool_name(name) {
            return Err(JsonRpcError::invalid_params(format!(
                "tool `{name}` is disabled in --read-only MCP mode"
            )));
        }

        let args = require_object_or_empty(map.get("arguments"))?;
        let domain_result = self.dispatch_tool(name, args)?;
        Ok(tool_call_result(domain_result))
    }

    fn dispatch_tool(
        &self,
        name: &str,
        args: &Map<String, Value>,
    ) -> std::result::Result<Result<Value>, JsonRpcError> {
        match name {
            "m3_status" => {
                reject_unknown_keys(args, &[])?;
                Ok(self.require_workspace().and_then(cmd_status))
            }
            "m3_doctor" => {
                reject_unknown_keys(args, &[])?;
                let ws_opt = self.workspace.as_ref().ok();
                Ok(cmd_doctor_for_workspace(
                    ws_opt,
                    self.updater_dir.as_deref(),
                ))
            }
            "m3_report" => {
                reject_unknown_keys(args, &["ticker", "summary", "years", "no_provenance"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                let summary = optional_bool(args, "summary")?.unwrap_or(false);
                let years = optional_usize_range(args, "years", 1, 50)?;
                let no_provenance = optional_bool(args, "no_provenance")?.unwrap_or(false);
                let opts = crate::ReportOptions {
                    summary,
                    years,
                    no_provenance,
                };
                Ok(self
                    .require_workspace()
                    .and_then(|paths| crate::execute_report(paths, &ticker, opts)))
            }
            "m3_dossier" => {
                reject_unknown_keys(args, &["ticker"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                Ok(self
                    .require_workspace()
                    .and_then(|paths| cmd_dossier(paths, &[ticker])))
            }
            "m3_universe_status" => {
                reject_unknown_keys(args, &[])?;
                Ok(self
                    .require_workspace()
                    .and_then(|paths| cmd_universe_status(paths, &[])))
            }
            "m3_universe_screen" => {
                reject_unknown_keys(
                    args,
                    &[
                        "min_roic",
                        "max_sbc_ocf",
                        "max_share_change_3y",
                        "max_net_debt_to_oe",
                        "min_years",
                        "exclude_financials",
                        "positive_oe_only",
                        "price_pool_only",
                        "strike_only",
                        "query",
                        "sort",
                        "sort_asc",
                        "limit",
                    ],
                )?;
                let defaults = UniverseFilter::default();
                let filter = UniverseFilter {
                    min_roic_5y: optional_decimal_range(
                        args,
                        "min_roic",
                        MIN_FILTER_METRIC,
                        MAX_FILTER_METRIC,
                    )?,
                    max_sbc_to_ocf: optional_decimal_range(
                        args,
                        "max_sbc_ocf",
                        MIN_FILTER_METRIC,
                        MAX_FILTER_METRIC,
                    )?,
                    max_share_change_3y: optional_decimal_range(
                        args,
                        "max_share_change_3y",
                        MIN_FILTER_METRIC,
                        MAX_FILTER_METRIC,
                    )?,
                    max_net_debt_to_oe: optional_decimal_range(
                        args,
                        "max_net_debt_to_oe",
                        MIN_FILTER_METRIC,
                        MAX_FILTER_METRIC,
                    )?,
                    min_years_of_data: optional_usize_range(args, "min_years", 1, MAX_MIN_YEARS)?,
                    exclude_financials: optional_bool(args, "exclude_financials")?
                        .unwrap_or(defaults.exclude_financials),
                    positive_strict_oe_only: optional_bool(args, "positive_oe_only")?
                        .unwrap_or(defaults.positive_strict_oe_only),
                    in_price_pool_only: optional_bool(args, "price_pool_only")?
                        .unwrap_or(defaults.in_price_pool_only),
                    strike_zone_only: optional_bool(args, "strike_only")?
                        .unwrap_or(defaults.strike_zone_only),
                    query: optional_trimmed_string(args, "query")?,
                    sort_by: match optional_trimmed_string(args, "sort")? {
                        Some(sort_raw) => UniverseSortBy::from_str(&sort_raw).map_err(|err| {
                            JsonRpcError::invalid_params(format!("invalid sort: {err}"))
                        })?,
                        None => defaults.sort_by,
                    },
                    sort_asc: optional_bool(args, "sort_asc")?.unwrap_or(defaults.sort_asc),
                    limit: optional_usize_range(args, "limit", 1, MAX_SCREEN_LIMIT)?
                        .unwrap_or(defaults.limit),
                };
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_universe_screen(paths, &filter)))
            }
            "m3_universe_peers" => {
                reject_unknown_keys(args, &["ticker", "limit"])?;
                let ticker = require_non_empty_string(args, "ticker")?.to_ascii_uppercase();
                let limit = optional_usize_range(args, "limit", 1, MAX_PEERS_LIMIT)?.unwrap_or(15);
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_universe_peers(paths, &ticker, limit)))
            }
            "m3_universe_similar" => {
                reject_unknown_keys(
                    args,
                    &[
                        "query",
                        "as_ticker",
                        "min_roic",
                        "max_sbc_ocf",
                        "exclude_financials",
                        "positive_oe_only",
                        "price_pool_only",
                        "limit",
                    ],
                )?;
                let query = require_non_empty_string(args, "query")?;
                let as_ticker = optional_bool(args, "as_ticker")?.unwrap_or(false);
                let defaults = SimilarSearchFilter::default();
                let filter = SimilarSearchFilter {
                    min_roic_5y: optional_decimal_range(
                        args,
                        "min_roic",
                        MIN_FILTER_METRIC,
                        MAX_FILTER_METRIC,
                    )?,
                    max_sbc_to_ocf: optional_decimal_range(
                        args,
                        "max_sbc_ocf",
                        MIN_FILTER_METRIC,
                        MAX_FILTER_METRIC,
                    )?,
                    exclude_financials: optional_bool(args, "exclude_financials")?
                        .unwrap_or(defaults.exclude_financials),
                    positive_strict_oe_only: optional_bool(args, "positive_oe_only")?
                        .unwrap_or(defaults.positive_strict_oe_only),
                    in_price_pool_only: optional_bool(args, "price_pool_only")?
                        .unwrap_or(defaults.in_price_pool_only),
                    limit: optional_usize_range(args, "limit", 1, MAX_SIMILAR_LIMIT)?
                        .unwrap_or(defaults.limit),
                    min_score: defaults.min_score,
                };
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_universe_similar(paths, &query, as_ticker, &filter)))
            }
            "m3_inbox_list" => {
                reject_unknown_keys(args, &["status", "kind", "limit"])?;
                let (status_raw, status) = match optional_trimmed_string(args, "status")? {
                    None => ("all".to_owned(), None),
                    Some(raw) => {
                        let lower = raw.to_ascii_lowercase();
                        if lower == "all" {
                            ("all".to_owned(), None)
                        } else {
                            let parsed = SignalStatus::from_str(&lower).map_err(|err| {
                                JsonRpcError::invalid_params(format!("invalid status: {err}"))
                            })?;
                            (parsed.as_str().to_owned(), Some(parsed))
                        }
                    }
                };
                let kind = match optional_trimmed_string(args, "kind")? {
                    None => None,
                    Some(raw) => Some(SignalKind::from_str(&raw).map_err(|err| {
                        JsonRpcError::invalid_params(format!("invalid kind: {err}"))
                    })?),
                };
                let limit =
                    optional_usize_range(args, "limit", 1, MAX_L1_LIST_LIMIT)?.unwrap_or(50);
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_inbox_list(paths, &status_raw, status, kind, limit)))
            }
            "m3_industry_list" => {
                reject_unknown_keys(args, &[])?;
                Ok(self.require_workspace().and_then(execute_industry_list))
            }
            "m3_industry_show" => {
                reject_unknown_keys(args, &["slug"])?;
                let slug = require_non_empty_string(args, "slug")?;
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_industry_show(paths, &slug)))
            }
            "m3_budget_status" => {
                reject_unknown_keys(args, &[])?;
                Ok(self
                    .require_workspace()
                    .and_then(|paths| cmd_budget_status(paths, &[])))
            }
            "m3_themes_list" => {
                reject_unknown_keys(args, &[])?;
                Ok(self
                    .require_workspace()
                    .and_then(|paths| cmd_themes_list(paths, &[])))
            }
            "m3_storage_status" => {
                reject_unknown_keys(args, &[])?;
                Ok(self.require_workspace().and_then(|paths| {
                    cmd_storage_with_updater(paths, &["status".into()], self.updater_dir.as_deref())
                }))
            }
            "m3_briefing_latest" => {
                reject_unknown_keys(args, &["period"])?;
                let period = optional_briefing_period(args, "period")?;
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_briefing_latest(paths, period)))
            }
            "m3_briefing_list" => {
                reject_unknown_keys(args, &["period", "limit"])?;
                let period = optional_briefing_period(args, "period")?;
                let limit =
                    optional_usize_range(args, "limit", 1, MAX_BRIEFING_LIST_LIMIT)?.unwrap_or(10);
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_briefing_list(paths, period, limit)))
            }
            "m3_triage_list" => {
                reject_unknown_keys(args, &["ticker", "verdict", "limit"])?;
                let ticker =
                    optional_trimmed_string(args, "ticker")?.map(|t| t.to_ascii_uppercase());
                let verdict = match optional_trimmed_string(args, "verdict")? {
                    None => None,
                    Some(raw) => Some(parse_mcp_triage_verdict(&raw)?),
                };
                let limit = optional_usize_range(args, "limit", 1, MAX_TRIAGE_LIMIT)?.unwrap_or(50);
                Ok(self.require_workspace().and_then(|paths| {
                    execute_triage_list(paths, ticker.as_deref(), verdict, limit)
                }))
            }
            "m3_alan_status" => {
                reject_unknown_keys(args, &[])?;
                Ok(execute_alan_status())
            }
            "m3_alan_session_show" => {
                reject_unknown_keys(args, &["scope"])?;
                let scope = parse_mcp_alan_scope(args, "scope")?;
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_alan_session_show(paths, &scope)))
            }
            "m3_journal_list" => {
                reject_unknown_keys(args, &[])?;
                Ok(self.require_workspace().and_then(execute_journal_list))
            }
            "m3_memo_read" => {
                reject_unknown_keys(args, &["ticker"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_memo_read(paths, &ticker)))
            }
            "m3_events_list" => {
                reject_unknown_keys(args, &["ticker", "event_type", "unprocessed_only", "limit"])?;
                let ticker = optional_trimmed_string(args, "ticker")?;
                let event_type = optional_trimmed_string(args, "event_type")?;
                let unprocessed_only = optional_bool(args, "unprocessed_only")?.unwrap_or(false);
                let limit =
                    optional_usize_range(args, "limit", 1, MAX_L1_LIST_LIMIT)?.unwrap_or(50);
                Ok(self.require_workspace().and_then(|paths| {
                    execute_events_list(
                        paths,
                        ticker.as_deref(),
                        event_type.as_deref(),
                        unprocessed_only,
                        limit,
                    )
                }))
            }
            "m3_research_status" => {
                reject_unknown_keys(args, &["ticker", "limit"])?;
                let ticker = optional_trimmed_string(args, "ticker")?;
                let limit = optional_usize_range(args, "limit", 1, MAX_RESEARCH_STATUS_LIMIT)?
                    .unwrap_or(20);
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_research_status(paths, ticker.as_deref(), limit)))
            }
            "m3_app_state" => {
                reject_unknown_keys(args, &["timeout_secs"])?;
                let timeout_secs = optional_app_timeout_secs(args)?;
                Ok(execute_app_control_at(
                    self.app_control_socket.as_deref(),
                    &AppControlRequest::GetState,
                    timeout_secs,
                ))
            }
            "m3_alan_test" => {
                reject_unknown_keys(args, &["profile_id"])?;
                let profile_id = optional_trimmed_string(args, "profile_id")?;
                Ok(execute_alan_test(profile_id.as_deref()))
            }
            "m3_alan_ask" => {
                reject_unknown_keys(args, &["scope", "question", "lang", "timeout_secs"])?;
                let scope = parse_mcp_alan_scope(args, "scope")?;
                let question = require_non_empty_string(args, "question")?;
                let lang = match optional_trimmed_string(args, "lang")? {
                    Some(raw) => parse_ui_lang(&raw)
                        .map_err(|err| JsonRpcError::invalid_params(format!("{err:#}")))?,
                    None => app_config::read_ui_language(),
                };
                let timeout_secs =
                    optional_usize_range(args, "timeout_secs", 1, MAX_ALAN_TIMEOUT_SECS)?
                        .map(|s| s as u64)
                        .unwrap_or(DEFAULT_ALAN_TIMEOUT_SECS);
                Ok(self.require_workspace().and_then(|paths| {
                    execute_alan_ask(paths, &scope, lang, &question, timeout_secs)
                }))
            }
            "m3_alan_session_clear" => {
                reject_unknown_keys(args, &["scope"])?;
                let scope = parse_mcp_alan_scope(args, "scope")?;
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_alan_session_clear(paths, &scope)))
            }
            "m3_watchlist_add" => {
                reject_unknown_keys(args, &["ticker", "bucket", "name", "circle", "reason"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                let bucket = match optional_trimmed_string(args, "bucket")? {
                    Some(raw) => parse_bucket_token(&raw)
                        .map_err(|err| JsonRpcError::invalid_params(format!("{err:#}")))?,
                    None => Bucket::Watch,
                };
                let name = optional_trimmed_string(args, "name")?;
                let circle = optional_trimmed_string(args, "circle")?;
                let reason = optional_trimmed_string(args, "reason")?;
                Ok(self.require_workspace().and_then(|paths| {
                    execute_watchlist_add_with_socket(
                        paths,
                        self.app_control_socket.as_deref(),
                        &ticker,
                        bucket,
                        name.as_deref(),
                        circle.as_deref(),
                        reason.as_deref(),
                    )
                }))
            }
            "m3_sync" => {
                reject_unknown_keys(args, &["ticker", "prices_only"])?;
                let ticker = optional_trimmed_string(args, "ticker")?;
                let prices_only = optional_bool(args, "prices_only")?.unwrap_or(false);
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_sync(paths, ticker.as_deref(), prices_only)))
            }
            "m3_inbox_triage" => {
                reject_unknown_keys(args, &["signal_id", "status", "promote_watch"])?;
                let signal_id = require_non_empty_string(args, "signal_id")?;
                let status_raw = require_non_empty_string(args, "status")?;
                let target_status = SignalStatus::from_str(&status_raw).map_err(|err| {
                    JsonRpcError::invalid_params(format!("invalid status: {err}"))
                })?;
                let promote_watch = optional_bool(args, "promote_watch")?.unwrap_or(false);
                Ok(self.require_workspace().and_then(|paths| {
                    execute_inbox_triage_with_socket(
                        paths,
                        self.app_control_socket.as_deref(),
                        &signal_id,
                        target_status,
                        promote_watch,
                    )
                }))
            }
            "m3_journal_record" => {
                reject_unknown_keys(
                    args,
                    &["ticker", "action", "note", "shares", "falsification"],
                )?;
                let ticker = require_non_empty_string(args, "ticker")?;
                let action_raw = require_non_empty_string(args, "action")?;
                let action = parse_journal_action_token(&action_raw)
                    .map_err(|err| JsonRpcError::invalid_params(format!("{err:#}")))?;
                let note = require_non_empty_string(args, "note")?;
                let shares = optional_decimal_any(args, "shares")?;
                let falsification = optional_trimmed_string(args, "falsification")?;
                Ok(self.require_workspace().and_then(|paths| {
                    execute_journal_record(
                        paths,
                        &ticker,
                        action,
                        &note,
                        shares,
                        falsification.as_deref(),
                    )
                }))
            }
            "m3_falsification_update" => {
                reject_unknown_keys(args, &["ticker", "action", "metric", "index", "metrics"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                let action = require_non_empty_string(args, "action")?.to_ascii_lowercase();
                let (metric, index, metrics) = match action.as_str() {
                    "add" => {
                        if args.get("index").is_some_and(|v| !v.is_null())
                            || args.get("metrics").is_some_and(|v| !v.is_null())
                        {
                            return Err(JsonRpcError::invalid_params(
                                "`add` action does not accept `index` or `metrics`",
                            ));
                        }
                        let m = require_non_empty_string(args, "metric")?;
                        (Some(m), None, None)
                    }
                    "remove" => {
                        if args.get("metric").is_some_and(|v| !v.is_null())
                            || args.get("metrics").is_some_and(|v| !v.is_null())
                        {
                            return Err(JsonRpcError::invalid_params(
                                "`remove` action does not accept `metric` or `metrics`",
                            ));
                        }
                        let idx = required_usize_index(args, "index")?;
                        (None, Some(idx), None)
                    }
                    "replace" => {
                        if args.get("metric").is_some_and(|v| !v.is_null())
                            || args.get("index").is_some_and(|v| !v.is_null())
                        {
                            return Err(JsonRpcError::invalid_params(
                                "`replace` action does not accept `metric` or `index`",
                            ));
                        }
                        let list = required_string_array(args, "metrics")?;
                        (None, None, Some(list))
                    }
                    _ => {
                        return Err(JsonRpcError::invalid_params(format!(
                            "invalid `action` `{action}`; expected add | remove | replace"
                        )));
                    }
                };
                Ok(self.require_workspace().and_then(|paths| {
                    execute_falsification_update(
                        paths,
                        &ticker,
                        &action,
                        metric.as_deref(),
                        index,
                        metrics,
                    )
                }))
            }
            "m3_research_run" => {
                reject_unknown_keys(args, &["ticker", "focus", "trigger"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                let focus = optional_trimmed_string(args, "focus")?;
                let trigger = optional_trimmed_string(args, "trigger")?
                    .unwrap_or_else(|| "cli".to_owned())
                    .to_ascii_lowercase();
                if !matches!(trigger.as_str(), "manual" | "inbox" | "cli") {
                    return Err(JsonRpcError::invalid_params(format!(
                        "invalid `trigger` `{trigger}`; expected manual|inbox|cli"
                    )));
                }
                Ok(self
                    .require_workspace()
                    .and_then(|paths| execute_research_run(paths, &ticker, focus, &trigger)))
            }
            "m3_briefing_run" => {
                reject_unknown_keys(args, &["period", "no_llm"])?;
                let period =
                    optional_briefing_period(args, "period")?.unwrap_or(BriefingPeriod::Daily);
                let no_llm = optional_bool(args, "no_llm")?.unwrap_or(false);
                Ok(self.require_workspace().and_then(|paths| {
                    execute_briefing_run_with_socket(
                        paths,
                        self.app_control_socket.as_deref(),
                        period,
                        no_llm,
                    )
                }))
            }
            "m3_triage_run" => {
                reject_unknown_keys(args, &["limit", "dry_run"])?;
                let limit = optional_usize_range(args, "limit", 1, MAX_TRIAGE_LIMIT)?.unwrap_or(10);
                let dry_run = optional_bool(args, "dry_run")?.unwrap_or(false);
                Ok(self.require_workspace().and_then(|paths| {
                    execute_triage_run_with_socket(
                        paths,
                        self.app_control_socket.as_deref(),
                        limit,
                        dry_run,
                    )
                }))
            }
            "m3_feynman_round" => {
                reject_unknown_keys(args, &["scope", "round", "answer", "lang", "draft_metrics"])?;
                let scope = parse_mcp_feynman_scope(args, "scope")?;
                let round_num = optional_usize_range(args, "round", 1, 3)?.ok_or_else(|| {
                    JsonRpcError::invalid_params("argument `round` (1..=3) is required")
                })?;
                let round = FeynmanRound::from_u8(round_num as u8).ok_or_else(|| {
                    JsonRpcError::invalid_params("argument `round` must be 1, 2, or 3")
                })?;
                let answer = require_non_empty_string(args, "answer")?;
                let lang = match optional_trimmed_string(args, "lang")? {
                    Some(raw) => parse_ui_lang(&raw)
                        .map_err(|err| JsonRpcError::invalid_params(format!("{err:#}")))?,
                    None => app_config::read_ui_language(),
                };
                let draft_metrics = match args.get("draft_metrics") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(_) => required_string_array(args, "draft_metrics")?,
                };
                Ok(self.require_workspace().and_then(|paths| {
                    execute_feynman_round(paths, &scope, round, &answer, lang, &draft_metrics)
                }))
            }
            "m3_app_navigate" => {
                reject_unknown_keys(args, &["tab", "ticker", "industry", "timeout_secs"])?;
                let tab = match optional_trimmed_string(args, "tab")? {
                    Some(raw) => Some(
                        parse_workspace_tab(&raw)
                            .map_err(|err| JsonRpcError::invalid_params(format!("{err:#}")))?,
                    ),
                    None => None,
                };
                let ticker = optional_string_allow_empty(args, "ticker")?.map(|s| {
                    let t = s.trim();
                    if t.is_empty() {
                        String::new()
                    } else {
                        t.to_ascii_uppercase()
                    }
                });
                let industry = optional_trimmed_string(args, "industry")?;
                if tab.is_none() && ticker.is_none() && industry.is_none() {
                    return Err(JsonRpcError::invalid_params(
                        "m3_app_navigate requires at least one of `tab`, `ticker`, or `industry`",
                    ));
                }
                let timeout_secs = optional_app_timeout_secs(args)?;
                Ok(execute_app_control_at(
                    self.app_control_socket.as_deref(),
                    &AppControlRequest::Navigate {
                        tab,
                        ticker,
                        industry,
                    },
                    timeout_secs,
                ))
            }
            "m3_app_alan" => {
                reject_unknown_keys(
                    args,
                    &[
                        "mode",
                        "tab",
                        "scope",
                        "pin",
                        "anchor_label",
                        "prompt",
                        "submit",
                        "timeout_secs",
                    ],
                )?;
                let mode = match optional_trimmed_string(args, "mode")? {
                    Some(raw) => Some(
                        parse_alan_stage_mode(&raw)
                            .map_err(|err| JsonRpcError::invalid_params(format!("{err:#}")))?,
                    ),
                    None => None,
                };
                let tab = match optional_trimmed_string(args, "tab")? {
                    Some(raw) => Some(
                        parse_alan_canvas_tab(&raw)
                            .map_err(|err| JsonRpcError::invalid_params(format!("{err:#}")))?,
                    ),
                    None => None,
                };
                let scope = match optional_trimmed_string(args, "scope")? {
                    Some(raw) => {
                        let parsed = parse_alan_scope(&raw)
                            .map_err(|err| JsonRpcError::invalid_params(format!("{err:#}")))?;
                        Some(format_alan_scope_token(&parsed))
                    }
                    None => None,
                };
                let pin = optional_bool(args, "pin")?;
                let anchor_label = optional_trimmed_string(args, "anchor_label")?;
                let prompt = optional_trimmed_string(args, "prompt")?;
                let submit = optional_bool(args, "submit")?.unwrap_or(false);
                if mode.is_none()
                    && tab.is_none()
                    && scope.is_none()
                    && pin.is_none()
                    && anchor_label.is_none()
                    && prompt.is_none()
                    && !submit
                {
                    return Err(JsonRpcError::invalid_params(
                        "m3_app_alan requires at least one state field or `submit: true`",
                    ));
                }
                let timeout_secs = optional_app_timeout_secs(args)?;
                Ok(execute_app_control_at(
                    self.app_control_socket.as_deref(),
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
                ))
            }
            "m3_app_action" => {
                reject_unknown_keys(args, &["action", "ticker", "timeout_secs"])?;
                let action = require_non_empty_string(args, "action")?.to_ascii_lowercase();
                let ticker =
                    optional_trimmed_string(args, "ticker")?.map(|t| t.to_ascii_uppercase());
                let timeout_secs = optional_app_timeout_secs(args)?;
                Ok(execute_app_control_at(
                    self.app_control_socket.as_deref(),
                    &AppControlRequest::TriggerAction { action, ticker },
                    timeout_secs,
                ))
            }
            "m3_app_screenshot" => {
                reject_unknown_keys(args, &["output_path", "timeout_secs"])?;
                let output_path = require_non_empty_string(args, "output_path")?;
                let timeout_secs = optional_app_timeout_secs(args)?;
                Ok(execute_app_control_at(
                    self.app_control_socket.as_deref(),
                    &AppControlRequest::Screenshot { output_path },
                    timeout_secs,
                ))
            }
            "m3_today" => {
                reject_unknown_keys(args, &[])?;
                Ok(self.require_workspace().and_then(|paths| {
                    let queue = m3_core::today_review::build_today_review_from_workspace_read_only(
                        paths,
                        m3_core::store::now_ms(),
                    )?;
                    Ok(json!({
                        "schema_version": 1,
                        "ok": true,
                        "data": queue,
                    }))
                }))
            }
            "m3_evidence_list" => {
                reject_unknown_keys(args, &["ticker"])?;
                let ticker = optional_trimmed_string(args, "ticker")?;
                let mut cli_args = vec!["list".to_owned()];
                if let Some(t) = ticker {
                    cli_args.push(t);
                }
                Ok(self
                    .require_workspace()
                    .and_then(|paths| crate::evidence_cmd::cmd_evidence(paths, &cli_args)))
            }
            "m3_understanding_show" => {
                reject_unknown_keys(args, &["ticker", "version"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                let version = optional_usize_range(args, "version", 1, usize::MAX)?;
                let mut cli_args = vec!["show".to_owned(), ticker];
                if let Some(v) = version {
                    cli_args.push("--version".to_owned());
                    cli_args.push(v.to_string());
                }
                Ok(self.require_workspace().and_then(|paths| {
                    crate::understanding_cmd::cmd_understanding(paths, &cli_args)
                }))
            }
            "m3_valuation_show" => {
                reject_unknown_keys(args, &["ticker", "price"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                let price = optional_decimal_any(args, "price")?;
                let mut cli_args = vec!["show".to_owned(), ticker];
                if let Some(p) = price {
                    cli_args.push("--price".to_owned());
                    cli_args.push(p.normalize().to_string());
                }
                Ok(self
                    .require_workspace()
                    .and_then(|paths| crate::valuation_plan_cmd::cmd_valuation(paths, &cli_args)))
            }
            "m3_monitor_status" => {
                reject_unknown_keys(args, &["ticker"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                Ok(self.require_workspace().and_then(|paths| {
                    let parsed = m3_core::Ticker::parse(&ticker)?.into_inner();
                    let conditions =
                        m3_core::operating_monitor::list_operating_conditions(paths, &parsed)?;
                    let latest_report =
                        m3_core::operating_monitor::load_latest_operating_report(paths, &parsed)?;
                    let evaluation_state = match latest_report.as_ref() {
                        None => "unevaluated",
                        Some(report)
                            if !report.active_challenges.is_empty()
                                || report.results.iter().any(|r| {
                                    matches!(
                                        r.verdict,
                                        m3_core::operating_monitor::OperatingConditionVerdict::PremiseChallenged { .. }
                                    )
                                }) =>
                        {
                            "premise_challenged"
                        }
                        Some(report)
                            if report.results.iter().any(|r| {
                                matches!(
                                    r.verdict,
                                    m3_core::operating_monitor::OperatingConditionVerdict::NeedsManualVerification { .. }
                                )
                            }) =>
                        {
                            "needs_manual_verification"
                        }
                        Some(report) if report.results.is_empty() => "unevaluated",
                        Some(_) => "intact",
                    };
                    Ok(json!({
                        "schema_version": 1,
                        "ok": true,
                        "data": {
                            "ticker": parsed,
                            "conditions": conditions,
                            "evaluation_state": evaluation_state,
                            "latest_report": latest_report,
                        }
                    }))
                }))
            }
            "m3_compare" => {
                reject_unknown_keys(
                    args,
                    &[
                        "amount",
                        "start",
                        "end",
                        "plan_a",
                        "plan_a_version",
                        "alt_b",
                        "benchmark",
                        "inputs",
                    ],
                )?;
                let amount = optional_decimal_any(args, "amount")?
                    .ok_or_else(|| JsonRpcError::invalid_params("argument `amount` is required"))?;
                let start = require_non_empty_string(args, "start")?;
                let end = require_non_empty_string(args, "end")?;
                let plan_a = require_non_empty_string(args, "plan_a")?;
                let alt_b = require_non_empty_string(args, "alt_b")?;
                let inputs = require_non_empty_string(args, "inputs")?;
                let plan_a_version = optional_usize_range(args, "plan_a_version", 1, usize::MAX)?;
                let benchmark = optional_trimmed_string(args, "benchmark")?;
                let mut cli_args = vec![
                    "capital".to_owned(),
                    "--amount".to_owned(),
                    amount.normalize().to_string(),
                    "--start".to_owned(),
                    start,
                    "--end".to_owned(),
                    end,
                    "--plan-a".to_owned(),
                    plan_a,
                    "--alt-b".to_owned(),
                    alt_b,
                    "--inputs".to_owned(),
                    inputs,
                ];
                if let Some(v) = plan_a_version {
                    cli_args.push("--plan-a-version".to_owned());
                    cli_args.push(v.to_string());
                }
                if let Some(b) = benchmark {
                    cli_args.push("--benchmark".to_owned());
                    cli_args.push(b);
                }
                Ok(self
                    .require_workspace()
                    .and_then(|paths| crate::compare_cmd::cmd_compare(paths, &cli_args)))
            }
            "m3_app_snapshot" => {
                reject_unknown_keys(args, &["timeout_secs"])?;
                let timeout_secs = optional_app_timeout_secs(args)?;
                Ok(crate::alan_cmd::execute_app_snapshot_at(
                    self.app_control_socket.as_deref(),
                    &nsh_ui_agent::AgentSnapshotOptions::default(),
                    timeout_secs,
                ))
            }
            "m3_app_query" => {
                reject_unknown_keys(
                    args,
                    &[
                        "within",
                        "text",
                        "component",
                        "role",
                        "section",
                        "timeout_secs",
                    ],
                )?;
                let component_arg = optional_trimmed_string(args, "component")?;
                let role_arg = optional_trimmed_string(args, "role")?;
                if let (Some(c), Some(r)) = (&component_arg, &role_arg)
                    && c != r
                {
                    return Err(JsonRpcError::invalid_params(
                        "conflicting `component` and `role` alias values; pass only `component`",
                    ));
                }
                let options = nsh_ui_agent::AgentQueryOptions {
                    within: optional_trimmed_string(args, "within")?,
                    text: optional_trimmed_string(args, "text")?,
                    component: component_arg.or(role_arg),
                    section: optional_trimmed_string(args, "section")?,
                    ..nsh_ui_agent::AgentQueryOptions::default()
                };
                let timeout_secs = optional_app_timeout_secs(args)?;
                Ok(crate::alan_cmd::execute_app_query_at(
                    self.app_control_socket.as_deref(),
                    &options,
                    timeout_secs,
                ))
            }
            "m3_app_act" => {
                reject_unknown_keys(
                    args,
                    &["ref", "action", "args", "confirm_token", "timeout_secs"],
                )?;
                let target_ref = require_non_empty_string(args, "ref")?;
                let action = require_non_empty_string(args, "action")?;
                let step_args = match args.get("args") {
                    None | Some(Value::Null) => None,
                    Some(Value::Array(items)) => Some(items.clone()),
                    Some(_) => {
                        return Err(JsonRpcError::invalid_params(
                            "argument `args` must be a JSON array",
                        ));
                    }
                };
                let confirm_token = optional_trimmed_string(args, "confirm_token")?;
                let timeout_secs = optional_app_timeout_secs(args)?;
                let mut step = nsh_ui_agent::AgentStep::new(target_ref, action);
                if let Some(items) = step_args {
                    step = step.with_args(items);
                }
                if let Some(tok) = confirm_token {
                    step = step.with_confirm_token(tok);
                }
                let params = nsh_ui_agent::ActParams {
                    steps: vec![step],
                    continue_on_error: false,
                };
                Ok(crate::alan_cmd::execute_app_act_at(
                    self.app_control_socket.as_deref(),
                    &params,
                    timeout_secs,
                ))
            }
            "m3_watchlist_remove" => {
                reject_unknown_keys(args, &["ticker"])?;
                let ticker = require_non_empty_string(args, "ticker")?;
                Ok(self.require_workspace().and_then(|paths| {
                    crate::alan_cmd::execute_watchlist_remove_with_socket(
                        paths,
                        self.app_control_socket.as_deref(),
                        &ticker,
                    )
                }))
            }
            unknown => Err(JsonRpcError::invalid_params(format!(
                "unknown tool `{unknown}`"
            ))),
        }
    }

    fn require_workspace(&self) -> Result<&WorkspacePaths> {
        self.workspace
            .as_ref()
            .map_err(|msg| anyhow::anyhow!("{msg}"))
    }
}

/// CLI entrypoint for `m3 mcp [--workspace <PATH>] [--read-only]`.
pub fn run_cli_mcp(args: &[String]) -> Result<i32> {
    let mut workspace_override: Option<PathBuf> = None;
    let mut read_only = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--workspace" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--workspace requires a directory path")?;
                ensure!(!raw.trim().is_empty(), "--workspace path must not be empty");
                workspace_override = Some(PathBuf::from(raw));
            }
            "--read-only" => read_only = true,
            other => anyhow::bail!("unknown mcp flag: {other}"),
        }
        i += 1;
    }

    let mut server = McpServer::from_env_with_mode(workspace_override, read_only)?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = BufWriter::new(stdout.lock());
    server.serve_io(reader, writer)?;
    Ok(0)
}

fn handle_ping(params: Option<&Value>) -> std::result::Result<Value, JsonRpcError> {
    match params {
        None | Some(Value::Null) => Ok(json!({})),
        Some(Value::Object(map)) if map.is_empty() => Ok(json!({})),
        Some(Value::Object(_)) => Ok(json!({})),
        Some(_) => Err(JsonRpcError::invalid_params(
            "ping params must be an object or null",
        )),
    }
}

fn tool_call_result(domain_result: Result<Value>) -> Value {
    match domain_result {
        Ok(value) => {
            let is_error = value.get("ok").and_then(Value::as_bool) == Some(false);
            let text = serde_json::to_string(&value).unwrap_or_else(|_| value.to_string());
            json!({
                "content": [{
                    "type": "text",
                    "text": text,
                }],
                "isError": is_error,
            })
        }
        Err(err) => {
            let payload = crate::error_payload(&err);
            let text = serde_json::to_string(&payload).unwrap_or_else(|_| payload.to_string());
            json!({
                "content": [{
                    "type": "text",
                    "text": text,
                }],
                "isError": true,
            })
        }
    }
}

fn error_response(id: Value, err: JsonRpcError) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": err.to_value(),
    })
}

fn is_valid_jsonrpc_id(v: &Value) -> bool {
    matches!(v, Value::String(_) | Value::Number(_) | Value::Null)
}

mod definitions;
mod params;
#[cfg(test)]
mod tests;

use definitions::is_action_tool_name;
pub use definitions::{read_only_tool_definitions, tool_definitions};
use params::*;

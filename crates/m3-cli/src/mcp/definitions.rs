use super::*;

pub(super) fn read_only_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

pub(super) fn action_annotations(idempotent: bool, open_world: bool) -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": idempotent,
        "openWorldHint": open_world,
    })
}

pub(super) fn tool_def(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": read_only_annotations(),
    })
}

pub(super) fn action_tool_def(
    name: &str,
    description: &str,
    input_schema: Value,
    idempotent: bool,
    open_world: bool,
) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": action_annotations(idempotent, open_world),
    })
}

pub(super) fn is_action_tool_name(name: &str) -> bool {
    tool_definitions().into_iter().any(|t| {
        t.get("name").and_then(Value::as_str) == Some(name)
            && t.get("annotations")
                .and_then(|a| a.get("readOnlyHint"))
                .and_then(Value::as_bool)
                == Some(false)
    })
}

/// Return only read-only (`annotations.readOnlyHint == true`) M3 MCP tool definitions.
pub fn read_only_tool_definitions() -> Vec<Value> {
    tool_definitions()
        .into_iter()
        .filter(|t| {
            t.get("annotations")
                .and_then(|a| a.get("readOnlyHint"))
                .and_then(Value::as_bool)
                == Some(true)
        })
        .collect()
}

pub(super) fn empty_object_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false,
    })
}

/// Return the canonical list of 40 full-capability M3 MCP tool definitions (24 read-only + 16 controlled action/Alan/desktop tools).
pub fn tool_definitions() -> Vec<Value> {
    vec![
        tool_def(
            "m3_status",
            "Get Circle watchlist summary, Strike Zone statuses, benchmark price, sync freshness, and paper decision journal balance (read-only).",
            empty_object_schema(),
        ),
        tool_def(
            "m3_doctor",
            "Diagnose M3 binary version, config, workspace, DuckDB lakehouse counts, storage footprint, and host tools (read-only; works without an initialized workspace).",
            empty_object_schema(),
        ),
        tool_def(
            "m3_report",
            "Compute and return the deterministic Charlie Calculator MungerReport (rust_decimal ROIC, Strict Owner Earnings = OCF - CapEx - SBC, reverse valuation, Strike Price, warnings, and XBRL provenance) for a watchlist ticker. Supports compact `summary`, `years`, and `no_provenance` projections.",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Stock ticker symbol in the Circle watchlist (e.g. AAPL, MCO)."
                    },
                    "summary": {
                        "type": "boolean",
                        "default": false,
                        "description": "Return only compact valuation, 5Y averages, status, and warning codes."
                    },
                    "years": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "description": "Keep only the most recent N annual rows."
                    },
                    "no_provenance": {
                        "type": "boolean",
                        "default": false,
                        "description": "Omit XBRL provenance_summary rows to reduce response size."
                    }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_dossier",
            "Load a company's human-agent interrogation dossier (AI cross-disciplinary draft, 5-year pre-mortem, and human_judgment fields) read-only. Never mutates human_judgment.",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Stock ticker symbol (e.g. AAPL, MCO)."
                    }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_universe_status",
            "Show L0 full-US DuckDB/Parquet lakehouse summary counts (companies, annual/TTM facts, price pool, sync timestamps). Returns zeros if not yet synced.",
            empty_object_schema(),
        ),
        tool_def(
            "m3_universe_screen",
            "Screen and rank companies in the local L0 DuckDB lakehouse by deterministic financial quality metrics (ROIC, SBC/OCF, 3Y share dilution, net debt / Owner Earnings, Strike Zone).",
            json!({
                "type": "object",
                "properties": {
                    "min_roic": {
                        "type": "number",
                        "description": "Minimum 5-year average ROIC (%). Range: -10000 to 100000."
                    },
                    "max_sbc_ocf": {
                        "type": "number",
                        "description": "Maximum SBC / OCF (%). Range: -10000 to 100000."
                    },
                    "max_share_change_3y": {
                        "type": "number",
                        "description": "Maximum 3-year share count change (%). Range: -10000 to 100000."
                    },
                    "max_net_debt_to_oe": {
                        "type": "number",
                        "description": "Maximum Net Debt / Strict Owner Earnings ratio. Range: -10000 to 100000."
                    },
                    "min_years": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 20,
                        "description": "Minimum years of SEC financial data (1..=20)."
                    },
                    "exclude_financials": {
                        "type": "boolean",
                        "default": true,
                        "description": "Exclude SIC 6000-6799 financials (default: true)."
                    },
                    "positive_oe_only": {
                        "type": "boolean",
                        "default": false,
                        "description": "Require positive Strict Owner Earnings."
                    },
                    "price_pool_only": {
                        "type": "boolean",
                        "default": false,
                        "description": "Require a latest daily price snapshot."
                    },
                    "strike_only": {
                        "type": "boolean",
                        "default": false,
                        "description": "Filter to companies inside the Strike Zone."
                    },
                    "query": {
                        "type": "string",
                        "description": "Case-insensitive ticker, company name, or SIC filter."
                    },
                    "sort": {
                        "type": "string",
                        "enum": [
                            "quality",
                            "roic",
                            "fcf_yield",
                            "distance",
                            "share_change",
                            "sbc_ocf",
                            "price",
                            "strike",
                            "warnings",
                            "ticker",
                            "name",
                            "sic",
                            "oe"
                        ],
                        "default": "quality",
                        "description": "Sort column (default: quality)."
                    },
                    "sort_asc": {
                        "type": "boolean",
                        "default": false,
                        "description": "Sort ascending when true, descending when false (default: false)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 5000,
                        "default": 200,
                        "description": "Maximum rows returned (1..=5000, default: 200)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_universe_peers",
            "Compare a company against its SIC peers in the local L0 DuckDB lakehouse (ROIC, gross margin, and strict FCF yield percentiles plus top peers).",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Target stock ticker symbol (e.g. MCO, ADSK)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "default": 15,
                        "description": "Maximum peer rows returned (1..=200, default: 15)."
                    }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_universe_similar",
            "Hybrid deterministic financial hard-filter + 256d cosine/BM25 semantic similarity search across local L1 SEC doc_chunks.",
            json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Natural-language moat/business query, or a ticker symbol when as_ticker is true."
                    },
                    "as_ticker": {
                        "type": "boolean",
                        "default": false,
                        "description": "Treat query as a ticker symbol in the lakehouse rather than free text."
                    },
                    "min_roic": {
                        "type": "number",
                        "description": "Minimum 5-year average ROIC (%). Range: -10000 to 100000."
                    },
                    "max_sbc_ocf": {
                        "type": "number",
                        "description": "Maximum SBC / OCF (%). Range: -10000 to 100000."
                    },
                    "exclude_financials": {
                        "type": "boolean",
                        "default": true,
                        "description": "Exclude SIC 6000-6799 financials (default: true)."
                    },
                    "positive_oe_only": {
                        "type": "boolean",
                        "default": false,
                        "description": "Require positive Strict Owner Earnings."
                    },
                    "price_pool_only": {
                        "type": "boolean",
                        "default": false,
                        "description": "Require a latest daily price snapshot."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "default": 20,
                        "description": "Maximum similarity hits returned (1..=200, default: 20)."
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_inbox_list",
            "List L1 event-driven research signals (discovery, ripple, strike, red_flag) with traceable filing evidence from DuckDB (read-only).",
            json!({
                "type": "object",
                "properties": {
                    "status": {
                        "type": "string",
                        "enum": ["all", "unread", "researching", "watch", "too_hard", "archived"],
                        "default": "all",
                        "description": "Filter by signal status (default: all)."
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["discovery", "ripple", "strike", "red_flag"],
                        "description": "Optional signal kind filter."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 5000,
                        "default": 50,
                        "description": "Maximum signals returned (1..=5000, default: 50)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_industry_list",
            "List all saved Industry Research Studio profiles (slug, status, SIC codes, bound tickers, valuation anchor, Feynman progress).",
            empty_object_schema(),
        ),
        tool_def(
            "m3_industry_show",
            "Load a full Industry Research Studio profile JSON and its Markdown primer (read-only).",
            json!({
                "type": "object",
                "properties": {
                    "slug": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Industry profile slug (e.g. enterprise-cad-software)."
                    }
                },
                "required": ["slug"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_budget_status",
            "Inspect monthly/per-run L2 Alan Deep Research budget limits, current month token/USD usage, and remaining auto-trigger quota.",
            empty_object_schema(),
        ),
        tool_def(
            "m3_themes_list",
            "Read saved commercial archetype theme clusters from workbench/themes.json (read-only).",
            empty_object_schema(),
        ),
        tool_def(
            "m3_storage_status",
            "Inspect local disk usage across M3's 5 storage buckets (including protected personal_workbench). Read-only; never deletes personal_workbench.",
            empty_object_schema(),
        ),
        tool_def(
            "m3_briefing_latest",
            "Fetch the latest persisted calm Circle briefing (Strike Radar, Filing & Red-Flag Delta, Alan L1.5 Watchdog Hits) from DuckDB (read-only).",
            json!({
                "type": "object",
                "properties": {
                    "period": {
                        "type": "string",
                        "enum": ["daily", "weekly"],
                        "description": "Optional briefing cadence filter (daily or weekly)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_briefing_list",
            "List persisted calm Circle briefings newest-first from DuckDB (read-only).",
            json!({
                "type": "object",
                "properties": {
                    "period": {
                        "type": "string",
                        "enum": ["daily", "weekly"],
                        "description": "Optional briefing cadence filter (daily or weekly)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "default": 10,
                        "description": "Maximum briefings returned (1..=50, default: 10)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_triage_list",
            "List persisted L1.5 Circle Filing Watchdog triage evaluations and daily triage quota status from DuckDB (read-only).",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "description": "Optional stock ticker symbol filter (e.g. MCO)."
                    },
                    "verdict": {
                        "type": "string",
                        "enum": ["noise", "material", "falsification_alert", "needs_verification"],
                        "description": "Optional Watchdog triage verdict filter."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 50,
                        "description": "Maximum triage records returned (1..=100, default: 50)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_alan_status",
            "Read Alan's active connection profile summary (default profile, provider, model, non-secret hint) without exposing secrets (read-only).",
            empty_object_schema(),
        ),
        tool_def(
            "m3_alan_session_show",
            "Load persisted Alan interrogation session messages for a scope (`company:TICKER|industry:SLUG|briefing:latest|portfolio`) read-only.",
            json!({
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "minLength": 1,
                        "description": "AlanScope (`company:TICKER`, `industry:SLUG`, `briefing:latest`, or `portfolio`)."
                    }
                },
                "required": ["scope"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_journal_list",
            "List paper decision journal entries, cash balance, and open paper positions (read-only).",
            empty_object_schema(),
        ),
        tool_def(
            "m3_memo_read",
            "Read a company's saved Living Research Memo (`workbench/memos/<TICKER>.md`) and Feynman Defense history (`workbench/memos/<TICKER>-feynman.md`) read-only.",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Stock ticker symbol (e.g. COST, MCO)."
                    }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_events_list",
            "List ingested L1 SEC filing / news events from DuckDB with optional ticker, event_type, and unprocessed filters (read-only).",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "description": "Optional stock ticker filter."
                    },
                    "event_type": {
                        "type": "string",
                        "description": "Optional event type filter (e.g. sec_8k, sec_10k)."
                    },
                    "unprocessed_only": {
                        "type": "boolean",
                        "default": false,
                        "description": "Filter to unprocessed events only."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 5000,
                        "default": 50,
                        "description": "Maximum events returned (1..=5000, default: 50)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_research_status",
            "List L2 Deep Research audit runs and monthly AI budget status, opportunistically reclaiming stale >= 15m running rows when RW DuckDB is free (read-only view).",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "description": "Optional stock ticker symbol filter."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "default": 20,
                        "description": "Maximum research runs returned (1..=500, default: 20)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_app_state",
            "Inspect the live state snapshot of the running M3 desktop window over local control IPC (read-only).",
            json!({
                "type": "object",
                "properties": {
                    "timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 120,
                        "default": 5,
                        "description": "IPC timeout in seconds (1..=120, default: 5)."
                    }
                },
                "additionalProperties": false
            }),
        ),
        action_tool_def(
            "m3_alan_test",
            "Probe an Alan LLM connection profile over the network and report HTTP status and latency.",
            json!({
                "type": "object",
                "properties": {
                    "profile_id": {
                        "type": "string",
                        "description": "Optional profile ID (defaults to active default profile)."
                    }
                },
                "additionalProperties": false
            }),
            true,
            true,
        ),
        action_tool_def(
            "m3_alan_ask",
            "Run a scoped Alan interrogation turn (`company:TICKER|industry:SLUG|briefing:latest|portfolio`), persist the bounded session, and return prose, Turing Tape, and verified InlineEvidenceCards.",
            json!({
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "minLength": 1,
                        "description": "AlanScope (`company:TICKER`, `industry:SLUG`, `briefing:latest`, or `portfolio`)."
                    },
                    "question": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Question to ask Alan within the selected scope."
                    },
                    "lang": {
                        "type": "string",
                        "enum": ["zh", "en"],
                        "description": "Optional response language override (defaults to configured UI language)."
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 600,
                        "default": 120,
                        "description": "Maximum seconds to wait for Alan reply (1..=600, default: 120)."
                    }
                },
                "required": ["scope", "question"],
                "additionalProperties": false
            }),
            false,
            true,
        ),
        action_tool_def(
            "m3_alan_session_clear",
            "Clear the persisted Alan interrogation session file for a scope without touching dossiers or human_judgment.",
            json!({
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "minLength": 1,
                        "description": "AlanScope (`company:TICKER`, `industry:SLUG`, `briefing:latest`, or `portfolio`)."
                    }
                },
                "required": ["scope"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
        action_tool_def(
            "m3_watchlist_add",
            "Add or update a company's Circle bucket (`core|in|watch|out|too_hard`), circle label, or Too Hard rationale in watchlist.json and DuckDB. Moving into `core`/`in` requires completed human Feynman verification (`FEYNMAN_GATE_REQUIRED`).",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Stock ticker symbol (e.g. COST, MCO)."
                    },
                    "bucket": {
                        "type": "string",
                        "enum": ["core", "in", "watch", "out", "too_hard"],
                        "default": "watch",
                        "description": "Target Circle bucket (default: watch)."
                    },
                    "name": {
                        "type": "string",
                        "description": "Optional company display name override."
                    },
                    "circle": {
                        "type": "string",
                        "description": "Optional circle/thesis label."
                    },
                    "reason": {
                        "type": "string",
                        "description": "Optional note or Too Hard rationale."
                    }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
        action_tool_def(
            "m3_sync",
            "Sync SEC EDGAR XBRL financials and Yahoo daily prices for the Circle watchlist (or a single ticker).",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "description": "Optional single ticker symbol to sync."
                    },
                    "prices_only": {
                        "type": "boolean",
                        "default": false,
                        "description": "Refresh daily prices only without fetching SEC XBRL."
                    }
                },
                "additionalProperties": false
            }),
            true,
            true,
        ),
        action_tool_def(
            "m3_inbox_triage",
            "Update an L1 signal status (`unread|researching|watch|too_hard|archived`) and optionally promote its primary_ticker to WATCH.",
            json!({
                "type": "object",
                "properties": {
                    "signal_id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Target signal_id in signal_inbox."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["unread", "researching", "watch", "too_hard", "archived"],
                        "description": "Target signal status."
                    },
                    "promote_watch": {
                        "type": "boolean",
                        "default": false,
                        "description": "Promote primary_ticker into watchlist WATCH bucket."
                    }
                },
                "required": ["signal_id", "status"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
        action_tool_def(
            "m3_journal_record",
            "Append a pre-committed paper decision journal entry (`wait|out|too_hard|paper_buy|paper_sell`). `paper_buy` requires completed human Feynman verification (`FEYNMAN_GATE_REQUIRED`). Never mutates human_judgment.",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Stock ticker symbol."
                    },
                    "action": {
                        "type": "string",
                        "enum": ["wait", "out", "too_hard", "paper_buy", "paper_sell"],
                        "description": "Paper decision action."
                    },
                    "note": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Pre-commitment thesis or wait rationale."
                    },
                    "shares": {
                        "type": ["number", "string"],
                        "description": "Optional share count (required for paper_buy / paper_sell)."
                    },
                    "falsification": {
                        "type": "string",
                        "description": "Optional falsification condition."
                    }
                },
                "required": ["ticker", "action", "note"],
                "additionalProperties": false
            }),
            false,
            false,
        ),
        action_tool_def(
            "m3_falsification_update",
            "Add, remove, or replace `human_judgment.falsification_metrics` on a dossier without ever modifying `feynman_checked_at`, `my_stance`, or `## Human Notes`.",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Stock ticker symbol."
                    },
                    "action": {
                        "type": "string",
                        "enum": ["add", "remove", "replace"],
                        "description": "Update operation: add | remove | replace."
                    },
                    "metric": {
                        "type": "string",
                        "description": "Falsification metric text (required when action is `add`)."
                    },
                    "index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "0-based index (required when action is `remove`)."
                    },
                    "metrics": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Replacement metrics list (required when action is `replace`)."
                    }
                },
                "required": ["ticker", "action"],
                "additionalProperties": false
            }),
            false,
            false,
        ),
        action_tool_def(
            "m3_research_run",
            "Run budget-gated L2 4-perspective Deep Research for a ticker and write `workbench/memos/<TICKER>.md` while preserving any `## Human Notes` footer.",
            json!({
                "type": "object",
                "properties": {
                    "ticker": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Stock ticker symbol."
                    },
                    "focus": {
                        "type": "string",
                        "description": "Optional research focus prompt."
                    },
                    "trigger": {
                        "type": "string",
                        "enum": ["manual", "inbox", "cli"],
                        "default": "cli",
                        "description": "Run trigger label (default: cli)."
                    }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
            false,
            true,
        ),
        action_tool_def(
            "m3_briefing_run",
            "Generate and persist a daily or weekly Circle briefing (with optional 0-token `--no-llm` mode).",
            json!({
                "type": "object",
                "properties": {
                    "period": {
                        "type": "string",
                        "enum": ["daily", "weekly"],
                        "default": "daily",
                        "description": "Briefing cadence: daily | weekly."
                    },
                    "no_llm": {
                        "type": "boolean",
                        "default": false,
                        "description": "Skip Alan executive summary (0 LLM tokens)."
                    }
                },
                "additionalProperties": false
            }),
            false,
            true,
        ),
        action_tool_def(
            "m3_triage_run",
            "Run L1.5 Circle Filing Watchdog triage against WATCH/CORE falsification metrics (respecting daily quota and supporting dry_run).",
            json!({
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 10,
                        "description": "Maximum pending signals to evaluate (1..=100, default: 10)."
                    },
                    "dry_run": {
                        "type": "boolean",
                        "default": false,
                        "description": "Preview without calling Alan or writing DuckDB."
                    }
                },
                "additionalProperties": false
            }),
            false,
            true,
        ),
        action_tool_def(
            "m3_feynman_round",
            "Run one Socratic Feynman Defense critique round (`1..=3`) for a company or industry scope. Never auto-signs `feynman_checked_at`.",
            json!({
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Feynman scope (`company:TICKER` or `industry:SLUG`)."
                    },
                    "round": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 3,
                        "description": "Feynman defense round number (1, 2, or 3)."
                    },
                    "answer": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Human investor's plain-language explanation for this round."
                    },
                    "lang": {
                        "type": "string",
                        "enum": ["zh", "en"],
                        "description": "Optional language override."
                    },
                    "draft_metrics": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional draft falsification metrics for company context."
                    }
                },
                "required": ["scope", "round", "answer"],
                "additionalProperties": false
            }),
            false,
            true,
        ),
        action_tool_def(
            "m3_app_navigate",
            "Navigate the running M3 desktop window to a workspace tab, company dossier (or `\"\"` to close), or industry study.",
            json!({
                "type": "object",
                "properties": {
                    "tab": {
                        "type": "string",
                        "enum": ["inbox", "universe", "industry", "baskets", "journal", "settings"],
                        "description": "Target workspace tab."
                    },
                    "ticker": {
                        "type": "string",
                        "description": "Company ticker to open (or empty string `\"\"` to close company overlay)."
                    },
                    "industry": {
                        "type": "string",
                        "description": "Industry profile slug to select."
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 120,
                        "default": 5,
                        "description": "IPC timeout in seconds (1..=120, default: 5)."
                    }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        action_tool_def(
            "m3_app_alan",
            "Configure the unified Alan Studio canvas (`closed|split|immersive`, `interrogate|feynman`, scope, pin lock, anchor, prompt, submit) in the running M3 desktop window.",
            json!({
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["closed", "split", "immersive"],
                        "description": "Alan stage mode."
                    },
                    "tab": {
                        "type": "string",
                        "enum": ["interrogate", "feynman"],
                        "description": "Alan canvas tab."
                    },
                    "scope": {
                        "type": "string",
                        "description": "AlanScope (`company:TICKER`, `industry:SLUG`, `briefing:latest`, `portfolio`)."
                    },
                    "pin": {
                        "type": "boolean",
                        "description": "Lock or unlock Alan auto-follow scope pin."
                    },
                    "anchor_label": {
                        "type": "string",
                        "description": "Optional UI anchor label."
                    },
                    "prompt": {
                        "type": "string",
                        "description": "Prompt text to pre-fill in Alan input."
                    },
                    "submit": {
                        "type": "boolean",
                        "default": false,
                        "description": "Submit the prompt immediately to Alan."
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 120,
                        "default": 5,
                        "description": "IPC timeout in seconds (1..=120, default: 5)."
                    }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        action_tool_def(
            "m3_app_action",
            "Trigger a named UI action (`toggle_sidebar`, `open_palette`, `close_palette`, `close_company`, `sync`, `refresh_briefing`, `reset_alan`, `deep_research`) in the running M3 desktop window.",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Action identifier."
                    },
                    "ticker": {
                        "type": "string",
                        "description": "Optional ticker parameter (used by `deep_research`)."
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 120,
                        "default": 5,
                        "description": "IPC timeout in seconds (1..=120, default: 5)."
                    }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            false,
            false,
        ),
        action_tool_def(
            "m3_app_screenshot",
            "Capture a PNG screenshot of the running M3 desktop window to `output_path` via local control IPC.",
            json!({
                "type": "object",
                "properties": {
                    "output_path": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Destination PNG file path."
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 120,
                        "default": 5,
                        "description": "IPC timeout in seconds (1..=120, default: 5)."
                    }
                },
                "required": ["output_path"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "m3_today",
            "Inspect the deterministic daily review queue (operating changes first, deduplicated, honest quiet state).",
            empty_object_schema(),
        ),
        tool_def(
            "m3_evidence_list",
            "List immutable EvidenceSnapshots in the workspace (optionally filtered by ticker).",
            json!({
                "type": "object",
                "properties": {
                    "ticker": { "type": "string", "description": "Optional stock ticker filter." }
                },
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_understanding_show",
            "Inspect a company's versioned owner understanding record and eligibility state (read-only).",
            json!({
                "type": "object",
                "properties": {
                    "ticker": { "type": "string", "minLength": 1, "description": "Stock ticker symbol." },
                    "version": { "type": "integer", "minimum": 1, "description": "Optional specific judgment version." }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_valuation_show",
            "Show deterministic valuation scenarios, willing price, and waiting plan status for a ticker.",
            json!({
                "type": "object",
                "properties": {
                    "ticker": { "type": "string", "minLength": 1, "description": "Stock ticker symbol." },
                    "price": { "type": ["number", "string"], "description": "Optional what-if price override." }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_monitor_status",
            "List defined operating monitor conditions and latest evaluation status for a ticker.",
            json!({
                "type": "object",
                "properties": {
                    "ticker": { "type": "string", "minLength": 1, "description": "Stock ticker symbol." }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_compare",
            "Compare a fixed-USD valuation waiting plan against an alternative ticker and benchmark over a historical window (read-only).",
            json!({
                "type": "object",
                "properties": {
                    "amount": { "type": ["number", "string"], "description": "Capital amount in USD." },
                    "start": { "type": "string", "minLength": 1, "description": "Start date YYYY-MM-DD." },
                    "end": { "type": "string", "minLength": 1, "description": "End date YYYY-MM-DD." },
                    "plan_a": { "type": "string", "minLength": 1, "description": "Plan A ticker." },
                    "plan_a_version": { "type": "integer", "minimum": 1, "description": "Optional Plan A version." },
                    "alt_b": { "type": "string", "minLength": 1, "description": "Alternative B ticker." },
                    "benchmark": { "type": "string", "description": "Optional benchmark ticker (default: SPY)." },
                    "inputs": { "type": "string", "minLength": 1, "description": "Path to local comparison inputs JSON." }
                },
                "required": ["amount", "start", "end", "plan_a", "alt_b", "inputs"],
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_app_snapshot",
            "Capture the `nsh-agent/0.3` semantic control snapshot (all 24 registered controls) from running M3.app over `control.sock`.",
            json!({
                "type": "object",
                "properties": {
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 120, "default": 5 }
                },
                "additionalProperties": false
            }),
        ),
        tool_def(
            "m3_app_query",
            "Query registered `nsh-agent/0.3` semantic controls in running M3.app by `within`, `text`, `component` (alias `role`), or `section`.",
            json!({
                "type": "object",
                "properties": {
                    "within": { "type": "string" },
                    "text": { "type": "string" },
                    "component": { "type": "string", "description": "Filter by `nsh-agent/0.3` component type (e.g. tabs, select, button)." },
                    "role": { "type": "string", "description": "Legacy alias for `component`." },
                    "section": { "type": "string" },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 120, "default": 5 }
                },
                "additionalProperties": false
            }),
        ),
        action_tool_def(
            "m3_app_act",
            "Invoke an `nsh-agent/0.3` semantic control action on running M3.app (`steps: [{ref, action, args?, confirmToken?}]`). Respects `--read-only` and two-phase `confirmToken`.",
            json!({
                "type": "object",
                "properties": {
                    "ref": { "type": "string", "minLength": 1, "description": "Control ID or label." },
                    "action": { "type": "string", "minLength": 1, "description": "Action name (e.g. select, open, setValue)." },
                    "args": { "type": "array", "description": "Optional JSON argument list for the action." },
                    "confirm_token": { "type": "string", "description": "Optional two-phase confirmToken returned by a gated step." },
                    "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 120, "default": 5 }
                },
                "required": ["ref", "action"],
                "additionalProperties": false
            }),
            false,
            false,
        ),
        action_tool_def(
            "m3_watchlist_remove",
            "Remove a ticker from `workbench/watchlist.json` and refresh DuckDB flags without deleting dossiers, memos, or journal entries.",
            json!({
                "type": "object",
                "properties": {
                    "ticker": { "type": "string", "minLength": 1, "description": "Stock ticker symbol to remove." }
                },
                "required": ["ticker"],
                "additionalProperties": false
            }),
            true,
            false,
        ),
    ]
}

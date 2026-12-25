#![deny(unsafe_code)]
#![deny(clippy::float_arithmetic)]
mod alan_cmd;
mod backup_cmd;
mod companion_cmd;
mod compare_cmd;
mod discovery_cmd;
mod error_codes;
mod evidence_cmd;
mod fileserver_cmd;
mod help;
mod lake_cmd;
pub mod lake_proxy;
mod ledger_cmd;
pub mod mcp;
mod monitor_cmd;
mod storage_cmd;
mod study_cmd;
mod today_cmd;
mod understanding_cmd;
mod valuation_plan_cmd;
use alan_cmd::*;
use anyhow::{Context, Result, ensure};
use lake_cmd::*;
pub use lake_proxy::execute_lake_write_direct;
use m3_core::{
    alan_connection, app_config,
    budget::{self, ThemesFile},
    industry,
    lake::LakeDb,
    lake_l2::DEFAULT_STALE_RESEARCH_RUN_MS,
    model::{
        Bucket, JournalAction, MungerReport, PriceSnapshot, StrikeZoneStatus, SyncStatusFile,
        parse_decimal_token,
    },
    storage,
    store::{self, WorkspacePaths},
    update::{self, ReleaseChannel, UpdateOptions, UpdateProgress, UpdateStage},
};
use rust_decimal::Decimal;
use serde_json::json;
use std::{
    io::{IsTerminal, Write as _},
    path::PathBuf,
    time::{Duration, Instant},
};
pub(crate) use storage_cmd::{cmd_storage, cmd_storage_with_updater};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Auto,
    Pretty,
    Compact,
}

fn extract_global_format(args: &[String]) -> (OutputFormat, Vec<String>) {
    let mut format = OutputFormat::Auto;
    let mut cleaned = Vec::with_capacity(args.len());
    let mut skip_next = false;
    for (idx, arg) in args.iter().enumerate() {
        if skip_next {
            cleaned.push(arg.clone());
            skip_next = false;
            continue;
        }
        match arg.as_str() {
            "--pretty" => {
                format = OutputFormat::Pretty;
                continue;
            }
            "--compact" | "--json" => {
                format = OutputFormat::Compact;
                continue;
            }
            _ => {}
        }
        if help::flag_takes_value(args, idx) {
            skip_next = true;
        }
        cleaned.push(arg.clone());
    }
    (format, cleaned)
}

fn maybe_handle_help(args: &[String], format: OutputFormat) -> Option<i32> {
    if args == ["-h"] || args == ["--help"] || args == ["help"] {
        print!("{}", help::render_root_help());
        return Some(0);
    }
    if args.first().map(String::as_str) == Some("help") {
        if let Some(topic) = args.get(1)
            && args.len() == 2
        {
            if let Some(doc) = help::render_command_help(topic) {
                print!("{doc}");
                return Some(0);
            }
            return Some(print_cli_result(
                Err(anyhow::anyhow!(
                    "unknown help topic `{topic}`; run 'm3 --help' to see available commands"
                )),
                format,
            ));
        }
        return Some(print_cli_result(
            Err(anyhow::anyhow!("usage: m3 help [COMMAND]")),
            format,
        ));
    }
    if args.len() >= 2
        && args[1..].iter().any(|a| a == "-h" || a == "--help")
        && let Some(doc) = help::render_command_help(&args[0])
    {
        print!("{doc}");
        return Some(0);
    }
    None
}

/// Dispatch CLI arguments (including `-h`/`--help`, `-V`/`--version`, standalone, and workspace commands),
/// print the output to stdout, and return the process exit code (`0` or `1`).
pub fn run_cli_args(args: &[String]) -> Result<i32> {
    let (format, forwarded) = extract_global_format(args);
    if forwarded == ["-V"] {
        println!("m3 {}", update::current_binary_version());
        return Ok(0);
    }
    if forwarded == ["--version"] {
        println!("m3 {}", update::current_long_version());
        return Ok(0);
    }
    if let Some(help_code) = maybe_handle_help(&forwarded, format) {
        return Ok(help_code);
    }
    if forwarded.first().map(String::as_str) == Some("mcp") {
        return mcp::run_cli_mcp(&forwarded[1..]);
    }
    if forwarded.first().map(String::as_str) == Some("fileserver") {
        return fileserver_cmd::run_cli_fileserver(&forwarded[1..]);
    }
    if forwarded.first().map(String::as_str) == Some("discovery") {
        let res = discovery_cmd::cmd_discovery_standalone(&forwarded[1..]);
        return Ok(print_cli_result(res, format));
    }
    if let Some(standalone) = run_standalone(&forwarded) {
        return Ok(print_cli_result(standalone, format));
    }
    let paths = WorkspacePaths::from_root(store::resolve_repo_root()?);
    Ok(print_cli_result(run(&paths, &forwarded), format))
}

pub(crate) use error_codes::error_payload;

fn print_cli_result(result: Result<serde_json::Value>, format: OutputFormat) -> i32 {
    let (value, code) = match result {
        Ok(val) => {
            let code = if val["ok"] == false { 1 } else { 0 };
            (val, code)
        }
        Err(err) => (error_payload(&err), 1),
    };
    let use_pretty = match format {
        OutputFormat::Pretty => true,
        OutputFormat::Compact => false,
        OutputFormat::Auto => std::io::stdout().is_terminal(),
    };
    if use_pretty {
        let formatted = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
        println!("{formatted}");
    } else {
        println!("{value}");
    }
    code
}

/// Execute standalone commands, returning `None` when a workspace is required.
pub fn run_standalone(args: &[String]) -> Option<Result<serde_json::Value>> {
    let (sub, rest) = args.split_first()?;
    match sub.as_str() {
        "version" => Some(cmd_version(rest)),
        "workspace" => Some(cmd_workspace(rest)),
        "update" => Some(cmd_update(rest)),
        "doctor" => Some(cmd_doctor(rest)),
        "app" => Some(cmd_app(rest)),
        "companion" => companion_cmd::standalone(rest),
        "alan" => match rest.first().map(String::as_str).unwrap_or("status") {
            "status" | "test" => Some(cmd_alan_standalone(rest)),
            _ => None,
        },
        "backup" => match rest.first().map(String::as_str) {
            Some("verify" | "restore") => Some(backup_cmd::cmd_backup_standalone(rest)),
            _ => None,
        },
        _ => None,
    }
}

pub fn run(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    if let Some(standalone) = run_standalone(args) {
        return standalone;
    }
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "status" => cmd_status(paths),
        "sync" => cmd_sync(paths, rest),
        "report" => cmd_report(paths, rest),
        "dossier" => cmd_dossier(paths, rest),
        "add" => cmd_add(paths, rest),
        "journal" => cmd_journal(paths, rest),
        "ledger" => ledger_cmd::cmd_ledger(paths, rest),
        "industry" => cmd_industry(paths, rest),
        "universe" => cmd_universe(paths, rest),
        "events" => cmd_events(paths, rest),
        "inbox" => cmd_inbox(paths, rest),
        "research" => cmd_research(paths, rest),
        "budget" => cmd_budget(paths, rest),
        "briefing" => cmd_briefing(paths, rest),
        "triage" => cmd_triage(paths, rest),
        "falsification" => cmd_falsification(paths, rest),
        "alan" => cmd_alan(paths, rest),
        "themes" => cmd_themes(paths, rest),
        "discovery" => discovery_cmd::cmd_discovery(paths, rest),
        "storage" => cmd_storage(paths, rest),
        "backup" => backup_cmd::cmd_backup(paths, rest),
        "evidence" => evidence_cmd::cmd_evidence(paths, rest),
        "understanding" => understanding_cmd::cmd_understanding(paths, rest),
        "valuation" => valuation_plan_cmd::cmd_valuation(paths, rest),
        "monitor" => monitor_cmd::cmd_monitor(paths, rest),
        "study" => study_cmd::cmd_study(paths, rest),
        "today" => today_cmd::cmd_today(paths, rest),
        "companion" => companion_cmd::cmd_companion(paths, rest),
        "compare" => compare_cmd::cmd_compare(paths, rest),
        "memo" => cmd_memo(paths, rest),
        "feynman" => cmd_feynman(paths, rest),
        "watchlist" => cmd_watchlist(paths, rest),
        "start" => cmd_start(paths, rest),
        _ => anyhow::bail!("unknown command `{sub}`; run 'm3 --help' to see available commands"),
    }
}

fn valid_report_price(report: &MungerReport, now_ms: u64) -> Option<&PriceSnapshot> {
    report.price.as_ref().filter(|p| {
        p.symbol.eq_ignore_ascii_case(&report.ticker)
            && m3_core::market::validate_quote_session(p, now_ms).is_ok()
    })
}
fn derive_report_status(report: &MungerReport, has_valid_price: bool) -> StrikeZoneStatus {
    m3_core::calculator::derive_strike_status(
        report.bucket,
        !report.annual_rows.is_empty(),
        has_valid_price,
        &report.warnings,
        report.fy_valuation.as_ref(),
        report.ttm_valuation.as_ref(),
    )
}
pub(crate) fn cmd_status(paths: &WorkspacePaths) -> Result<serde_json::Value> {
    let wl = store::load_watchlist(paths)?;
    let reports = store::load_or_compute_reports(paths)?;
    let journal = store::load_journal(paths)?;
    let sync_status: Option<SyncStatusFile> = store::read_json(&paths.sync_status_path()).ok();
    let now = store::now_ms();
    let benchmark = store::load_cached_price(paths, &wl.benchmark_symbol)
        .filter(|p| m3_core::market::validate_quote_session(p, now).is_ok());
    let summary: Vec<serde_json::Value> = reports
        .iter()
        .map(|r| {
            let valid_price = valid_report_price(r, now);
            let val = r.ttm_valuation.as_ref().or(r.fy_valuation.as_ref());
            let status = derive_report_status(r, valid_price.is_some());
            json!({
                "ticker": r.ticker,
                "name": r.name,
                "bucket": r.bucket,
                "status": status,
                "currency": r.currency,
                "price": valid_price.map(|p| p.price.normalize().to_string()),
                "strike_price": val.and_then(|v| v.strike_price.map(|s| s.normalize().to_string())),
                "distance_to_strike_pct": valid_price.and_then(|_| {
                    val.and_then(|v| v.distance_to_strike_pct.map(|d| format!("{:.2}", d)))
                }),
                "strict_fcf_yield_pct": valid_price.and_then(|_| {
                    val.and_then(|v| v.strict_fcf_yield_mcap_pct.map(|y| format!("{:.2}", y)))
                }),
                "roic_5y_avg_pct": r.roic_5y_avg_pct.map(|v| format!("{:.2}", v)),
                "warnings": r.warnings.len(),
            })
        })
        .collect();
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "workbench_root": paths.repo_root.display().to_string(),
            "benchmark": benchmark,
            "sync_status": sync_status,
            "companies": summary,
            "journal_entries": journal.entries.len(),
            "cash_balance": journal.cash_balance.normalize().to_string()
        }
    }))
}

fn cmd_sync(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<String> = None;
    let mut prices_only = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ticker" => {
                i += 1;
                ticker = Some(args.get(i).context("--ticker requires symbol")?.clone());
            }
            "--prices-only" => prices_only = true,
            other => anyhow::bail!("unknown sync flag: {other}"),
        }
        i += 1;
    }
    execute_sync(paths, ticker.as_deref(), prices_only)
}

pub(crate) fn execute_sync(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    prices_only: bool,
) -> Result<serde_json::Value> {
    let sync = store::sync_all(paths, ticker, prices_only)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": sync
    }))
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ReportOptions {
    pub summary: bool,
    pub years: Option<usize>,
    pub no_provenance: bool,
}

pub(crate) fn cmd_report(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sym = args
        .first()
        .context("usage: m3 report <TICKER> [--summary] [--years <N>] [--no-provenance]")?;
    let mut opts = ReportOptions::default();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--summary" => opts.summary = true,
            "--no-provenance" => opts.no_provenance = true,
            "--years" => {
                i += 1;
                let raw = args.get(i).context("--years requires a positive integer")?;
                let parsed: usize = raw
                    .parse()
                    .map_err(|e| anyhow::anyhow!("invalid --years integer value: {e}"))?;
                ensure!(parsed >= 1, "--years must be >= 1, got {parsed}");
                opts.years = Some(parsed);
            }
            other => anyhow::bail!("unknown report flag: {other}"),
        }
        i += 1;
    }
    execute_report(paths, sym, opts)
}

pub(crate) fn execute_report(
    paths: &WorkspacePaths,
    ticker: &str,
    opts: ReportOptions,
) -> Result<serde_json::Value> {
    let mut report = store::recompute_ticker(paths, ticker)?;
    let now = store::now_ms();
    if valid_report_price(&report, now).is_none() {
        report.price = None;
    }
    report.status = derive_report_status(&report, report.price.is_some());
    report.schema_version = 1;
    report.round_for_display();

    if let Some(years) = opts.years
        && report.annual_rows.len() > years
    {
        let drop_count = report.annual_rows.len() - years;
        report.annual_rows.drain(0..drop_count);
    }
    if opts.no_provenance {
        report.provenance_summary.clear();
    }

    if opts.summary {
        let active_val = report
            .ttm_valuation
            .as_ref()
            .or(report.fy_valuation.as_ref());
        let warning_codes: Vec<&str> = report.warnings.iter().map(|w| w.code.as_str()).collect();
        return Ok(json!({
            "schema_version": 1,
            "ok": true,
            "data": {
                "ticker": report.ticker,
                "name": report.name,
                "bucket": report.bucket,
                "currency": report.currency,
                "status": report.status,
                "latest_filing_end": report.latest_filing_end,
                "price": report.price.as_ref().map(|p| json!({
                    "price": p.price.normalize().to_string(),
                    "currency": p.currency,
                    "market_time_ms": p.market_time_ms,
                })),
                "roic_5y_avg_pct": report.roic_5y_avg_pct.map(|v| v.round_dp(4).normalize().to_string()),
                "gross_margin_5y_avg_pct": report.gross_margin_5y_avg_pct.map(|v| v.round_dp(4).normalize().to_string()),
                "net_debt_to_owner_earnings": report.net_debt_to_owner_earnings.map(|v| v.round_dp(4).normalize().to_string()),
                "valuation": active_val,
                "annual_years_count": report.annual_rows.len(),
                "warnings_count": report.warnings.len(),
                "warning_codes": warning_codes,
            }
        }));
    }

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": report
    }))
}

pub(crate) fn cmd_dossier(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sym = args.first().context("usage: m3 dossier <TICKER>")?;
    let dossier = store::load_dossier(paths, &sym.to_ascii_uppercase())?
        .with_context(|| format!("未找到 {sym} 的审讯档案"))?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": dossier
    }))
}

pub(crate) fn parse_bucket_token(raw: &str) -> Result<Bucket> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "core" | "in" => Ok(Bucket::Core),
        "watch" => Ok(Bucket::Watch),
        "out" => Ok(Bucket::Out),
        "too_hard" => Ok(Bucket::TooHard),
        _ => anyhow::bail!("invalid bucket {raw}; use core|in|watch|out|too_hard"),
    }
}

pub(crate) fn parse_journal_action_token(raw: &str) -> Result<JournalAction> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "wait" => Ok(JournalAction::Wait),
        "out" => Ok(JournalAction::Out),
        "too_hard" => Ok(JournalAction::TooHard),
        "paper_buy" => Ok(JournalAction::PaperBuy),
        "paper_sell" => Ok(JournalAction::PaperSell),
        _ => anyhow::bail!("invalid action {raw}"),
    }
}

fn cmd_add(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sym = args
        .first()
        .context("usage: m3 add <TICKER> --bucket core|in|watch|out|too_hard ...")?;
    let mut bucket = Bucket::Watch;
    let mut name: Option<String> = None;
    let mut circle: Option<String> = None;
    let mut reason: Option<String> = None;
    let mut gate = store::FeynmanGatePolicy::Enforce;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--bucket" => {
                i += 1;
                let raw = args.get(i).context("--bucket requires value")?;
                bucket = parse_bucket_token(raw)?;
            }
            "--name" => {
                i += 1;
                name = Some(args.get(i).context("--name requires value")?.clone());
            }
            "--circle" => {
                i += 1;
                circle = Some(args.get(i).context("--circle requires value")?.clone());
            }
            "--reason" => {
                i += 1;
                reason = Some(args.get(i).context("--reason requires value")?.clone());
            }
            "--allow-unverified-feynman" => {
                gate = store::FeynmanGatePolicy::HumanOverride;
            }
            other => anyhow::bail!("unknown add flag: {other}"),
        }
        i += 1;
    }

    execute_watchlist_add_with_gate(
        paths,
        None,
        sym,
        bucket,
        name.as_deref(),
        circle.as_deref(),
        reason.as_deref(),
        gate,
    )
}

pub(crate) fn execute_watchlist_add_with_socket(
    paths: &WorkspacePaths,
    socket_override: Option<&std::path::Path>,
    ticker: &str,
    bucket: Bucket,
    name: Option<&str>,
    circle: Option<&str>,
    reason: Option<&str>,
) -> Result<serde_json::Value> {
    execute_watchlist_add_with_gate(
        paths,
        socket_override,
        ticker,
        bucket,
        name,
        circle,
        reason,
        store::FeynmanGatePolicy::Enforce,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_watchlist_add_with_gate(
    paths: &WorkspacePaths,
    socket_override: Option<&std::path::Path>,
    ticker: &str,
    bucket: Bucket,
    name: Option<&str>,
    circle: Option<&str>,
    reason: Option<&str>,
    gate: store::FeynmanGatePolicy,
) -> Result<serde_json::Value> {
    let lake_handle = lake_proxy::prepare_watchlist_lake_write(
        paths,
        socket_override,
        "failed to open m3.duckdb before updating watchlist; watchlist.json was not modified",
    )?;

    let entry = store::add_or_update_company_with_cik_and_gate(
        paths, ticker, bucket, name, None, circle, reason, gate,
    )?;

    if let Some(handle) = lake_handle {
        handle
            .refresh_watchlist_flags(paths)
            .context("watchlist updated, but failed to refresh m3.duckdb watchlist flags")?;
    }

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": entry
    }))
}

fn cmd_journal(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => execute_journal_list(paths),
        "record" => {
            let mut ticker: Option<String> = None;
            let mut action: Option<JournalAction> = None;
            let mut note: Option<String> = None;
            let mut shares: Option<Decimal> = None;
            let mut falsification: Option<String> = None;
            let mut gate = store::FeynmanGatePolicy::Enforce;

            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--ticker" => {
                        i += 1;
                        ticker = Some(args.get(i).context("--ticker requires symbol")?.clone());
                    }
                    "--action" => {
                        i += 1;
                        let raw = args.get(i).context("--action requires value")?;
                        action = Some(parse_journal_action_token(raw)?);
                    }
                    "--note" => {
                        i += 1;
                        note = Some(args.get(i).context("--note requires text")?.clone());
                    }
                    "--shares" => {
                        i += 1;
                        let raw = args.get(i).context("--shares requires number")?;
                        let parsed = parse_decimal_token(raw)
                            .map_err(|e| anyhow::anyhow!("invalid --shares decimal value: {e}"))?;
                        shares = Some(parsed);
                    }
                    "--falsification" => {
                        i += 1;
                        falsification = Some(
                            args.get(i)
                                .context("--falsification requires text")?
                                .clone(),
                        );
                    }
                    "--allow-unverified-feynman" => {
                        gate = store::FeynmanGatePolicy::HumanOverride;
                    }
                    other => anyhow::bail!("unknown journal record flag: {other}"),
                }
                i += 1;
            }

            execute_journal_record_with_gate(
                paths,
                ticker.as_deref().context("--ticker is required")?,
                action.context("--action is required")?,
                note.as_deref().context("--note is required")?,
                shares,
                falsification.as_deref(),
                gate,
            )
        }
        _ => anyhow::bail!(
            "usage: m3 journal list | record --ticker SYM --action wait|out|too_hard|paper_buy|paper_sell --note ..."
        ),
    }
}

pub(crate) fn execute_journal_list(paths: &WorkspacePaths) -> Result<serde_json::Value> {
    let journal = store::load_journal(paths)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": journal
    }))
}

pub(crate) fn execute_journal_record(
    paths: &WorkspacePaths,
    ticker: &str,
    action: JournalAction,
    note: &str,
    shares: Option<Decimal>,
    falsification: Option<&str>,
) -> Result<serde_json::Value> {
    execute_journal_record_with_gate(
        paths,
        ticker,
        action,
        note,
        shares,
        falsification,
        store::FeynmanGatePolicy::Enforce,
    )
}

fn execute_journal_record_with_gate(
    paths: &WorkspacePaths,
    ticker: &str,
    action: JournalAction,
    note: &str,
    shares: Option<Decimal>,
    falsification: Option<&str>,
    gate: store::FeynmanGatePolicy,
) -> Result<serde_json::Value> {
    let entry = store::record_journal_entry_with_gate(
        paths,
        ticker,
        action,
        note,
        shares,
        falsification,
        gate,
    )?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": entry
    }))
}

const MAX_PRICES_TOP: usize = 1_000;
pub(crate) const MAX_SCREEN_LIMIT: usize = 5_000;
pub(crate) const MAX_PEERS_LIMIT: usize = 200;
pub(crate) const MAX_SIMILAR_LIMIT: usize = 200;
pub(crate) const MAX_L1_LIST_LIMIT: usize = 5_000;
pub(crate) const MAX_MIN_YEARS: usize = 20;
pub(crate) const MIN_FILTER_METRIC: i64 = -10_000;
pub(crate) const MAX_FILTER_METRIC: i64 = 100_000;

fn parse_decimal_flag(args: &[String], index: &mut usize, flag: &str) -> Result<Decimal> {
    *index += 1;
    let raw = args
        .get(*index)
        .with_context(|| format!("{flag} requires a numeric value"))?;
    let parsed = parse_decimal_token(raw)
        .map_err(|e| anyhow::anyhow!("invalid {flag} decimal value: {e}"))?;
    let min = Decimal::from(MIN_FILTER_METRIC);
    let max = Decimal::from(MAX_FILTER_METRIC);
    ensure!(
        parsed >= min && parsed <= max,
        "{flag} must be between {min} and {max}, got {parsed}"
    );
    Ok(parsed)
}

fn parse_usize_flag(
    args: &[String],
    index: &mut usize,
    flag: &str,
    min_value: usize,
    max_value: usize,
) -> Result<usize> {
    *index += 1;
    let raw = args
        .get(*index)
        .with_context(|| format!("{flag} requires an integer value"))?;
    let parsed = raw
        .trim()
        .parse::<usize>()
        .with_context(|| format!("invalid {flag} integer value: {raw}"))?;
    ensure!(
        parsed >= min_value && parsed <= max_value,
        "{flag} must be between {min_value} and {max_value}, got {parsed}"
    );
    Ok(parsed)
}

fn cmd_falsification(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let raw_ticker = args
        .first()
        .filter(|s| !s.starts_with('-'))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .context("usage: m3 falsification <TICKER> [list|add <TEXT>|remove <INDEX>]")?;
    let ticker = raw_ticker.to_ascii_uppercase();
    let action = args.get(1).map(String::as_str).unwrap_or("list");
    let rest = args.get(2..).unwrap_or(&[]);

    match action {
        "list" => {
            if let Some(unexpected) = rest.first() {
                anyhow::bail!("unexpected extra argument for falsification list: {unexpected}");
            }
            let dossier = store::load_or_init_dossier(paths, &ticker)?;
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
        "add" => {
            let text = rest
                .first()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .context("usage: m3 falsification <TICKER> add <TEXT>")?;
            if let Some(unexpected) = rest.get(1) {
                anyhow::bail!(
                    "unexpected extra argument `{unexpected}`; quote multi-word metric text"
                );
            }
            execute_falsification_update(paths, &ticker, "add", Some(text), None, None)
        }
        "remove" => {
            let idx_raw = rest
                .first()
                .context("usage: m3 falsification <TICKER> remove <INDEX>")?;
            if let Some(unexpected) = rest.get(1) {
                anyhow::bail!("unexpected extra argument for falsification remove: {unexpected}");
            }
            let index = idx_raw
                .trim()
                .parse::<usize>()
                .with_context(|| format!("invalid falsification metric index: {idx_raw}"))?;
            execute_falsification_update(paths, &ticker, "remove", None, Some(index), None)
        }
        other => anyhow::bail!(
            "unknown falsification action `{other}`; expected list | add <TEXT> | remove <INDEX>"
        ),
    }
}

fn cmd_themes(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "list" => cmd_themes_list(paths, rest),
        "sync" => cmd_themes_sync(paths, rest),
        _ => anyhow::bail!("usage: m3 themes <list|sync>"),
    }
}

pub(crate) fn cmd_themes_list(
    paths: &WorkspacePaths,
    args: &[String],
) -> Result<serde_json::Value> {
    if let Some(unexpected) = args.first() {
        anyhow::bail!("unknown themes list argument: {unexpected}");
    }
    let themes: ThemesFile = budget::load_themes(paths)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": themes
    }))
}

fn cmd_themes_sync(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    if let Some(unexpected) = args.first() {
        anyhow::bail!("unknown themes sync argument: {unexpected}");
    }
    let db = LakeDb::open_read_only_if_exists(paths)?
        .context("universe lake has not been synced yet; run `m3 universe sync` first")?;
    let themes = db.sync_and_load_themes(paths)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": themes
    }))
}

fn cmd_start(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut background = false;
    for arg in args {
        match arg.as_str() {
            "--background" => background = true,
            other => anyhow::bail!("unknown start flag: {other}; usage: m3 start [--background]"),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (paths, background);
        anyhow::bail!("start is only supported on macOS");
    }
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe()?;
        let bundled_app = exe
            .parent()
            .and_then(std::path::Path::parent)
            .and_then(std::path::Path::parent)
            .filter(|p| p.extension().is_some_and(|s| s == "app"))
            .map(PathBuf::from);
        let app = match bundled_app {
            Some(p) => p,
            None => {
                let installed = PathBuf::from("/Applications/M3.app");
                ensure!(
                    installed.exists(),
                    "start expects M3.app bundle or /Applications/M3.app"
                );
                installed
            }
        };
        let mut cmd = std::process::Command::new("/usr/bin/open");
        if background {
            cmd.arg("-g")
                .args(["--env", "NSH_AGENT_BACKGROUND=1"])
                .args(["--env", "M3_NSH_BACKGROUND=1"]);
        }
        ensure!(cmd.arg(&app).status()?.success(), "failed to launch M3.app");
        Ok(json!({
            "schema_version": 1,
            "ok": true,
            "data": {
                "launched": app.display().to_string(),
                "background": background,
                "workbench_root": paths.repo_root.display().to_string()
            }
        }))
    }
}

fn cmd_version(args: &[String]) -> Result<serde_json::Value> {
    if let Some(unexpected) = args.first().filter(|a| a.as_str() != "--json") {
        anyhow::bail!("unknown version argument: {unexpected}");
    }
    let (effective_channel, channel_source) = update::effective_channel();
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "version": update::current_binary_version(),
            "long_version": update::current_long_version(),
            "channel": update::current_binary_channel().as_str(),
            "effective_channel": effective_channel.as_str(),
            "channel_source": channel_source.as_str(),
            "commit": update::current_build_commit(),
            "target": update::semver::current_target_triple().ok(),
            "exe_path": std::env::current_exe().ok().map(|p| p.display().to_string()),
            "workspace_root": store::resolve_repo_root().ok().map(|p| p.display().to_string()),
        }
    }))
}

fn cmd_workspace(args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("show");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "show" => {
            if let Some(unexpected) = rest.first().filter(|a| a.as_str() != "--json") {
                anyhow::bail!("unknown workspace show argument: {unexpected}");
            }
            let cfg_path = app_config::config_path()?;
            let configured = app_config::read_app_config()?.and_then(|c| c.workspace_root);
            let resolved = store::resolve_repo_root()
                .ok()
                .map(|p| p.display().to_string());
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": {
                    "config_path": cfg_path.display().to_string(),
                    "configured_workspace_root": configured,
                    "resolved_workspace_root": resolved,
                }
            }))
        }
        "set" => {
            let target = rest
                .first()
                .filter(|s| !s.starts_with('-'))
                .context("usage: m3 workspace set <PATH>")?;
            if let Some(extra) = rest.get(1).filter(|a| a.as_str() != "--json") {
                anyhow::bail!("unexpected extra argument for workspace set: {extra}");
            }
            let saved = app_config::write_workspace_root(std::path::Path::new(target))?;
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": {
                    "config_path": app_config::config_path()?.display().to_string(),
                    "workspace_root": saved.display().to_string(),
                }
            }))
        }
        _ => anyhow::bail!("usage: m3 workspace [show | set <PATH>]"),
    }
}

fn update_stage_label(stage: UpdateStage) -> &'static str {
    match stage {
        UpdateStage::Resolving => "Resolving release",
        UpdateStage::Downloading => "Downloading archive",
        UpdateStage::Verifying => "Verifying SHA-256",
        UpdateStage::Extracting => "Extracting bundle",
        UpdateStage::Installing => "Installing app",
        UpdateStage::Completed => "Completed",
    }
}

#[allow(clippy::float_arithmetic)]
fn render_update_progress(progress: &UpdateProgress) -> String {
    const BAR_WIDTH: usize = 20;
    let clamped = progress.fraction.clamp(0.0, 1.0);
    let pct = (clamped * 100.0).round() as u32;
    let filled = ((clamped * BAR_WIDTH as f32).round() as usize).min(BAR_WIDTH);
    let empty = BAR_WIDTH.saturating_sub(filled);
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(empty));
    let label = update_stage_label(progress.stage);

    if progress.stage == UpdateStage::Downloading {
        let dl = storage::format_bytes(progress.downloaded_bytes);
        if let Some(total) = progress.total_bytes.filter(|t| *t > 0) {
            let tot = storage::format_bytes(total);
            return format!("[{bar}] {pct:>3}% · {label} ({dl} / {tot})");
        }
        return format!("[{bar}] {pct:>3}% · {label} ({dl})");
    }

    format!("[{bar}] {pct:>3}% · {label}")
}

fn cmd_update(args: &[String]) -> Result<serde_json::Value> {
    if args.first().map(String::as_str) == Some("channel") {
        let rest = args.get(1..).unwrap_or(&[]);
        return cmd_update_channel(rest);
    }

    let mut opts = UpdateOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => opts.check_only = true,
            "--force" => opts.force = true,
            "--no-cli-link" => opts.no_cli_link = true,
            "--json" => {}
            "--channel" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--channel requires `stable` or `beta`")?;
                opts.channel = Some(ReleaseChannel::parse(raw)?);
            }
            "--version" => {
                i += 1;
                let raw = args.get(i).context("--version requires a version string")?;
                opts.version = Some(raw.clone());
            }
            "--app-dir" => {
                i += 1;
                let raw = args.get(i).context("--app-dir requires a directory path")?;
                opts.app_dir = Some(PathBuf::from(raw));
            }
            "--bin-dir" => {
                i += 1;
                let raw = args.get(i).context("--bin-dir requires a directory path")?;
                opts.bin_dir = Some(PathBuf::from(raw));
            }
            "--manifest-url" => {
                i += 1;
                let raw = args.get(i).context("--manifest-url requires a URL")?;
                opts.manifest_url = Some(raw.clone());
            }
            other => anyhow::bail!(
                "unknown update argument `{other}`; usage: m3 update [--check] [--channel stable|beta] [--version VER] [--force] [--app-dir DIR] [--bin-dir DIR] [--no-cli-link] [--manifest-url URL] | channel [stable|beta]"
            ),
        }
        i += 1;
    }

    let report = if !opts.check_only && std::io::stderr().is_terminal() {
        let mut last_stage: Option<UpdateStage> = None;
        let mut last_draw: Option<Instant> = None;
        let mut drew_any = false;
        let result = update::run_update_with_progress(&opts, |progress| {
            let now = Instant::now();
            let stage_changed = last_stage != Some(progress.stage);
            let throttle_elapsed = last_draw
                .map(|prev| now.duration_since(prev) >= Duration::from_millis(80))
                .unwrap_or(true);
            if stage_changed || progress.stage == UpdateStage::Completed || throttle_elapsed {
                let line = render_update_progress(&progress);
                let mut err = std::io::stderr();
                let _ = write!(err, "\r\x1b[2K  {line}");
                let _ = err.flush();
                last_stage = Some(progress.stage);
                last_draw = Some(now);
                drew_any = true;
            }
        });
        if drew_any {
            let _ = writeln!(std::io::stderr());
        }
        result?
    } else {
        update::run_update(&opts)?
    };
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": report
    }))
}

fn cmd_update_channel(args: &[String]) -> Result<serde_json::Value> {
    let mut target: Option<ReleaseChannel> = None;
    for arg in args {
        if arg == "--json" {
            continue;
        }
        if arg.starts_with('-') {
            anyhow::bail!("unknown update channel flag: {arg}");
        }
        ensure!(
            target.is_none(),
            "unexpected extra argument `{arg}` for `m3 update channel [stable|beta]`"
        );
        target = Some(ReleaseChannel::parse(arg)?);
    }

    if let Some(ch) = target {
        update::channel::write_configured_channel(ch)?;
    }
    let status = update::channel::channel_status_report();
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": status
    }))
}

fn cmd_industry(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "list" => {
            if let Some(unexpected) = rest.first() {
                anyhow::bail!("unknown industry list argument: {unexpected}");
            }
            execute_industry_list(paths)
        }
        "show" => {
            let slug = rest
                .first()
                .filter(|s| !s.starts_with('-'))
                .context("usage: m3 industry show <SLUG>")?;
            if let Some(extra) = rest.get(1) {
                anyhow::bail!("unexpected extra argument for industry show: {extra}");
            }
            execute_industry_show(paths, slug)
        }
        _ => anyhow::bail!("usage: m3 industry [list | show <SLUG>]"),
    }
}

pub(crate) fn execute_industry_list(paths: &WorkspacePaths) -> Result<serde_json::Value> {
    let profiles = industry::list_industries(paths)?;
    let items = profiles
        .iter()
        .map(|p| {
            let feynman_done = p.feynman_checked.iter().filter(|&&done| done).count();
            let primer_path = paths.industry_primer_path(&p.slug);
            json!({
                "slug": p.slug,
                "title": p.title,
                "status": p.status,
                "sic_codes": p.sic_codes,
                "bound_tickers": p.bound_tickers,
                "valuation_anchor": p.valuation_anchor_label(),
                "feynman_done": feynman_done,
                "feynman_total": p.feynman_questions.len(),
                "has_primer": primer_path.exists(),
                "updated_at_ms": p.updated_at_ms,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "count": items.len(),
            "industries": items,
        }
    }))
}

pub(crate) fn execute_industry_show(
    paths: &WorkspacePaths,
    slug: &str,
) -> Result<serde_json::Value> {
    let profile = industry::load_industry(paths, slug)?;
    let primer_path = paths.industry_primer_path(&profile.slug);
    let primer_markdown = industry::load_industry_primer_md(paths, &profile.slug);
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "profile": profile,
            "primer_path": primer_path.exists().then(|| primer_path.display().to_string()),
            "primer_markdown": primer_markdown,
        }
    }))
}

fn binary_on_host(name: &str) -> Option<String> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|raw| std::env::split_paths(&raw).collect())
        .unwrap_or_default();
    for fallback in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let p = PathBuf::from(fallback);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let local_bin = PathBuf::from(home).join(".local/bin");
        if !dirs.contains(&local_bin) {
            dirs.push(local_bin);
        }
    }
    for dir in dirs {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate.display().to_string());
        }
    }
    None
}

fn cmd_doctor(args: &[String]) -> Result<serde_json::Value> {
    if let Some(unexpected) = args.first() {
        anyhow::bail!("unknown doctor argument: {unexpected}");
    }
    let resolved_paths = store::resolve_repo_root()
        .ok()
        .map(WorkspacePaths::from_root);
    let updater_dir = app_config::M3Paths::resolve().ok().map(|p| p.updater_dir());
    cmd_doctor_for_workspace(resolved_paths.as_ref(), updater_dir.as_deref())
}

pub(crate) fn cmd_doctor_for_workspace(
    workspace: Option<&WorkspacePaths>,
    updater_dir: Option<&std::path::Path>,
) -> Result<serde_json::Value> {
    cmd_doctor_for_workspace_with_alan(
        workspace,
        updater_dir,
        alan_connection::list_alan_connection_status(),
    )
}

pub(crate) fn cmd_doctor_for_workspace_with_alan(
    workspace: Option<&WorkspacePaths>,
    updater_dir: Option<&std::path::Path>,
    alan_status_res: Result<alan_connection::AlanConnectionStatus>,
) -> Result<serde_json::Value> {
    let (effective_channel, channel_source) = update::effective_channel();
    let config_path = app_config::config_path().ok();
    let config_exists = config_path.as_ref().is_some_and(|p| p.exists());

    let mut checks = Vec::new();
    checks.push(json!({
        "id": "binary",
        "ok": true,
        "detail": update::current_long_version(),
    }));
    checks.push(json!({
        "id": "config",
        "ok": config_path.is_some(),
        "detail": config_path.as_ref().map(|p| p.display().to_string()),
    }));

    let now_ms = store::now_ms();
    let workspace_info = if let Some(paths) = workspace {
        let ws_exists = paths.repo_root.exists();
        let watchlist_count = store::load_watchlist(paths)
            .map(|w| w.companies.len())
            .unwrap_or(0);
        let journal_count = store::load_journal(paths)
            .map(|j| j.entries.len())
            .unwrap_or(0);
        let industries_count = industry::list_industries(paths)
            .map(|list| list.len())
            .unwrap_or(0);
        let lake_db_path = paths.lake_db_path();
        let duckdb_exists = lake_db_path.exists();
        let (l0_companies, l1_signals, running_runs, stale_running_runs, lake_lock_note) =
            match LakeDb::open_read_only_if_exists(paths) {
                Ok(db_opt) => {
                    let (l0, l1) = db_opt
                        .as_ref()
                        .map(|db| {
                            (
                                db.universe_summary()
                                    .map(|u| u.total_companies)
                                    .unwrap_or(0),
                                db.l1_summary().map(|s| s.total_signals).unwrap_or(0),
                            )
                        })
                        .unwrap_or((0, 0));
                    let (running_all, stale) =
                        m3_core::durable_research::count_running_and_stale_runs(
                            paths,
                            db_opt.as_ref(),
                            MAX_RESEARCH_STATUS_LIMIT,
                            now_ms,
                            DEFAULT_STALE_RESEARCH_RUN_MS,
                        );
                    (l0, l1, running_all, stale, None)
                }
                Err(err) => (0, 0, 0, 0, Some(format!("{err:#}"))),
            };
        let storage_report = storage::scan_workspace_storage(paths, updater_dir);

        checks.push(json!({
            "id": "workspace",
            "ok": ws_exists,
            "detail": paths.repo_root.display().to_string(),
        }));
        checks.push(json!({
            "id": "lakehouse",
            "ok": duckdb_exists,
            "detail": if let Some(lock_err) = &lake_lock_note {
                format!("m3.duckdb present but unreadable ({lock_err})")
            } else if duckdb_exists {
                format!("{l0_companies} L0 companies, {l1_signals} L1 signals")
            } else {
                "m3.duckdb not initialized yet".to_owned()
            },
        }));
        checks.push(json!({
            "id": "stale_research_runs",
            "ok": stale_running_runs == 0,
            "detail": if let Some(lock_err) = &lake_lock_note {
                format!("skipped stale run inspection ({lock_err})")
            } else if stale_running_runs == 0 {
                format!("0 stale running Deep Research runs ({running_runs} active)")
            } else {
                format!(
                    "{stale_running_runs} stale running Deep Research run(s) >= 15m (run `m3 research status` to reclaim)"
                )
            },
        }));

        Some(json!({
            "root": paths.repo_root.display().to_string(),
            "exists": ws_exists,
            "watchlist_companies": watchlist_count,
            "journal_entries": journal_count,
            "industries_count": industries_count,
            "duckdb_path": lake_db_path.display().to_string(),
            "duckdb_exists": duckdb_exists,
            "l0_companies": l0_companies,
            "l1_signals": l1_signals,
            "running_research_runs": running_runs,
            "stale_running_research_runs": stale_running_runs,
            "storage": {
                "total_bytes": storage_report.total_bytes,
                "total_human": storage::format_bytes(storage_report.total_bytes),
                "cleanable_bytes": storage_report.cleanable_bytes,
                "cleanable_human": storage::format_bytes(storage_report.cleanable_bytes),
            },
        }))
    } else {
        checks.push(json!({
            "id": "workspace",
            "ok": false,
            "detail": "unable to resolve active M3 workspace",
        }));
        None
    };

    let alan_connection_info = match alan_status_res {
        Ok(status) => {
            if let Some(active) = status.active_profile().cloned() {
                let remediation = if active.has_secret {
                    None
                } else {
                    Some(format!(
                        "Run `alan connection login {}` / `alan connection set-secret {}` or configure credentials in M3 Settings",
                        active.id, active.id
                    ))
                };
                let model_label = active.model.as_deref().unwrap_or("-");
                let hint_label = active.masked_hint.as_deref().unwrap_or("configured");
                checks.push(json!({
                    "id": "alan_connection",
                    "ok": active.has_secret,
                    "detail": if active.has_secret {
                        format!(
                            "default={} ({}, model={}, hint={})",
                            active.id, active.provider, model_label, hint_label
                        )
                    } else {
                        format!(
                            "default={} ({}, model={}) missing credentials; {}",
                            active.id,
                            active.provider,
                            model_label,
                            remediation.as_deref().unwrap_or("configure credentials")
                        )
                    },
                }));
                json!({
                    "configured": active.has_secret,
                    "default_profile": status.default_profile,
                    "active_profile": active,
                    "profile_count": status.profiles.len(),
                    "remediation": remediation,
                })
            } else {
                let remediation = "Run `alan connection add <provider> --profile <id>` and `alan connection default set <id>`, or configure Alan in M3 Settings";
                checks.push(json!({
                    "id": "alan_connection",
                    "ok": false,
                    "detail": format!("no default Alan connection profile configured; {remediation}"),
                }));
                json!({
                    "configured": false,
                    "default_profile": status.default_profile,
                    "active_profile": serde_json::Value::Null,
                    "profile_count": status.profiles.len(),
                    "remediation": remediation,
                })
            }
        }
        Err(err) => {
            let remediation = "Run `alan connection list` or configure Alan in M3 Settings";
            checks.push(json!({
                "id": "alan_connection",
                "ok": false,
                "detail": format!("failed to inspect Alan connection store: {err:#}; {remediation}"),
            }));
            json!({
                "configured": false,
                "default_profile": serde_json::Value::Null,
                "active_profile": serde_json::Value::Null,
                "profile_count": 0,
                "error": format!("{err:#}"),
                "remediation": remediation,
            })
        }
    };

    let app_bundle = PathBuf::from("/Applications/M3.app");
    let app_bundle_installed = app_bundle.exists();
    let gh_path = binary_on_host("gh");
    let alan_path = binary_on_host("alan");

    checks.push(json!({
        "id": "desktop_app",
        "ok": app_bundle_installed,
        "detail": if app_bundle_installed {
            app_bundle.display().to_string()
        } else {
            "/Applications/M3.app not installed".to_owned()
        },
    }));

    let healthy = checks
        .iter()
        .filter(|c| matches!(c["id"].as_str(), Some("binary" | "workspace")))
        .all(|c| c["ok"] == true);

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "healthy": healthy,
            "binary": {
                "version": update::current_binary_version(),
                "long_version": update::current_long_version(),
                "channel": update::current_binary_channel().as_str(),
                "effective_channel": effective_channel.as_str(),
                "channel_source": channel_source.as_str(),
                "commit": update::current_build_commit(),
                "target": update::semver::current_target_triple().ok(),
                "exe_path": std::env::current_exe().ok().map(|p| p.display().to_string()),
            },
            "config": {
                "path": config_path.map(|p| p.display().to_string()),
                "exists": config_exists,
            },
            "alan_connection": alan_connection_info,
            "workspace": workspace_info,
            "host_tools": {
                "app_bundle_path": app_bundle.display().to_string(),
                "app_bundle_installed": app_bundle_installed,
                "gh_path": gh_path,
                "alan_path": alan_path,
            },
            "checks": checks,
        }
    }))
}

#[cfg(test)]
mod tests;

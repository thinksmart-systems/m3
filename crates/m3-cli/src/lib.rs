#![deny(unsafe_code)]

mod help;
pub mod mcp;

use anyhow::{Context, Result, ensure};
use m3_core::{
    UiLang, alan_connection,
    alan_interrogator::{self, AlanScope},
    alan_session, app_config,
    app_control::{self, AppControlRequest},
    budget::{self, ThemesFile},
    events::{self, EventCatchupOptions},
    industry,
    lake::{LakeDb, UniverseFilter, UniverseSortBy, UniverseSummary},
    lake_l1::{L1Summary, SignalKind, SignalStatus, SimilarSearchFilter},
    lake_l2::{self, DEFAULT_STALE_RESEARCH_RUN_MS, ResearchRunStatus},
    model::{Bucket, JournalAction, SyncStatusFile, parse_decimal_token},
    proactive::{self, BriefingPeriod, TriageVerdict},
    research::{self, DeepResearchRequest},
    storage::{self, StorageCategory, StorageReport},
    store::{self, WorkspacePaths},
    universe::{self, UniverseSyncOptions},
    update::{self, ReleaseChannel, UpdateOptions, UpdateProgress, UpdateStage},
};
use rust_decimal::Decimal;
use serde_json::json;
use std::{
    io::{IsTerminal, Write as _},
    path::{Path, PathBuf},
    str::FromStr,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Auto,
    Pretty,
    Compact,
}

fn flag_takes_value(args: &[String], flag_idx: usize) -> bool {
    let flag = args[flag_idx].as_str();
    let is_universe_similar = args.first().map(String::as_str) == Some("universe")
        && args.get(1).map(String::as_str) == Some("similar");
    if flag == "--ticker" && is_universe_similar {
        return false;
    }
    matches!(
        flag,
        "--ticker"
            | "--bucket"
            | "--circle"
            | "--name"
            | "--reason"
            | "--action"
            | "--note"
            | "--shares"
            | "--falsification"
            | "--min-roic"
            | "--max-sbc-ocf"
            | "--max-share-change-3y"
            | "--max-net-debt-to-oe"
            | "--min-years"
            | "--query"
            | "--sort"
            | "--limit"
            | "--prices-top"
            | "--max-ciks"
            | "--max-docs"
            | "--max-news-tickers"
            | "--type"
            | "--status"
            | "--kind"
            | "--focus"
            | "--trigger"
            | "--channel"
            | "--version"
            | "--app-dir"
            | "--bin-dir"
            | "--manifest-url"
            | "--workspace"
            | "--period"
            | "--verdict"
            | "--scope"
            | "--lang"
            | "--timeout"
            | "--profile"
            | "--tab"
            | "--industry"
            | "--mode"
            | "--pin"
            | "--anchor"
            | "--prompt"
    )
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
        if flag_takes_value(args, idx) {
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

    if !forwarded.is_empty()
        && let Some(standalone) = run_standalone(&forwarded)
    {
        return Ok(print_cli_result(standalone, format));
    }

    let repo_root = store::resolve_repo_root()?;
    let paths = WorkspacePaths::from_root(repo_root);
    Ok(print_cli_result(run(&paths, &forwarded), format))
}

fn print_cli_result(result: Result<serde_json::Value>, format: OutputFormat) -> i32 {
    let (value, code) = match result {
        Ok(val) => {
            let code = if val["ok"] == false { 1 } else { 0 };
            (val, code)
        }
        Err(err) => (
            json!({
                "schema_version": 1,
                "ok": false,
                "error": format!("{err:#}")
            }),
            1,
        ),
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

/// Execute workspace-independent CLI subcommands (`version`, `workspace`, `update`, `doctor`, `app`, `alan status|test`).
/// Returns `None` if the subcommand requires an initialized M3 workspace.
pub fn run_standalone(args: &[String]) -> Option<Result<serde_json::Value>> {
    let sub = args.first().map(String::as_str)?;
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "version" => Some(cmd_version(rest)),
        "workspace" => Some(cmd_workspace(rest)),
        "update" => Some(cmd_update(rest)),
        "doctor" => Some(cmd_doctor(rest)),
        "app" => Some(cmd_app(rest)),
        "alan" => match rest.first().map(String::as_str).unwrap_or("status") {
            "status" | "test" => Some(cmd_alan_standalone(rest)),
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
        "storage" => cmd_storage(paths, rest),
        "start" => cmd_start(paths),
        _ => anyhow::bail!("unknown command `{sub}`; run 'm3 --help' to see available commands"),
    }
}

fn valid_report_price(
    report: &m3_core::model::MungerReport,
    now_ms: u64,
) -> Option<&m3_core::model::PriceSnapshot> {
    report.price.as_ref().filter(|p| {
        p.symbol.eq_ignore_ascii_case(&report.ticker)
            && m3_core::market::validate_quote_session(p, now_ms).is_ok()
    })
}

fn derive_report_status(
    report: &m3_core::model::MungerReport,
    has_valid_price: bool,
) -> m3_core::model::StrikeZoneStatus {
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

pub(crate) fn cmd_report(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sym = args.first().context("usage: m3 report <TICKER>")?;
    let mut report = store::recompute_ticker(paths, sym)?;
    let now = store::now_ms();
    if valid_report_price(&report, now).is_none() {
        report.price = None;
    }
    report.status = derive_report_status(&report, report.price.is_some());
    report.schema_version = 1;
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
            other => anyhow::bail!("unknown add flag: {other}"),
        }
        i += 1;
    }

    execute_watchlist_add(
        paths,
        sym,
        bucket,
        name.as_deref(),
        circle.as_deref(),
        reason.as_deref(),
    )
}

pub(crate) fn execute_watchlist_add(
    paths: &WorkspacePaths,
    ticker: &str,
    bucket: Bucket,
    name: Option<&str>,
    circle: Option<&str>,
    reason: Option<&str>,
) -> Result<serde_json::Value> {
    let entry = store::add_or_update_company(paths, ticker, bucket, name, circle, reason)?;

    if paths.lake_db_path().exists() {
        let db = LakeDb::open(paths).context(
            "watchlist updated, but failed to open m3.duckdb to refresh watchlist flags",
        )?;
        db.refresh_watchlist_flags(paths)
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
                    other => anyhow::bail!("unknown journal record flag: {other}"),
                }
                i += 1;
            }

            execute_journal_record(
                paths,
                ticker.as_deref().context("--ticker is required")?,
                action.context("--action is required")?,
                note.as_deref().context("--note is required")?,
                shares,
                falsification.as_deref(),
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
    let entry = store::record_journal_entry(paths, ticker, action, note, shares, falsification)?;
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

fn cmd_universe(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "status" => cmd_universe_status(paths, rest),
        "sync" => cmd_universe_sync(paths, rest),
        "screen" => cmd_universe_screen(paths, rest),
        "peers" => cmd_universe_peers(paths, rest),
        "similar" => cmd_universe_similar(paths, rest),
        _ => anyhow::bail!(
            "usage: m3 universe <status|sync [--full] [--prices-top N] [--skip-prices]|screen [--min-roic N] [--max-sbc-ocf N] [--max-share-change-3y N] [--max-net-debt-to-oe N] [--min-years N] [--exclude-financials|--include-financials] [--positive-oe-only] [--price-pool-only] [--strike-only] [--query TEXT] [--sort COL] [--asc|--desc] [--limit N]|peers <TICKER> [--limit N]|similar <TICKER_OR_QUERY> [--ticker] [--min-roic N] [--max-sbc-ocf N] [--exclude-financials|--include-financials] [--limit N]>"
        ),
    }
}

pub(crate) fn cmd_universe_status(
    paths: &WorkspacePaths,
    args: &[String],
) -> Result<serde_json::Value> {
    if let Some(unexpected) = args.first() {
        anyhow::bail!("unknown universe status argument: {unexpected}");
    }
    let summary = match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => db.universe_summary()?,
        None => UniverseSummary::default(),
    };
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": summary
    }))
}

fn cmd_universe_sync(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut opts = UniverseSyncOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--full" => opts.full_sec = true,
            "--prices-top" => {
                opts.prices_top =
                    parse_usize_flag(args, &mut i, "--prices-top", 1, MAX_PRICES_TOP)?;
            }
            "--skip-prices" => opts.skip_prices = true,
            other => anyhow::bail!("unknown universe sync flag: {other}"),
        }
        i += 1;
    }

    let report = universe::sync_universe_with_progress(paths, &opts, |msg| {
        eprintln!("[m3 universe sync] {msg}");
    })?;

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": report
    }))
}

fn cmd_universe_screen(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut filter = UniverseFilter::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--min-roic" => {
                filter.min_roic_5y = Some(parse_decimal_flag(args, &mut i, "--min-roic")?);
            }
            "--max-sbc-ocf" => {
                filter.max_sbc_to_ocf = Some(parse_decimal_flag(args, &mut i, "--max-sbc-ocf")?);
            }
            "--max-share-change-3y" => {
                filter.max_share_change_3y =
                    Some(parse_decimal_flag(args, &mut i, "--max-share-change-3y")?);
            }
            "--max-net-debt-to-oe" => {
                filter.max_net_debt_to_oe =
                    Some(parse_decimal_flag(args, &mut i, "--max-net-debt-to-oe")?);
            }
            "--min-years" => {
                filter.min_years_of_data = Some(parse_usize_flag(
                    args,
                    &mut i,
                    "--min-years",
                    1,
                    MAX_MIN_YEARS,
                )?);
            }
            "--exclude-financials" => filter.exclude_financials = true,
            "--include-financials" => filter.exclude_financials = false,
            "--positive-oe-only" => filter.positive_strict_oe_only = true,
            "--price-pool-only" => filter.in_price_pool_only = true,
            "--strike-only" => filter.strike_zone_only = true,
            "--query" => {
                i += 1;
                let raw = args.get(i).context("--query requires search text")?;
                let trimmed = raw.trim();
                filter.query = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            }
            "--sort" => {
                i += 1;
                let raw = args.get(i).context("--sort requires sort column")?;
                filter.sort_by = UniverseSortBy::from_str(raw)?;
            }
            "--asc" => filter.sort_asc = true,
            "--desc" => filter.sort_asc = false,
            "--limit" => {
                filter.limit = parse_usize_flag(args, &mut i, "--limit", 1, MAX_SCREEN_LIMIT)?;
            }
            other => anyhow::bail!("unknown universe screen flag: {other}"),
        }
        i += 1;
    }

    execute_universe_screen(paths, &filter)
}

pub(crate) fn execute_universe_screen(
    paths: &WorkspacePaths,
    filter: &UniverseFilter,
) -> Result<serde_json::Value> {
    let db = LakeDb::open_read_only_if_exists(paths)?
        .context("universe lake has not been synced yet; run `m3 universe sync` first")?;
    let started = Instant::now();
    let rows = db.screen_universe(filter)?;
    let query_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "query_ms": query_ms,
            "count": rows.len(),
            "filter": filter,
            "rows": rows,
        }
    }))
}

fn cmd_universe_peers(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<String> = None;
    let mut limit: usize = 15;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--limit" => {
                limit = parse_usize_flag(args, &mut i, "--limit", 1, MAX_PEERS_LIMIT)?;
            }
            other if other.starts_with('-') => {
                anyhow::bail!("unknown universe peers flag: {other}");
            }
            sym => {
                ensure!(
                    ticker.is_none(),
                    "unexpected extra argument for universe peers: {sym}"
                );
                ticker = Some(sym.trim().to_ascii_uppercase());
            }
        }
        i += 1;
    }

    let ticker = ticker
        .filter(|t| !t.is_empty())
        .context("usage: m3 universe peers <TICKER> [--limit N]")?;
    execute_universe_peers(paths, &ticker, limit)
}

pub(crate) fn execute_universe_peers(
    paths: &WorkspacePaths,
    ticker: &str,
    limit: usize,
) -> Result<serde_json::Value> {
    let db = LakeDb::open_read_only_if_exists(paths)?
        .context("universe lake has not been synced yet; run `m3 universe sync` first")?;
    let peers = db.query_peers(ticker, limit)?;

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": peers
    }))
}

fn cmd_universe_similar(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut query_or_ticker: Option<String> = None;
    let mut as_ticker = false;
    let mut filter = SimilarSearchFilter::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ticker" => as_ticker = true,
            "--min-roic" => {
                filter.min_roic_5y = Some(parse_decimal_flag(args, &mut i, "--min-roic")?);
            }
            "--max-sbc-ocf" => {
                filter.max_sbc_to_ocf = Some(parse_decimal_flag(args, &mut i, "--max-sbc-ocf")?);
            }
            "--exclude-financials" => filter.exclude_financials = true,
            "--include-financials" => filter.exclude_financials = false,
            "--positive-oe-only" => filter.positive_strict_oe_only = true,
            "--price-pool-only" => filter.in_price_pool_only = true,
            "--limit" => {
                filter.limit = parse_usize_flag(args, &mut i, "--limit", 1, MAX_SIMILAR_LIMIT)?;
            }
            other if other.starts_with('-') => {
                anyhow::bail!("unknown universe similar flag: {other}");
            }
            text => {
                ensure!(
                    query_or_ticker.is_none(),
                    "unexpected extra argument for universe similar: {text}"
                );
                query_or_ticker = Some(text.trim().to_owned());
            }
        }
        i += 1;
    }

    let query_or_ticker = query_or_ticker
        .filter(|q| !q.is_empty())
        .context("usage: m3 universe similar <TICKER_OR_QUERY> [--ticker] [--min-roic N] [--max-sbc-ocf N] [--exclude-financials|--include-financials] [--limit N]")?;
    execute_universe_similar(paths, &query_or_ticker, as_ticker, &filter)
}

pub(crate) fn execute_universe_similar(
    paths: &WorkspacePaths,
    query_or_ticker: &str,
    as_ticker: bool,
    filter: &SimilarSearchFilter,
) -> Result<serde_json::Value> {
    let db = LakeDb::open_read_only_if_exists(paths)?
        .context("universe lake has not been synced yet; run `m3 universe sync` first")?;
    let started = Instant::now();
    let hits = db.search_similar(query_or_ticker, as_ticker, filter)?;
    let query_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "query_ms": query_ms,
            "query": query_or_ticker,
            "as_ticker": as_ticker,
            "count": hits.len(),
            "filter": filter,
            "hits": hits,
        }
    }))
}

fn cmd_events(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "catchup" => cmd_events_catchup(paths, rest),
        "list" => cmd_events_list(paths, rest),
        _ => anyhow::bail!(
            "usage: m3 events <catchup [--bootstrap] [--skip-sec] [--skip-news] [--skip-docs] [--max-ciks N] [--max-docs N] [--max-news-tickers N]|list [--ticker SYM] [--type TYPE] [--limit N]>"
        ),
    }
}

fn cmd_events_catchup(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut opts = EventCatchupOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--bootstrap" => opts.bootstrap = true,
            "--skip-sec" => opts.skip_sec = true,
            "--skip-news" => opts.skip_news = true,
            "--skip-docs" => opts.skip_docs = true,
            "--max-ciks" => {
                opts.max_ciks = parse_usize_flag(args, &mut i, "--max-ciks", 1, 5_000)?;
            }
            "--max-docs" => {
                opts.max_docs = parse_usize_flag(args, &mut i, "--max-docs", 1, 1_000)?;
            }
            "--max-news-tickers" => {
                opts.max_news_tickers =
                    parse_usize_flag(args, &mut i, "--max-news-tickers", 1, 1_000)?;
            }
            other => anyhow::bail!("unknown events catchup flag: {other}"),
        }
        i += 1;
    }

    let report = events::catchup_events_with_progress(paths, &opts, |msg| {
        eprintln!("[m3 events catchup] {msg}");
    })?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": report
    }))
}

fn cmd_events_list(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<String> = None;
    let mut event_type: Option<String> = None;
    let mut unprocessed_only = false;
    let mut limit: usize = 50;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ticker" => {
                i += 1;
                let raw = args.get(i).context("--ticker requires symbol")?.trim();
                ensure!(!raw.is_empty(), "--ticker cannot be empty");
                ticker = Some(raw.to_ascii_uppercase());
            }
            "--type" => {
                i += 1;
                let raw = args.get(i).context("--type requires event type")?.trim();
                ensure!(!raw.is_empty(), "--type cannot be empty");
                event_type = Some(raw.to_owned());
            }
            "--unprocessed-only" => unprocessed_only = true,
            "--limit" => {
                limit = parse_usize_flag(args, &mut i, "--limit", 1, MAX_L1_LIST_LIMIT)?;
            }
            other => anyhow::bail!("unknown events list flag: {other}"),
        }
        i += 1;
    }

    execute_events_list(
        paths,
        ticker.as_deref(),
        event_type.as_deref(),
        unprocessed_only,
        limit,
    )
}

pub(crate) fn execute_events_list(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    event_type: Option<&str>,
    unprocessed_only: bool,
    limit: usize,
) -> Result<serde_json::Value> {
    let normalized_ticker = ticker
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);
    let normalized_type = event_type
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let events = match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => db.list_events(
            normalized_ticker.as_deref(),
            normalized_type.as_deref(),
            unprocessed_only,
            limit,
        )?,
        None => Vec::new(),
    };

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "count": events.len(),
            "events": events,
        }
    }))
}

fn cmd_inbox(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "list" => cmd_inbox_list(paths, rest),
        "triage" => cmd_inbox_triage(paths, rest),
        _ => anyhow::bail!(
            "usage: m3 inbox <list [--status unread|all|watch|too_hard|researching|archived] [--kind discovery|ripple|strike|red_flag] [--limit N]|triage <SIGNAL_ID> --status unread|researching|watch|too_hard|archived [--promote-watch]>"
        ),
    }
}

fn cmd_inbox_list(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut status_raw = "all".to_owned();
    let mut status: Option<SignalStatus> = None;
    let mut kind: Option<SignalKind> = None;
    let mut limit: usize = 50;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--status" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--status requires unread|all|watch|too_hard|researching|archived")?;
                let lower = raw.trim().to_ascii_lowercase();
                if lower == "all" {
                    status = None;
                    status_raw = "all".to_owned();
                } else {
                    let parsed = SignalStatus::from_str(&lower)?;
                    status = Some(parsed);
                    status_raw = parsed.as_str().to_owned();
                }
            }
            "--kind" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--kind requires discovery|ripple|strike|red_flag")?;
                kind = Some(SignalKind::from_str(raw)?);
            }
            "--limit" => {
                limit = parse_usize_flag(args, &mut i, "--limit", 1, MAX_L1_LIST_LIMIT)?;
            }
            other => anyhow::bail!("unknown inbox list flag: {other}"),
        }
        i += 1;
    }

    execute_inbox_list(paths, &status_raw, status, kind, limit)
}

pub(crate) fn execute_inbox_list(
    paths: &WorkspacePaths,
    status_raw: &str,
    status: Option<SignalStatus>,
    kind: Option<SignalKind>,
    limit: usize,
) -> Result<serde_json::Value> {
    let (summary, signals) = match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => (
            db.l1_summary()?,
            db.list_inbox_signals(status, kind, limit)?,
        ),
        None => (L1Summary::default(), Vec::new()),
    };

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "status_filter": status_raw,
            "kind_filter": kind.map(|k| k.as_str()),
            "summary": summary,
            "count": signals.len(),
            "signals": signals,
        }
    }))
}

fn cmd_inbox_triage(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut signal_id: Option<String> = None;
    let mut status: Option<SignalStatus> = None;
    let mut promote_watch = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--status" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--status requires unread|researching|watch|too_hard|archived")?;
                status = Some(SignalStatus::from_str(raw)?);
            }
            "--promote-watch" => promote_watch = true,
            other if other.starts_with('-') => {
                anyhow::bail!("unknown inbox triage flag: {other}");
            }
            sid => {
                ensure!(
                    signal_id.is_none(),
                    "unexpected extra argument for inbox triage: {sid}"
                );
                signal_id = Some(sid.trim().to_owned());
            }
        }
        i += 1;
    }

    let signal_id = signal_id
        .filter(|s| !s.is_empty())
        .context("usage: m3 inbox triage <SIGNAL_ID> --status unread|researching|watch|too_hard|archived [--promote-watch]")?;
    let target_status = status.context("--status is required for inbox triage")?;

    execute_inbox_triage(paths, &signal_id, target_status, promote_watch)
}

pub(crate) fn execute_inbox_triage(
    paths: &WorkspacePaths,
    signal_id: &str,
    target_status: SignalStatus,
    promote_watch: bool,
) -> Result<serde_json::Value> {
    ensure!(
        LakeDb::open_read_only_if_exists(paths)?.is_some(),
        "universe lake has not been synced yet; run `m3 universe sync` first"
    );
    let db = LakeDb::open(paths)?;
    let now_ms = store::now_ms();
    let updated = db.triage_signal(signal_id, target_status, now_ms)?;
    ensure!(updated, "signal '{signal_id}' not found in signal_inbox");

    let signal = db
        .list_inbox_signals(None, None, 10_000)?
        .into_iter()
        .find(|s| s.signal_id == signal_id)
        .context("triaged signal disappeared from signal_inbox")?;

    let promoted = if promote_watch {
        let ticker = signal.primary_ticker.trim().to_ascii_uppercase();
        let u_row = db
            .screen_universe(&UniverseFilter {
                exclude_financials: false,
                query: Some(ticker.clone()),
                limit: 20,
                ..Default::default()
            })
            .ok()
            .and_then(|rows| {
                rows.into_iter()
                    .find(|r| r.ticker.eq_ignore_ascii_case(&ticker))
            });
        let (name_opt, cik_opt, circle_opt) = if let Some(row) = &u_row {
            let circle = match (row.sic, row.sic_description.as_deref()) {
                (Some(sic), Some(desc)) if !desc.trim().is_empty() => {
                    Some(format!("{} / SIC {sic}", desc.trim()))
                }
                (None, Some(desc)) if !desc.trim().is_empty() => Some(desc.trim().to_owned()),
                (Some(sic), _) => Some(format!("SIC {sic}")),
                _ => None,
            };
            let cik = (!row.cik.trim().is_empty()).then_some(row.cik.as_str());
            (Some(row.name.as_str()), cik, circle)
        } else {
            (None, None, None)
        };
        let entry = store::add_or_update_company_with_cik(
            paths,
            &ticker,
            Bucket::Watch,
            name_opt,
            cik_opt,
            circle_opt.as_deref(),
            None,
        )?;
        db.refresh_watchlist_flags(paths)?;
        Some(entry)
    } else {
        None
    };

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "signal": signal,
            "promoted_to_watch": promoted,
        }
    }))
}

pub(crate) const MAX_RESEARCH_STATUS_LIMIT: usize = 500;
pub(crate) const MAX_BRIEFING_LIST_LIMIT: usize = 50;
pub(crate) const MAX_TRIAGE_LIMIT: usize = 100;

fn cmd_research(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "run" => cmd_research_run(paths, rest),
        "status" => cmd_research_status(paths, rest),
        _ => anyhow::bail!(
            "usage: m3 research <run <TICKER> [--focus \"...\"] [--trigger manual|inbox|cli]|status [--ticker SYM] [--limit N]>"
        ),
    }
}

fn cmd_research_run(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<String> = None;
    let mut focus: Option<String> = None;
    let mut trigger = "cli".to_owned();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--focus" => {
                i += 1;
                let raw = args.get(i).context("--focus requires text")?.trim();
                ensure!(!raw.is_empty(), "--focus cannot be empty");
                focus = Some(raw.to_owned());
            }
            "--trigger" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--trigger requires manual|inbox|cli")?
                    .trim()
                    .to_ascii_lowercase();
                ensure!(
                    matches!(raw.as_str(), "manual" | "inbox" | "cli"),
                    "invalid --trigger '{raw}'; expected manual|inbox|cli"
                );
                trigger = raw;
            }
            other if other.starts_with('-') => {
                anyhow::bail!("unknown research run flag: {other}");
            }
            sym => {
                ensure!(
                    ticker.is_none(),
                    "unexpected extra argument for research run: {sym}"
                );
                let normalized = sym.trim().to_ascii_uppercase();
                ensure!(!normalized.is_empty(), "ticker cannot be empty");
                ticker = Some(normalized);
            }
        }
        i += 1;
    }

    let ticker = ticker.context(
        "usage: m3 research run <TICKER> [--focus \"...\"] [--trigger manual|inbox|cli]",
    )?;
    execute_research_run(paths, &ticker, focus, &trigger)
}

pub(crate) fn execute_research_run(
    paths: &WorkspacePaths,
    ticker: &str,
    focus: Option<String>,
    trigger: &str,
) -> Result<serde_json::Value> {
    let normalized = ticker.trim().to_ascii_uppercase();
    ensure!(!normalized.is_empty(), "ticker cannot be empty");
    let norm_trigger = trigger.trim().to_ascii_lowercase();
    ensure!(
        matches!(norm_trigger.as_str(), "manual" | "inbox" | "cli"),
        "invalid trigger '{trigger}'; expected manual|inbox|cli"
    );
    let req = DeepResearchRequest {
        ticker: normalized,
        focus,
        trigger: norm_trigger,
    };
    let result = research::run_deep_research(paths, &req, None)?;
    if result.status == "completed" {
        Ok(json!({
            "schema_version": 1,
            "ok": true,
            "data": result
        }))
    } else {
        let err_msg = result
            .error
            .clone()
            .unwrap_or_else(|| format!("deep research ended with status '{}'", result.status));
        Ok(json!({
            "schema_version": 1,
            "ok": false,
            "error": err_msg,
            "data": result
        }))
    }
}

fn cmd_research_status(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<String> = None;
    let mut limit: usize = 20;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ticker" => {
                i += 1;
                let raw = args.get(i).context("--ticker requires symbol")?.trim();
                ensure!(!raw.is_empty(), "--ticker cannot be empty");
                ticker = Some(raw.to_ascii_uppercase());
            }
            "--limit" => {
                limit = parse_usize_flag(args, &mut i, "--limit", 1, MAX_RESEARCH_STATUS_LIMIT)?;
            }
            other => anyhow::bail!("unknown research status flag: {other}"),
        }
        i += 1;
    }

    execute_research_status(paths, ticker.as_deref(), limit)
}

pub(crate) fn execute_research_status(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    limit: usize,
) -> Result<serde_json::Value> {
    let normalized_ticker = ticker
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);
    let mut reclaimed_stale_runs: usize = 0;

    // Opportunistically reclaim stale `running` rows when opening RW DuckDB safely;
    // ignore harmless lock/RO conflicts gracefully if another process (e.g. desktop app) holds RW lock.
    let (runs, budget) = if paths.lake_db_path().exists() {
        match LakeDb::open(paths) {
            Ok(db) => {
                if let Ok(reclaimed) =
                    db.reclaim_stale_running_runs(store::now_ms(), DEFAULT_STALE_RESEARCH_RUN_MS)
                {
                    reclaimed_stale_runs = reclaimed;
                }
                (
                    db.list_research_runs(normalized_ticker.as_deref(), limit)?,
                    db.budget_status_report(paths)?,
                )
            }
            Err(_) => match LakeDb::open_read_only_if_exists(paths)? {
                Some(db) => (
                    db.list_research_runs(normalized_ticker.as_deref(), limit)?,
                    db.budget_status_report(paths)?,
                ),
                None => (Vec::new(), lake_l2::fallback_budget_status_report(paths)?),
            },
        }
    } else {
        (Vec::new(), lake_l2::fallback_budget_status_report(paths)?)
    };

    let memo_path = normalized_ticker.as_deref().and_then(|sym| {
        let p = research::memo_path_for(paths, sym);
        p.exists().then(|| p.display().to_string())
    });

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "ticker_filter": normalized_ticker,
            "memo_path": memo_path,
            "reclaimed_stale_runs": reclaimed_stale_runs,
            "count": runs.len(),
            "runs": runs,
            "budget": budget,
        }
    }))
}

fn cmd_budget(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "status" => cmd_budget_status(paths, rest),
        _ => anyhow::bail!("usage: m3 budget status"),
    }
}

pub(crate) fn cmd_budget_status(
    paths: &WorkspacePaths,
    args: &[String],
) -> Result<serde_json::Value> {
    if let Some(unexpected) = args.first() {
        anyhow::bail!("unknown budget status argument: {unexpected}");
    }
    let report = lake_l2::load_budget_status_report(paths)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": report
    }))
}

fn cmd_briefing(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let (sub, rest) = match args.first().map(String::as_str) {
        Some(first) if !first.starts_with('-') => (first, &args[1..]),
        _ => ("show", args),
    };
    match sub {
        "show" => cmd_briefing_show(paths, rest),
        "run" => cmd_briefing_run(paths, rest),
        "list" => cmd_briefing_list(paths, rest),
        _ => anyhow::bail!(
            "usage: m3 briefing [show|run|list] [--period daily|weekly] [--no-llm] [--limit N]"
        ),
    }
}

fn parse_briefing_period_flag(args: &[String], index: &mut usize) -> Result<BriefingPeriod> {
    *index += 1;
    let raw = args
        .get(*index)
        .context("--period requires `daily` or `weekly`")?;
    BriefingPeriod::from_str(raw)
}

fn cmd_briefing_show(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut period: Option<BriefingPeriod> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--period" => period = Some(parse_briefing_period_flag(args, &mut i)?),
            other => anyhow::bail!("unknown briefing show flag: {other}"),
        }
        i += 1;
    }

    if let Some(db) = LakeDb::open_read_only_if_exists(paths)? {
        if let Some(saved) = db.latest_circle_briefing(period)? {
            return Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": {
                    "source": "persisted",
                    "briefing": saved,
                }
            }));
        }
        let lang = app_config::read_ui_language();
        let preview = proactive::build_deterministic_briefing(
            paths,
            &db,
            period.unwrap_or(BriefingPeriod::Daily),
            lang,
        )?;
        return Ok(json!({
            "schema_version": 1,
            "ok": true,
            "data": {
                "source": "preview",
                "briefing": preview,
            }
        }));
    }

    let db = LakeDb::open(paths)?;
    let lang = app_config::read_ui_language();
    let preview = proactive::build_deterministic_briefing(
        paths,
        &db,
        period.unwrap_or(BriefingPeriod::Daily),
        lang,
    )?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "source": "preview",
            "briefing": preview,
        }
    }))
}

fn cmd_briefing_run(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut period = BriefingPeriod::Daily;
    let mut no_llm = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--period" => period = parse_briefing_period_flag(args, &mut i)?,
            "--no-llm" => no_llm = true,
            other => anyhow::bail!("unknown briefing run flag: {other}"),
        }
        i += 1;
    }

    execute_briefing_run(paths, period, no_llm)
}

pub(crate) fn execute_briefing_run(
    paths: &WorkspacePaths,
    period: BriefingPeriod,
    no_llm: bool,
) -> Result<serde_json::Value> {
    let db = LakeDb::open(paths)?;
    let lang = app_config::read_ui_language();
    let briefing =
        proactive::generate_and_save_briefing_blocking(paths, &db, period, lang, !no_llm)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "source": "generated",
            "briefing": briefing,
        }
    }))
}

fn cmd_briefing_list(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut period: Option<BriefingPeriod> = None;
    let mut limit: usize = 10;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--period" => period = Some(parse_briefing_period_flag(args, &mut i)?),
            "--limit" => {
                limit = parse_usize_flag(args, &mut i, "--limit", 1, MAX_BRIEFING_LIST_LIMIT)?;
            }
            other => anyhow::bail!("unknown briefing list flag: {other}"),
        }
        i += 1;
    }
    execute_briefing_list(paths, period, limit)
}

pub(crate) fn execute_briefing_latest(
    paths: &WorkspacePaths,
    period: Option<BriefingPeriod>,
) -> Result<serde_json::Value> {
    let briefing = match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => db.latest_circle_briefing(period)?,
        None => None,
    };
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "period_filter": period.map(|p| p.as_str()),
            "briefing": briefing,
        }
    }))
}

pub(crate) fn execute_briefing_list(
    paths: &WorkspacePaths,
    period: Option<BriefingPeriod>,
    limit: usize,
) -> Result<serde_json::Value> {
    let briefings = match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => db.list_circle_briefings(period, limit)?,
        None => Vec::new(),
    };
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "period_filter": period.map(|p| p.as_str()),
            "count": briefings.len(),
            "briefings": briefings,
        }
    }))
}

fn cmd_triage(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let (sub, rest) = match args.first().map(String::as_str) {
        Some(first) if !first.starts_with('-') => (first, &args[1..]),
        _ => ("status", args),
    };
    match sub {
        "status" => cmd_triage_status(paths, rest),
        "run" => cmd_triage_run(paths, rest),
        _ => anyhow::bail!(
            "usage: m3 triage [status|run] [--ticker TICKER] [--verdict noise|material|falsification_alert] [--limit N] [--dry-run]"
        ),
    }
}

fn cmd_triage_status(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<String> = None;
    let mut verdict: Option<TriageVerdict> = None;
    let mut limit: usize = 50;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ticker" => {
                i += 1;
                let raw = args.get(i).context("--ticker requires symbol")?.trim();
                ensure!(!raw.is_empty(), "--ticker cannot be empty");
                ticker = Some(raw.to_ascii_uppercase());
            }
            "--verdict" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--verdict requires noise|material|falsification_alert")?;
                verdict = Some(TriageVerdict::from_str(raw)?);
            }
            "--limit" => {
                limit = parse_usize_flag(args, &mut i, "--limit", 1, MAX_TRIAGE_LIMIT)?;
            }
            other => anyhow::bail!("unknown triage status flag: {other}"),
        }
        i += 1;
    }
    execute_triage_list(paths, ticker.as_deref(), verdict, limit)
}

fn cmd_triage_run(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut limit: usize = 10;
    let mut dry_run = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--limit" => {
                limit = parse_usize_flag(args, &mut i, "--limit", 1, MAX_TRIAGE_LIMIT)?;
            }
            "--dry-run" => dry_run = true,
            other => anyhow::bail!("unknown triage run flag: {other}"),
        }
        i += 1;
    }

    execute_triage_run(paths, limit, dry_run)
}

pub(crate) fn execute_triage_run(
    paths: &WorkspacePaths,
    limit: usize,
    dry_run: bool,
) -> Result<serde_json::Value> {
    let db = LakeDb::open(paths)?;
    let summary = proactive::run_l15_circle_triage_blocking(paths, &db, limit, dry_run)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": summary,
    }))
}

pub(crate) fn execute_triage_list(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    verdict: Option<TriageVerdict>,
    limit: usize,
) -> Result<serde_json::Value> {
    let now_ms = store::now_ms();
    let (triages, triages_today) = match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => (
            db.list_signal_triages(ticker, verdict, limit)?,
            db.count_triages_today(now_ms)?,
        ),
        None => (Vec::new(), 0),
    };
    let budget_cfg = budget::load_budget_config(paths)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "ticker_filter": ticker,
            "verdict_filter": verdict.map(|v| v.as_str()),
            "daily_quota": budget_cfg.daily_triage_quota,
            "triages_today": triages_today,
            "remaining_today": budget_cfg.daily_triage_quota.saturating_sub(triages_today),
            "proactive_triage_enabled": budget_cfg.proactive_triage_enabled,
            "count": triages.len(),
            "triages": triages,
        }
    }))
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
                    "count": dossier.human_judgment.falsification_metrics.len(),
                    "falsification_metrics": dossier.human_judgment.falsification_metrics,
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

fn cmd_alan_standalone(args: &[String]) -> Result<serde_json::Value> {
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

fn cmd_alan(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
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

fn cmd_app(args: &[String]) -> Result<serde_json::Value> {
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
        _ => anyhow::bail!("usage: m3 app <ping|state|navigate|alan|action|screenshot> [OPTIONS]"),
    }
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
    let dossier = match action {
        "add" => {
            let text = metric
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("metric text is required for `add`")?;
            store::add_falsification_metric(paths, &upper, text)?
        }
        "remove" => {
            let idx = index.context("index is required for `remove`")?;
            let existing = store::load_or_init_dossier(paths, &upper)?;
            let count = existing.human_judgment.falsification_metrics.len();
            ensure!(
                idx < count,
                "falsification metric index {idx} out of range (count: {count})"
            );
            store::remove_falsification_metric(paths, &upper, idx)?
        }
        "replace" => {
            let list = metrics.context("metrics array is required for `replace`")?;
            store::update_falsification_metrics(paths, &upper, list)?
        }
        other => {
            anyhow::bail!("unknown falsification action `{other}`; expected add | remove | replace")
        }
    };

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "ticker": dossier.ticker,
            "name": dossier.name,
            "count": dossier.human_judgment.falsification_metrics.len(),
            "falsification_metrics": dossier.human_judgment.falsification_metrics,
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
                metrics = dos.human_judgment.falsification_metrics.clone();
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

fn cmd_start(paths: &WorkspacePaths) -> Result<serde_json::Value> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = paths;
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
        ensure!(
            std::process::Command::new("/usr/bin/open")
                .arg(&app)
                .status()?
                .success(),
            "failed to launch M3.app"
        );
        Ok(json!({
            "schema_version": 1,
            "ok": true,
            "data": {
                "launched": app.display().to_string(),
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

fn storage_report_to_json(report: &StorageReport) -> serde_json::Value {
    let categories = report
        .categories
        .iter()
        .map(|cat| {
            json!({
                "category": cat.category,
                "bytes": cat.bytes,
                "human": storage::format_bytes(cat.bytes),
                "file_count": cat.file_count,
                "cleanable": cat.cleanable,
                "reveal_path": cat.reveal_path.display().to_string(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "total_bytes": report.total_bytes,
        "total_human": storage::format_bytes(report.total_bytes),
        "cleanable_bytes": report.cleanable_bytes,
        "cleanable_human": storage::format_bytes(report.cleanable_bytes),
        "scanned_at_ms": report.scanned_at_ms,
        "categories": categories,
    })
}

fn parse_storage_clean_targets(raw: &str) -> Result<Vec<StorageCategory>> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "sec_bulk_archives" | "sec-bulk" => Ok(vec![StorageCategory::SecBulkArchives]),
        "sec_filings_cache" | "sec-filings" => Ok(vec![StorageCategory::SecFilingsCache]),
        "duckdb_lakehouse" | "duck_db_lakehouse" | "duckdb" => {
            Ok(vec![StorageCategory::DuckDbLakehouse])
        }
        "quotes_and_cache" | "quotes" => Ok(vec![StorageCategory::QuotesAndCache]),
        "personal_workbench" | "workbench" => Ok(vec![StorageCategory::PersonalWorkbench]),
        "all" => Ok(vec![
            StorageCategory::SecBulkArchives,
            StorageCategory::SecFilingsCache,
            StorageCategory::DuckDbLakehouse,
            StorageCategory::QuotesAndCache,
        ]),
        _ => anyhow::bail!(
            "unknown storage category `{raw}`; use sec_bulk_archives | sec_filings_cache | duckdb_lakehouse | quotes_and_cache | all"
        ),
    }
}

fn cmd_storage(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let updater_dir = app_config::M3Paths::resolve().ok().map(|p| p.updater_dir());
    cmd_storage_with_updater(paths, args, updater_dir.as_deref())
}

pub(crate) fn cmd_storage_with_updater(
    paths: &WorkspacePaths,
    args: &[String],
    updater_dir: Option<&std::path::Path>,
) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "status" => {
            if let Some(unexpected) = rest.first() {
                anyhow::bail!("unknown storage status argument: {unexpected}");
            }
            let report = storage::scan_workspace_storage(paths, updater_dir);
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": storage_report_to_json(&report),
            }))
        }
        "clean" => {
            let target_raw = rest
                .first()
                .filter(|s| !s.starts_with('-'))
                .context("usage: m3 storage clean <CATEGORY|all>")?;
            if let Some(extra) = rest.get(1) {
                anyhow::bail!("unexpected extra argument for storage clean: {extra}");
            }
            let targets = parse_storage_clean_targets(target_raw)?;
            let mut freed_bytes = 0u64;
            for category in &targets {
                let freed = storage::clean_storage_category(paths, updater_dir, *category)?;
                freed_bytes = freed_bytes.saturating_add(freed);
            }
            let after = storage::scan_workspace_storage(paths, updater_dir);
            Ok(json!({
                "schema_version": 1,
                "ok": true,
                "data": {
                    "cleaned_categories": targets,
                    "freed_bytes": freed_bytes,
                    "freed_human": storage::format_bytes(freed_bytes),
                    "storage": storage_report_to_json(&after),
                }
            }))
        }
        _ => anyhow::bail!("usage: m3 storage [status | clean <CATEGORY|all>]"),
    }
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
                Ok(Some(db)) => {
                    let l0 = db
                        .universe_summary()
                        .map(|u| u.total_companies)
                        .unwrap_or(0);
                    let l1 = db.l1_summary().map(|s| s.total_signals).unwrap_or(0);
                    let runs = db
                        .list_research_runs(None, MAX_RESEARCH_STATUS_LIMIT)
                        .unwrap_or_default();
                    let running_all = runs
                        .iter()
                        .filter(|r| r.status == ResearchRunStatus::Running)
                        .count();
                    let stale = runs
                        .iter()
                        .filter(|r| {
                            r.status == ResearchRunStatus::Running
                                && now_ms.saturating_sub(r.started_at_ms)
                                    >= DEFAULT_STALE_RESEARCH_RUN_MS
                        })
                        .count();
                    (l0, l1, running_all, stale, None)
                }
                Ok(None) => (0, 0, 0, 0, None),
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
mod tests {
    use super::*;
    use m3_core::{
        lake::{LakePriceDailyRow, QuoteSnapshotUpdate, SyncWatermark, UniverseRow},
        model::{
            CompanyEntry, DataSource, DecisionJournal, ValuationAssumptions, WarningFlag,
            WarningSeverity, WatchlistFile,
        },
    };
    use std::fs;

    struct SyntheticRowSpec<'a> {
        ticker: &'a str,
        cik: &'a str,
        sic: Option<u32>,
        sic_desc: Option<&'a str>,
        is_financial: bool,
        roic_5y: Option<i64>,
        gm_5y: Option<i64>,
        sbc_ocf: Option<i64>,
        share_3y: Option<i64>,
        dist: Option<i64>,
        fcf_yield: Option<i64>,
        quality: i64,
    }

    fn synthetic_universe_row(spec: SyntheticRowSpec<'_>) -> UniverseRow {
        UniverseRow {
            ticker: spec.ticker.to_owned(),
            cik: spec.cik.to_owned(),
            name: format!("{} Corp.", spec.ticker),
            exchange: "Nasdaq".to_owned(),
            sic: spec.sic,
            sic_description: spec.sic_desc.map(str::to_owned),
            is_financial: spec.is_financial,
            latest_filing_end: Some("2025-12-31".to_owned()),
            years_of_data: 6,
            quality_score: Decimal::from(spec.quality),
            in_price_pool: true,
            in_watchlist: false,
            bucket_opt: None,
            latest_price: Some(Decimal::from(100)),
            strike_price: Some(Decimal::from(110)),
            distance_to_strike_pct: spec.dist.map(Decimal::from),
            strict_fcf_yield_pct: spec.fcf_yield.map(Decimal::from),
            roic_5y_avg_pct: spec.roic_5y.map(Decimal::from),
            roic_5y_stddev_pct: Some(Decimal::new(15, 1)),
            gross_margin_5y_avg_pct: spec.gm_5y.map(Decimal::from),
            gross_margin_5y_stddev_pct: Some(Decimal::new(9, 1)),
            share_change_3y_pct: spec.share_3y.map(Decimal::from),
            sbc_to_ocf_pct: spec.sbc_ocf.map(Decimal::from),
            net_debt_to_oe: Some(Decimal::new(-4, 1)),
            strict_owner_earnings: Some(Decimal::from(1_000_000_000)),
            warnings_count: 1,
            warnings_json: serde_json::to_string(&vec![WarningFlag {
                code: "TEST_WARN".to_owned(),
                severity: WarningSeverity::Info,
                title: "Info".to_owned(),
                detail: "Test".to_owned(),
            }])
            .unwrap(),
            raw_sha256: Some("abc123".to_owned()),
        }
    }

    #[test]
    fn cli_status_and_journal_list_emit_valid_schema() {
        let dir = std::env::temp_dir().join(format!("m3-cli-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        store::save_watchlist(
            &paths,
            &WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "^GSPC".into(),
                default_target_return_pct: Decimal::from(10),
                companies: vec![CompanyEntry {
                    ticker: "AAPL".into(),
                    name: "Apple Inc.".into(),
                    bucket: Bucket::Core,
                    source: DataSource::Manual,
                    cik: None,
                    currency: "USD".into(),
                    circle: "生态".into(),
                    too_hard_reason: None,
                    assumptions: ValuationAssumptions {
                        multiple_low: Decimal::from(18),
                        multiple_high: Decimal::from(22),
                        target_return_pct: Decimal::from(10),
                        expected_growth_pct: Decimal::from(7),
                        strike_price_override: None,
                    },
                }],
            },
        )
        .unwrap();
        store::save_journal(
            &paths,
            &DecisionJournal {
                schema_version: 1,
                account_note: "PAPER".into(),
                currency: "USD".into(),
                starting_cash: Decimal::from(100_000),
                cash_balance: Decimal::from(100_000),
                benchmark_symbol: "^GSPC".into(),
                benchmark_start_price: None,
                positions: Vec::new(),
                entries: Vec::new(),
            },
        )
        .unwrap();

        let status = run(&paths, &["status".into()]).unwrap();
        assert_eq!(status["schema_version"], 1);
        assert_eq!(status["ok"], true);
        assert_eq!(status["data"]["companies"][0]["ticker"], "AAPL");

        let report = run(&paths, &["report".into(), "AAPL".into()]).unwrap();
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["ok"], true);
        assert_eq!(report["data"]["schema_version"], 1);
        assert_eq!(report["data"]["ticker"], "AAPL");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_universe_unsynced_and_flag_validation() {
        let dir =
            std::env::temp_dir().join(format!("m3-cli-universe-unsynced-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        let u_status = run(&paths, &["universe".into(), "status".into()]).unwrap();
        assert_eq!(u_status["schema_version"], 1);
        assert_eq!(u_status["ok"], true);
        assert_eq!(u_status["data"]["total_companies"], 0);

        let u_default = run(&paths, &["universe".into()]).unwrap();
        assert_eq!(u_default["ok"], true);
        assert_eq!(u_default["data"]["total_companies"], 0);

        let screen_err = run(&paths, &["universe".into(), "screen".into()]).unwrap_err();
        assert!(screen_err.to_string().contains("m3 universe sync"));

        let peers_err =
            run(&paths, &["universe".into(), "peers".into(), "ADSK".into()]).unwrap_err();
        assert!(peers_err.to_string().contains("m3 universe sync"));

        let limit_zero = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--limit".into(),
                "0".into(),
            ],
        )
        .unwrap_err();
        assert!(limit_zero.to_string().contains("between 1 and"));

        let limit_huge = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--limit".into(),
                "5001".into(),
            ],
        )
        .unwrap_err();
        assert!(limit_huge.to_string().contains("between 1 and 5000"));

        let peers_limit_huge = run(
            &paths,
            &[
                "universe".into(),
                "peers".into(),
                "ADSK".into(),
                "--limit".into(),
                "201".into(),
            ],
        )
        .unwrap_err();
        assert!(peers_limit_huge.to_string().contains("between 1 and 200"));

        let prices_top_zero = run(
            &paths,
            &[
                "universe".into(),
                "sync".into(),
                "--prices-top".into(),
                "0".into(),
            ],
        )
        .unwrap_err();
        assert!(prices_top_zero.to_string().contains("between 1 and 1000"));

        let prices_top_huge = run(
            &paths,
            &[
                "universe".into(),
                "sync".into(),
                "--prices-top".into(),
                "1001".into(),
            ],
        )
        .unwrap_err();
        assert!(prices_top_huge.to_string().contains("between 1 and 1000"));

        let roic_oob = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--min-roic".into(),
                "99999999".into(),
            ],
        )
        .unwrap_err();
        assert!(roic_oob.to_string().contains("must be between"));

        let min_years_oob = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--min-years".into(),
                "21".into(),
            ],
        )
        .unwrap_err();
        assert!(min_years_oob.to_string().contains("between 1 and 20"));

        let bad_sort = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--sort".into(),
                "bogus".into(),
            ],
        )
        .unwrap_err();
        assert!(bad_sort.to_string().contains("unknown sort column"));

        let roic_underflow = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--min-roic".into(),
                "0.00000000000000000000000000001e0".into(),
            ],
        )
        .unwrap_err();
        assert!(
            roic_underflow
                .to_string()
                .contains("exceeds maximum 28-decimal-place exact precision")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_scientific_decimal_flags_reject_silent_zero_and_preserve_exact_scale() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-sci-decimal-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        store::save_watchlist(
            &paths,
            &WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "^GSPC".into(),
                default_target_return_pct: Decimal::from(10),
                companies: Vec::new(),
            },
        )
        .unwrap();

        let snapshot = vec![
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "ZERO",
                cik: "0000000001",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(0),
                gm_5y: Some(50),
                sbc_ocf: Some(10),
                share_3y: Some(0),
                dist: Some(-5),
                fcf_yield: Some(5),
                quality: 50,
            }),
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "HIGH",
                cik: "0000000002",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(15),
                gm_5y: Some(80),
                sbc_ocf: Some(10),
                share_3y: Some(0),
                dist: Some(-5),
                fcf_yield: Some(5),
                quality: 80,
            }),
        ];

        {
            let mut db = LakeDb::open(&paths).unwrap();
            db.replace_sec_lake_data(&[], &[], &[], &snapshot).unwrap();
        }

        // Exact 1e-28 (represented as 29dp * e1) must parse as 1e-28, NOT round to 0,
        // and therefore must exclude the ROIC=0 row.
        let tiny_positive = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--min-roic".into(),
                "0.00000000000000000000000000001e1".into(),
            ],
        )
        .unwrap();
        assert_eq!(
            tiny_positive["data"]["filter"]["min_roic_5y"],
            "0.0000000000000000000000000001"
        );
        assert_eq!(tiny_positive["data"]["count"], 1);
        assert_eq!(tiny_positive["data"]["rows"][0]["ticker"], "HIGH");

        // Standard scientific notation (1.5e1 == 15) works identically to fixed decimal.
        let sci_fifteen = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--min-roic".into(),
                "1.5e1".into(),
            ],
        )
        .unwrap();
        assert_eq!(sci_fifteen["data"]["filter"]["min_roic_5y"], "15");
        assert_eq!(sci_fifteen["data"]["count"], 1);
        assert_eq!(sci_fifteen["data"]["rows"][0]["ticker"], "HIGH");

        let shares_underflow = run(
            &paths,
            &[
                "journal".into(),
                "record".into(),
                "--ticker".into(),
                "HIGH".into(),
                "--action".into(),
                "wait".into(),
                "--note".into(),
                "precision check".into(),
                "--shares".into(),
                "0.00000000000000000000000000001e0".into(),
            ],
        )
        .unwrap_err();
        assert!(
            shares_underflow
                .to_string()
                .contains("exceeds maximum 28-decimal-place exact precision")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_universe_status_screen_and_peers_on_synthetic_lake() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-universe-lake-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        store::save_watchlist(
            &paths,
            &WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "^GSPC".into(),
                default_target_return_pct: Decimal::from(10),
                companies: Vec::new(),
            },
        )
        .unwrap();

        let snapshot = vec![
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "ADSK",
                cik: "0000769397",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(28),
                gm_5y: Some(91),
                sbc_ocf: Some(42),
                share_3y: Some(-2),
                dist: Some(12),
                fcf_yield: Some(4),
                quality: 82,
            }),
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "PTC",
                cik: "0000857005",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(22),
                gm_5y: Some(80),
                sbc_ocf: Some(18),
                share_3y: Some(1),
                dist: Some(-5),
                fcf_yield: Some(5),
                quality: 86,
            }),
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "SNPS",
                cik: "0000883241",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(25),
                gm_5y: Some(79),
                sbc_ocf: Some(24),
                share_3y: Some(0),
                dist: Some(20),
                fcf_yield: Some(3),
                quality: 84,
            }),
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "ADBE",
                cik: "0000796343",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(35),
                gm_5y: Some(88),
                sbc_ocf: Some(19),
                share_3y: Some(-5),
                dist: Some(-8),
                fcf_yield: Some(5),
                quality: 93,
            }),
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "BAC",
                cik: "0000070858",
                sic: Some(6021),
                sic_desc: Some("National Commercial Banks"),
                is_financial: true,
                roic_5y: Some(40),
                gm_5y: Some(95),
                sbc_ocf: Some(5),
                share_3y: Some(-3),
                dist: Some(-10),
                fcf_yield: Some(8),
                quality: 0,
            }),
        ];

        {
            let now_ms = store::now_ms();
            let trade_date = m3_core::market::civil_iso_from_unix_secs((now_ms / 1000) as i64);
            let mut db = LakeDb::open(&paths).unwrap();
            db.replace_sec_lake_data(&[], &[], &[], &snapshot).unwrap();
            let prices: Vec<LakePriceDailyRow> = snapshot
                .iter()
                .map(|row| LakePriceDailyRow {
                    symbol: row.ticker.clone(),
                    trade_date: trade_date.clone(),
                    price: Decimal::from(100),
                    previous_close: Some(Decimal::from(99)),
                    currency: "USD".into(),
                    exchange: row.exchange.clone(),
                    market_time_ms: Some(now_ms),
                    fetched_at_ms: now_ms,
                    source_url: "https://example.test/quote".into(),
                })
                .collect();
            let quote_updates: Vec<QuoteSnapshotUpdate> = snapshot
                .iter()
                .map(|row| QuoteSnapshotUpdate {
                    cik: row.cik.clone(),
                    expected_ticker: row.ticker.clone(),
                    expected_raw_sha256: row.raw_sha256.clone(),
                    expected_latest_filing_end: row.latest_filing_end.clone(),
                    expected_basis_period_end: None,
                    quote_market_time_ms: Some(now_ms),
                    quote_fetched_at_ms: now_ms,
                    latest_price: row.latest_price,
                    strike_price: row.strike_price,
                    distance_to_strike_pct: row.distance_to_strike_pct,
                    strict_fcf_yield_pct: row.strict_fcf_yield_pct,
                })
                .collect();
            db.upsert_prices_and_update_snapshot(&prices, &quote_updates, &[])
                .unwrap();
            db.write_watermark(&SyncWatermark {
                source_key: "sec_companyfacts_zip".into(),
                cursor: Some(trade_date),
                etag: None,
                last_modified: None,
                synced_at_ms: 1_795_400_000_000,
            })
            .unwrap();
            db.write_watermark(&SyncWatermark {
                source_key: "yahoo_prices".into(),
                cursor: None,
                etag: None,
                last_modified: None,
                synced_at_ms: 1_795_400_001_000,
            })
            .unwrap();
        }

        let u_status = run(&paths, &["universe".into(), "status".into()]).unwrap();
        assert_eq!(u_status["schema_version"], 1);
        assert_eq!(u_status["ok"], true);
        assert_eq!(u_status["data"]["total_companies"], 5);
        assert_eq!(u_status["data"]["parsed_financial_companies"], 5);
        assert_eq!(u_status["data"]["non_financial_companies"], 4);
        assert_eq!(u_status["data"]["quality_pool_count"], 5);
        assert_eq!(u_status["data"]["priced_count"], 5);
        assert_eq!(u_status["data"]["strike_zone_count"], 3);
        assert_eq!(u_status["data"]["last_sec_sync_ms"], 1_795_400_000_000u64);
        assert_eq!(u_status["data"]["last_price_sync_ms"], 1_795_400_001_000u64);

        let screened = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--min-roic".into(),
                "20".into(),
                "--max-sbc-ocf".into(),
                "25".into(),
                "--max-share-change-3y".into(),
                "2".into(),
                "--min-years".into(),
                "5".into(),
                "--exclude-financials".into(),
                "--strike-only".into(),
                "--query".into(),
                "Prepackaged".into(),
                "--sort".into(),
                "roic".into(),
                "--limit".into(),
                "1".into(),
            ],
        )
        .unwrap();
        assert_eq!(screened["schema_version"], 1);
        assert_eq!(screened["ok"], true);
        assert_eq!(screened["data"]["count"], 1);
        assert_eq!(screened["data"]["rows"][0]["ticker"], "ADBE");

        let with_fin = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--include-financials".into(),
                "--sort".into(),
                "distance".into(),
                "--asc".into(),
                "--limit".into(),
                "10".into(),
            ],
        )
        .unwrap();
        assert_eq!(with_fin["data"]["count"], 5);
        assert_eq!(with_fin["data"]["rows"][0]["ticker"], "BAC");

        let peers = run(
            &paths,
            &[
                "universe".into(),
                "peers".into(),
                "adsk".into(),
                "--limit".into(),
                "2".into(),
            ],
        )
        .unwrap();
        assert_eq!(peers["schema_version"], 1);
        assert_eq!(peers["ok"], true);
        assert_eq!(peers["data"]["target"]["ticker"], "ADSK");
        assert_eq!(peers["data"]["peer_count"], 3);
        assert!(
            peers["data"]["sic_group"]
                .as_str()
                .unwrap()
                .contains("7372")
        );
        assert_eq!(peers["data"]["roic_percentile"], "66.67");
        assert_eq!(peers["data"]["top_peers"].as_array().unwrap().len(), 2);

        let added = run(
            &paths,
            &[
                "add".into(),
                "PTC".into(),
                "--bucket".into(),
                "core".into(),
                "--name".into(),
                "PTC Inc.".into(),
                "--circle".into(),
                "CAD/PLM".into(),
            ],
        )
        .unwrap();
        assert_eq!(added["ok"], true);
        let ptc_screen = run(
            &paths,
            &[
                "universe".into(),
                "screen".into(),
                "--query".into(),
                "PTC".into(),
            ],
        )
        .unwrap();
        assert_eq!(ptc_screen["data"]["rows"][0]["in_watchlist"], true);
        assert_eq!(ptc_screen["data"]["rows"][0]["bucket_opt"], "core");

        fs::write(paths.lake_db_path(), b"corrupt-duckdb").unwrap();
        let add_db_err = run(
            &paths,
            &[
                "add".into(),
                "NVDA".into(),
                "--bucket".into(),
                "watch".into(),
            ],
        )
        .unwrap_err();
        assert!(
            add_db_err.to_string().contains("m3.duckdb"),
            "unexpected add error: {add_db_err:#}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_status_and_report_suppress_expired_quote_and_warrant_strike_status() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-status-consistency-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());
        let now_ms = store::now_ms();
        let stale_ms = now_ms.saturating_sub(10 * 24 * 60 * 60 * 1000);

        let acme_raw = br#"{
            "entityName": "ACME CORP",
            "facts": { "us-gaap": {
                "Revenues": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":1000000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "GrossProfit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":600000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "OperatingIncomeLoss": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "IncomeTaxExpenseBenefit": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":60000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":300000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":260000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":20000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "ShareBasedCompensation": { "units": { "USD": [
                    {"start":"2025-01-01","end":"2025-12-31","val":10000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": [
                    {"end":"2025-12-31","val":200000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "LongTermDebtNoncurrent": { "units": { "USD": [
                    {"end":"2025-12-31","val":50000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "StockholdersEquity": { "units": { "USD": [
                    {"end":"2025-12-31","val":800000000,"form":"10-K","filed":"2026-02-10"}
                ]}},
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": [
                    {"start":"2025-01-01","end":"2025-12-31","val":100000000,"form":"10-K","filed":"2026-02-10"}
                ]}}
            }}
        }"#;

        let assumptions = ValuationAssumptions {
            multiple_low: Decimal::from(18),
            multiple_high: Decimal::from(22),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(7),
            strike_price_override: None,
        };
        let acme_entry = CompanyEntry {
            ticker: "ACME".into(),
            name: "Acme Corp.".into(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: Some("0000000100".into()),
            currency: "USD".into(),
            circle: "Software".into(),
            too_hard_reason: None,
            assumptions: assumptions.clone(),
        };
        let warrant_entry = CompanyEntry {
            ticker: "SBCWW".into(),
            name: "SBC Warrant".into(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: Some("0001930313".into()),
            currency: "USD".into(),
            circle: "Healthcare".into(),
            too_hard_reason: None,
            assumptions,
        };
        store::save_watchlist(
            &paths,
            &WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "^GSPC".into(),
                default_target_return_pct: Decimal::from(10),
                companies: vec![acme_entry.clone(), warrant_entry],
            },
        )
        .unwrap();
        store::save_journal(
            &paths,
            &DecisionJournal {
                schema_version: 1,
                account_note: "PAPER".into(),
                currency: "USD".into(),
                starting_cash: Decimal::from(100_000),
                cash_balance: Decimal::from(100_000),
                benchmark_symbol: "^GSPC".into(),
                benchmark_start_price: None,
                positions: Vec::new(),
                entries: Vec::new(),
            },
        )
        .unwrap();

        let acme_facts = m3_core::edgar::parse_companyfacts_bytes(
            acme_raw,
            "ACME",
            "0000000100",
            "https://sec.test",
            now_ms,
        )
        .unwrap();
        let sbcww_facts = m3_core::edgar::parse_companyfacts_bytes(
            acme_raw,
            "SBCWW",
            "0001930313",
            "https://sec.test",
            now_ms,
        )
        .unwrap();
        store::write_json_atomic(&paths.sec_facts_summary_path("ACME"), &acme_facts).unwrap();
        store::write_json_atomic(&paths.sec_facts_summary_path("SBCWW"), &sbcww_facts).unwrap();

        let stale_price = m3_core::model::PriceSnapshot {
            schema_version: 1,
            symbol: "ACME".into(),
            price: Decimal::from(10),
            previous_close: Some(Decimal::from(10)),
            currency: "USD".into(),
            exchange: "Nasdaq".into(),
            market_time_ms: Some(stale_ms),
            fetched_at_ms: stale_ms,
            source_url: "https://example.test/acme".into(),
        };
        let fresh_warrant_price = m3_core::model::PriceSnapshot {
            schema_version: 1,
            symbol: "SBCWW".into(),
            price: Decimal::from(5),
            previous_close: Some(Decimal::from(5)),
            currency: "USD".into(),
            exchange: "Nasdaq".into(),
            market_time_ms: Some(now_ms),
            fetched_at_ms: now_ms,
            source_url: "https://example.test/sbcww".into(),
        };
        let expired_benchmark = m3_core::model::PriceSnapshot {
            schema_version: 1,
            symbol: "^GSPC".into(),
            price: Decimal::from(5000),
            previous_close: Some(Decimal::from(5000)),
            currency: "USD".into(),
            exchange: "SNP".into(),
            market_time_ms: Some(stale_ms),
            fetched_at_ms: stale_ms,
            source_url: "https://example.test/gspc".into(),
        };
        store::write_json_atomic(&paths.price_path("ACME"), &stale_price).unwrap();
        store::write_json_atomic(&paths.price_path("SBCWW"), &fresh_warrant_price).unwrap();
        store::write_json_atomic(&paths.price_path("^GSPC"), &expired_benchmark).unwrap();

        // Seed a stale cached report claiming InStrikeZone from an old quote.
        let mut stale_cached_report = m3_core::calculator::build_report(
            &acme_entry,
            Some(&acme_facts),
            Some(&stale_price),
            stale_ms,
        );
        stale_cached_report.status = m3_core::model::StrikeZoneStatus::InStrikeZone;
        store::write_json_atomic(&paths.computed_report_path("ACME"), &stale_cached_report)
            .unwrap();

        let status = run(&paths, &["status".into()]).unwrap();
        assert_eq!(status["data"]["benchmark"], serde_json::Value::Null);
        let acme_row = &status["data"]["companies"][0];
        assert_eq!(acme_row["ticker"], "ACME");
        assert_eq!(acme_row["status"], "wait");
        assert_eq!(acme_row["price"], serde_json::Value::Null);
        assert_eq!(acme_row["distance_to_strike_pct"], serde_json::Value::Null);
        assert_eq!(acme_row["strict_fcf_yield_pct"], serde_json::Value::Null);

        let sbcww_row = &status["data"]["companies"][1];
        assert_eq!(sbcww_row["ticker"], "SBCWW");
        assert_ne!(sbcww_row["status"], "in_strike_zone");
        assert_eq!(sbcww_row["strike_price"], serde_json::Value::Null);
        assert_eq!(sbcww_row["distance_to_strike_pct"], serde_json::Value::Null);
        assert_eq!(sbcww_row["strict_fcf_yield_pct"], serde_json::Value::Null);

        let acme_rep = run(&paths, &["report".into(), "ACME".into()]).unwrap();
        assert_eq!(acme_rep["data"]["status"], "wait");
        assert_eq!(acme_rep["data"]["price"], serde_json::Value::Null);

        let sbcww_rep = run(&paths, &["report".into(), "SBCWW".into()]).unwrap();
        assert_ne!(sbcww_rep["data"]["status"], "in_strike_zone");
        assert_eq!(
            sbcww_rep["data"]["fy_valuation"]["strike_price"],
            serde_json::Value::Null
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_l1_events_inbox_and_universe_similar_validation_and_queries() {
        use m3_core::{
            lake_l1::{DocChunkRow, LakeEventRow, SignalEvidence, SignalInboxRow},
            latent::{
                LOCAL_EMBEDDING_DIM, LOCAL_EMBEDDING_MODEL, encode_embedding_json, local_embed,
                sha256_hex,
            },
        };

        let dir = std::env::temp_dir().join(format!(
            "m3-cli-l1-suite-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        store::save_watchlist(
            &paths,
            &WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "^GSPC".into(),
                default_target_return_pct: Decimal::from(10),
                companies: Vec::new(),
            },
        )
        .unwrap();

        // Empty-lake defaults for events list & inbox list; unsynced error for similar & triage.
        let empty_ev = run(&paths, &["events".into(), "list".into()]).unwrap();
        assert_eq!(empty_ev["ok"], true);
        assert_eq!(empty_ev["data"]["count"], 0);

        let empty_inbox = run(&paths, &["inbox".into(), "list".into()]).unwrap();
        assert_eq!(empty_inbox["ok"], true);
        assert_eq!(empty_inbox["data"]["count"], 0);

        let sim_unsynced = run(
            &paths,
            &["universe".into(), "similar".into(), "ADSK".into()],
        )
        .unwrap_err();
        assert!(sim_unsynced.to_string().contains("m3 universe sync"));

        let triage_unsynced = run(
            &paths,
            &[
                "inbox".into(),
                "triage".into(),
                "sig-1".into(),
                "--status".into(),
                "watch".into(),
            ],
        )
        .unwrap_err();
        assert!(triage_unsynced.to_string().contains("m3 universe sync"));

        // Flag validation checks.
        assert!(
            run(
                &paths,
                &[
                    "events".into(),
                    "catchup".into(),
                    "--max-ciks".into(),
                    "0".into()
                ]
            )
            .is_err()
        );
        assert!(
            run(
                &paths,
                &[
                    "inbox".into(),
                    "list".into(),
                    "--status".into(),
                    "bogus".into()
                ]
            )
            .is_err()
        );
        assert!(
            run(
                &paths,
                &[
                    "inbox".into(),
                    "list".into(),
                    "--kind".into(),
                    "bogus".into()
                ]
            )
            .is_err()
        );
        assert!(run(&paths, &["inbox".into(), "triage".into(), "sig-1".into()]).is_err());
        assert!(
            run(
                &paths,
                &[
                    "universe".into(),
                    "similar".into(),
                    "--limit".into(),
                    "201".into(),
                    "ADSK".into()
                ]
            )
            .is_err()
        );

        let snapshot = vec![
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "ADSK",
                cik: "0000769397",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(28),
                gm_5y: Some(91),
                sbc_ocf: Some(42),
                share_3y: Some(-2),
                dist: Some(12),
                fcf_yield: Some(4),
                quality: 82,
            }),
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "PTC",
                cik: "0000857005",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(22),
                gm_5y: Some(80),
                sbc_ocf: Some(18),
                share_3y: Some(1),
                dist: Some(-5),
                fcf_yield: Some(5),
                quality: 86,
            }),
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "BAC",
                cik: "0000070858",
                sic: Some(6021),
                sic_desc: Some("National Commercial Banks"),
                is_financial: true,
                roic_5y: Some(40),
                gm_5y: Some(95),
                sbc_ocf: Some(5),
                share_3y: Some(-3),
                dist: Some(-10),
                fcf_yield: Some(8),
                quality: 0,
            }),
        ];

        {
            let db = LakeDb::open(&paths).unwrap();
            let mut db_mut = db;
            db_mut
                .replace_sec_lake_data(&[], &[], &[], &snapshot)
                .unwrap();
            db_mut.ensure_l1_schema(&paths).unwrap();

            let adsk_text = "Autodesk builds enterprise engineering CAD design and subscription construction software.";
            let ptc_text = "PTC provides industrial engineering CAD and PLM subscription software for manufacturing.";
            let bac_text =
                "Bank of America provides commercial banking deposits and consumer credit loans.";
            let chunks = vec![
                DocChunkRow {
                    chunk_id: "chunk-adsk-1".into(),
                    cik: "0000769397".into(),
                    ticker: "ADSK".into(),
                    doc_type: "10-K".into(),
                    source_id: "acc-adsk-1".into(),
                    period_end: Some("2026-01-31".into()),
                    filing_date: Some("2026-03-10".into()),
                    section: "item_1".into(),
                    title: "Business".into(),
                    content: adsk_text.into(),
                    content_sha256: sha256_hex(adsk_text.as_bytes()),
                    source_url: "https://www.sec.gov/Archives/edgar/data/769397/adsk.htm".into(),
                    embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                    embedding_dim: LOCAL_EMBEDDING_DIM,
                    embedding_json: encode_embedding_json(&local_embed(adsk_text)),
                },
                DocChunkRow {
                    chunk_id: "chunk-ptc-1".into(),
                    cik: "0000857005".into(),
                    ticker: "PTC".into(),
                    doc_type: "10-K".into(),
                    source_id: "acc-ptc-1".into(),
                    period_end: Some("2025-09-30".into()),
                    filing_date: Some("2025-11-15".into()),
                    section: "item_1".into(),
                    title: "Business".into(),
                    content: ptc_text.into(),
                    content_sha256: sha256_hex(ptc_text.as_bytes()),
                    source_url: "https://www.sec.gov/Archives/edgar/data/857005/ptc.htm".into(),
                    embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                    embedding_dim: LOCAL_EMBEDDING_DIM,
                    embedding_json: encode_embedding_json(&local_embed(ptc_text)),
                },
                DocChunkRow {
                    chunk_id: "chunk-bac-1".into(),
                    cik: "0000070858".into(),
                    ticker: "BAC".into(),
                    doc_type: "10-K".into(),
                    source_id: "acc-bac-1".into(),
                    period_end: Some("2025-12-31".into()),
                    filing_date: Some("2026-02-20".into()),
                    section: "item_1".into(),
                    title: "Business".into(),
                    content: bac_text.into(),
                    content_sha256: sha256_hex(bac_text.as_bytes()),
                    source_url: "https://www.sec.gov/Archives/edgar/data/70858/bac.htm".into(),
                    embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                    embedding_dim: LOCAL_EMBEDDING_DIM,
                    embedding_json: encode_embedding_json(&local_embed(bac_text)),
                },
            ];
            db_mut.upsert_doc_chunks(&chunks).unwrap();

            db_mut
                .upsert_events(&[LakeEventRow {
                    event_id: "ev-ptc-8k".into(),
                    source: "sec_edgar".into(),
                    cik: Some("0000857005".into()),
                    ticker: Some("PTC".into()),
                    event_type: "sec_8k".into(),
                    occurred_at_ms: 1_795_450_000_000,
                    filing_date: Some("2026-11-20".into()),
                    title: "PTC Form 8-K Item 2.02".into(),
                    summary: "Strong recurring ARR growth".into(),
                    url: "https://www.sec.gov/Archives/edgar/data/857005/8k.htm".into(),
                    metadata_json: "{}".into(),
                    processed_mask: 0,
                }])
                .unwrap();

            db_mut
                .upsert_signals(&[
                    SignalInboxRow {
                        signal_id: "sig-ptc-disc".into(),
                        kind: SignalKind::Discovery,
                        score: 0.91,
                        primary_ticker: "PTC".into(),
                        tickers: vec!["PTC".into()],
                        title: "PTC 新浮现高质量击球候选".into(),
                        summary: "5Y ROIC 22%, 位于击球区".into(),
                        evidence: vec![SignalEvidence {
                            chunk_id: Some("chunk-ptc-1".into()),
                            ticker: "PTC".into(),
                            doc_type: "10-K".into(),
                            section: "item_1".into(),
                            filing_date: Some("2025-11-15".into()),
                            title: "Business".into(),
                            quote: ptc_text.into(),
                            source_url: "https://www.sec.gov/Archives/edgar/data/857005/ptc.htm"
                                .into(),
                            similarity: 0.91,
                        }],
                        status: SignalStatus::Unread,
                        event_id: Some("ev-ptc-8k".into()),
                        created_at_ms: 1_795_450_000_000,
                        updated_at_ms: 1_795_450_000_000,
                    },
                    SignalInboxRow {
                        signal_id: "sig-adsk-ripple".into(),
                        kind: SignalKind::Ripple,
                        score: 0.77,
                        primary_ticker: "ADSK".into(),
                        tickers: vec!["ADSK".into(), "PTC".into()],
                        title: "PTC 8-K 隐空间传导至 ADSK".into(),
                        summary: "工业 CAD 订阅景气度共振".into(),
                        evidence: Vec::new(),
                        status: SignalStatus::Unread,
                        event_id: Some("ev-ptc-8k".into()),
                        created_at_ms: 1_795_450_000_000,
                        updated_at_ms: 1_795_450_000_000,
                    },
                ])
                .unwrap();
        }

        // `m3 events catchup --skip-sec --skip-news --skip-docs` offline check.
        let catchup = run(
            &paths,
            &[
                "events".into(),
                "catchup".into(),
                "--skip-sec".into(),
                "--skip-news".into(),
                "--skip-docs".into(),
                "--max-ciks".into(),
                "5".into(),
                "--max-docs".into(),
                "2".into(),
                "--max-news-tickers".into(),
                "2".into(),
            ],
        )
        .unwrap();
        assert_eq!(catchup["ok"], true);
        assert_eq!(catchup["data"]["flagship_tokens_used"], 0);

        // `m3 events list`
        let ev_list = run(
            &paths,
            &[
                "events".into(),
                "list".into(),
                "--ticker".into(),
                "ptc".into(),
                "--type".into(),
                "sec_8k".into(),
                "--limit".into(),
                "10".into(),
            ],
        )
        .unwrap();
        assert_eq!(ev_list["ok"], true);
        assert_eq!(ev_list["data"]["count"], 1);
        assert_eq!(ev_list["data"]["events"][0]["event_id"], "ev-ptc-8k");

        // `m3 inbox list`
        let inbox_disc = run(
            &paths,
            &[
                "inbox".into(),
                "list".into(),
                "--status".into(),
                "unread".into(),
                "--kind".into(),
                "discovery".into(),
                "--limit".into(),
                "10".into(),
            ],
        )
        .unwrap();
        assert_eq!(inbox_disc["ok"], true);
        let disc_signals = inbox_disc["data"]["signals"].as_array().unwrap();
        let ptc_disc = disc_signals
            .iter()
            .find(|s| s["signal_id"] == "sig-ptc-disc")
            .expect("sig-ptc-disc should appear in unread discovery signals");
        assert_eq!(ptc_disc["evidence"][0]["doc_type"], "10-K");

        // `m3 inbox triage ... --promote-watch`
        let triaged = run(
            &paths,
            &[
                "inbox".into(),
                "triage".into(),
                "sig-ptc-disc".into(),
                "--status".into(),
                "watch".into(),
                "--promote-watch".into(),
            ],
        )
        .unwrap();
        assert_eq!(triaged["ok"], true);
        assert_eq!(triaged["data"]["signal"]["status"], "watch");
        assert_eq!(triaged["data"]["promoted_to_watch"]["ticker"], "PTC");
        assert_eq!(triaged["data"]["promoted_to_watch"]["bucket"], "watch");

        let unread_after = run(
            &paths,
            &[
                "inbox".into(),
                "list".into(),
                "--status".into(),
                "unread".into(),
            ],
        )
        .unwrap();
        let unread_signals = unread_after["data"]["signals"].as_array().unwrap();
        assert!(
            unread_signals
                .iter()
                .all(|s| s["signal_id"] != "sig-ptc-disc")
        );
        assert!(
            unread_signals
                .iter()
                .any(|s| s["signal_id"] == "sig-adsk-ripple")
        );

        // `m3 universe similar` (by ticker and by text + financial hard filter)
        let sim_ticker = run(
            &paths,
            &[
                "universe".into(),
                "similar".into(),
                "ADSK".into(),
                "--ticker".into(),
                "--limit".into(),
                "5".into(),
            ],
        )
        .unwrap();
        assert_eq!(sim_ticker["ok"], true);
        assert_eq!(sim_ticker["data"]["as_ticker"], true);
        assert_eq!(sim_ticker["data"]["count"], 1);
        assert_eq!(sim_ticker["data"]["hits"][0]["company"]["ticker"], "PTC");
        assert_eq!(
            sim_ticker["data"]["hits"][0]["company"]["in_watchlist"],
            true
        );

        let sim_query = run(
            &paths,
            &[
                "universe".into(),
                "similar".into(),
                "enterprise engineering CAD subscription software".into(),
                "--min-roic".into(),
                "20".into(),
                "--max-sbc-ocf".into(),
                "25".into(),
                "--exclude-financials".into(),
                "--limit".into(),
                "5".into(),
            ],
        )
        .unwrap();
        assert_eq!(sim_query["ok"], true);
        assert_eq!(sim_query["data"]["count"], 1);
        assert_eq!(sim_query["data"]["hits"][0]["company"]["ticker"], "PTC");

        let sim_with_fin = run(
            &paths,
            &[
                "universe".into(),
                "similar".into(),
                "banking deposits credit".into(),
                "--include-financials".into(),
                "--limit".into(),
                "5".into(),
            ],
        )
        .unwrap();
        assert_eq!(sim_with_fin["ok"], true);
        assert_eq!(sim_with_fin["data"]["hits"][0]["company"]["ticker"], "BAC");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_l2_budget_themes_research_status_and_budget_blocked_run() {
        use m3_core::{
            budget::BudgetConfig,
            lake_l1::DocChunkRow,
            lake_l2::{ResearchRunRow, ResearchRunStatus},
            latent::{
                LOCAL_EMBEDDING_DIM, LOCAL_EMBEDDING_MODEL, encode_embedding_json, local_embed,
                sha256_hex,
            },
        };

        let dir = std::env::temp_dir().join(format!(
            "m3-cli-l2-suite-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        store::save_watchlist(
            &paths,
            &WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "^GSPC".into(),
                default_target_return_pct: Decimal::from(10),
                companies: Vec::new(),
            },
        )
        .unwrap();

        // 1. Unsynced defaults for budget status, research status, themes list, and error for themes sync.
        let b_init = run(&paths, &["budget".into(), "status".into()]).unwrap();
        assert_eq!(b_init["ok"], true);
        assert_eq!(b_init["data"]["config"]["monthly_budget_usd"], "10");
        assert_eq!(b_init["data"]["remaining_monthly_usd"], "10");
        assert_eq!(b_init["data"]["usage"]["total_runs"], 0);

        let r_init = run(&paths, &["research".into(), "status".into()]).unwrap();
        assert_eq!(r_init["ok"], true);
        assert_eq!(r_init["data"]["count"], 0);

        let t_init = run(&paths, &["themes".into(), "list".into()]).unwrap();
        assert_eq!(t_init["ok"], true);
        assert_eq!(t_init["data"]["clusters"].as_array().unwrap().len(), 0);

        let t_sync_err = run(&paths, &["themes".into(), "sync".into()]).unwrap_err();
        assert!(t_sync_err.to_string().contains("m3 universe sync"));

        // Flag validation for research run & research status.
        assert!(run(&paths, &["research".into(), "run".into()]).is_err());
        assert!(
            run(
                &paths,
                &[
                    "research".into(),
                    "run".into(),
                    "ADSK".into(),
                    "--trigger".into(),
                    "bogus".into()
                ]
            )
            .is_err()
        );
        assert!(
            run(
                &paths,
                &[
                    "research".into(),
                    "status".into(),
                    "--limit".into(),
                    "0".into()
                ]
            )
            .is_err()
        );

        // 2. Seed synthetic L0/L1 lakehouse + one historical L2 research run.
        let snapshot = vec![
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "ADSK",
                cik: "0000769397",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(28),
                gm_5y: Some(91),
                sbc_ocf: Some(42),
                share_3y: Some(-2),
                dist: Some(12),
                fcf_yield: Some(4),
                quality: 82,
            }),
            synthetic_universe_row(SyntheticRowSpec {
                ticker: "PTC",
                cik: "0000857005",
                sic: Some(7372),
                sic_desc: Some("Prepackaged Software"),
                is_financial: false,
                roic_5y: Some(22),
                gm_5y: Some(80),
                sbc_ocf: Some(18),
                share_3y: Some(1),
                dist: Some(-5),
                fcf_yield: Some(5),
                quality: 86,
            }),
        ];

        {
            let mut db = LakeDb::open(&paths).unwrap();
            db.replace_sec_lake_data(&[], &[], &[], &snapshot).unwrap();
            db.ensure_l1_schema(&paths).unwrap();
            let adsk_text =
                "Autodesk CAD subscription design software for architecture and engineering.";
            let ptc_text = "PTC industrial CAD PLM subscription software for manufacturing.";
            db.upsert_doc_chunks(&[
                DocChunkRow {
                    chunk_id: "chunk-adsk-theme".into(),
                    cik: "0000769397".into(),
                    ticker: "ADSK".into(),
                    doc_type: "10-K".into(),
                    source_id: "acc-adsk".into(),
                    period_end: Some("2026-01-31".into()),
                    filing_date: Some("2026-03-10".into()),
                    section: "item_1".into(),
                    title: "Business".into(),
                    content: adsk_text.into(),
                    content_sha256: sha256_hex(adsk_text.as_bytes()),
                    source_url: "https://www.sec.gov/adsk".into(),
                    embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                    embedding_dim: LOCAL_EMBEDDING_DIM,
                    embedding_json: encode_embedding_json(&local_embed(adsk_text)),
                },
                DocChunkRow {
                    chunk_id: "chunk-ptc-theme".into(),
                    cik: "0000857005".into(),
                    ticker: "PTC".into(),
                    doc_type: "10-K".into(),
                    source_id: "acc-ptc".into(),
                    period_end: Some("2025-09-30".into()),
                    filing_date: Some("2025-11-15".into()),
                    section: "item_1".into(),
                    title: "Business".into(),
                    content: ptc_text.into(),
                    content_sha256: sha256_hex(ptc_text.as_bytes()),
                    source_url: "https://www.sec.gov/ptc".into(),
                    embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                    embedding_dim: LOCAL_EMBEDDING_DIM,
                    embedding_json: encode_embedding_json(&local_embed(ptc_text)),
                },
            ])
            .unwrap();

            db.insert_research_run(&ResearchRunRow {
                run_id: "run-hist-1".into(),
                ticker: "ADSK".into(),
                trigger: "manual".into(),
                focus: Some("moat".into()),
                model: "test-model".into(),
                input_tokens: 1_000,
                output_tokens: 500,
                cost_usd: Decimal::new(15, 2),
                started_at_ms: store::now_ms().saturating_sub(1_000),
                finished_at_ms: Some(store::now_ms()),
                status: ResearchRunStatus::Completed,
                error: None,
                memo_path: Some("workbench/memos/ADSK.md".into()),
                perspectives_json: "[]".into(),
                citations_json: "[]".into(),
            })
            .unwrap();
        }

        // 3. `m3 themes sync` + `m3 themes list`
        let t_sync = run(&paths, &["themes".into(), "sync".into()]).unwrap();
        assert_eq!(t_sync["ok"], true);
        assert!(t_sync["data"]["total_indexed_companies"].as_u64().unwrap() >= 2);
        assert!(!t_sync["data"]["clusters"].as_array().unwrap().is_empty());

        let t_list = run(&paths, &["themes".into(), "list".into()]).unwrap();
        assert_eq!(t_list["ok"], true);
        assert_eq!(
            t_list["data"]["clusters"].as_array().unwrap().len(),
            t_sync["data"]["clusters"].as_array().unwrap().len()
        );

        // 4. `m3 research status` + `m3 budget status`
        let r_status = run(
            &paths,
            &[
                "research".into(),
                "status".into(),
                "--ticker".into(),
                "adsk".into(),
                "--limit".into(),
                "5".into(),
            ],
        )
        .unwrap();
        assert_eq!(r_status["ok"], true);
        assert_eq!(r_status["data"]["count"], 1);
        assert_eq!(r_status["data"]["runs"][0]["run_id"], "run-hist-1");

        // 5. `m3 research run` with budget exhausted -> hard-blocked cleanly without LLM boot.
        budget::save_budget_config(
            &paths,
            &BudgetConfig {
                monthly_budget_usd: Decimal::ZERO,
                ..BudgetConfig::default()
            },
        )
        .unwrap();

        let blocked = run(
            &paths,
            &[
                "research".into(),
                "run".into(),
                "PTC".into(),
                "--focus".into(),
                "check moat".into(),
                "--trigger".into(),
                "cli".into(),
            ],
        )
        .unwrap();
        assert_eq!(blocked["ok"], false);
        assert_eq!(blocked["data"]["status"], "blocked_budget");
        assert_eq!(blocked["data"]["input_tokens"], 0);
        assert_eq!(blocked["data"]["cost_usd"], "0");

        let b_after = run(&paths, &["budget".into(), "status".into()]).unwrap();
        assert_eq!(b_after["ok"], true);
        assert_eq!(b_after["data"]["usage"]["completed_runs"], 1);
        assert_eq!(b_after["data"]["usage"]["blocked_runs"], 1);
        assert_eq!(b_after["data"]["usage"]["total_cost_usd"], "0.15");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_help_covers_all_commands_and_extracts_global_flags() {
        let root = help::render_root_help();
        let commands = [
            "status",
            "sync",
            "report",
            "dossier",
            "add",
            "journal",
            "industry",
            "start",
            "universe",
            "events",
            "inbox",
            "themes",
            "research",
            "budget",
            "briefing",
            "triage",
            "falsification",
            "alan",
            "app",
            "mcp",
            "storage",
            "doctor",
            "workspace",
            "update",
            "version",
            "help",
        ];
        for cmd in commands {
            assert!(root.contains(cmd), "root help missing `{cmd}`");
            assert!(
                help::render_command_help(cmd).is_some(),
                "command help missing for `{cmd}`"
            );
        }
        assert!(help::render_command_help("nonexistent-command").is_none());
        assert!(
            help::render_command_help("mcp")
                .unwrap()
                .contains("--read-only")
        );

        let (fmt_pretty, stripped_pretty) =
            extract_global_format(&["status".into(), "--pretty".into()]);
        assert_eq!(fmt_pretty, OutputFormat::Pretty);
        assert_eq!(stripped_pretty, vec!["status".to_string()]);

        let (fmt_compact, stripped_compact) =
            extract_global_format(&["--json".into(), "doctor".into()]);
        assert_eq!(fmt_compact, OutputFormat::Compact);
        assert_eq!(stripped_compact, vec!["doctor".to_string()]);

        let (fmt_note_literal, preserved_note) = extract_global_format(&[
            "journal".into(),
            "record".into(),
            "--note".into(),
            "--pretty".into(),
        ]);
        assert_eq!(fmt_note_literal, OutputFormat::Auto);
        assert_eq!(
            preserved_note,
            vec![
                "journal".to_string(),
                "record".to_string(),
                "--note".to_string(),
                "--pretty".to_string(),
            ]
        );

        let (fmt_similar, stripped_similar) = extract_global_format(&[
            "universe".into(),
            "similar".into(),
            "AAPL".into(),
            "--ticker".into(),
            "--pretty".into(),
        ]);
        assert_eq!(fmt_similar, OutputFormat::Pretty);
        assert_eq!(
            stripped_similar,
            vec![
                "universe".to_string(),
                "similar".to_string(),
                "AAPL".to_string(),
                "--ticker".to_string(),
            ]
        );

        let (fmt_period, stripped_period) = extract_global_format(&[
            "briefing".into(),
            "show".into(),
            "--period".into(),
            "weekly".into(),
            "--json".into(),
        ]);
        assert_eq!(fmt_period, OutputFormat::Compact);
        assert_eq!(
            stripped_period,
            vec![
                "briefing".to_string(),
                "show".to_string(),
                "--period".to_string(),
                "weekly".to_string(),
            ]
        );

        let (fmt_verdict, stripped_verdict) = extract_global_format(&[
            "triage".into(),
            "status".into(),
            "--verdict".into(),
            "material".into(),
            "--pretty".into(),
        ]);
        assert_eq!(fmt_verdict, OutputFormat::Pretty);
        assert_eq!(
            stripped_verdict,
            vec![
                "triage".to_string(),
                "status".to_string(),
                "--verdict".to_string(),
                "material".to_string(),
            ]
        );
    }

    #[test]
    fn cli_storage_status_and_clean_protects_workbench() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-storage-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        let paths = WorkspacePaths::from_root(dir.clone());
        fs::create_dir_all(paths.lake_raw_sec_dir()).unwrap();
        fs::create_dir_all(paths.data_dir.join("raw")).unwrap();
        fs::create_dir_all(&paths.workbench_dir).unwrap();

        fs::write(paths.lake_raw_sec_dir().join("bulk.zip"), vec![b's'; 1500]).unwrap();
        fs::write(paths.data_dir.join("raw/prices.json"), vec![b'q'; 400]).unwrap();
        let watchlist = paths.workbench_dir.join("watchlist.json");
        fs::write(&watchlist, br#"{"schema_version":1,"companies":[]}"#).unwrap();

        let status = cmd_storage_with_updater(&paths, &["status".into()], None).unwrap();
        assert_eq!(status["schema_version"], 1);
        assert_eq!(status["ok"], true);
        assert!(status["data"]["cleanable_bytes"].as_u64().unwrap() >= 1900);

        let via_run = run(&paths, &["storage".into(), "status".into()]).unwrap();
        assert_eq!(via_run["ok"], true);

        let blocked_err =
            cmd_storage_with_updater(&paths, &["clean".into(), "personal_workbench".into()], None)
                .unwrap_err();
        assert!(blocked_err.to_string().contains("protected"));
        assert!(watchlist.exists());

        let cleaned_sec =
            cmd_storage_with_updater(&paths, &["clean".into(), "sec_bulk_archives".into()], None)
                .unwrap();
        assert_eq!(cleaned_sec["ok"], true);
        assert_eq!(cleaned_sec["data"]["freed_bytes"], 1500);
        assert!(watchlist.exists());

        let cleaned_all =
            cmd_storage_with_updater(&paths, &["clean".into(), "all".into()], None).unwrap();
        assert_eq!(cleaned_all["ok"], true);
        assert_eq!(cleaned_all["data"]["freed_bytes"], 400);
        assert_eq!(cleaned_all["data"]["storage"]["cleanable_bytes"], 0);
        assert!(watchlist.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_industry_list_and_show_emit_valid_schema() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-industry-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        let paths = WorkspacePaths::from_root(dir.clone());
        fs::create_dir_all(paths.industries_dir()).unwrap();

        let profile = industry::IndustryProfile {
            slug: "credit-ratings".into(),
            title: "Credit Ratings Oligopoly".into(),
            status: industry::IndustryStatus::InsideCircle,
            sic_codes: vec![7320],
            keywords: vec!["ratings".into(), "royalty".into()],
            bound_tickers: vec!["MCO".into()],
            multiple_low: Some(Decimal::from(20)),
            multiple_high: Some(Decimal::from(25)),
            key_kpis: vec!["Issuance volume".into()],
            feynman_questions: vec!["Why do issuers pay for two ratings?".into()],
            feynman_checked: vec![true],
            human_notes: "Regulatory moat.".into(),
            created_at_ms: 1000,
            updated_at_ms: 2000,
            last_research_run_id: None,
        };
        industry::save_industry(&paths, &profile).unwrap();
        industry::write_industry_primer_preserving_human_notes(
            &paths,
            "credit-ratings",
            "# Credit Ratings\nToll-bridge economics.",
            Some("Human memo"),
        )
        .unwrap();

        let listed = run(&paths, &["industry".into(), "list".into()]).unwrap();
        assert_eq!(listed["schema_version"], 1);
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["data"]["count"], 1);
        assert_eq!(listed["data"]["industries"][0]["slug"], "credit-ratings");
        assert_eq!(listed["data"]["industries"][0]["has_primer"], true);
        assert_eq!(listed["data"]["industries"][0]["feynman_done"], 1);

        let shown = run(
            &paths,
            &["industry".into(), "show".into(), "credit-ratings".into()],
        )
        .unwrap();
        assert_eq!(shown["ok"], true);
        assert_eq!(
            shown["data"]["profile"]["title"],
            "Credit Ratings Oligopoly"
        );
        assert!(
            shown["data"]["primer_markdown"]
                .as_str()
                .unwrap()
                .contains("Toll-bridge economics")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_doctor_emits_valid_schema() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-doctor-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        let report = cmd_doctor_for_workspace(Some(&paths), None).unwrap();
        assert_eq!(report["schema_version"], 1);
        assert_eq!(report["ok"], true);
        assert_eq!(report["data"]["healthy"], true);
        assert!(report["data"]["checks"].as_array().unwrap().len() >= 4);
        assert_eq!(report["data"]["workspace"]["exists"], true);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_falsification_crud_preserves_human_sovereignty() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-falsification-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        let initial_dossier = m3_core::model::Dossier {
            schema_version: 1,
            ticker: "MCO".into(),
            name: "Moody's Corporation".into(),
            updated_at: "2026-11-25".into(),
            draft_source: "human_verified".into(),
            three_sentence_business: "Credit ratings toll bridge.".into(),
            latticework: m3_core::model::Latticework {
                microeconomics: "Duopoly pricing power".into(),
                ecology: "Debt capital markets".into(),
                psychology_incentives: "Institutional credential".into(),
                capital_allocation: "Buybacks".into(),
            },
            premortem: vec!["Private credit bypasses public ratings".into()],
            open_questions: vec![],
            human_judgment: m3_core::model::HumanJudgment {
                pending_human_review: false,
                my_stance: Some("Long-term compounder".into()),
                weight_rationale: Some("Toll bridge".into()),
                falsification_metrics: vec!["Operating margin < 35%".into()],
                feynman_checked_at: Some("2026-11-20".into()),
            },
        };
        store::save_dossier(&paths, &initial_dossier).unwrap();

        let listed = run(&paths, &["falsification".into(), "mco".into()]).unwrap();
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["data"]["ticker"], "MCO");
        assert_eq!(listed["data"]["count"], 1);
        assert_eq!(
            listed["data"]["falsification_metrics"][0],
            "Operating margin < 35%"
        );

        let added = run(
            &paths,
            &[
                "falsification".into(),
                "MCO".into(),
                "add".into(),
                "MIS revenue share < 45%".into(),
            ],
        )
        .unwrap();
        assert_eq!(added["data"]["count"], 2);
        assert_eq!(
            added["data"]["falsification_metrics"],
            json!(["Operating margin < 35%", "MIS revenue share < 45%"])
        );

        let removed = run(
            &paths,
            &[
                "falsification".into(),
                "MCO".into(),
                "remove".into(),
                "0".into(),
            ],
        )
        .unwrap();
        assert_eq!(removed["data"]["count"], 1);
        assert_eq!(
            removed["data"]["falsification_metrics"],
            json!(["MIS revenue share < 45%"])
        );

        let out_of_range = run(
            &paths,
            &[
                "falsification".into(),
                "MCO".into(),
                "remove".into(),
                "9".into(),
            ],
        );
        assert!(out_of_range.is_err());

        let reloaded = store::load_dossier(&paths, "MCO").unwrap().unwrap();
        assert_eq!(
            reloaded.human_judgment.my_stance.as_deref(),
            Some("Long-term compounder")
        );
        assert_eq!(
            reloaded.human_judgment.feynman_checked_at.as_deref(),
            Some("2026-11-20")
        );
        assert_eq!(
            reloaded.human_judgment.falsification_metrics,
            vec!["MIS revenue share < 45%".to_string()]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_briefing_and_triage_commands_execute_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "m3-cli-proactive-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        store::save_watchlist(
            &paths,
            &WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "^GSPC".into(),
                default_target_return_pct: Decimal::from(10),
                companies: vec![CompanyEntry {
                    ticker: "MCO".into(),
                    name: "Moody's Corporation".into(),
                    bucket: Bucket::Core,
                    source: DataSource::Manual,
                    cik: Some("0001059556".into()),
                    currency: "USD".into(),
                    circle: "Ratings".into(),
                    too_hard_reason: None,
                    assumptions: ValuationAssumptions {
                        multiple_low: Decimal::from(20),
                        multiple_high: Decimal::from(24),
                        target_return_pct: Decimal::from(10),
                        expected_growth_pct: Decimal::from(8),
                        strike_price_override: None,
                    },
                }],
            },
        )
        .unwrap();

        let preview = run(
            &paths,
            &[
                "briefing".into(),
                "show".into(),
                "--period".into(),
                "daily".into(),
            ],
        )
        .unwrap();
        assert_eq!(preview["ok"], true);
        assert_eq!(preview["data"]["source"], "preview");
        assert_eq!(preview["data"]["briefing"]["period"], "daily");
        assert_eq!(preview["data"]["briefing"]["is_quiet"], true);

        let generated = run(
            &paths,
            &[
                "briefing".into(),
                "run".into(),
                "--period".into(),
                "weekly".into(),
                "--no-llm".into(),
            ],
        )
        .unwrap();
        assert_eq!(generated["ok"], true);
        assert_eq!(generated["data"]["source"], "generated");
        assert_eq!(generated["data"]["briefing"]["period"], "weekly");
        assert_eq!(generated["data"]["briefing"]["summary_tokens_used"], 0);

        let shown_weekly = run(
            &paths,
            &["briefing".into(), "--period".into(), "weekly".into()],
        )
        .unwrap();
        assert_eq!(shown_weekly["ok"], true);
        assert_eq!(shown_weekly["data"]["source"], "persisted");
        assert_eq!(shown_weekly["data"]["briefing"]["period"], "weekly");

        let listed = run(
            &paths,
            &[
                "briefing".into(),
                "list".into(),
                "--period".into(),
                "weekly".into(),
                "--limit".into(),
                "5".into(),
            ],
        )
        .unwrap();
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["data"]["count"], 1);

        let triage_status = run(
            &paths,
            &[
                "triage".into(),
                "--ticker".into(),
                "MCO".into(),
                "--verdict".into(),
                "material".into(),
                "--limit".into(),
                "10".into(),
            ],
        )
        .unwrap();
        assert_eq!(triage_status["ok"], true);
        assert_eq!(triage_status["data"]["count"], 0);
        assert_eq!(triage_status["data"]["daily_quota"], 10);

        let triage_dry = run(
            &paths,
            &[
                "triage".into(),
                "run".into(),
                "--dry-run".into(),
                "--limit".into(),
                "5".into(),
            ],
        )
        .unwrap();
        assert_eq!(triage_dry["ok"], true);
        assert_eq!(triage_dry["data"]["dry_run"], true);
        assert_eq!(triage_dry["data"]["evaluated"], 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_alan_scope_session_and_validation() {
        use m3_core::alan_session::{
            AlanMessageRole, PersistedAlanMessage, PersistedAlanSession, save_alan_session,
        };

        let dir = std::env::temp_dir().join(format!(
            "m3-cli-alan-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        assert_eq!(
            parse_alan_scope("company:cost").unwrap(),
            AlanScope::Company("COST".into())
        );
        assert_eq!(
            parse_alan_scope("industry:retail").unwrap(),
            AlanScope::Industry("retail".into())
        );
        assert_eq!(
            parse_alan_scope("briefing:latest").unwrap(),
            AlanScope::Briefing("latest".into())
        );
        assert_eq!(parse_alan_scope("portfolio").unwrap(), AlanScope::Portfolio);
        assert!(parse_alan_scope("company:").is_err());
        assert!(parse_alan_scope("unknown:x").is_err());

        // `extract_global_format` preserves `--pretty` inside `--prompt` / `--scope`.
        let (fmt, cleaned) = extract_global_format(&[
            "app".into(),
            "alan".into(),
            "--prompt".into(),
            "--pretty".into(),
            "--json".into(),
        ]);
        assert_eq!(fmt, OutputFormat::Compact);
        assert_eq!(
            cleaned,
            vec![
                "app".to_string(),
                "alan".to_string(),
                "--prompt".to_string(),
                "--pretty".to_string(),
            ]
        );

        // `m3 alan status` succeeds cleanly (even when no default profile exists) without secrets.
        let status = run(&paths, &["alan".into(), "status".into()]).unwrap();
        assert_eq!(status["ok"], true);
        assert!(status["data"].get("profiles").is_some());

        // `m3 alan test` & `m3 alan ask` flag validation.
        assert!(run(&paths, &["alan".into(), "test".into(), "--bogus".into()]).is_err());
        assert!(run(&paths, &["alan".into(), "ask".into(), "hello".into()]).is_err());
        assert!(
            run(
                &paths,
                &[
                    "alan".into(),
                    "ask".into(),
                    "--scope".into(),
                    "company:COST".into()
                ]
            )
            .is_err()
        );
        assert!(
            run(
                &paths,
                &[
                    "alan".into(),
                    "ask".into(),
                    "--scope".into(),
                    "company:COST".into(),
                    "--lang".into(),
                    "fr".into(),
                    "hello".into()
                ]
            )
            .is_err()
        );
        assert!(
            run(
                &paths,
                &[
                    "alan".into(),
                    "ask".into(),
                    "--scope".into(),
                    "company:COST".into(),
                    "--timeout".into(),
                    "0".into(),
                    "hello".into()
                ]
            )
            .is_err()
        );

        // `m3 alan session show` & `clear` roundtrip.
        let scope = AlanScope::Company("COST".into());
        let mut session = PersistedAlanSession::empty(&scope);
        session.messages.push(PersistedAlanMessage {
            id: "u-1".into(),
            role: AlanMessageRole::User,
            text: "Membership moat?".into(),
            raw_text: "Membership moat?".into(),
            created_at_ms: 1_700_000_000_000,
        });
        save_alan_session(&paths, &session).unwrap();

        let shown = run(
            &paths,
            &[
                "alan".into(),
                "session".into(),
                "show".into(),
                "--scope".into(),
                "company:cost".into(),
            ],
        )
        .unwrap();
        assert_eq!(shown["ok"], true);
        assert_eq!(shown["data"]["exists"], true);
        assert_eq!(shown["data"]["message_count"], 1);
        assert_eq!(
            shown["data"]["session"]["messages"][0]["text"],
            "Membership moat?"
        );

        let cleared = run(
            &paths,
            &[
                "alan".into(),
                "session".into(),
                "clear".into(),
                "--scope".into(),
                "company:COST".into(),
            ],
        )
        .unwrap();
        assert_eq!(cleared["ok"], true);
        assert_eq!(cleared["data"]["cleared"], true);

        let shown_after = run(
            &paths,
            &[
                "alan".into(),
                "session".into(),
                "show".into(),
                "--scope".into(),
                "company:COST".into(),
            ],
        )
        .unwrap();
        assert_eq!(shown_after["data"]["exists"], false);
        assert_eq!(shown_after["data"]["message_count"], 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn cli_app_ipc_roundtrip_and_flag_validation() {
        use m3_core::app_control::{AppControlResponse, AppControlState};
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let sock_path = PathBuf::from(format!(
            "/tmp/m3-cli-app-{}-{}.sock",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_file(&sock_path);

        // Validation errors on `m3 app` commands before touching any socket.
        assert!(cmd_app(&["navigate".into()]).is_err());
        assert!(cmd_app(&["navigate".into(), "--tab".into(), "bogus".into()]).is_err());
        assert!(cmd_app(&["alan".into()]).is_err());
        assert!(cmd_app(&["alan".into(), "--mode".into(), "wide".into()]).is_err());
        assert!(cmd_app(&["alan".into(), "--pin".into(), "maybe".into()]).is_err());
        assert!(cmd_app(&["action".into()]).is_err());
        assert!(cmd_app(&["screenshot".into()]).is_err());

        let listener = UnixListener::bind(&sock_path).unwrap();
        let server = std::thread::spawn(move || {
            for stream_res in listener.incoming().take(3) {
                let mut stream = stream_res.unwrap();
                let mut line = String::new();
                {
                    let mut reader = BufReader::new(&stream);
                    reader.read_line(&mut line).unwrap();
                }
                let req: AppControlRequest = serde_json::from_str(line.trim()).unwrap();
                let resp = match req {
                    AppControlRequest::Ping => AppControlResponse {
                        ok: true,
                        state: Some(AppControlState {
                            active_tab: "inbox".into(),
                            ..Default::default()
                        }),
                        message: Some("pong".into()),
                        ..Default::default()
                    },
                    AppControlRequest::SetAlan {
                        mode,
                        scope,
                        pin,
                        submit,
                        ..
                    } => AppControlResponse {
                        ok: true,
                        state: Some(AppControlState {
                            alan_stage_mode: mode.unwrap_or_default(),
                            alan_scope: scope.unwrap_or_default(),
                            alan_context_pinned: pin.unwrap_or(false),
                            alan_streaming: submit,
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    AppControlRequest::Screenshot { output_path } => AppControlResponse {
                        ok: false,
                        error: Some(format!("no window for {output_path}")),
                        ..Default::default()
                    },
                    _ => AppControlResponse::default(),
                };
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                stream.write_all(out.as_bytes()).unwrap();
            }
        });

        let ping = execute_app_control_at(Some(&sock_path), &AppControlRequest::Ping, 2).unwrap();
        assert_eq!(ping["ok"], true);
        assert_eq!(ping["data"]["message"], "pong");
        assert_eq!(ping["data"]["state"]["active_tab"], "inbox");

        let set_alan = execute_app_control_at(
            Some(&sock_path),
            &AppControlRequest::SetAlan {
                mode: Some("split".into()),
                tab: Some("interrogate".into()),
                scope: Some("company:COST".into()),
                pin: Some(true),
                anchor_label: None,
                prompt: Some("Moat?".into()),
                submit: true,
            },
            2,
        )
        .unwrap();
        assert_eq!(set_alan["ok"], true);
        assert_eq!(set_alan["data"]["state"]["alan_stage_mode"], "split");
        assert_eq!(set_alan["data"]["state"]["alan_scope"], "company:COST");
        assert_eq!(set_alan["data"]["state"]["alan_context_pinned"], true);

        let shot_err = execute_app_control_at(
            Some(&sock_path),
            &AppControlRequest::Screenshot {
                output_path: "/tmp/m3.png".into(),
            },
            2,
        )
        .unwrap();
        assert_eq!(shot_err["ok"], false);
        assert!(
            shot_err["error"]
                .as_str()
                .unwrap()
                .contains("no window for /tmp/m3.png")
        );

        server.join().unwrap();
        let _ = fs::remove_file(&sock_path);
    }

    #[test]
    fn cli_doctor_checks_alan_connection_and_stale_research_runs() {
        use m3_core::alan_connection::{AlanConnectionProfileSummary, AlanConnectionStatus};
        use m3_core::lake_l2::ResearchRunRow;

        let dir = std::env::temp_dir().join(format!(
            "m3-cli-doctor-enhanced-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("workbench")).unwrap();
        let paths = WorkspacePaths::from_root(dir.clone());

        let now = store::now_ms();
        {
            let db = LakeDb::open(&paths).unwrap();
            db.insert_research_run(&ResearchRunRow {
                run_id: "run-stale-1".into(),
                ticker: "COST".into(),
                trigger: "manual".into(),
                focus: None,
                model: "test".into(),
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: Decimal::ZERO,
                started_at_ms: now.saturating_sub(DEFAULT_STALE_RESEARCH_RUN_MS + 60_000),
                finished_at_ms: None,
                status: ResearchRunStatus::Running,
                error: None,
                memo_path: None,
                perspectives_json: "[]".into(),
                citations_json: "[]".into(),
            })
            .unwrap();
        }

        // 1. Missing default Alan profile -> remediation shown, stale run count = 1.
        let doc_missing = cmd_doctor_for_workspace_with_alan(
            Some(&paths),
            None,
            Ok(AlanConnectionStatus::default()),
        )
        .unwrap();
        assert_eq!(doc_missing["data"]["alan_connection"]["configured"], false);
        assert!(
            doc_missing["data"]["alan_connection"]["remediation"]
                .as_str()
                .unwrap()
                .contains("alan connection add")
        );
        let alan_check_missing = doc_missing["data"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "alan_connection")
            .unwrap();
        assert_eq!(alan_check_missing["ok"], false);
        let stale_check = doc_missing["data"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "stale_research_runs")
            .unwrap();
        assert_eq!(stale_check["ok"], false);
        assert_eq!(
            doc_missing["data"]["workspace"]["stale_running_research_runs"],
            1
        );

        // 2. Configured Alan profile -> non-secret hint shown, check ok: true.
        let configured_status = AlanConnectionStatus {
            default_profile: Some("openrouter-main".into()),
            profiles: vec![AlanConnectionProfileSummary {
                id: "openrouter-main".into(),
                provider: "openrouter".into(),
                model: Some("moonshotai/kimi-k2.6".into()),
                base_url: Some("https://openrouter.ai/api/v1".into()),
                project_id: None,
                location: None,
                has_secret: true,
                masked_hint: Some("sk-o••••1234".into()),
                is_default: true,
            }],
        };
        let doc_ok =
            cmd_doctor_for_workspace_with_alan(Some(&paths), None, Ok(configured_status)).unwrap();
        assert_eq!(doc_ok["data"]["alan_connection"]["configured"], true);
        let alan_check_ok = doc_ok["data"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "alan_connection")
            .unwrap();
        assert_eq!(alan_check_ok["ok"], true);
        assert!(
            alan_check_ok["detail"]
                .as_str()
                .unwrap()
                .contains("sk-o••••1234")
        );

        // 3. `m3 research status` opportunistically reclaims the stale running run and preserves fresh runs.
        let fresh_now = store::now_ms();
        {
            let db = LakeDb::open(&paths).unwrap();
            db.insert_research_run(&ResearchRunRow {
                run_id: "run-fresh-1".into(),
                ticker: "COST".into(),
                trigger: "manual".into(),
                focus: None,
                model: "test".into(),
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: Decimal::ZERO,
                started_at_ms: fresh_now.saturating_sub(30_000),
                finished_at_ms: None,
                status: ResearchRunStatus::Running,
                error: None,
                memo_path: None,
                perspectives_json: "[]".into(),
                citations_json: "[]".into(),
            })
            .unwrap();
        }
        let args = ["research", "status", "--ticker", "COST"].map(String::from);
        let r_status = run(&paths, &args).unwrap();
        assert_eq!(r_status["ok"], true);
        assert_eq!(r_status["data"]["reclaimed_stale_runs"], 1);
        let runs = r_status["data"]["runs"].as_array().unwrap();
        let fresh_row = runs.iter().find(|r| r["run_id"] == "run-fresh-1").unwrap();
        let stale_row = runs.iter().find(|r| r["run_id"] == "run-stale-1").unwrap();
        assert_eq!(fresh_row["status"], "running");
        assert_eq!(stale_row["status"], "failed");

        let _ = fs::remove_dir_all(&dir);
    }
}

use super::{
    MAX_L1_LIST_LIMIT, MAX_MIN_YEARS, MAX_PEERS_LIMIT, MAX_PRICES_TOP, MAX_SCREEN_LIMIT,
    MAX_SIMILAR_LIMIT, parse_decimal_flag, parse_usize_flag,
};
use anyhow::{Context, Result, ensure};
use m3_core::{
    app_config, budget,
    events::{self, EventCatchupOptions},
    lake::{LakeDb, UniverseFilter, UniverseSortBy, UniverseSummary},
    lake_l1::{SignalKind, SignalStatus, SimilarSearchFilter},
    lake_l2::{self, DEFAULT_STALE_RESEARCH_RUN_MS},
    model::Bucket,
    proactive::{self, BriefingPeriod, TriageVerdict},
    research::{self, DeepResearchRequest},
    store::{self, WorkspacePaths},
    universe::{self, UniverseSyncOptions},
};
use serde_json::json;
use std::{str::FromStr, time::Instant};

pub(super) fn cmd_universe(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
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

pub(super) fn cmd_events(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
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

pub(super) fn cmd_inbox(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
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
        None => m3_core::durable_research::list_triaged_inbox_filtered(paths, status, kind, limit),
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
        m3_core::durable_research::inbox_triage_path(paths).exists()
            || LakeDb::open_read_only_if_exists(paths)?.is_some(),
        "universe lake has not been synced yet; run `m3 universe sync` first"
    );
    let db = LakeDb::open(paths)?;
    let updated = db.triage_signal(signal_id, target_status, store::now_ms())?;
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

pub(super) fn cmd_research(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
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
    let (runs, budget, reclaimed_stale_runs) =
        m3_core::durable_research::load_research_status_for_workspace(
            paths,
            normalized_ticker.as_deref(),
            limit,
            DEFAULT_STALE_RESEARCH_RUN_MS,
        )?;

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

pub(super) fn cmd_budget(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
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

pub(super) fn cmd_briefing(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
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
    let briefing = m3_core::durable_research::latest_circle_briefing_for_workspace(paths, period)?;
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
    let briefings =
        m3_core::durable_research::list_circle_briefings_for_workspace(paths, period, limit)?;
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

pub(super) fn cmd_triage(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let (sub, rest) = match args.first().map(String::as_str) {
        Some(first) if !first.starts_with('-') => (first, &args[1..]),
        _ => ("status", args),
    };
    match sub {
        "status" => cmd_triage_status(paths, rest),
        "run" => cmd_triage_run(paths, rest),
        _ => anyhow::bail!(
            "usage: m3 triage [status|run] [--ticker TICKER] [--verdict noise|material|falsification_alert|needs_verification] [--limit N] [--dry-run]"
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
                let raw = args.get(i).context("--verdict requires a verdict")?;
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
    let (triages, triages_today) = m3_core::durable_research::list_triages_for_workspace(
        paths, ticker, verdict, limit, now_ms,
    )?;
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

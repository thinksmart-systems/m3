use super::*;

/// Builds Alan's read-only `/mnt/m3/briefings/latest.json` and `/mnt/m3/events/recent.json`
/// payloads, falling back to protected `workbench/research_store/` when `m3.duckdb` is absent.
pub fn load_alan_mount_briefing_and_events(
    paths: &WorkspacePaths,
    cap: usize,
) -> (serde_json::Value, serde_json::Value) {
    use serde_json::{Value, json};

    let format_briefing = |res: Result<Option<CircleBriefing>>| match res {
        Ok(Some(b)) => json!({ "available": true, "briefing": b }),
        Ok(None) => json!({
            "available": false,
            "briefing": Value::Null,
            "note": "No persisted circle briefing found yet.",
        }),
        Err(err) => json!({
            "available": false,
            "briefing": Value::Null,
            "note": format!("Failed to read latest briefing: {err}"),
        }),
    };

    match LakeDb::open_read_only_if_exists(paths) {
        Ok(Some(db)) => {
            let briefing_json = format_briefing(db.latest_circle_briefing(None));
            let signals = db.list_inbox_signals(None, None, cap).unwrap_or_default();
            let triages = db.list_signal_triages(None, None, cap).unwrap_or_default();
            let events_json = json!({
                "available": true,
                "cap": cap,
                "count": signals.len(),
                "signals": signals,
                "triage_count": triages.len(),
                "triages": triages,
            });
            (briefing_json, events_json)
        }
        Ok(None) => {
            let briefing_json = format_briefing(latest_circle_briefing(paths, None, None));
            let signals = list_triaged_inbox_signals(paths, cap);
            let triages = list_signal_triages(paths, None, None, None, cap).unwrap_or_default();
            let events_json = json!({
                "available": !signals.is_empty() || !triages.is_empty(),
                "cap": cap,
                "count": signals.len(),
                "signals": signals,
                "triage_count": triages.len(),
                "triages": triages,
            });
            (briefing_json, events_json)
        }
        Err(err) => (
            json!({
                "available": false,
                "briefing": Value::Null,
                "note": format!("Lake database unavailable: {err}"),
            }),
            json!({
                "available": false,
                "cap": cap,
                "count": 0,
                "signals": [],
                "triage_count": 0,
                "triages": [],
                "note": format!("Lake database unavailable: {err}"),
            }),
        ),
    }
}

/// Loads briefing context and recent signal/triage counts for Alan's briefing preamble,
/// falling back to protected `workbench/research_store/` when `m3.duckdb` is absent.
pub fn load_alan_briefing_context(
    paths: &WorkspacePaths,
    target_id: &str,
    cap: usize,
) -> (Option<CircleBriefing>, usize, usize) {
    if let Ok(Some(db)) = LakeDb::open_read_only_if_exists(paths) {
        let briefing_opt = if target_id.eq_ignore_ascii_case("latest") {
            db.latest_circle_briefing(None).ok().flatten()
        } else {
            db.list_circle_briefings(None, 25).ok().and_then(|list| {
                list.into_iter()
                    .find(|b| b.briefing_id == target_id || b.period_key == target_id)
            })
        };
        let signals_count = db
            .list_inbox_signals(None, None, cap)
            .map(|v| v.len())
            .unwrap_or(0);
        let triages_count = db
            .list_signal_triages(None, None, cap)
            .map(|v| v.len())
            .unwrap_or(0);
        return (briefing_opt, signals_count, triages_count);
    }

    let briefing_opt = if target_id.eq_ignore_ascii_case("latest") {
        latest_circle_briefing(paths, None, None).ok().flatten()
    } else {
        list_circle_briefings(paths, None, None, 25)
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|b| b.briefing_id == target_id || b.period_key == target_id)
            })
    };
    let signals_count = list_triaged_inbox_signals(paths, cap).len();
    let triages_count = list_signal_triages(paths, None, None, None, cap)
        .map(|v| v.len())
        .unwrap_or(0);
    (briefing_opt, signals_count, triages_count)
}

/// Loads durable research runs and budget status when `m3.duckdb` does not exist,
/// opportunistically reclaiming stale `running` entries.
pub fn load_research_status_standalone(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    limit: usize,
    stale_after_ms: u64,
) -> Result<(
    Vec<ResearchRunRow>,
    crate::lake_l2::BudgetStatusReport,
    usize,
)> {
    let reclaimed =
        reclaim_stale_running_runs(paths, None, store::now_ms(), stale_after_ms).unwrap_or(0);
    let runs = list_research_runs(paths, None, ticker, limit)?;
    let budget = crate::lake_l2::fallback_budget_status_report(paths)?;
    Ok((runs, budget, reclaimed))
}

/// Lists durable triages and counts today's non-dry-run evaluations without DuckDB.
pub fn list_triages_and_today_count_standalone(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    verdict: Option<TriageVerdict>,
    limit: usize,
    now_ms: u64,
) -> Result<(Vec<SignalTriageRecord>, usize)> {
    let triages = list_signal_triages(paths, None, ticker, verdict, limit)?;
    let today = count_triages_since(paths, None, proactive::utc_day_start_ms(now_ms))?;
    Ok((triages, today))
}

/// Workspace-level research status loader that works with or without `m3.duckdb`.
pub fn load_research_status_for_workspace(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    limit: usize,
    stale_after_ms: u64,
) -> Result<(
    Vec<ResearchRunRow>,
    crate::lake_l2::BudgetStatusReport,
    usize,
)> {
    if paths.lake_db_path().exists() {
        match LakeDb::open(paths) {
            Ok(db) => {
                let reclaimed = db
                    .reclaim_stale_running_runs(store::now_ms(), stale_after_ms)
                    .unwrap_or(0);
                let runs = db.list_research_runs(ticker, limit)?;
                let budget = db.budget_status_report(paths)?;
                return Ok((runs, budget, reclaimed));
            }
            Err(_) => {
                if let Some(db) = LakeDb::open_read_only_if_exists(paths)? {
                    let runs = db.list_research_runs(ticker, limit)?;
                    let budget = db.budget_status_report(paths)?;
                    return Ok((runs, budget, 0));
                }
            }
        }
    }
    load_research_status_standalone(paths, ticker, limit, stale_after_ms)
}

/// Workspace-level latest briefing lookup (merges legacy DuckDB rows if present).
pub fn latest_circle_briefing_for_workspace(
    paths: &WorkspacePaths,
    period: Option<BriefingPeriod>,
) -> Result<Option<CircleBriefing>> {
    match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => db.latest_circle_briefing(period),
        None => latest_circle_briefing(paths, None, period),
    }
}

/// Workspace-level briefing list (merges legacy DuckDB rows if present).
pub fn list_circle_briefings_for_workspace(
    paths: &WorkspacePaths,
    period: Option<BriefingPeriod>,
    limit: usize,
) -> Result<Vec<CircleBriefing>> {
    match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => db.list_circle_briefings(period, limit),
        None => list_circle_briefings(paths, None, period, limit),
    }
}

/// Workspace-level triage list and daily count (merges legacy DuckDB rows if present).
pub fn list_triages_for_workspace(
    paths: &WorkspacePaths,
    ticker: Option<&str>,
    verdict: Option<TriageVerdict>,
    limit: usize,
    now_ms: u64,
) -> Result<(Vec<SignalTriageRecord>, usize)> {
    match LakeDb::open_read_only_if_exists(paths)? {
        Some(db) => Ok((
            db.list_signal_triages(ticker, verdict, limit)?,
            db.count_triages_today(now_ms)?,
        )),
        None => list_triages_and_today_count_standalone(paths, ticker, verdict, limit, now_ms),
    }
}

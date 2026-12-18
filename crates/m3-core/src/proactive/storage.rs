use std::str::FromStr;

use anyhow::{Context, Result};
use duckdb::{Connection, OptionalExt, ToSql, params, params_from_iter};
use rust_decimal::Decimal;

use crate::alan_companion::InferenceStatus;
use crate::i18n::UiLang;

use super::{
    BriefingPeriod, CircleBriefing, PROACTIVE_SCHEMA_SQL, SignalTriageRecord, TriageVerdict,
};

/// Creates additive `signal_triage` and `circle_briefings` tables idempotently.
pub fn ensure_proactive_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(PROACTIVE_SCHEMA_SQL)
        .context("failed to initialize proactive DuckDB tables")?;
    migrate_legacy_double_cost_column(conn, "signal_triage", "cost_usd")?;
    migrate_legacy_double_cost_column(conn, "circle_briefings", "summary_cost_usd")?;
    Ok(())
}

fn migrate_legacy_double_cost_column(
    conn: &Connection,
    table_name: &str,
    column_name: &str,
) -> Result<()> {
    let data_type: Option<String> = conn
        .query_row(
            "SELECT data_type
             FROM information_schema.columns
             WHERE table_name = ? AND column_name = ?",
            [table_name, column_name],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(dt) = data_type
        && dt.eq_ignore_ascii_case("DOUBLE")
    {
        conn.execute(
            &format!("ALTER TABLE {table_name} ALTER COLUMN {column_name} TYPE DECIMAL(18, 6)"),
            [],
        )
        .with_context(|| {
            format!("failed to migrate {table_name}.{column_name} from DOUBLE to DECIMAL(18, 6)")
        })?;
    }
    Ok(())
}

fn table_exists(conn: &Connection, table_name: &str) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = ?",
        [table_name],
        |r| r.get(0),
    )?;
    Ok(count > 0)
}

/// Returns `true` when both `signal_triage` and `circle_briefings` tables exist.
pub fn has_proactive_tables(conn: &Connection) -> Result<bool> {
    Ok(table_exists(conn, "signal_triage")? && table_exists(conn, "circle_briefings")?)
}

fn normalize_usd_cost(value: Decimal) -> Decimal {
    if value <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    value.round_dp(6).normalize()
}

/// Inserts or replaces a [`SignalTriageRecord`] into `signal_triage`.
pub fn upsert_signal_triage(conn: &Connection, record: &SignalTriageRecord) -> Result<()> {
    if !table_exists(conn, "signal_triage")? {
        ensure_proactive_schema(conn)?;
    }
    let matched_json = serde_json::to_string(&record.matched_metrics)?;
    let suggested_json = serde_json::to_string(&record.suggested_metrics)?;
    let quotes_json = serde_json::to_string(&record.quotes)?;
    let cost_usd = normalize_usd_cost(record.cost_usd);

    conn.execute(
        "INSERT OR REPLACE INTO signal_triage (
            signal_id, ticker, verdict, headline, rationale,
            matched_metrics_json, suggested_metrics_json, quotes_json,
            fallback_no_metrics_warning, model_used, tokens_used, cost_usd, created_at_ms
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            record.signal_id,
            record.ticker.trim().to_ascii_uppercase(),
            record.verdict.as_str(),
            record.headline,
            record.rationale,
            matched_json,
            suggested_json,
            quotes_json,
            record.fallback_no_metrics_warning,
            record.model_used,
            record.tokens_used,
            cost_usd,
            record.created_at_ms,
        ],
    )
    .with_context(|| format!("failed to upsert signal_triage {}", record.signal_id))?;
    Ok(())
}

/// Lists persisted `signal_triage` records newest-first, optionally filtered by ticker or verdict.
pub fn list_signal_triages(
    conn: &Connection,
    ticker_opt: Option<&str>,
    verdict_opt: Option<TriageVerdict>,
    limit: usize,
) -> Result<Vec<SignalTriageRecord>> {
    if limit == 0 || !table_exists(conn, "signal_triage")? {
        return Ok(Vec::new());
    }
    let mut clauses: Vec<&str> = Vec::new();
    let mut owned_params: Vec<Box<dyn ToSql>> = Vec::new();
    if let Some(t) = ticker_opt.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push("UPPER(ticker) = UPPER(?)");
        owned_params.push(Box::new(t.to_owned()));
    }
    if let Some(v) = verdict_opt {
        clauses.push("LOWER(verdict) = ?");
        owned_params.push(Box::new(v.as_str().to_owned()));
    }
    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    owned_params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));

    let sql = format!(
        "SELECT signal_id, ticker, verdict, headline, rationale,
                matched_metrics_json, suggested_metrics_json, quotes_json,
                fallback_no_metrics_warning, model_used, tokens_used,
                CAST(cost_usd AS DECIMAL(18, 6)), created_at_ms
         FROM signal_triage
         {where_sql}
         ORDER BY created_at_ms DESC, signal_id ASC
         LIMIT ?"
    );
    let mut stmt = conn.prepare(&sql)?;
    let refs = owned_params.iter().map(|b| b.as_ref());
    let rows = stmt.query_map(params_from_iter(refs), read_signal_triage_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .context("failed to list signal_triage records")
}

/// Looks up one persisted triage record by `signal_id`.
pub fn get_signal_triage(conn: &Connection, signal_id: &str) -> Result<Option<SignalTriageRecord>> {
    if !table_exists(conn, "signal_triage")? {
        return Ok(None);
    }
    conn.query_row(
        "SELECT signal_id, ticker, verdict, headline, rationale,
                matched_metrics_json, suggested_metrics_json, quotes_json,
                fallback_no_metrics_warning, model_used, tokens_used,
                CAST(cost_usd AS DECIMAL(18, 6)), created_at_ms
         FROM signal_triage
         WHERE signal_id = ?
         LIMIT 1",
        [signal_id],
        read_signal_triage_row,
    )
    .optional()
    .context("failed to query signal_triage by signal_id")
}

/// Counts LLM triage evaluations recorded at or after `since_ms` (excluding zero-LLM dry runs).
pub fn count_triages_since(conn: &Connection, since_ms: u64) -> Result<usize> {
    if !table_exists(conn, "signal_triage")? {
        return Ok(0);
    }
    let count: i64 = conn.query_row(
        "SELECT COUNT(*)
         FROM signal_triage
         WHERE created_at_ms >= ?
           AND LOWER(model_used) NOT IN ('dry_run', 'deterministic')",
        [since_ms],
        |r| r.get(0),
    )?;
    Ok(usize::try_from(count.max(0)).unwrap_or(0))
}

/// Sums proactive tokens and USD cost across `signal_triage` and `circle_briefings` since `month_start_ms`.
pub fn monthly_proactive_usage(conn: &Connection, month_start_ms: u64) -> Result<(u64, Decimal)> {
    let mut total_tokens = 0u64;
    let mut total_cost = Decimal::ZERO;

    if table_exists(conn, "signal_triage")? {
        let (tok_sum, usd_sum): (Option<i128>, Option<Decimal>) = conn.query_row(
            "SELECT COALESCE(SUM(CAST(tokens_used AS HUGEINT)), 0),
                    COALESCE(SUM(CAST(cost_usd AS DECIMAL(18, 6))), CAST(0 AS DECIMAL(18, 6)))
             FROM signal_triage
             WHERE created_at_ms >= ?",
            [month_start_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let tok_u64 = tok_sum
            .and_then(|v| u64::try_from(v.max(0)).ok())
            .unwrap_or(0);
        total_tokens = total_tokens.saturating_add(tok_u64);
        if let Some(usd) = usd_sum
            && usd > Decimal::ZERO
        {
            total_cost += usd;
        }
    }

    if table_exists(conn, "circle_briefings")? {
        let (tok_sum, usd_sum): (Option<i128>, Option<Decimal>) = conn.query_row(
            "SELECT COALESCE(SUM(CAST(summary_tokens_used AS HUGEINT)), 0),
                    COALESCE(SUM(CAST(summary_cost_usd AS DECIMAL(18, 6))), CAST(0 AS DECIMAL(18, 6)))
             FROM circle_briefings
             WHERE generated_at_ms >= ?",
            [month_start_ms],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let tok_u64 = tok_sum
            .and_then(|v| u64::try_from(v.max(0)).ok())
            .unwrap_or(0);
        total_tokens = total_tokens.saturating_add(tok_u64);
        if let Some(usd) = usd_sum
            && usd > Decimal::ZERO
        {
            total_cost += usd;
        }
    }

    Ok((total_tokens, normalize_usd_cost(total_cost)))
}

/// Inserts or replaces a [`CircleBriefing`] into `circle_briefings`.
pub fn upsert_circle_briefing(conn: &Connection, briefing: &CircleBriefing) -> Result<()> {
    if !table_exists(conn, "circle_briefings")? {
        ensure_proactive_schema(conn)?;
    }
    let payload_json = serde_json::to_string(briefing)?;
    let summary_cost_usd = normalize_usd_cost(briefing.summary_cost_usd);

    conn.execute(
        "INSERT OR REPLACE INTO circle_briefings (
            briefing_id, period, period_key, generated_at_ms, is_quiet,
            headline, executive_summary, summary_tokens_used, summary_cost_usd, payload_json
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            briefing.briefing_id,
            briefing.period.as_str(),
            briefing.period_key,
            briefing.generated_at_ms,
            briefing.is_quiet,
            briefing.headline,
            briefing.executive_summary,
            briefing.summary_tokens_used,
            summary_cost_usd,
            payload_json,
        ],
    )
    .with_context(|| format!("failed to upsert circle_briefing {}", briefing.briefing_id))?;
    Ok(())
}

/// Lists persisted [`CircleBriefing`] records newest-first, optionally filtered by period.
pub fn list_circle_briefings(
    conn: &Connection,
    period_opt: Option<BriefingPeriod>,
    limit: usize,
) -> Result<Vec<CircleBriefing>> {
    if limit == 0 || !table_exists(conn, "circle_briefings")? {
        return Ok(Vec::new());
    }
    let mut owned_params: Vec<Box<dyn ToSql>> = Vec::new();
    let where_sql = if let Some(period) = period_opt {
        owned_params.push(Box::new(period.as_str().to_owned()));
        "WHERE LOWER(period) = ?"
    } else {
        ""
    };
    owned_params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));

    let sql = format!(
        "SELECT briefing_id, period, period_key, generated_at_ms, is_quiet,
                headline, executive_summary, summary_tokens_used,
                CAST(summary_cost_usd AS DECIMAL(18, 6)), payload_json
         FROM circle_briefings
         {where_sql}
         ORDER BY generated_at_ms DESC, briefing_id DESC
         LIMIT ?"
    );
    let mut stmt = conn.prepare(&sql)?;
    let refs = owned_params.iter().map(|b| b.as_ref());
    let rows = stmt.query_map(params_from_iter(refs), read_circle_briefing_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .context("failed to list circle_briefings")
}

/// Returns the most recent persisted [`CircleBriefing`], optionally filtered by period.
pub fn latest_circle_briefing(
    conn: &Connection,
    period_opt: Option<BriefingPeriod>,
) -> Result<Option<CircleBriefing>> {
    let mut items = list_circle_briefings(conn, period_opt, 1)?;
    Ok(items.pop())
}

/// Counts LLM-generated briefing executive summaries recorded at or after `since_ms`.
pub fn count_briefing_summaries_since(conn: &Connection, since_ms: u64) -> Result<usize> {
    if !table_exists(conn, "circle_briefings")? {
        return Ok(0);
    }
    let count: i64 = conn.query_row(
        "SELECT COUNT(*)
         FROM circle_briefings
         WHERE generated_at_ms >= ?
           AND executive_summary IS NOT NULL
           AND TRIM(executive_summary) != ''",
        [since_ms],
        |r| r.get(0),
    )?;
    Ok(usize::try_from(count.max(0)).unwrap_or(0))
}

fn read_signal_triage_row(row: &duckdb::Row<'_>) -> duckdb::Result<SignalTriageRecord> {
    let signal_id: String = row.get(0)?;
    let ticker: String = row.get(1)?;
    let verdict_raw: String = row.get(2)?;
    let headline: String = row.get(3)?;
    let rationale: String = row.get(4)?;
    let matched_json: String = row.get(5)?;
    let suggested_json: String = row.get(6)?;
    let quotes_json: String = row.get(7)?;
    let fallback_no_metrics_warning: bool = row.get(8)?;
    let model_used: String = row.get(9)?;
    let tokens_used: u64 = row.get(10)?;
    let cost_usd: Decimal = row.get(11)?;
    let created_at_ms: u64 = row.get(12)?;

    Ok(SignalTriageRecord {
        signal_id,
        ticker,
        verdict: TriageVerdict::from_str(&verdict_raw).unwrap_or(TriageVerdict::NeedsVerification),
        inference: InferenceStatus::UnverifiedInference,
        headline,
        rationale,
        matched_metrics: serde_json::from_str(&matched_json).unwrap_or_default(),
        suggested_metrics: serde_json::from_str(&suggested_json).unwrap_or_default(),
        quotes: serde_json::from_str(&quotes_json).unwrap_or_default(),
        fallback_no_metrics_warning,
        model_used,
        tokens_used,
        cost_usd: normalize_usd_cost(cost_usd),
        created_at_ms,
    })
}

fn read_circle_briefing_row(row: &duckdb::Row<'_>) -> duckdb::Result<CircleBriefing> {
    let briefing_id: String = row.get(0)?;
    let period_raw: String = row.get(1)?;
    let period_key: String = row.get(2)?;
    let generated_at_ms: u64 = row.get(3)?;
    let is_quiet: bool = row.get(4)?;
    let headline: String = row.get(5)?;
    let executive_summary: Option<String> = row.get(6)?;
    let summary_tokens_used: u64 = row.get(7)?;
    let summary_cost_usd: Decimal = row.get(8)?;
    let payload_json: String = row.get(9)?;

    if let Ok(mut parsed) = serde_json::from_str::<CircleBriefing>(&payload_json) {
        parsed.briefing_id = briefing_id;
        parsed.period = BriefingPeriod::from_str(&period_raw).unwrap_or(parsed.period);
        parsed.period_key = period_key;
        parsed.generated_at_ms = generated_at_ms;
        parsed.is_quiet = is_quiet;
        parsed.headline = headline;
        parsed.executive_summary = executive_summary;
        parsed.summary_tokens_used = summary_tokens_used;
        parsed.summary_cost_usd = normalize_usd_cost(summary_cost_usd);
        return Ok(parsed);
    }

    Ok(CircleBriefing {
        briefing_id,
        period: BriefingPeriod::from_str(&period_raw).unwrap_or(BriefingPeriod::Daily),
        period_key,
        generated_at_ms,
        lang: UiLang::Zh,
        is_quiet,
        pending_verification_count: 0,
        headline,
        executive_summary,
        summary_tokens_used,
        summary_cost_usd: normalize_usd_cost(summary_cost_usd),
        strike_radar: Vec::new(),
        filing_deltas: Vec::new(),
        watchdog_hits: Vec::new(),
    })
}

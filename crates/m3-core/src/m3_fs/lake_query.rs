//! Deterministic read-only DuckDB query surface backing `/mnt/m3/lake/query`.

use std::str::FromStr;

use alan_ap::ErrorCode;
use anyhow::{Context, Result};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::industry;
use crate::lake::{LakeDb, UniverseFilter, UniverseSortBy};
use crate::lake_l1::SimilarSearchFilter;
use crate::store::WorkspacePaths;

const MAX_LAKE_QUERY_BYTES: usize = 16 * 1024;

/// Structured, strictly read-only query accepted on `/mnt/m3/lake/query`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LakeQueryRequest {
    UniverseScreen {
        query: Option<String>,
        min_roic_5y: Option<Value>,
        max_sbc_to_ocf: Option<Value>,
        max_share_change_3y: Option<Value>,
        max_net_debt_to_oe: Option<Value>,
        min_years_of_data: Option<usize>,
        #[serde(default = "default_true")]
        exclude_financials: bool,
        #[serde(default)]
        positive_strict_oe_only: bool,
        #[serde(default)]
        in_price_pool_only: bool,
        #[serde(default)]
        strike_zone_only: bool,
        sort_by: Option<String>,
        #[serde(default)]
        sort_asc: bool,
        #[serde(default = "default_screen_limit")]
        limit: usize,
    },
    PeerPercentiles {
        ticker: String,
        #[serde(default = "default_peer_limit")]
        limit: usize,
    },
    SemanticNeighbors {
        ticker: Option<String>,
        query: Option<String>,
        as_ticker: Option<bool>,
        min_roic_5y: Option<Value>,
        max_sbc_to_ocf: Option<Value>,
        #[serde(default = "default_true")]
        exclude_financials: bool,
        #[serde(default)]
        positive_strict_oe_only: bool,
        #[serde(default)]
        in_price_pool_only: bool,
        #[serde(default)]
        min_score: f64,
        #[serde(default = "default_peer_limit")]
        limit: usize,
    },
    EventsForTicker {
        ticker: String,
        #[serde(default = "default_filings_limit")]
        filings_limit: usize,
        #[serde(default = "default_events_limit")]
        events_limit: usize,
        #[serde(default = "default_chunks_limit")]
        chunks_limit: usize,
        #[serde(default = "default_max_chunk_chars")]
        max_chunk_chars: usize,
    },
    IndustryMatrix {
        industry_slug: Option<String>,
        #[serde(default)]
        tickers: Vec<String>,
    },
}

fn default_true() -> bool {
    true
}

fn default_screen_limit() -> usize {
    20
}

fn default_peer_limit() -> usize {
    10
}

fn default_filings_limit() -> usize {
    8
}

fn default_events_limit() -> usize {
    20
}

fn default_chunks_limit() -> usize {
    6
}

fn default_max_chunk_chars() -> usize {
    600
}

fn truncate_excerpt(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{out}…")
    } else {
        out
    }
}

fn lake_table_exists(db: &LakeDb, table: &str) -> Result<bool> {
    let count: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = ?",
        [table],
        |r| r.get(0),
    )?;
    Ok(count > 0)
}

pub(super) fn lake_query_capabilities_bytes() -> Vec<u8> {
    serde_json::to_vec_pretty(&json!({
        "surface": "/mnt/m3/lake/query",
        "access": "deterministic_read_only_query",
        "protocol": "open(ReadWrite) -> write(offset=0, JSON LakeQueryRequest) -> read(offset, count)",
        "supported_kinds": [
            "universe_screen",
            "peer_percentiles",
            "semantic_neighbors",
            "events_for_ticker",
            "industry_matrix"
        ],
        "guarantees": {
            "duckdb_mode": "read_only",
            "arbitrary_sql": false,
            "numeric_parsing": "rust_decimal"
        }
    }))
    .unwrap_or_else(|_| b"{}".to_vec())
}

fn parse_opt_decimal_value(val: Option<&Value>, field: &str) -> Result<Option<Decimal>> {
    let Some(v) = val else {
        return Ok(None);
    };
    match v {
        Value::Null => Ok(None),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Decimal::from_str(trimmed)
                    .map(Some)
                    .with_context(|| format!("{field} is not a valid Decimal: {trimmed}"))
            }
        }
        Value::Number(n) => Decimal::from_str(&n.to_string())
            .map(Some)
            .with_context(|| format!("{field} is not a valid Decimal: {n}")),
        other => anyhow::bail!("{field} expects a number or string, got {other}"),
    }
}

pub(super) fn execute_lake_query(
    paths: &WorkspacePaths,
    data: &[u8],
) -> Result<Vec<u8>, ErrorCode> {
    if data.is_empty() || data.len() > MAX_LAKE_QUERY_BYTES {
        return Err(ErrorCode::BadRequest);
    }
    let req: LakeQueryRequest = serde_json::from_slice(data).map_err(|_| ErrorCode::BadRequest)?;

    let response_val = match req {
        LakeQueryRequest::UniverseScreen {
            query,
            min_roic_5y,
            max_sbc_to_ocf,
            max_share_change_3y,
            max_net_debt_to_oe,
            min_years_of_data,
            exclude_financials,
            positive_strict_oe_only,
            in_price_pool_only,
            strike_zone_only,
            sort_by,
            sort_asc,
            limit,
        } => {
            let parsed_sort = match sort_by.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => UniverseSortBy::from_str(raw).map_err(|_| ErrorCode::BadRequest)?,
                None => UniverseSortBy::QualityScore,
            };
            let filter = UniverseFilter {
                min_roic_5y: parse_opt_decimal_value(min_roic_5y.as_ref(), "min_roic_5y")
                    .map_err(|_| ErrorCode::BadRequest)?,
                max_sbc_to_ocf: parse_opt_decimal_value(max_sbc_to_ocf.as_ref(), "max_sbc_to_ocf")
                    .map_err(|_| ErrorCode::BadRequest)?,
                max_share_change_3y: parse_opt_decimal_value(
                    max_share_change_3y.as_ref(),
                    "max_share_change_3y",
                )
                .map_err(|_| ErrorCode::BadRequest)?,
                max_net_debt_to_oe: parse_opt_decimal_value(
                    max_net_debt_to_oe.as_ref(),
                    "max_net_debt_to_oe",
                )
                .map_err(|_| ErrorCode::BadRequest)?,
                min_years_of_data,
                exclude_financials,
                positive_strict_oe_only,
                in_price_pool_only,
                strike_zone_only,
                query: query.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
                sort_by: parsed_sort,
                sort_asc,
                limit: limit.clamp(1, 50),
            };

            match LakeDb::open_read_only_if_exists(paths).map_err(|_| ErrorCode::Io)? {
                Some(db) => {
                    let rows = db.screen_universe(&filter).map_err(|_| ErrorCode::Io)?;
                    json!({
                        "ok": true,
                        "kind": "universe_screen",
                        "lake_available": true,
                        "count": rows.len(),
                        "rows": rows,
                    })
                }
                None => json!({
                    "ok": true,
                    "kind": "universe_screen",
                    "lake_available": false,
                    "count": 0,
                    "rows": [],
                }),
            }
        }
        LakeQueryRequest::PeerPercentiles { ticker, limit } => {
            let norm = ticker.trim().to_ascii_uppercase();
            if norm.is_empty() {
                return Err(ErrorCode::BadRequest);
            }
            let capped = limit.clamp(1, 20);
            match LakeDb::open_read_only_if_exists(paths).map_err(|_| ErrorCode::Io)? {
                Some(db) => match db.query_peers(&norm, capped) {
                    Ok(comparison) => json!({
                        "ok": true,
                        "kind": "peer_percentiles",
                        "lake_available": true,
                        "ticker": norm,
                        "comparison": comparison,
                    }),
                    Err(err) => json!({
                        "ok": false,
                        "kind": "peer_percentiles",
                        "lake_available": true,
                        "ticker": norm,
                        "error": format!("{err:#}"),
                    }),
                },
                None => json!({
                    "ok": true,
                    "kind": "peer_percentiles",
                    "lake_available": false,
                    "ticker": norm,
                    "comparison": Value::Null,
                }),
            }
        }
        LakeQueryRequest::SemanticNeighbors {
            ticker,
            query,
            as_ticker,
            min_roic_5y,
            max_sbc_to_ocf,
            exclude_financials,
            positive_strict_oe_only,
            in_price_pool_only,
            min_score,
            limit,
        } => {
            let query_clean = query.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
            let ticker_clean = ticker
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty());
            let (needle, is_ticker) = match (query_clean, ticker_clean) {
                (Some(q), _) => (q, as_ticker.unwrap_or(false)),
                (None, Some(t)) => (t, as_ticker.unwrap_or(true)),
                (None, None) => return Err(ErrorCode::BadRequest),
            };

            let filter = SimilarSearchFilter {
                min_roic_5y: parse_opt_decimal_value(min_roic_5y.as_ref(), "min_roic_5y")
                    .map_err(|_| ErrorCode::BadRequest)?,
                max_sbc_to_ocf: parse_opt_decimal_value(max_sbc_to_ocf.as_ref(), "max_sbc_to_ocf")
                    .map_err(|_| ErrorCode::BadRequest)?,
                exclude_financials,
                positive_strict_oe_only,
                in_price_pool_only,
                min_score: min_score as f32,
                limit: limit.clamp(1, 20),
            };

            match LakeDb::open_read_only_if_exists(paths).map_err(|_| ErrorCode::Io)? {
                Some(db) => match db.search_similar(&needle, is_ticker, &filter) {
                    Ok(hits) => json!({
                        "ok": true,
                        "kind": "semantic_neighbors",
                        "lake_available": true,
                        "query": needle,
                        "as_ticker": is_ticker,
                        "count": hits.len(),
                        "hits": hits,
                    }),
                    Err(err) => json!({
                        "ok": false,
                        "kind": "semantic_neighbors",
                        "lake_available": true,
                        "query": needle,
                        "error": format!("{err:#}"),
                    }),
                },
                None => json!({
                    "ok": true,
                    "kind": "semantic_neighbors",
                    "lake_available": false,
                    "count": 0,
                    "hits": [],
                }),
            }
        }
        LakeQueryRequest::EventsForTicker {
            ticker,
            filings_limit,
            events_limit,
            chunks_limit,
            max_chunk_chars,
        } => {
            let norm = ticker.trim().to_ascii_uppercase();
            if norm.is_empty() {
                return Err(ErrorCode::BadRequest);
            }
            let filings_cap = filings_limit.min(20);
            let events_cap = events_limit.clamp(1, 50);
            let chunks_cap = chunks_limit.min(15);
            let chars_cap = max_chunk_chars.clamp(100, 1500);
            match LakeDb::open_read_only_if_exists(paths).map_err(|_| ErrorCode::Io)? {
                Some(db) => {
                    let mut filings = Vec::new();
                    if filings_cap > 0 && lake_table_exists(&db, "filings").unwrap_or(false) {
                        let cik_opt: Option<String> = if lake_table_exists(&db, "universe_snapshot")
                            .unwrap_or(false)
                        {
                            db.conn
                                    .query_row(
                                        "SELECT cik FROM universe_snapshot WHERE UPPER(ticker) = ? LIMIT 1",
                                        [&norm],
                                        |r| r.get(0),
                                    )
                                    .ok()
                        } else {
                            None
                        };
                        if let Some(cik) = cik_opt {
                            filings = db
                                .list_filings_for_cik(&cik, filings_cap)
                                .map_err(|_| ErrorCode::Io)?;
                        } else if let Ok(mut stmt) = db.conn.prepare(
                            "SELECT accession_no, cik, ticker, form, filing_date, report_date,
                                    primary_document, primary_doc_description, items_json,
                                    filing_url, ingested_at_ms
                             FROM filings
                             WHERE UPPER(ticker) = UPPER(?)
                             ORDER BY filing_date DESC, accession_no DESC
                             LIMIT ?",
                        ) {
                            let sql_limit = i64::try_from(filings_cap).unwrap_or(20);
                            if let Ok(rows) =
                                stmt.query_map(duckdb::params![norm.as_str(), sql_limit], |r| {
                                    Ok(crate::lake_l1::LakeFilingRow {
                                        accession_no: r.get(0)?,
                                        cik: r.get(1)?,
                                        ticker: r.get(2)?,
                                        form: r.get(3)?,
                                        filing_date: r.get(4)?,
                                        report_date: r.get(5)?,
                                        primary_document: r.get(6)?,
                                        primary_doc_description: r.get(7)?,
                                        items_json: r.get(8)?,
                                        filing_url: r.get(9)?,
                                        ingested_at_ms: r.get(10)?,
                                    })
                                })
                            {
                                for row in rows.flatten() {
                                    filings.push(row);
                                }
                            }
                        }
                    }

                    let events = db
                        .list_events(Some(&norm), None, false, events_cap)
                        .map_err(|_| ErrorCode::Io)?;

                    let mut doc_chunks: Vec<Value> = Vec::new();
                    if chunks_cap > 0 && lake_table_exists(&db, "doc_chunks").unwrap_or(false) {
                        let sql_limit = i64::try_from(chunks_cap).unwrap_or(15);
                        if let Ok(mut stmt) = db.conn.prepare(
                            "SELECT chunk_id, doc_type, source_id, period_end, filing_date,
                                    section, title, content, source_url
                             FROM doc_chunks
                             WHERE UPPER(ticker) = UPPER(?)
                             ORDER BY
                                CASE section
                                    WHEN 'item_1' THEN 0
                                    WHEN 'company_profile' THEN 1
                                    WHEN 'item_1a' THEN 2
                                    WHEN 'item_7' THEN 3
                                    WHEN 'item_8k' THEN 4
                                    ELSE 5
                                END ASC,
                                COALESCE(filing_date, '') DESC,
                                chunk_id ASC
                             LIMIT ?",
                        ) && let Ok(rows) =
                            stmt.query_map(duckdb::params![norm.as_str(), sql_limit], |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, Option<String>>(3)?,
                                    r.get::<_, Option<String>>(4)?,
                                    r.get::<_, String>(5)?,
                                    r.get::<_, String>(6)?,
                                    r.get::<_, String>(7)?,
                                    r.get::<_, String>(8)?,
                                ))
                            })
                        {
                            for (
                                chunk_id,
                                doc_type,
                                source_id,
                                period_end,
                                filing_date,
                                section,
                                title,
                                content,
                                source_url,
                            ) in rows.flatten()
                            {
                                doc_chunks.push(json!({
                                    "chunk_id": chunk_id,
                                    "doc_type": doc_type,
                                    "source_id": source_id,
                                    "period_end": period_end,
                                    "filing_date": filing_date,
                                    "section": section,
                                    "title": title,
                                    "excerpt": truncate_excerpt(&content, chars_cap),
                                    "source_url": source_url,
                                }));
                            }
                        }
                    }

                    json!({
                        "ok": true,
                        "kind": "events_for_ticker",
                        "lake_available": true,
                        "ticker": norm,
                        "count": events.len(),
                        "filings": filings,
                        "events": events,
                        "doc_chunks": doc_chunks,
                    })
                }
                None => json!({
                    "ok": true,
                    "kind": "events_for_ticker",
                    "lake_available": false,
                    "ticker": norm,
                    "count": 0,
                    "filings": [],
                    "events": [],
                    "doc_chunks": [],
                }),
            }
        }
        LakeQueryRequest::IndustryMatrix {
            industry_slug,
            tickers: raw_tickers,
        } => {
            let mut tickers: Vec<String> = Vec::new();
            let mut industry_meta: Option<Value> = None;

            if let Some(slug) = industry_slug
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && let Ok(profile) = industry::load_industry(paths, slug)
            {
                tickers.extend(profile.bound_tickers.iter().cloned());
                industry_meta = Some(json!({
                    "slug": profile.slug,
                    "title": profile.title,
                    "status": profile.status,
                    "sic_codes": profile.sic_codes,
                    "multiple_low": profile.multiple_low.map(|d| d.normalize().to_string()),
                    "multiple_high": profile.multiple_high.map(|d| d.normalize().to_string()),
                }));
            }

            for item in raw_tickers {
                let up = item.trim().to_ascii_uppercase();
                if !up.is_empty() && !tickers.iter().any(|t| t.eq_ignore_ascii_case(&up)) {
                    tickers.push(up);
                }
            }
            tickers.truncate(15);

            if tickers.is_empty() {
                json!({
                    "ok": true,
                    "kind": "industry_matrix",
                    "lake_available": false,
                    "industry": industry_meta,
                    "count": 0,
                    "rows": [],
                })
            } else {
                match LakeDb::open_read_only_if_exists(paths).map_err(|_| ErrorCode::Io)? {
                    Some(db) => {
                        let rows = db
                            .load_universe_rows_by_tickers(&tickers)
                            .map_err(|_| ErrorCode::Io)?;
                        let sec_counts = db
                            .count_sec_10k_chunks_by_ticker(&tickers)
                            .map_err(|_| ErrorCode::Io)?;
                        let matrix: Vec<Value> = rows
                                .into_iter()
                                .map(|r| {
                                    let up = r.ticker.to_ascii_uppercase();
                                    json!({
                                        "ticker": r.ticker,
                                        "name": r.name,
                                        "sic": r.sic,
                                        "sic_description": r.sic_description,
                                        "years_of_data": r.years_of_data,
                                        "roic_5y_avg_pct": r.roic_5y_avg_pct.map(|v| v.round_dp(2).normalize().to_string()),
                                        "gross_margin_5y_avg_pct": r.gross_margin_5y_avg_pct.map(|v| v.round_dp(2).normalize().to_string()),
                                        "strict_owner_earnings": r.strict_owner_earnings.map(|v| v.round_dp(0).normalize().to_string()),
                                        "strict_fcf_yield_pct": r.strict_fcf_yield_pct.map(|v| v.round_dp(2).normalize().to_string()),
                                        "sbc_to_ocf_pct": r.sbc_to_ocf_pct.map(|v| v.round_dp(2).normalize().to_string()),
                                        "share_change_3y_pct": r.share_change_3y_pct.map(|v| v.round_dp(2).normalize().to_string()),
                                        "net_debt_to_oe": r.net_debt_to_oe.map(|v| v.round_dp(2).normalize().to_string()),
                                        "quality_score": r.quality_score.round_dp(1).normalize().to_string(),
                                        "latest_price": r.latest_price.map(|v| v.round_dp(2).normalize().to_string()),
                                        "strike_price_18x": r.strike_price.map(|v| v.round_dp(2).normalize().to_string()),
                                        "sec_10k_chunks": sec_counts.get(&up).copied().unwrap_or(0),
                                        "warnings": r.parsed_warnings().into_iter().map(|w| w.title).collect::<Vec<_>>(),
                                    })
                                })
                                .collect();
                        json!({
                            "ok": true,
                            "kind": "industry_matrix",
                            "lake_available": true,
                            "industry": industry_meta,
                            "count": matrix.len(),
                            "rows": matrix,
                        })
                    }
                    None => json!({
                        "ok": true,
                        "kind": "industry_matrix",
                        "lake_available": false,
                        "industry": industry_meta,
                        "tickers": tickers,
                        "count": 0,
                        "rows": [],
                    }),
                }
            }
        }
    };

    serde_json::to_vec_pretty(&response_val).map_err(|_| ErrorCode::Io)
}

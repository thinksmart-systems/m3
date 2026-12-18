use super::{CatchupEnv, format_opt_decimal, push_error_sample};
use crate::{
    edgar,
    industry::{self, IndustryProfile, IndustryStatus},
    lake::{LakeDb, UniverseRow},
    lake_l1::{LakeEventRow, SignalEvidence, SignalInboxRow, SignalKind, SignalStatus},
    latent::{self, Embedder},
    model::{Bucket, WarningSeverity},
};
use anyhow::Result;
use rust_decimal::Decimal;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

const MAX_STRIKE_SIGNALS: usize = 30;
const MAX_DISCOVERY_SIGNALS: usize = 25;
const MAX_WARNING_RED_FLAGS: usize = 25;
const MAX_RIPPLE_SIGNALS_PER_RUN: usize = 20;
pub(super) const MAX_UNREAD_RIPPLES_TOTAL: usize = 25;
const RIPPLE_MIN_SCORE: f32 = 0.30;
const RIPPLE_LIMIT_PER_EVENT: usize = 2;
const FORM4_CLUSTER_WINDOW_DAYS: i64 = 14;
const FORM4_CLUSTER_MIN_COUNT: usize = 3;

pub(super) fn generate_signals_and_ripples(
    db: &LakeDb,
    candidates: &[UniverseRow],
    industries: &[IndustryProfile],
    embedder: &Embedder,
    env: &CatchupEnv,
    errors: &mut Vec<String>,
) -> Result<(usize, usize)> {
    let mut signals: Vec<SignalInboxRow> = Vec::new();
    let candidate_by_ticker: HashMap<String, &UniverseRow> = candidates
        .iter()
        .map(|r| (r.ticker.to_ascii_uppercase(), r))
        .collect();

    struct StrikeCandidate<'a> {
        row: &'a UniverseRow,
        eff_strike: Decimal,
        eff_dist: Decimal,
        from_industry: Option<&'a IndustryProfile>,
    }

    // 1. Strike signals (Watchlist CORE/WATCH OR InsideCircle graduated industry)
    let mut strike_candidates: Vec<StrikeCandidate<'_>> = candidates
        .iter()
        .filter_map(|row| {
            if row.is_financial || row.latest_price.is_none() || has_red_warning(row) {
                return None;
            }
            let in_watch_circle = row.in_watchlist
                && matches!(row.bucket_opt, Some(Bucket::Core) | Some(Bucket::Watch));
            if in_watch_circle {
                let eff_strike = row.strike_price?;
                let eff_dist = row.distance_to_strike_pct?;
                if eff_dist <= Decimal::from(5) {
                    return Some(StrikeCandidate {
                        row,
                        eff_strike,
                        eff_dist,
                        from_industry: None,
                    });
                }
                return None;
            }
            if matches!(row.bucket_opt, Some(Bucket::Out) | Some(Bucket::TooHard)) {
                return None;
            }
            let ind = industry::find_industry_for_company(industries, &row.ticker, row.sic)?;
            if ind.status != IndustryStatus::InsideCircle {
                return None;
            }
            let (Some(eff_strike), Some(eff_dist)) =
                industry::compute_industry_strike_price(row, ind.multiple_low)
            else {
                return None;
            };
            if eff_dist <= Decimal::from(5) {
                Some(StrikeCandidate {
                    row,
                    eff_strike,
                    eff_dist,
                    from_industry: Some(ind),
                })
            } else {
                None
            }
        })
        .collect();
    strike_candidates.sort_by(|a, b| {
        b.row
            .in_watchlist
            .cmp(&a.row.in_watchlist)
            .then_with(|| a.eff_dist.cmp(&b.eff_dist))
            .then_with(|| b.row.quality_score.cmp(&a.row.quality_score))
    });
    let mut active_strike_ids: HashSet<String> = HashSet::new();
    let mut strike_tickers: HashSet<String> = HashSet::new();
    for item in strike_candidates.into_iter().take(MAX_STRIKE_SIGNALS) {
        let row = item.row;
        let dist = item.eff_dist;
        let score = crate::domain_types::strike_signal_score_f64(dist, row.quality_score);
        let evidence = best_evidence_for_ticker(db, row);
        let zone_label = if dist <= Decimal::ZERO {
            "进入击球区"
        } else {
            "接近击球区"
        };
        let industry_suffix = item
            .from_industry
            .map(|ind| {
                let mult_lbl = ind
                    .multiple_low
                    .map(|m| format!("{}x 锚", m.round_dp(1).normalize()))
                    .unwrap_or_else(|| "18x 默认锚".to_owned());
                format!(" · 来自已毕业能力圈行业「{}」({mult_lbl})", ind.title)
            })
            .unwrap_or_default();
        let signal_id = format!("strike:{}", row.ticker);
        active_strike_ids.insert(signal_id.clone());
        strike_tickers.insert(row.ticker.to_ascii_uppercase());
        signals.push(SignalInboxRow {
            signal_id,
            kind: SignalKind::Strike,
            score,
            primary_ticker: row.ticker.clone(),
            tickers: vec![row.ticker.clone()],
            title: format!(
                "{} {zone_label} · 距击球价 {}%",
                row.ticker,
                dist.round_dp(2).normalize()
            ),
            summary: format!(
                "{} ({}) 现价 {} vs 击球价 {}，5Y ROIC {}%，严苛 FCF 收益率 {}%，质量分 {}{industry_suffix}。",
                row.name,
                row.ticker,
                format_opt_decimal(row.latest_price, ""),
                format_opt_decimal(Some(item.eff_strike), ""),
                format_opt_decimal(row.roic_5y_avg_pct, ""),
                format_opt_decimal(row.strict_fcf_yield_pct, ""),
                row.quality_score.round_dp(1).normalize(),
            ),
            evidence,
            status: SignalStatus::Unread,
            event_id: None,
            created_at_ms: env.now_ms,
            updated_at_ms: env.now_ms,
        });
    }

    // 2. Discovery signals (non-watchlist, non-strike, non-TooHard quantitative candidates)
    let mut discovery_rows: Vec<&UniverseRow> = candidates
        .iter()
        .filter(|row| {
            let ind_too_hard =
                industry::find_industry_for_company(industries, &row.ticker, row.sic)
                    .is_some_and(|ind| ind.status == IndustryStatus::TooHard);
            !row.in_watchlist
                && !strike_tickers.contains(&row.ticker.to_ascii_uppercase())
                && !ind_too_hard
                && !row.is_financial
                && row.years_of_data >= 5
                && !has_red_warning(row)
                && row.roic_5y_avg_pct.is_some_and(|v| v >= Decimal::from(15))
                && row.strict_owner_earnings.is_some_and(|v| v > Decimal::ZERO)
                && row.sbc_to_ocf_pct.is_some_and(|v| v <= Decimal::from(25))
        })
        .collect();
    discovery_rows.sort_by(|a, b| {
        b.quality_score
            .cmp(&a.quality_score)
            .then_with(|| b.roic_5y_avg_pct.cmp(&a.roic_5y_avg_pct))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });
    let mut active_discovery_ids: HashSet<String> = HashSet::new();
    for row in discovery_rows.into_iter().take(MAX_DISCOVERY_SIGNALS) {
        let score = crate::domain_types::discovery_signal_score_f64(
            row.quality_score,
            row.roic_5y_avg_pct,
            row.strict_fcf_yield_pct,
        );
        let evidence = best_evidence_for_ticker(db, row);
        let signal_id = format!("discovery:{}", row.ticker);
        active_discovery_ids.insert(signal_id.clone());
        signals.push(SignalInboxRow {
            signal_id,
            kind: SignalKind::Discovery,
            score,
            primary_ticker: row.ticker.clone(),
            tickers: vec![row.ticker.clone()],
            title: format!(
                "{} 量化候选 · 5Y ROIC {}%",
                row.ticker,
                row.roic_5y_avg_pct
                    .unwrap_or(Decimal::ZERO)
                    .round_dp(1)
                    .normalize()
            ),
            summary: format!(
                "{} ({}) · {} · 连续 {} 年数据，5Y ROIC {}%，SBC/OCF {}%，3Y 股本变化 {}%，严苛股东盈余 {}。",
                row.name,
                row.ticker,
                row.sic_description
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("未分类行业"),
                row.years_of_data,
                format_opt_decimal(row.roic_5y_avg_pct, ""),
                format_opt_decimal(row.sbc_to_ocf_pct, ""),
                format_opt_decimal(row.share_change_3y_pct, ""),
                format_opt_decimal(row.strict_owner_earnings, ""),
            ),
            evidence,
            status: SignalStatus::Unread,
            event_id: None,
            created_at_ms: env.now_ms,
            updated_at_ms: env.now_ms,
        });
    }

    // 3. Red-flag signals from high-severity financial warnings
    let mut warned_rows: Vec<&UniverseRow> = candidates
        .iter()
        .filter(|row| has_red_warning(row))
        .collect();
    warned_rows.sort_by(|a, b| {
        b.in_watchlist
            .cmp(&a.in_watchlist)
            .then_with(|| b.warnings_count.cmp(&a.warnings_count))
            .then_with(|| b.quality_score.cmp(&a.quality_score))
    });
    for row in warned_rows.into_iter().take(MAX_WARNING_RED_FLAGS) {
        let warnings = row.parsed_warnings();
        let red_titles: Vec<String> = warnings
            .iter()
            .filter(|w| w.severity == WarningSeverity::Red)
            .map(|w| format!("{} ({})", w.title, w.detail))
            .collect();
        if red_titles.is_empty() {
            continue;
        }
        let mut evidence = best_evidence_for_ticker(db, row);
        if evidence.is_empty() {
            evidence.push(SignalEvidence {
                chunk_id: None,
                ticker: row.ticker.clone(),
                doc_type: "xbrl_warning".to_owned(),
                section: "warnings".to_owned(),
                filing_date: row.latest_filing_end.clone(),
                title: format!("{} 财务排雷预警", row.ticker),
                quote: red_titles.join("；"),
                source_url: format!(
                    "https://www.sec.gov/edgar/browse/?CIK={}",
                    row.cik.trim_start_matches('0')
                ),
                similarity: 1.0,
            });
        }
        let score = if row.in_watchlist { 91.0 } else { 80.0 };
        signals.push(SignalInboxRow {
            signal_id: format!("red_flag:warn:{}", row.ticker),
            kind: SignalKind::RedFlag,
            score,
            primary_ticker: row.ticker.clone(),
            tickers: vec![row.ticker.clone()],
            title: format!("{} 财报高危预警 ({}项)", row.ticker, red_titles.len()),
            summary: red_titles.join("；"),
            evidence,
            status: SignalStatus::Unread,
            event_id: None,
            created_at_ms: env.now_ms,
            updated_at_ms: env.now_ms,
        });
    }

    // 4. Process unprocessed events -> 8-K/Form 4 red flags + bounded cross-company Ripples
    let mut unprocessed = db.list_events(None, None, true, 200)?;
    unprocessed.sort_by(|a, b| {
        let a_wl = a
            .ticker
            .as_deref()
            .and_then(|t| candidate_by_ticker.get(&t.trim().to_ascii_uppercase()))
            .is_some_and(|r| r.in_watchlist);
        let b_wl = b
            .ticker
            .as_deref()
            .and_then(|t| candidate_by_ticker.get(&t.trim().to_ascii_uppercase()))
            .is_some_and(|r| r.in_watchlist);
        b_wl.cmp(&a_wl)
            .then_with(|| b.occurred_at_ms.cmp(&a.occurred_at_ms))
    });
    let mut form4_by_ticker: HashMap<String, Vec<LakeEventRow>> = HashMap::new();
    let mut ripple_emitted = 0usize;

    for ev in &unprocessed {
        let Some(ticker) = ev
            .ticker
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            db.mark_event_processed(&ev.event_id, 1)?;
            continue;
        };
        let ticker_upper = ticker.to_ascii_uppercase();

        if matches!(ev.event_type.as_str(), "4" | "4/A") {
            form4_by_ticker
                .entry(ticker_upper.clone())
                .or_default()
                .push(ev.clone());
            if ev.event_type == "4/A"
                && candidate_by_ticker
                    .get(&ticker_upper)
                    .is_some_and(|r| r.in_watchlist)
            {
                signals.push(SignalInboxRow {
                    signal_id: format!("red_flag:form4a:{}", ev.event_id),
                    kind: SignalKind::RedFlag,
                    score: 76.0,
                    primary_ticker: ticker_upper.clone(),
                    tickers: vec![ticker_upper],
                    title: format!(
                        "{} 内部人 Form 4/A 更正申报",
                        ev.ticker.as_deref().unwrap_or("")
                    ),
                    summary: ev.summary.clone(),
                    evidence: vec![SignalEvidence {
                        chunk_id: None,
                        ticker: ev.ticker.clone().unwrap_or_default(),
                        doc_type: "form_4".to_owned(),
                        section: "insider_amendment".to_owned(),
                        filing_date: ev.filing_date.clone(),
                        title: ev.title.clone(),
                        quote: ev.summary.clone(),
                        source_url: ev.url.clone(),
                        similarity: 1.0,
                    }],
                    status: SignalStatus::Unread,
                    event_id: Some(ev.event_id.clone()),
                    created_at_ms: env.now_ms,
                    updated_at_ms: env.now_ms,
                });
            }
            db.mark_event_processed(&ev.event_id, 1)?;
            continue;
        }

        // Check 8-K red-flag items (4.01, 4.02, 5.02, 1.03)
        if matches!(ev.event_type.as_str(), "8-K" | "8-K/A") {
            let mut items = extract_items_from_event_metadata(&ev.metadata_json);
            if let Some(acc) = ev.event_id.strip_prefix("sec:") {
                let text_codes = extract_8k_item_codes_from_chunks(db, ev.cik.as_deref(), acc);
                for code in text_codes {
                    if !items.contains(&code) {
                        items.push(code);
                    }
                }
            }
            let flagged: Vec<String> = items
                .iter()
                .filter(|item| matches!(item.as_str(), "4.01" | "4.02" | "5.02" | "1.03"))
                .cloned()
                .collect();
            if !flagged.is_empty() {
                let score = if flagged
                    .iter()
                    .any(|i| matches!(i.as_str(), "4.02" | "1.03" | "4.01"))
                {
                    94.0
                } else {
                    78.0
                };
                let mut evidence = event_evidence_from_chunks(db, ev);
                if evidence.is_empty() {
                    evidence.push(SignalEvidence {
                        chunk_id: None,
                        ticker: ticker_upper.clone(),
                        doc_type: "8k".to_owned(),
                        section: "item_8k".to_owned(),
                        filing_date: ev.filing_date.clone(),
                        title: ev.title.clone(),
                        quote: ev.summary.clone(),
                        source_url: ev.url.clone(),
                        similarity: 1.0,
                    });
                }
                signals.push(SignalInboxRow {
                    signal_id: format!("red_flag:event:{}", ev.event_id),
                    kind: SignalKind::RedFlag,
                    score,
                    primary_ticker: ticker_upper.clone(),
                    tickers: vec![ticker_upper.clone()],
                    title: format!("{} 8-K 高敏感事项 ({})", ticker_upper, flagged.join(", ")),
                    summary: format!("{} · {}", ev.title, ev.summary),
                    evidence,
                    status: SignalStatus::Unread,
                    event_id: Some(ev.event_id.clone()),
                    created_at_ms: env.now_ms,
                    updated_at_ms: env.now_ms,
                });
            }
        }

        // Cross-company ripple generation for 8-K / 10-K / news (strictly capped)
        if ripple_emitted < MAX_RIPPLE_SIGNALS_PER_RUN
            && matches!(
                ev.event_type.as_str(),
                "8-K" | "8-K/A" | "10-K" | "10-K/A" | "news"
            )
        {
            let source_text = build_ripple_source_text(db, ev);
            if !source_text.trim().is_empty() {
                let source_vec = match embedder.embed(&source_text) {
                    Ok(e) => e.vector,
                    Err(err) => {
                        push_error_sample(
                            errors,
                            format!("embed ripple source {}: {err:#}", ev.event_id),
                        );
                        latent::local_embed(&source_text)
                    }
                };
                match db.find_ripple_targets(
                    &ticker_upper,
                    &source_text,
                    &source_vec,
                    RIPPLE_MIN_SCORE,
                    RIPPLE_LIMIT_PER_EVENT,
                ) {
                    Ok(targets) => {
                        let source_citation = SignalEvidence {
                            chunk_id: None,
                            ticker: ticker_upper.clone(),
                            doc_type: ev.event_type.to_ascii_lowercase(),
                            section: "source_event".to_owned(),
                            filing_date: ev.filing_date.clone(),
                            title: ev.title.clone(),
                            quote: latent::extract_verbatim_snippet(&source_text, &ev.title, 240),
                            source_url: ev.url.clone(),
                            similarity: 1.0,
                        };
                        for hit in targets {
                            if ripple_emitted >= MAX_RIPPLE_SIGNALS_PER_RUN {
                                break;
                            }
                            if hit.evidence.is_empty() {
                                continue;
                            }
                            let mut combined_evidence = Vec::with_capacity(1 + hit.evidence.len());
                            combined_evidence.push(source_citation.clone());
                            combined_evidence.extend(hit.evidence.clone());

                            #[allow(clippy::float_arithmetic)]
                            let (score, pct) = (
                                (55.0 + f64::from(hit.score) * 45.0).clamp(50.0, 99.0),
                                hit.score * 100.0,
                            );
                            signals.push(SignalInboxRow {
                                signal_id: format!("ripple:{}:{}", ev.event_id, hit.company.ticker),
                                kind: SignalKind::Ripple,
                                score: round_score(score),
                                primary_ticker: hit.company.ticker.clone(),
                                tickers: vec![ticker_upper.clone(), hit.company.ticker.clone()],
                                title: format!(
                                    "{} → {} 隐空间传导 ({:.0}%)",
                                    ticker_upper, hit.company.ticker, pct
                                ),
                                summary: format!(
                                    "源事件「{}」在隐空间与 {} ({}) 共振，语义 {:.2} / 词法 {:.2}。",
                                    ev.title,
                                    hit.company.name,
                                    hit.company.ticker,
                                    hit.semantic_score,
                                    hit.lexical_score,
                                ),
                                evidence: combined_evidence,
                                status: SignalStatus::Unread,
                                event_id: Some(ev.event_id.clone()),
                                created_at_ms: env.now_ms,
                                updated_at_ms: env.now_ms,
                            });
                            ripple_emitted += 1;
                        }
                    }
                    Err(err) => push_error_sample(
                        errors,
                        format!("find_ripple_targets {}: {err:#}", ev.event_id),
                    ),
                }
            }
        }

        db.mark_event_processed(&ev.event_id, 1)?;
    }

    // Check Form 4 clusters (>= 3 filings in 14 days) across unprocessed Form 4 events
    for (ticker_upper, evs) in form4_by_ticker {
        let recent_count = count_recent_cluster(&evs, env.now_ms, FORM4_CLUSTER_WINDOW_DAYS);
        if recent_count >= FORM4_CLUSTER_MIN_COUNT
            && let Some(latest) = evs.iter().max_by_key(|e| e.occurred_at_ms)
        {
            let date_tag = latest.filing_date.as_deref().unwrap_or("recent");
            signals.push(SignalInboxRow {
                signal_id: format!("red_flag:form4_cluster:{ticker_upper}:{date_tag}"),
                kind: SignalKind::RedFlag,
                score: 79.0,
                primary_ticker: ticker_upper.clone(),
                tickers: vec![ticker_upper.clone()],
                title: format!("{ticker_upper} 近期 Form 4 密集申报 ({recent_count}笔/14天)"),
                summary: format!(
                    "{ticker_upper} 近 14 天内发生 {recent_count} 次 Form 4 内部人持股变动披露，建议核对交易性质。"
                ),
                evidence: vec![SignalEvidence {
                    chunk_id: None,
                    ticker: ticker_upper,
                    doc_type: "form_4".to_owned(),
                    section: "insider_cluster".to_owned(),
                    filing_date: latest.filing_date.clone(),
                    title: latest.title.clone(),
                    quote: latest.summary.clone(),
                    source_url: latest.url.clone(),
                    similarity: 1.0,
                }],
                status: SignalStatus::Unread,
                event_id: Some(latest.event_id.clone()),
                created_at_ms: env.now_ms,
                updated_at_ms: env.now_ms,
            });
        }
    }

    let count = signals.len();
    if !signals.is_empty() {
        db.upsert_signals(&signals)?;
    }
    db.prune_stale_unread_signals(
        &active_strike_ids,
        &active_discovery_ids,
        MAX_UNREAD_RIPPLES_TOTAL,
    )?;
    Ok((count, ripple_emitted))
}

fn has_red_warning(row: &UniverseRow) -> bool {
    row.parsed_warnings()
        .iter()
        .any(|w| w.severity == WarningSeverity::Red)
}

#[allow(clippy::float_arithmetic)]
fn round_score(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn count_recent_cluster(evs: &[LakeEventRow], now_ms: u64, window_days: i64) -> usize {
    let window_ms = u64::try_from(window_days.max(0))
        .unwrap_or(0)
        .saturating_mul(86_400_000);
    let cutoff = now_ms.saturating_sub(window_ms);
    evs.iter().filter(|e| e.occurred_at_ms >= cutoff).count()
}

fn extract_items_from_event_metadata(metadata_json: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct Meta {
        #[serde(default)]
        items: Vec<String>,
    }
    serde_json::from_str::<Meta>(metadata_json)
        .map(|m| m.items)
        .unwrap_or_default()
}

fn extract_8k_item_codes_from_chunks(
    db: &LakeDb,
    cik_opt: Option<&str>,
    accession_no: &str,
) -> Vec<String> {
    let Some(cik) = cik_opt else {
        return Vec::new();
    };
    let mut stmt = match db
        .conn
        .prepare("SELECT content FROM doc_chunks WHERE cik = ? AND source_id = ? LIMIT 4")
    {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let Ok(rows) = stmt.query_map([cik, accession_no], |r| r.get::<_, String>(0)) else {
        return Vec::new();
    };
    let mut codes = Vec::new();
    for text in rows.flatten() {
        for c in latent::extract_8k_item_codes(&text) {
            if !codes.contains(&c) {
                codes.push(c);
            }
        }
    }
    codes
}

fn event_evidence_from_chunks(db: &LakeDb, ev: &LakeEventRow) -> Vec<SignalEvidence> {
    let Some(cik) = ev.cik.as_deref() else {
        return Vec::new();
    };
    let source_id = ev.event_id.strip_prefix("sec:").unwrap_or(&ev.event_id);
    let mut stmt = match db.conn.prepare(
        "SELECT chunk_id, ticker, doc_type, section, filing_date, title, content, source_url
         FROM doc_chunks
         WHERE cik = ? AND source_id = ?
         ORDER BY chunk_id ASC
         LIMIT 2",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let Ok(rows) = stmt.query_map([cik, source_id], |r| {
        Ok(SignalEvidence {
            chunk_id: Some(r.get::<_, String>(0)?),
            ticker: r.get::<_, String>(1)?,
            doc_type: r.get::<_, String>(2)?,
            section: r.get::<_, String>(3)?,
            filing_date: r.get::<_, Option<String>>(4)?,
            title: r.get::<_, String>(5)?,
            quote: latent::extract_verbatim_snippet(&r.get::<_, String>(6)?, &ev.title, 260),
            source_url: r.get::<_, String>(7)?,
            similarity: 1.0,
        })
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn build_ripple_source_text(db: &LakeDb, ev: &LakeEventRow) -> String {
    let mut parts = Vec::new();
    if !ev.title.trim().is_empty() {
        parts.push(ev.title.trim().to_owned());
    }
    if !ev.summary.trim().is_empty() && ev.summary.trim() != ev.title.trim() {
        parts.push(ev.summary.trim().to_owned());
    }

    if let Some(cik) = ev.cik.as_deref() {
        let source_id = ev.event_id.strip_prefix("sec:").unwrap_or(&ev.event_id);
        if let Ok(mut stmt) = db.conn.prepare(
            "SELECT content FROM doc_chunks
             WHERE cik = ? AND source_id = ?
             ORDER BY chunk_id ASC
             LIMIT 3",
        ) && let Ok(rows) = stmt.query_map([cik, source_id], |r| r.get::<_, String>(0))
        {
            for content in rows.flatten() {
                if !content.trim().is_empty() {
                    parts.push(content.chars().take(1200).collect());
                }
            }
        }
    }

    parts.join("\n\n")
}

fn best_evidence_for_ticker(db: &LakeDb, row: &UniverseRow) -> Vec<SignalEvidence> {
    let Ok(norm_cik) = edgar::normalize_cik(&row.cik) else {
        return Vec::new();
    };
    let mut stmt = match db.conn.prepare(
        "SELECT chunk_id, ticker, doc_type, section, filing_date, title, content, source_url
         FROM doc_chunks
         WHERE cik = ?
         ORDER BY
            CASE section
                WHEN 'item_1' THEN 0
                WHEN 'item_7' THEN 1
                WHEN 'item_8k' THEN 2
                WHEN 'news' THEN 3
                WHEN 'company_profile' THEN 4
                ELSE 5
            END ASC,
            chunk_id ASC
         LIMIT 2",
    ) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let Ok(rows) = stmt.query_map([norm_cik.as_str()], |r| {
        Ok(SignalEvidence {
            chunk_id: Some(r.get::<_, String>(0)?),
            ticker: r.get::<_, String>(1)?,
            doc_type: r.get::<_, String>(2)?,
            section: r.get::<_, String>(3)?,
            filing_date: r.get::<_, Option<String>>(4)?,
            title: r.get::<_, String>(5)?,
            quote: latent::extract_verbatim_snippet(&r.get::<_, String>(6)?, &row.name, 260),
            source_url: r.get::<_, String>(7)?,
            similarity: 1.0,
        })
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

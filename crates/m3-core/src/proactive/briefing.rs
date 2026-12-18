use std::collections::HashSet;

use anyhow::{Context, Result};
use rust_decimal::Decimal;

use crate::alan_client::M3AlanBackend;
use crate::budget;
use crate::i18n::UiLang;
use crate::lake::LakeDb;
use crate::lake_l1::SignalKind;
use crate::model::Bucket;
use crate::store::{self, WorkspacePaths};

use super::storage::ensure_proactive_schema;
use super::triage::is_proactive_triage_eligible;
use super::{
    BriefingPeriod, CircleBriefing, DAILY_LOOKBACK_MS, FilingDeltaItem,
    STRIKE_RADAR_MAX_DISTANCE_PCT, StrikeRadarItem, TriageVerdict, WEEKLY_LOOKBACK_MS,
    WatchdogHitItem, combined_monthly_usage, load_watchlist_bucket_map, period_key_for,
    resolve_ready_alan_model, run_single_alan_turn, truncate_chars,
};

/// Builds the deterministic 3-part Calm Briefing skeleton (0 LLM tokens).
///
/// 1. Strike Radar: Circle `WATCH + IN` companies in Strike Zone or `<= 15%` above Strike.
/// 2. Filing & Red-Flag Delta: recent events & Red-Flag signals within the period window for `WATCH + IN`.
/// 3. Alan L1.5 Watchdog Hits: non-noise `Material` / `FalsificationAlert` triage results in the window.
pub fn build_deterministic_briefing(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    period: BriefingPeriod,
    lang: UiLang,
) -> Result<CircleBriefing> {
    let now_ms = store::now_ms();
    let window_ms = match period {
        BriefingPeriod::Daily => DAILY_LOOKBACK_MS,
        BriefingPeriod::Weekly => WEEKLY_LOOKBACK_MS,
    };
    let window_start_ms = now_ms.saturating_sub(window_ms);
    let period_key = period_key_for(period, now_ms);
    let briefing_id = format!("briefing-{}-{period_key}", period.as_str());

    let bucket_by_ticker = load_watchlist_bucket_map(paths)?;

    // Part 1: Strike Radar (`WATCH + IN`, Strike Zone or <= 15% above Strike).
    let mut strike_radar: Vec<StrikeRadarItem> = Vec::new();
    if paths.watchlist_path().exists() {
        let reports = store::load_or_compute_reports(paths)?;
        let max_dist = Decimal::from(STRIKE_RADAR_MAX_DISTANCE_PCT);
        for rep in reports {
            if !is_proactive_triage_eligible(Some(rep.bucket)) {
                continue;
            }
            let val = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref());
            let Some(val) = val else {
                continue;
            };
            if val.strike_price.is_none() {
                continue;
            }
            let Some(dist) = val.distance_to_strike_pct else {
                continue;
            };
            if dist <= max_dist {
                strike_radar.push(StrikeRadarItem {
                    ticker: rep.ticker,
                    name: rep.name,
                    bucket: rep.bucket,
                    currency: rep.currency,
                    latest_price: rep.price.as_ref().map(|p| p.price),
                    strike_price: val.strike_price,
                    distance_to_strike_pct: Some(dist),
                    status: rep.status,
                    in_strike_zone: rep.bucket == Bucket::Core && dist <= Decimal::ZERO,
                });
            }
        }
    }
    strike_radar.sort_by(|a, b| {
        a.distance_to_strike_pct
            .cmp(&b.distance_to_strike_pct)
            .then_with(|| a.ticker.cmp(&b.ticker))
    });

    // Part 2: Filing & Red-Flag Delta (`WATCH + IN` within lookback window).
    let mut filing_deltas: Vec<FilingDeltaItem> = Vec::new();
    let mut seen_delta_keys: HashSet<String> = HashSet::new();

    for ev in lake.list_events(None, None, false, 200)? {
        if ev.occurred_at_ms < window_start_ms {
            continue;
        }
        let Some(raw_ticker) = ev.ticker.as_deref() else {
            continue;
        };
        let ticker = raw_ticker.trim().to_ascii_uppercase();
        if !is_proactive_triage_eligible(bucket_by_ticker.get(&ticker).copied()) {
            continue;
        }
        let is_red_flag = ev.event_type.to_ascii_lowercase().contains("red_flag");
        let dedup_key = format!("ev:{}", ev.event_id);
        if seen_delta_keys.insert(dedup_key) {
            filing_deltas.push(FilingDeltaItem {
                ticker,
                event_type: ev.event_type,
                title: ev.title,
                summary: ev.summary,
                filing_date: ev.filing_date,
                url: ev.url,
                occurred_at_ms: ev.occurred_at_ms,
                is_red_flag,
            });
        }
    }

    for sig in lake.list_inbox_signals(None, Some(SignalKind::RedFlag), 100)? {
        if sig.updated_at_ms < window_start_ms {
            continue;
        }
        let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
        if !is_proactive_triage_eligible(bucket_by_ticker.get(&ticker).copied()) {
            continue;
        }
        let dedup_key = format!("rf:{}", sig.signal_id);
        if seen_delta_keys.insert(dedup_key) {
            let url = sig
                .evidence
                .first()
                .map(|ev| ev.source_url.clone())
                .unwrap_or_default();
            let filing_date = sig.evidence.first().and_then(|ev| ev.filing_date.clone());
            filing_deltas.push(FilingDeltaItem {
                ticker,
                event_type: "red_flag".to_owned(),
                title: sig.title,
                summary: sig.summary,
                filing_date,
                url,
                occurred_at_ms: sig.updated_at_ms,
                is_red_flag: true,
            });
        }
    }
    filing_deltas.sort_by(|a, b| {
        b.is_red_flag
            .cmp(&a.is_red_flag)
            .then_with(|| b.occurred_at_ms.cmp(&a.occurred_at_ms))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });

    // A pending check stays open until its verdict changes, regardless of age or display limits.
    let mut pending_verification_count = 0;
    let mut watchdog_hits = Vec::new();
    for rec in lake.list_signal_triages(None, None, usize::MAX)? {
        let ticker = rec.ticker.trim().to_ascii_uppercase();
        if !is_proactive_triage_eligible(bucket_by_ticker.get(&ticker).copied()) {
            continue;
        }
        match rec.verdict {
            TriageVerdict::NeedsVerification => pending_verification_count += 1,
            TriageVerdict::Material | TriageVerdict::FalsificationAlert
                if rec.created_at_ms >= window_start_ms && watchdog_hits.len() < 200 =>
            {
                watchdog_hits.push(WatchdogHitItem {
                    signal_id: rec.signal_id,
                    ticker,
                    verdict: rec.verdict,
                    inference: rec.inference,
                    headline: rec.headline,
                    rationale: rec.rationale,
                    fallback_no_metrics_warning: rec.fallback_no_metrics_warning,
                    quotes: rec.quotes,
                    created_at_ms: rec.created_at_ms,
                });
            }
            _ => {}
        }
    }
    watchdog_hits.sort_by(|a, b| {
        b.verdict
            .priority()
            .cmp(&a.verdict.priority())
            .then_with(|| b.created_at_ms.cmp(&a.created_at_ms))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });

    let (radar, deltas, hits) = (strike_radar.len(), filing_deltas.len(), watchdog_hits.len());
    let is_quiet = pending_verification_count == 0 && radar == 0 && deltas == 0 && hits == 0;
    let headline = if is_quiet {
        lang.t("无球可挥 · 耐心等待", "No Fat Pitches · Stay Patient")
            .to_owned()
    } else {
        let title = match period {
            BriefingPeriod::Daily => lang.t("能力圈每日简报", "Circle Daily Briefing"),
            BriefingPeriod::Weekly => lang.t("能力圈每周简报", "Circle Weekly Briefing"),
        };
        let pending = match pending_verification_count {
            0 => String::new(),
            n => format!(" · {} ({n})", lang.t("待核查", "Pending verification")),
        };
        match lang {
            UiLang::Zh => format!(
                "{title}{pending} · 击球雷达 {radar} · 公告与预警异动 {deltas} · Watchdog 命中 {hits}"
            ),
            UiLang::En => format!(
                "{title}{pending} · {radar} Strike Radar · {deltas} Filing Deltas · {hits} Watchdog Hits"
            ),
        }
    };

    Ok(CircleBriefing {
        briefing_id,
        period,
        period_key,
        generated_at_ms: now_ms,
        lang,
        is_quiet,
        pending_verification_count,
        headline,
        executive_summary: None,
        summary_tokens_used: 0,
        summary_cost_usd: Decimal::ZERO,
        strike_radar,
        filing_deltas,
        watchdog_hits,
    })
}

/// Synchronous wrapper for [`generate_and_save_briefing`] for CLI and blocking callers.
pub fn generate_and_save_briefing_blocking(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    period: BriefingPeriod,
    lang: UiLang,
    allow_llm_summary: bool,
) -> Result<CircleBriefing> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build tokio runtime for circle briefing")?;
    rt.block_on(generate_and_save_briefing(
        paths,
        lake,
        period,
        lang,
        allow_llm_summary,
    ))
}

/// Generates a deterministic 3-part briefing, optionally adds at most 1 lightweight Alan
/// Munger-style executive summary for complete, non-quiet checks, and persists the result to `circle_briefings`.
pub async fn generate_and_save_briefing(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    period: BriefingPeriod,
    lang: UiLang,
    allow_llm_summary: bool,
) -> Result<CircleBriefing> {
    generate_and_save_briefing_with_backend(paths, lake, period, lang, allow_llm_summary, None)
        .await
}

/// Testable briefing generator accepting an explicit [`M3AlanBackend`].
pub async fn generate_and_save_briefing_with_backend(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    period: BriefingPeriod,
    lang: UiLang,
    allow_llm_summary: bool,
    backend_override: Option<M3AlanBackend>,
) -> Result<CircleBriefing> {
    ensure_proactive_schema(&lake.conn)?;
    let mut briefing = build_deterministic_briefing(paths, lake, period, lang)?;

    if allow_llm_summary && !briefing.is_quiet && briefing.pending_verification_count == 0 {
        let backend_opt = match backend_override {
            Some(b) => Some(b),
            None => resolve_ready_alan_model()?.map(|_| M3AlanBackend::Live),
        };

        if let Some(backend) = backend_opt {
            let now_ms = briefing.generated_at_ms;
            let budget_cfg = budget::load_budget_config(paths)?;
            let (monthly_tokens, monthly_usd) = combined_monthly_usage(lake, now_ms)?;
            let summaries_today = lake.count_briefing_summaries_today(now_ms)?;
            let gate = budget::evaluate_briefing_summary_gate(
                &budget_cfg,
                monthly_tokens,
                monthly_usd,
                summaries_today,
            );

            if gate.allowed {
                let sys_prompt = match lang {
                    UiLang::Zh => {
                        "你是 Project-M3 的 Alan（查理·芒格派研究幕僚）。严禁调用工具，严禁自行编造或改写任何数字；请用不超过 160 字给出冷静、克制的执行摘要。"
                    }
                    UiLang::En => {
                        "You are Alan, Project-M3's Charlie Munger-style research aide. Never call tools and never invent or alter numbers; write a calm, concise executive summary under 140 words."
                    }
                };
                let user_prompt = compose_briefing_summary_prompt(&briefing, lang);
                let turn_res = run_single_alan_turn(paths, &backend, sys_prompt, user_prompt).await;
                if let Ok((raw_summary, in_tok, out_tok)) = turn_res {
                    let trimmed = raw_summary.trim();
                    if !trimmed.is_empty() {
                        briefing.executive_summary = Some(trimmed.to_owned());
                        briefing.summary_tokens_used = in_tok.saturating_add(out_tok);
                        briefing.summary_cost_usd =
                            budget::estimate_cost_usd(&budget_cfg, in_tok, out_tok);
                    }
                }
            }
        }
    }

    lake.upsert_circle_briefing(&briefing)?;
    Ok(briefing)
}

fn compose_briefing_summary_prompt(briefing: &CircleBriefing, lang: UiLang) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "Period: {} ({})",
        briefing.period.as_str(),
        briefing.period_key
    ));
    if !briefing.strike_radar.is_empty() {
        lines.push("Strike Radar:".to_owned());
        for item in briefing.strike_radar.iter().take(10) {
            let price = item
                .latest_price
                .map(|p| format!("{} {}", item.currency, p.round_dp(2).normalize()))
                .unwrap_or_else(|| "—".to_owned());
            let strike = item
                .strike_price
                .map(|s| format!("{} {}", item.currency, s.round_dp(2).normalize()))
                .unwrap_or_else(|| "—".to_owned());
            let dist = item
                .distance_to_strike_pct
                .map(|d| format!("{:.2}%", d))
                .unwrap_or_else(|| "—".to_owned());
            lines.push(format!(
                "- {} [{}]: price={price}, strike={strike}, distance={dist}, in_zone={}",
                item.ticker,
                item.bucket.code(),
                item.in_strike_zone
            ));
        }
    }
    if !briefing.filing_deltas.is_empty() {
        lines.push("Filing & Red-Flag Delta:".to_owned());
        for item in briefing.filing_deltas.iter().take(10) {
            lines.push(format!(
                "- {} [{}]: {} — {}",
                item.ticker,
                item.event_type,
                item.title,
                truncate_chars(&item.summary, 140)
            ));
        }
    }
    if !briefing.watchdog_hits.is_empty() {
        lines.push("Alan L1.5 Watchdog Hits (unverified inferences):".to_owned());
        for hit in briefing.watchdog_hits.iter().take(10) {
            lines.push(format!(
                "- {} [{}]: {} — {}",
                hit.ticker,
                hit.verdict.as_str(),
                hit.headline,
                truncate_chars(&hit.rationale, 160)
            ));
        }
    }

    let instruction = match lang {
        UiLang::Zh => {
            "请基于以上确定性简报骨架，输出一段查理·芒格风格的冷静执行摘要（先关注证伪风险，再看击球价边界，不要给出买卖指令）。"
        }
        UiLang::En => {
            "Based strictly on the deterministic briefing facts above, write a calm Charlie Munger-style executive summary highlighting falsification risks first, then strike-price discipline, with no buy/sell advice."
        }
    };

    format!("{instruction}\n\n{}", lines.join("\n"))
}

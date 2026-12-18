use std::collections::HashSet;

use anyhow::{Context, Result};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;

use crate::alan_client::M3AlanBackend;
use crate::alan_companion::{InferenceStatus, SourceText, TextStatus, model_object};
use crate::budget;
use crate::lake::LakeDb;
use crate::lake_l1::{SignalEvidence, SignalInboxRow, SignalKind};
use crate::model::{Bucket, Dossier, MungerReport};
use crate::store::{self, WorkspacePaths};

use super::storage::ensure_proactive_schema;
use super::{
    SignalTriageRecord, TriageQuote, TriageRunSummary, TriageVerdict, combined_monthly_usage,
    load_watchlist_bucket_map, resolve_ready_alan_model, run_single_alan_turn, truncate_chars,
};

/// Q2 invariant: L1.5 proactive Watchdog ONLY watches `Bucket::Watch` and `Bucket::Core` (`WATCH + IN`).
/// `OUT`, `TOO HARD`, and non-Circle Discovery companies stay at 0 LLM tokens.
pub fn is_proactive_triage_eligible(bucket: Option<Bucket>) -> bool {
    matches!(bucket, Some(Bucket::Watch | Bucket::Core))
}

// Signals can include another issuer's disclosures and generated warning/event summaries.
fn approved_evidence(signal: &SignalInboxRow) -> impl Iterator<Item = &SignalEvidence> {
    signal.evidence.iter().take(5).filter(|ev| {
        ev.ticker.eq_ignore_ascii_case(signal.primary_ticker.trim())
            && ev
                .chunk_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty())
            && ev
                .filing_date
                .as_deref()
                .is_some_and(|d| d.parse::<NaiveDate>().is_ok())
            && !ev.section.trim().is_empty()
            && !ev.quote.trim().is_empty()
    })
}

/// Composes the L1.5 Circle Filing Watchdog triage prompt for a single signal.
///
/// Returns `(prompt, fallback_no_metrics_warning)` per Q3: when
/// `Dossier.human_judgment.falsification_metrics` is empty, falls back to `Dossier.premortem` +
/// deterministic report warnings and sets `fallback_no_metrics_warning = true`.
pub fn compose_l15_triage_prompt(
    signal: &SignalInboxRow,
    dossier: Option<&Dossier>,
    report: Option<&MungerReport>,
) -> (String, bool) {
    let ticker = signal.primary_ticker.trim().to_ascii_uppercase();
    let human_metrics: Vec<String> = dossier
        .map(|d| {
            d.human_judgment()
                .falsification_metrics
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let fallback_no_metrics_warning = human_metrics.is_empty();

    let metrics_block = if !fallback_no_metrics_warning {
        let lines: Vec<String> = human_metrics
            .iter()
            .enumerate()
            .map(|(i, m)| format!("  {}. {}", i + 1, m))
            .collect();
        format!(
            "人类设定的核心证伪指标 (falsification_metrics):\n{}",
            lines.join("\n")
        )
    } else {
        let premortem_lines: Vec<String> = dossier
            .map(|d| {
                d.premortem
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .enumerate()
                    .map(|(i, item)| format!("  - [Premortem {}] {}", i + 1, item))
                    .collect()
            })
            .unwrap_or_default();
        let warning_lines: Vec<String> = report
            .map(|r| {
                r.warnings
                    .iter()
                    .map(|w| {
                        format!(
                            "  - [{:?}:{}] {} — {}",
                            w.severity, w.code, w.title, w.detail
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut parts = vec![
            "注意：该标的尚未设定人类 `falsification_metrics`，已回退至 `premortem` 与确定性财报预警作为初筛锚点，请在 `suggested_metrics` 中建议 1–3 条可量化检验的证伪指标。".to_owned(),
        ];
        if premortem_lines.is_empty() {
            parts.push("Pre-mortem 摘要: （暂无）".to_owned());
        } else {
            parts.push(format!("Pre-mortem 摘要:\n{}", premortem_lines.join("\n")));
        }
        if !warning_lines.is_empty() {
            parts.push(format!("确定性财务预警:\n{}", warning_lines.join("\n")));
        }
        parts.join("\n")
    };

    let report_summary = if let Some(rep) = report {
        let val = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref());
        let price = rep
            .price
            .as_ref()
            .map(|p| format!("{} {}", rep.currency, p.price.round_dp(2).normalize()))
            .unwrap_or_else(|| "—".to_owned());
        let strike = val
            .and_then(|v| v.strike_price)
            .map(|s| format!("{} {}", rep.currency, s.round_dp(2).normalize()))
            .unwrap_or_else(|| "—".to_owned());
        let dist = val
            .and_then(|v| v.distance_to_strike_pct)
            .map(|d| format!("{:.2}%", d))
            .unwrap_or_else(|| "—".to_owned());
        let roic = rep
            .roic_5y_avg_pct
            .map(|v| format!("{:.2}%", v))
            .unwrap_or_else(|| "—".to_owned());
        format!(
            "确定性底表快照: 篮子={} | 现价={price} | 击球价={strike} | 距击球={dist} | 5Y ROIC={roic} | 预警数={}",
            rep.bucket.code(),
            rep.warnings.len()
        )
    } else {
        "确定性底表快照: （暂无计算报告）".to_owned()
    };

    let evidence_block = approved_evidence(signal)
        .map(|ev| {
            serde_json::json!({"ticker": ev.ticker, "section": ev.section,
            "filing_date": ev.filing_date, "source_url": ev.source_url, "quote": ev.quote})
        })
        .collect::<Vec<_>>();

    let prompt = format!(
        "你是 Project-M3 的 Alan L1.5 能力圈公告守望者 (Watchdog)。\n\
         严禁调用任何外部或湖仓工具；严禁心算或篡改财务数字；严禁给出买卖建议或删除任何信号。\n\
         请严格根据以下信号、原文切片与证伪锚点，判断该事件是否对 {ticker} 构成噪音 (`noise`)、实质基本面变化 (`material`) 或触发核心逻辑证伪警报 (`falsification_alert`)。\n\n\
         [待初筛信号]\n\
         - signal_id: {}\n\
         - kind: {}\n\
         - ticker: {ticker}\n\
         - title: {}\n\
         - summary: {}\n\n\
         {report_summary}\n\n\
         {metrics_block}\n\n\
         可引用的原文切片：{}\n\n\
         仅引用上述切片，逐字复制出处与连续原文；转述标记 paraphrase=true，无引用请返回空数组。\n\
         请仅输出一个合法 JSON 对象（不要加多余解释），字段格式如下：\n\
         {{\n\
           \"verdict\": \"noise | material | falsification_alert\",\n\
           \"headline\": \"一句话客观结论\",\n\
           \"rationale\": \"结合原文引文与证伪锚点的简明理由\",\n\
           \"matched_metrics\": [\"命中的证伪指标或预警条目\"],\n\
           \"suggested_metrics\": [\"建议补充到档案的可检验证伪指标\"],\n\
           \"quotes\": [{{\"ticker\": \"{ticker}\", \"paraphrase\": false, \"section\": \"...\", \"filing_date\": \"...\", \"quote\": \"原文逐字摘录\", \"source_url\": \"...\"}}]\n\
         }}",
        signal.signal_id,
        signal.kind.as_str(),
        signal.title,
        signal.summary,
        serde_json::Value::Array(evidence_block),
    );

    (prompt, fallback_no_metrics_warning)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawTriageJson<'a> {
    verdict: Option<TriageVerdict>,
    headline: String,
    rationale: String,
    matched_metrics: Vec<String>,
    suggested_metrics: Vec<String>,
    #[serde(borrow)]
    quotes: Vec<&'a serde_json::value::RawValue>,
}

// The model can declare a paraphrase, never its own verification status.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawQuote {
    ticker: String,
    section: String,
    filing_date: Option<String>,
    quote: String,
    source_url: String,
    paraphrase: bool,
}

impl RawQuote {
    fn check(self, signal: &SignalInboxRow) -> TriageQuote {
        let status = approved_evidence(signal)
            .filter(|ev| ev.section == self.section && ev.source_url == self.source_url)
            .map(|ev| {
                SourceText {
                    ticker: &ev.ticker,
                    period: ev.filing_date.as_deref().unwrap_or_default(),
                    text: &ev.quote,
                }
                .check(
                    &self.ticker,
                    self.filing_date.as_deref().unwrap_or_default(),
                    &self.quote,
                    self.paraphrase,
                )
            })
            .find(|status| *status != TextStatus::NeedsVerification)
            .unwrap_or_default();
        TriageQuote {
            ticker: self.ticker,
            status,
            section: self.section,
            filing_date: self.filing_date,
            quote: self.quote,
            source_url: self.source_url,
        }
    }
}

/// Parses Alan's L1.5 triage response into a [`SignalTriageRecord`], never panicking on malformed output.
pub fn parse_l15_triage_response(
    raw: &str,
    signal: &SignalInboxRow,
    fallback_no_metrics_warning: bool,
    model_used: &str,
    tokens_used: u64,
    cost_usd: Decimal,
    created_at_ms: u64,
) -> SignalTriageRecord {
    let ticker = signal.primary_ticker.trim().to_ascii_uppercase();
    let raw = raw.trim();
    let json = raw
        .strip_prefix("```json")
        .or_else(|| raw.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(raw);
    let (parsed, quotes) = model_object::<RawTriageJson>(json)
        .and_then(|parsed| {
            let quotes = parsed
                .quotes
                .iter()
                .map(|q| model_object::<RawQuote>(q.get()))
                .collect::<Option<Vec<_>>>()?;
            Some((parsed, quotes))
        })
        .unwrap_or_default();
    let summary = |text: &str, fallback: &str| match text.trim() {
        "" => fallback.to_owned(),
        text => text.to_owned(),
    };
    SignalTriageRecord {
        signal_id: signal.signal_id.clone(),
        ticker,
        verdict: parsed.verdict.unwrap_or(TriageVerdict::NeedsVerification),
        inference: InferenceStatus::UnverifiedInference,
        headline: summary(&parsed.headline, &signal.title),
        rationale: summary(&parsed.rationale, &signal.summary),
        matched_metrics: clean_string_list(parsed.matched_metrics),
        suggested_metrics: clean_string_list(parsed.suggested_metrics),
        quotes: quotes.into_iter().map(|q| q.check(signal)).collect(),
        fallback_no_metrics_warning,
        model_used: model_used.to_owned(),
        tokens_used,
        cost_usd: cost_usd.normalize(),
        created_at_ms,
    }
}

fn clean_string_list(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// Synchronous wrapper for [`run_l15_circle_triage`] for CLI and blocking callers.
pub fn run_l15_circle_triage_blocking(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    limit: usize,
    dry_run: bool,
) -> Result<TriageRunSummary> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build tokio runtime for L1.5 circle triage")?;
    rt.block_on(run_l15_circle_triage(paths, lake, limit, dry_run))
}

/// Runs L1.5 Circle Filing Watchdog triage across eligible `WATCH + IN` signals.
///
/// Enforces Q2 (`WATCH + IN` only), Q3 (non-destructive on `signal_inbox` and never auto-triggers
/// Deep Research), and Q9 (daily triage quota + monthly USD/token hard ceilings + clean 0-token
/// degradation when Alan is unconfigured).
pub async fn run_l15_circle_triage(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    limit: usize,
    dry_run: bool,
) -> Result<TriageRunSummary> {
    run_l15_circle_triage_with_backend(paths, lake, limit, dry_run, None).await
}

/// Testable L1.5 Circle Filing Watchdog entrypoint accepting an explicit [`M3AlanBackend`].
pub async fn run_l15_circle_triage_with_backend(
    paths: &WorkspacePaths,
    lake: &LakeDb,
    limit: usize,
    dry_run: bool,
    backend_override: Option<(M3AlanBackend, String)>,
) -> Result<TriageRunSummary> {
    ensure_proactive_schema(&lake.conn)?;

    let mut summary = TriageRunSummary {
        evaluated: 0,
        skipped_outside_circle: 0,
        skipped_already_triaged: 0,
        skipped_budget_or_quota: 0,
        skipped_no_connection: 0,
        dry_run,
        needs_verification_count: 0,
        noise_count: 0,
        material_count: 0,
        falsification_alert_count: 0,
        tokens_used: 0,
        cost_usd: Decimal::ZERO,
        budget_reason: None,
        records: Vec::new(),
    };

    if limit == 0 {
        return Ok(summary);
    }

    let bucket_by_ticker = load_watchlist_bucket_map(paths)?;
    if bucket_by_ticker.is_empty() {
        return Ok(summary);
    }

    let signals = lake.list_inbox_signals(None, None, 500)?;
    let mut pending_signals: Vec<SignalInboxRow> = Vec::new();

    for sig in signals {
        let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
        let bucket = bucket_by_ticker.get(&ticker).copied();
        if !is_proactive_triage_eligible(bucket) {
            summary.skipped_outside_circle += 1;
            continue;
        }
        if lake.get_signal_triage(&sig.signal_id)?.is_some() {
            summary.skipped_already_triaged += 1;
            continue;
        }
        pending_signals.push(sig);
    }

    if pending_signals.is_empty() {
        return Ok(summary);
    }

    let budget_cfg = budget::load_budget_config(paths)?;

    if dry_run {
        for sig in pending_signals.into_iter().take(limit) {
            let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
            let dossier = store::load_dossier(paths, &ticker).ok().flatten();
            let report = store::load_or_recompute_ticker(paths, &ticker).ok();
            let (prompt, fallback_warning) =
                compose_l15_triage_prompt(&sig, dossier.as_ref(), report.as_ref());
            let record = SignalTriageRecord {
                signal_id: sig.signal_id,
                ticker,
                verdict: if sig.kind == SignalKind::RedFlag {
                    TriageVerdict::Material
                } else {
                    TriageVerdict::Noise
                },
                headline: format!("[dry-run] {}", sig.title),
                rationale: truncate_chars(&prompt, 240),
                matched_metrics: Vec::new(),
                suggested_metrics: Vec::new(),
                inference: InferenceStatus::UnverifiedInference,
                quotes: Vec::new(),
                fallback_no_metrics_warning: fallback_warning,
                model_used: "dry_run".to_owned(),
                tokens_used: 0,
                cost_usd: Decimal::ZERO,
                created_at_ms: store::now_ms(),
            };
            tally_record(&mut summary, &record);
        }
        return Ok(summary);
    }

    let (backend, model_used) = match backend_override {
        Some(pair) => pair,
        None => match resolve_ready_alan_model()? {
            Some(model_name) => (M3AlanBackend::Live, model_name),
            None => {
                summary.skipped_no_connection = pending_signals.len().min(limit);
                return Ok(summary);
            }
        },
    };

    for (idx, sig) in pending_signals.iter().enumerate() {
        if summary.evaluated >= limit {
            break;
        }

        let now_ms = store::now_ms();
        let (monthly_tokens, monthly_usd) = combined_monthly_usage(lake, now_ms)?;
        let triages_today = lake.count_triages_today(now_ms)?;
        let gate = budget::evaluate_proactive_triage_gate(
            &budget_cfg,
            monthly_tokens,
            monthly_usd,
            triages_today,
        );
        if !gate.allowed {
            let remaining = pending_signals
                .len()
                .saturating_sub(idx)
                .min(limit - summary.evaluated);
            summary.skipped_budget_or_quota += remaining;
            summary.budget_reason = gate.reason;
            break;
        }

        let ticker = sig.primary_ticker.trim().to_ascii_uppercase();
        let dossier = store::load_dossier(paths, &ticker).ok().flatten();
        let report = store::load_or_recompute_ticker(paths, &ticker).ok();
        let (prompt, fallback_warning) =
            compose_l15_triage_prompt(sig, dossier.as_ref(), report.as_ref());

        let sys_prompt = "你是 Project-M3 的 Alan L1.5 能力圈公告守望者。\
                          严禁调用任何工具，严禁心算或篡改财务数字，仅输出一段严格合法的 JSON 对象。";
        let (raw_text, in_tokens, out_tokens) =
            run_single_alan_turn(paths, &backend, sys_prompt, prompt).await?;
        let total_tokens = in_tokens.saturating_add(out_tokens);
        let cost_usd = budget::estimate_cost_usd(&budget_cfg, in_tokens, out_tokens);
        let record = parse_l15_triage_response(
            &raw_text,
            sig,
            fallback_warning,
            &model_used,
            total_tokens,
            cost_usd,
            store::now_ms(),
        );
        lake.upsert_signal_triage(&record)?;
        tally_record(&mut summary, &record);
    }

    Ok(summary)
}

fn tally_record(summary: &mut TriageRunSummary, record: &SignalTriageRecord) {
    summary.evaluated += 1;
    summary.tokens_used = summary.tokens_used.saturating_add(record.tokens_used);
    summary.cost_usd = (summary.cost_usd + record.cost_usd).normalize();
    match record.verdict {
        TriageVerdict::NeedsVerification => summary.needs_verification_count += 1,
        TriageVerdict::Noise => summary.noise_count += 1,
        TriageVerdict::Material => summary.material_count += 1,
        TriageVerdict::FalsificationAlert => summary.falsification_alert_count += 1,
    }
    summary.records.push(record.clone());
}

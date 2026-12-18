use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result};
use duckdb::params;

use crate::lake::{LakeDb, UniverseRow};
use crate::lake_l1::{SignalEvidence, SimilarSearchFilter};
use crate::latent::extract_verbatim_snippet;
use crate::model::MungerReport;
use crate::store;

use super::{
    DeepResearchPerspective, DeterministicLakeFacts, HUMAN_NOTES_HEADER, MemoRenderContext,
    PerspectiveOutcome,
};

pub(super) fn gather_deterministic_lake_facts(
    db: &LakeDb,
    ticker: &str,
    report: Option<&MungerReport>,
) -> DeterministicLakeFacts {
    let peers = db.query_peers(ticker, 5).ok();
    let universe_row = peers
        .as_ref()
        .map(|p| p.target.clone())
        .or_else(|| load_universe_row_fallback(db, ticker));

    let mut citations = Vec::new();
    let mut seen_keys = HashSet::new();

    // 1. Target company's own top SEC filing chunks (if L1 doc_chunks is populated).
    for ev in load_ticker_doc_chunk_citations(db, ticker, 5) {
        let key = format!(
            "{}:{}:{}",
            ev.chunk_id.as_deref().unwrap_or(""),
            ev.ticker,
            ev.source_url
        );
        if seen_keys.insert(key) {
            citations.push(ev);
        }
    }

    // 2. Cross-company lookalike citations via `LakeDb::search_similar`.
    let similar_filter = SimilarSearchFilter {
        exclude_financials: false,
        limit: 5,
        ..Default::default()
    };
    let as_ticker = universe_row.is_some();
    let query_needle = if as_ticker {
        ticker.to_owned()
    } else if let Some(rep) = report {
        format!("{} {} {}", rep.ticker, rep.name, rep.circle)
    } else {
        ticker.to_owned()
    };

    if let Ok(hits) = db.search_similar(&query_needle, as_ticker, &similar_filter) {
        for hit in hits {
            for ev in hit.evidence {
                let key = format!(
                    "{}:{}:{}",
                    ev.chunk_id.as_deref().unwrap_or(""),
                    ev.ticker,
                    ev.source_url
                );
                if seen_keys.insert(key) {
                    citations.push(ev);
                    if citations.len() >= 10 {
                        break;
                    }
                }
            }
            if citations.len() >= 10 {
                break;
            }
        }
    }

    DeterministicLakeFacts {
        universe_row,
        peers,
        citations,
    }
}

fn load_universe_row_fallback(db: &LakeDb, ticker: &str) -> Option<UniverseRow> {
    let filter = crate::lake::UniverseFilter {
        query: Some(ticker.to_owned()),
        exclude_financials: false,
        limit: 20,
        ..Default::default()
    };
    db.screen_universe(&filter).ok().and_then(|rows| {
        rows.into_iter()
            .find(|r| r.ticker.eq_ignore_ascii_case(ticker))
    })
}

fn load_ticker_doc_chunk_citations(db: &LakeDb, ticker: &str, limit: usize) -> Vec<SignalEvidence> {
    let table_ok = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'doc_chunks'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        > 0;
    if !table_ok || limit == 0 {
        return Vec::new();
    }

    let sql_limit = i64::try_from(limit).unwrap_or(5);
    let Ok(mut stmt) = db.conn.prepare(
        "SELECT chunk_id, ticker, doc_type, section, filing_date, title, content, source_url
         FROM doc_chunks
         WHERE UPPER(ticker) = UPPER(?)
         ORDER BY
            CASE section
                WHEN 'item_1' THEN 0
                WHEN 'item_1a' THEN 1
                WHEN 'item_7' THEN 2
                WHEN 'item_8k' THEN 3
                ELSE 4
            END ASC,
            COALESCE(filing_date, '') DESC,
            chunk_id ASC
         LIMIT ?",
    ) else {
        return Vec::new();
    };

    let Ok(rows) = stmt.query_map(params![ticker, sql_limit], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
        ))
    }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in rows.flatten() {
        let (chunk_id, sym, doc_type, section, filing_date, title, content, source_url) = item;
        let quote = extract_verbatim_snippet(&content, &sym, 280);
        out.push(SignalEvidence {
            chunk_id: Some(chunk_id),
            ticker: sym,
            doc_type,
            section,
            filing_date,
            title,
            quote,
            source_url,
            similarity: 1.0,
        });
    }
    out
}

pub(super) fn render_living_memo(
    ctx: &MemoRenderContext<'_>,
    report: Option<&MungerReport>,
    facts: &DeterministicLakeFacts,
    outcomes: &[PerspectiveOutcome],
    session_errors: &[String],
    existing_memo: Option<&str>,
) -> String {
    let company_name = report
        .map(|r| r.name.as_str())
        .or_else(|| facts.universe_row.as_ref().map(|u| u.name.as_str()))
        .unwrap_or(ctx.ticker);

    let mut md = String::new();
    md.push_str(&format!(
        "# {} · {} — Living Research Memo\n\n",
        ctx.ticker, company_name
    ));
    md.push_str(&format!("- **Run ID**: `{}`\n", ctx.run_id));
    md.push_str(&format!(
        "- **Updated Date**: {}\n",
        store::civil_today_iso()
    ));
    md.push_str(&format!(
        "- **Updated At (ms)**: `{}`\n",
        ctx.finished_at_ms
    ));
    md.push_str(&format!("- **Trigger**: `{}`\n", ctx.trigger));
    md.push_str(&format!("- **Model**: `{}`\n", ctx.model));
    md.push_str(&format!(
        "- **Usage**: `{}` in / `{}` out tokens · `${}` USD\n",
        ctx.input_tokens,
        ctx.output_tokens,
        ctx.cost_usd.round_dp(4).normalize()
    ));
    if let Some(focus) = ctx.focus {
        md.push_str(&format!("- **Research Focus**: {focus}\n"));
    }
    md.push('\n');

    // Deterministic facts block — strictly sourced from `recompute_ticker` / `LakeDb`.
    md.push_str("## Deterministic Financial Snapshot\n\n");
    md.push_str(
        "> 以下财务与分位数指标全部直接来自 `store::recompute_ticker` 与 `LakeDb`，严禁由 LLM 改写或推算。\n\n",
    );

    if let Some(rep) = report {
        let val = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref());
        let price_str = rep
            .price
            .as_ref()
            .map(|p| format!("{} {}", rep.currency, p.price.round_dp(2).normalize()))
            .unwrap_or_else(|| "—".to_owned());
        let strike_str = val
            .and_then(|v| v.strike_price)
            .map(|s| format!("{} {}", rep.currency, s.round_dp(2).normalize()))
            .unwrap_or_else(|| "—".to_owned());
        let dist_str = val
            .and_then(|v| v.distance_to_strike_pct)
            .map(|d| format!("{:.2}%", d))
            .unwrap_or_else(|| "—".to_owned());
        let yield_str = val
            .and_then(|v| v.strict_fcf_yield_mcap_pct)
            .map(|y| format!("{:.2}%", y))
            .unwrap_or_else(|| "—".to_owned());
        let oe_str = val
            .and_then(|v| v.strict_owner_earnings)
            .map(|oe| format!("{} {}", rep.currency, oe.normalize()))
            .unwrap_or_else(|| "—".to_owned());
        let roic_str = rep
            .roic_5y_avg_pct
            .map(|v| format!("{:.2}%", v))
            .unwrap_or_else(|| "—".to_owned());
        let gm_str = rep
            .gross_margin_5y_avg_pct
            .map(|v| format!("{:.2}%", v))
            .unwrap_or_else(|| "—".to_owned());
        let share_5y_str = rep
            .share_change_5y_pct
            .map(|v| format!("{:.2}%", v))
            .unwrap_or_else(|| "—".to_owned());
        let nd_oe_str = rep
            .net_debt_to_owner_earnings
            .map(|v| format!("{:.2}x", v))
            .unwrap_or_else(|| "—".to_owned());

        md.push_str("| 指标 | 确定性数值 | 来源 |\n");
        md.push_str("| --- | --- | --- |\n");
        md.push_str(&format!(
            "| 篮子 / 击球状态 | `{}` / {} | `watchlist.json` + `calculator.rs` |\n",
            rep.bucket.code(),
            rep.status.label()
        ));
        md.push_str(&format!("| 最新价格 | {price_str} | `raw/prices` |\n"));
        md.push_str(&format!(
            "| 击球价 / 距击球 | {strike_str} / {dist_str} | `calculator.rs` |\n"
        ));
        md.push_str(&format!(
            "| 严格股东盈余 (OE) | {oe_str} | `calculator.rs` |\n"
        ));
        md.push_str(&format!(
            "| 严格 FCF 收益率 | {yield_str} | `calculator.rs` |\n"
        ));
        md.push_str(&format!(
            "| 5Y ROIC 均值 | {roic_str} | `calculator.rs` |\n"
        ));
        md.push_str(&format!("| 5Y 毛利率均值 | {gm_str} | `calculator.rs` |\n"));
        md.push_str(&format!(
            "| 5Y 股本变化 | {share_5y_str} | `calculator.rs` |\n"
        ));
        md.push_str(&format!(
            "| 净负债 / 股东盈余 | {nd_oe_str} | `calculator.rs` |\n"
        ));
        md.push_str(&format!(
            "| 最近财报期 / 预警 | {} / {} 项 | `raw/sec` |\n\n",
            rep.latest_filing_end.as_deref().unwrap_or("—"),
            rep.warnings.len()
        ));

        if !rep.warnings.is_empty() {
            md.push_str("**财报预警 (Deterministic Warnings)**:\n");
            for w in rep.warnings.iter().take(6) {
                md.push_str(&format!("- `{}` — {}: {}\n", w.code, w.title, w.detail));
            }
            md.push('\n');
        }
    } else if let Some(u) = facts.universe_row.as_ref() {
        let price_str = u
            .latest_price
            .map(|p| format!("${}", p.round_dp(2).normalize()))
            .unwrap_or_else(|| "—".to_owned());
        let roic_str = u
            .roic_5y_avg_pct
            .map(|v| format!("{:.2}%", v))
            .unwrap_or_else(|| "—".to_owned());
        let gm_str = u
            .gross_margin_5y_avg_pct
            .map(|v| format!("{:.2}%", v))
            .unwrap_or_else(|| "—".to_owned());
        let yield_str = u
            .strict_fcf_yield_pct
            .map(|v| format!("{:.2}%", v))
            .unwrap_or_else(|| "—".to_owned());

        md.push_str("| 指标 | 确定性数值 | 来源 |\n");
        md.push_str("| --- | --- | --- |\n");
        md.push_str(&format!(
            "| CIK / 交易所 | `{}` / {} | `m3.duckdb` |\n",
            u.cik, u.exchange
        ));
        md.push_str(&format!(
            "| SIC 行业 | {} ({}) | `m3.duckdb` |\n",
            u.sic.map_or_else(|| "—".to_owned(), |s| s.to_string()),
            u.sic_description.as_deref().unwrap_or("—")
        ));
        md.push_str(&format!(
            "| 最新价格 | {price_str} | `universe_snapshot` |\n"
        ));
        md.push_str(&format!(
            "| 5Y ROIC 均值 | {roic_str} | `universe_snapshot` |\n"
        ));
        md.push_str(&format!(
            "| 5Y 毛利率均值 | {gm_str} | `universe_snapshot` |\n"
        ));
        md.push_str(&format!(
            "| 严格 FCF 收益率 | {yield_str} | `universe_snapshot` |\n"
        ));
        md.push_str(&format!(
            "| 预警数量 | {} 项 | `universe_snapshot` |\n\n",
            u.warnings_count
        ));
    } else {
        md.push_str("_暂未找到该标的的本地计算报告或 Lakehouse 财报快照。_\n\n");
    }

    if let Some(peers) = facts.peers.as_ref() {
        let roic_p = peers
            .roic_percentile
            .map(|v| format!("P{:.0}", v))
            .unwrap_or_else(|| "—".to_owned());
        let gm_p = peers
            .gross_margin_percentile
            .map(|v| format!("P{:.0}", v))
            .unwrap_or_else(|| "—".to_owned());
        let fcf_p = peers
            .strict_fcf_yield_percentile
            .map(|v| format!("P{:.0}", v))
            .unwrap_or_else(|| "—".to_owned());
        md.push_str(&format!(
            "**同行分位数 ({} · {} 家对比)**: ROIC `{roic_p}` · 毛利率 `{gm_p}` · 严格 FCF 收益率 `{fcf_p}`\n\n",
            peers.sic_group, peers.peer_count
        ));
        if !peers.top_peers.is_empty() {
            let peer_list: Vec<String> = peers
                .top_peers
                .iter()
                .take(5)
                .map(|p| {
                    let r = p
                        .roic_5y_avg_pct
                        .map(|v| format!("{:.1}%", v))
                        .unwrap_or_else(|| "—".to_owned());
                    format!("{} (ROIC {r})", p.ticker)
                })
                .collect();
            md.push_str(&format!("- 头部同行：{}\n\n", peer_list.join(" · ")));
        }
    }

    if !session_errors.is_empty() {
        md.push_str("**部分视角执行提示**:\n");
        for err in session_errors {
            md.push_str(&format!("- {err}\n"));
        }
        md.push('\n');
    }

    // 4 Perspective sections
    let by_id: BTreeMap<&str, &PerspectiveOutcome> = outcomes
        .iter()
        .map(|o| (o.perspective.as_str(), o))
        .collect();
    for perspective in DeepResearchPerspective::all() {
        md.push_str(&format!(
            "## {} ({})\n\n",
            perspective.title_cn(),
            perspective.id()
        ));
        if let Some(outcome) = by_id.get(perspective.id()) {
            let tools = if outcome.tools_used.is_empty() {
                "none".to_owned()
            } else {
                outcome.tools_used.join(", ")
            };
            md.push_str(&format!(
                "_Tools: `{tools}` · Tokens: {} in / {} out_\n\n",
                outcome.input_tokens, outcome.output_tokens
            ));
            if outcome.content.is_empty() {
                md.push_str("_该视角未产生正文输出。_\n\n");
            } else {
                md.push_str(&outcome.content);
                md.push_str("\n\n");
            }
        } else {
            md.push_str("_未返回该视角结果。_\n\n");
        }
    }

    // Citations section
    md.push_str("## Evidence & Citations\n\n");
    if facts.citations.is_empty() {
        md.push_str("_暂无可引用的 SEC 原文切片或隐空间同行证据。_\n\n");
    } else {
        for (idx, ev) in facts.citations.iter().enumerate() {
            let date = ev.filing_date.as_deref().unwrap_or("—");
            let single_line_quote = ev.quote.split_whitespace().collect::<Vec<_>>().join(" ");
            md.push_str(&format!(
                "{}. **[{}]** `{} · {}` ({date}, sim `{:.2}`): \"{}\" — {}\n",
                idx + 1,
                ev.ticker,
                ev.doc_type,
                ev.section,
                ev.similarity,
                single_line_quote,
                ev.source_url
            ));
        }
        md.push('\n');
    }

    // Preserve any existing `## Human Notes` footer verbatim.
    if let Some(preserved_footer) = existing_memo.and_then(extract_human_notes_footer) {
        md.push_str(preserved_footer);
        if !preserved_footer.ends_with('\n') {
            md.push('\n');
        }
    } else {
        md.push_str(HUMAN_NOTES_HEADER);
        md.push_str(
            "\n\n<!-- 人类投资者亲笔备忘区：Alan Deep Research 永不覆盖此标题及以下内容 -->\n",
        );
    }

    md
}

pub(super) fn extract_human_notes_footer(markdown: &str) -> Option<&str> {
    let mut offset = 0usize;
    for line in markdown.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']).trim();
        if trimmed == HUMAN_NOTES_HEADER {
            return Some(&markdown[offset..]);
        }
        offset += line.len();
    }
    None
}

pub(super) fn write_text_atomic(dest: &std::path::Path, content: &str) -> Result<()> {
    store::write_atomic(dest, content.as_bytes())
        .with_context(|| format!("failed to commit memo {}", dest.display()))
}

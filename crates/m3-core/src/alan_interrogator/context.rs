use rust_decimal::Decimal;

use crate::i18n::UiLang;
use crate::industry::{self, IndustryProfile};
use crate::m3_fs::RECENT_EVENTS_MOUNT_CAP;
use crate::model::{Bucket, MungerReport};
use crate::store::{self, WorkspacePaths};

use super::truncate_chars;

pub fn compose_interrogation_turn(
    ticker: &str,
    name: &str,
    bucket: Bucket,
    question: &str,
) -> String {
    format!(
        "[当前审讯标的: {ticker} · {name} · 分桶 {}]\n\
         请先读取 `/mnt/m3/computed/{ticker}.json` 与 `/mnt/m3/dossiers/{ticker}.json` 核对确定性数据，再用 `[report:{ticker}]`、`[xbrl:{ticker}]`、`[dossier:{ticker}]` 标注核心依据：\n\n\
         {question}",
        bucket.code()
    )
}

pub fn compose_industry_tutor_turn(
    profile: &IndustryProfile,
    primer_excerpt: &str,
    question: &str,
) -> String {
    let tickers = if profile.bound_tickers.is_empty() {
        "暂无绑定标的".to_owned()
    } else {
        profile.bound_tickers.join(", ")
    };
    let anchor = profile
        .valuation_anchor_label()
        .unwrap_or_else(|| "尚未由人类设定".to_owned());
    let excerpt = if primer_excerpt.trim().is_empty() {
        "（尚未生成行业活手册正文，请直接调用工具检索代表公司 10-K、DuckDB 财务矩阵与公开网页资料）"
            .to_owned()
    } else {
        truncate_chars(primer_excerpt, 2000)
    };
    format!(
        "[当前行业学习台：{} (slug: `{}`) | 代表公司池：{tickers} | 人类估值锚：{anchor}]\n\
         请先读取 `/mnt/m3/industries/{}.json` 并通过 `/mnt/m3/lake/query` 查询 `industry_matrix` / `events_for_ticker` 核对事实；\n\
         并在引用出处时严格区分 `[SEC 10-K: TICKER]`（一手官方年报/财务）与 `[Web: 标题 (URL)]`（公开网页资料）；严禁给出买卖建议或代改人类判断。\n\n\
         当前行业活手册摘要：\n{excerpt}\n\n\
         人类提问：{question}",
        profile.title, profile.slug, profile.slug
    )
}

pub fn compose_feynman_quiz_turn(profile: &IndustryProfile, primer_excerpt: &str) -> String {
    let tickers = if profile.bound_tickers.is_empty() {
        "暂无绑定标的".to_owned()
    } else {
        profile.bound_tickers.join(", ")
    };
    let excerpt = truncate_chars(primer_excerpt, 2000);
    format!(
        "[费曼通关自测：{} (slug: `{}`) | 代表公司池：{tickers}]\n\
         请先通过 `/mnt/m3/lake/query` 查询 `industry_matrix` 查看代表公司 5Y ROIC、毛利与资本开支差异，然后严格模仿查理·芒格，向我提出 **4 道极具穿透力的费曼通关拷问**（编号 1–4）：\n\
         1. 利润池与单位经济（为什么不是最赚钱的环节在承担周期风险？）\n\
         2. 护城河与替代品边界（客户为什么不能自己做，或者几年后会被谁颠覆？）\n\
         3. 历史死法与杠杆反噬（这个行业过去 20 年破产或长期毁灭股东价值的公司通常犯了什么错？）\n\
         4. 估值锚验证（我能否用一句话说清它合理的股东盈余倍数区间，以及什么指标变化说明我判断错了？）\n\
         不要直接帮我作答！列出这 4 个问题后等待我用大白话回答，再由你指出逻辑漏洞。\n\n\
         行业手册参考：\n{excerpt}",
        profile.title, profile.slug
    )
}

fn fmt_opt_dec(v: Option<Decimal>, dp: u32) -> String {
    v.map(|d| d.round_dp(dp).normalize().to_string())
        .unwrap_or_else(|| "—".to_owned())
}

pub(super) fn build_company_context_preamble(
    paths: &WorkspacePaths,
    ticker: &str,
    lang: UiLang,
) -> String {
    let upper = ticker.trim().to_ascii_uppercase();
    let safe = crate::market::safe_symbol_filename(&upper);
    let rep_opt = store::read_json::<MungerReport>(&paths.computed_report_path(&upper))
        .ok()
        .or_else(|| store::load_or_recompute_ticker(paths, &upper).ok());
    let dossier_opt = store::load_dossier(paths, &upper).ok().flatten();
    let has_memo = paths
        .workbench_dir
        .join("memos")
        .join(format!("{safe}.md"))
        .is_file();
    let has_feynman = paths
        .workbench_dir
        .join("memos")
        .join(format!("{safe}-feynman.md"))
        .is_file();

    let mut lines = Vec::new();
    match rep_opt {
        Some(rep) => {
            let val = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref());
            let price = fmt_opt_dec(rep.price.as_ref().map(|p| p.price), 2);
            let strike = fmt_opt_dec(val.and_then(|v| v.strike_price), 2);
            let gap = fmt_opt_dec(val.and_then(|v| v.distance_to_strike_pct), 2);
            let roic = fmt_opt_dec(rep.roic_5y_avg_pct, 2);
            lines.push(match lang {
                UiLang::Zh => format!(
                    "[当前研究范围：公司 {upper} · {} | 分桶 {} | 状态 {} | 现价 {price} {} | 击球价 {strike} ({gap}%) | 5Y ROIC {roic}% | 预警 {} 项]",
                    rep.name,
                    rep.bucket.code(),
                    rep.status.label_for(lang),
                    rep.currency,
                    rep.warnings.len(),
                ),
                UiLang::En => format!(
                    "[Active Scope: Company {upper} · {} | Bucket {} | Status {} | Price {price} {} | Strike {strike} ({gap}%) | 5Y ROIC {roic}% | Warnings {}]",
                    rep.name,
                    rep.bucket.code(),
                    rep.status.label_for(lang),
                    rep.currency,
                    rep.warnings.len(),
                ),
            });
        }
        None => {
            lines.push(match lang {
                UiLang::Zh => format!("[当前研究范围：公司 {upper}（观察池/计算报告尚未生成）]"),
                UiLang::En => {
                    format!("[Active Scope: Company {upper} (no saved computed report yet)]")
                }
            });
        }
    }

    if let Some(d) = dossier_opt {
        let stance = d
            .human_judgment()
            .my_stance
            .as_deref()
            .unwrap_or("UNDECIDED");
        let excerpt = truncate_chars(d.three_sentence_business.trim(), 240);
        lines.push(match lang {
            UiLang::Zh => format!(
                "现有档案摘要（人类立场只读 {stance} | 待人类答辩 {}）：{excerpt}",
                d.human_judgment().pending_human_review
            ),
            UiLang::En => format!(
                "Existing dossier (read-only human stance {stance} | pending_review={}): {excerpt}",
                d.human_judgment().pending_human_review
            ),
        });
    }

    lines.push(match lang {
        UiLang::Zh => format!(
            "请优先读取 `/mnt/m3/computed/{safe}.json`、`/mnt/m3/dossiers/{safe}.json`{}{}，并按需通过 `/mnt/m3/lake/query` 查询 `events_for_ticker`；引用依据时请标注 `[report:{upper}]`、`[xbrl:{upper}]`、`[dossier:{upper}]`，严禁修改 `human_judgment` 或直接给出买卖指令。",
            if has_memo { format!("、`/mnt/m3/memos/{safe}.md`") } else { String::new() },
            if has_feynman { format!("、`/mnt/m3/memos/{safe}-feynman.md`") } else { String::new() },
        ),
        UiLang::En => format!(
            "Verify facts from read-only `/mnt/m3/computed/{safe}.json`, `/mnt/m3/dossiers/{safe}.json`{}{}, and `/mnt/m3/lake/query` (`events_for_ticker`); cite `[report:{upper}]`, `[xbrl:{upper}]`, `[dossier:{upper}]`. Never modify `human_judgment` or issue buy/sell commands.",
            if has_memo { format!(", `/mnt/m3/memos/{safe}.md`") } else { String::new() },
            if has_feynman { format!(", `/mnt/m3/memos/{safe}-feynman.md`") } else { String::new() },
        ),
    });

    lines.join("\n")
}

pub(super) fn build_industry_context_preamble(
    paths: &WorkspacePaths,
    slug: &str,
    lang: UiLang,
) -> String {
    let trimmed = slug.trim();
    if let Ok(profile) = industry::load_industry(paths, trimmed) {
        let primer = industry::load_industry_primer_md(paths, trimmed).unwrap_or_default();
        let tickers = if profile.bound_tickers.is_empty() {
            lang.t("暂无绑定标的", "none bound").to_owned()
        } else {
            profile.bound_tickers.join(", ")
        };
        let anchor = profile
            .valuation_anchor_label()
            .unwrap_or_else(|| lang.t("尚未设定", "not set").to_owned());
        let excerpt = if primer.trim().is_empty() {
            lang.t("（暂无行业活手册正文）", "(No industry living primer yet)")
                .to_owned()
        } else {
            truncate_chars(&primer, 1600)
        };
        return match lang {
            UiLang::Zh => format!(
                "[当前研究范围：行业 {} (slug: `{}`) | 状态 {} | 代表公司池：{tickers} | 人类估值锚：{anchor}]\n\
                 请读取 `/mnt/m3/industries/{}.json` 并通过 `/mnt/m3/lake/query` 查询 `industry_matrix` / `events_for_ticker` 核对事实；严格区分 `[SEC 10-K: TICKER]` 与 `[Web: 标题 (URL)]`，禁止修改人类判断。\n\
                 行业活手册摘要：\n{excerpt}",
                profile.title,
                profile.slug,
                profile.status.label_for(lang),
                profile.slug
            ),
            UiLang::En => format!(
                "[Active Scope: Industry {} (slug: `{}`) | Status {} | Bound Tickers: {tickers} | Human Valuation Anchor: {anchor}]\n\
                 Verify facts from `/mnt/m3/industries/{}.json` and `/mnt/m3/lake/query` (`industry_matrix`, `events_for_ticker`); distinguish `[SEC 10-K: TICKER]` from `[Web: Title (URL)]`. Never alter human judgment.\n\
                 Primer Excerpt:\n{excerpt}",
                profile.title,
                profile.slug,
                profile.status.label_for(lang),
                profile.slug
            ),
        };
    }

    match lang {
        UiLang::Zh => format!(
            "[当前研究范围：行业 `{trimmed}`]\n\
             未找到该行业档案，可先读取 `/mnt/m3/industries/index.json` 或通过 `/mnt/m3/lake/query` 查询 `universe_screen` 核对。"
        ),
        UiLang::En => format!(
            "[Active Scope: Industry `{trimmed}`]\n\
             Industry profile not found on disk; read `/mnt/m3/industries/index.json` or query `universe_screen` via `/mnt/m3/lake/query`."
        ),
    }
}

pub(super) fn build_briefing_context_preamble(
    paths: &WorkspacePaths,
    briefing_id: &str,
    lang: UiLang,
) -> String {
    let trimmed = briefing_id.trim();
    let target_id = if trimmed.is_empty() {
        "latest"
    } else {
        trimmed
    };

    let (briefing_opt, recent_signals_count, recent_triages_count) =
        crate::durable_research::load_alan_briefing_context(
            paths,
            target_id,
            RECENT_EVENTS_MOUNT_CAP,
        );

    match briefing_opt {
        Some(b) => {
            let radar_tickers: Vec<&str> = b
                .strike_radar
                .iter()
                .take(8)
                .map(|r| r.ticker.as_str())
                .collect();
            let radar_label = if radar_tickers.is_empty() {
                lang.t("无", "none").to_owned()
            } else {
                radar_tickers.join(", ")
            };
            let exec_summary = b
                .executive_summary
                .as_deref()
                .map(|s| truncate_chars(s.trim(), 500))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    lang.t(
                        "（静默期或未生成 LLM 摘要）",
                        "(Quiet period or deterministic preview)",
                    )
                    .to_owned()
                });
            match lang {
                UiLang::Zh => format!(
                    "[当前研究范围：能力圈简报 {} ({}) | 击球雷达 {} 项: {radar_label} | 财报异动 {} 项 | L1.5 哨兵命中 {} 项 | 近 40 条信号 {recent_signals_count} / 研判 {recent_triages_count}]\n\
                     简报标题：{}\n\
                     摘要：{exec_summary}\n\
                     请读取 `/mnt/m3/briefings/latest.json`、`/mnt/m3/events/recent.json`、`/mnt/m3/computed/<TICKER>.json` 及 `/mnt/m3/lake/query`（`events_for_ticker`）回答，并用 `[report:TICKER]` / `[xbrl:TICKER]` 标注相关标的。",
                    b.period_key,
                    b.period.as_str(),
                    b.strike_radar.len(),
                    b.filing_deltas.len(),
                    b.watchdog_hits.len(),
                    b.headline,
                ),
                UiLang::En => format!(
                    "[Active Scope: Circle Briefing {} ({}) | Strike Radar {}: {radar_label} | Filing Deltas {} | Watchdog Hits {} | Recent signals {recent_signals_count} / triages {recent_triages_count}]\n\
                     Headline: {}\n\
                     Summary: {exec_summary}\n\
                     Read `/mnt/m3/briefings/latest.json`, `/mnt/m3/events/recent.json`, `/mnt/m3/computed/<TICKER>.json`, and query `events_for_ticker` via `/mnt/m3/lake/query`, citing `[report:TICKER]` / `[xbrl:TICKER]`.",
                    b.period_key,
                    b.period.as_str(),
                    b.strike_radar.len(),
                    b.filing_deltas.len(),
                    b.watchdog_hits.len(),
                    b.headline,
                ),
            }
        }
        None => match lang {
            UiLang::Zh => format!(
                "[当前研究范围：能力圈简报 `{target_id}`（暂未持久化简报）| 近 40 条信号 {recent_signals_count} / 研判 {recent_triages_count}]\n\
                 请读取 `/mnt/m3/briefings/latest.json`、`/mnt/m3/events/recent.json` 与 `/mnt/m3/watchlist.json` 核对最新观察池与事件动态。"
            ),
            UiLang::En => format!(
                "[Active Scope: Circle Briefing `{target_id}` (no persisted briefing yet) | Recent signals {recent_signals_count} / triages {recent_triages_count}]\n\
                 Read `/mnt/m3/briefings/latest.json`, `/mnt/m3/events/recent.json`, and `/mnt/m3/watchlist.json` for current circle and event state."
            ),
        },
    }
}

pub(super) fn build_portfolio_context_preamble(paths: &WorkspacePaths, lang: UiLang) -> String {
    let wl = store::load_watchlist(paths).ok();
    let journal = store::load_journal(paths).ok();
    let reports = store::load_or_compute_reports(paths).unwrap_or_default();
    let industries = industry::list_industries(paths).unwrap_or_default();

    let (core_n, watch_n, out_n, hard_n) = wl.as_ref().map_or((0, 0, 0, 0), |w| {
        let mut c = 0usize;
        let mut wa = 0usize;
        let mut o = 0usize;
        let mut h = 0usize;
        for co in &w.companies {
            match co.bucket {
                Bucket::Core => c += 1,
                Bucket::Watch => wa += 1,
                Bucket::Out => o += 1,
                Bucket::TooHard => h += 1,
            }
        }
        (c, wa, o, h)
    });

    let strike_tickers: Vec<String> = reports
        .iter()
        .filter(|r| {
            matches!(
                r.status,
                crate::model::StrikeZoneStatus::InStrikeZone
                    | crate::model::StrikeZoneStatus::NearStrikeZone
            )
        })
        .take(8)
        .map(|r| r.ticker.clone())
        .collect();
    let strike_summary = if strike_tickers.is_empty() {
        lang.t("暂无接近或进入击球区标的", "none in/near strike zone")
            .to_owned()
    } else {
        strike_tickers.join(", ")
    };

    let (positions_n, cash_label) = journal.as_ref().map_or((0, "—".to_owned()), |j| {
        (
            j.positions.len(),
            format!("{} {}", j.cash_balance.round_dp(2).normalize(), j.currency),
        )
    });

    match lang {
        UiLang::Zh => format!(
            "[当前研究范围：全局能力圈组合 | 观察池 IN={core_n}, WATCH={watch_n}, OUT={out_n}, TOO_HARD={hard_n} | 击球雷达：{strike_summary} | 模拟持仓 {positions_n} 笔 · 现金 {cash_label} | 行业研究 {} 个]\n\
             请读取 `/mnt/m3/watchlist.json`、`/mnt/m3/journal.json`、`/mnt/m3/industries/index.json` 并按需通过 `/mnt/m3/lake/query` 查询 `universe_screen` / `industry_matrix` 核对全盘数据；引用标的时标注 `[report:TICKER]`、`[xbrl:TICKER]`、`[dossier:TICKER]`，严禁篡改 `watchlist.json`、`journal.json` 或 `human_judgment`。",
            industries.len()
        ),
        UiLang::En => format!(
            "[Active Scope: Circle Portfolio | Watchlist IN={core_n}, WATCH={watch_n}, OUT={out_n}, TOO_HARD={hard_n} | Strike Radar: {strike_summary} | Paper Positions: {positions_n} · Cash {cash_label} | Industry Studies: {}]\n\
             Read `/mnt/m3/watchlist.json`, `/mnt/m3/journal.json`, `/mnt/m3/industries/index.json`, and query `universe_screen` / `industry_matrix` via `/mnt/m3/lake/query`; cite `[report:TICKER]`, `[xbrl:TICKER]`, `[dossier:TICKER]`. Never mutate `watchlist.json`, `journal.json`, or `human_judgment`.",
            industries.len()
        ),
    }
}

pub fn friendly_m3_credentials_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("no connection service profile")
        || lower.contains("connection profile")
        || lower.contains("missing secret")
        || lower.contains("api key")
        || lower.contains("unconfigured")
        || lower.contains("not configured")
    {
        return "尚未配置 Alan 模型连接（不影响计算器底表与手动档案）。\n\
                可在终端运行：\n  \
                alan connection add openrouter --profile main\n  \
                alan connection set-secret main\n  \
                alan connection default set main\n\
                或直接点击右上角「复制审讯 Prompt (p)」交由外部会话运行。"
            .to_string();
    }
    raw.to_string()
}

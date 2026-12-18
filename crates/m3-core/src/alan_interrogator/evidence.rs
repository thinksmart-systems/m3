use std::collections::{BTreeSet, HashMap};

use crate::lake::{LakeDb, UniverseRow};
use crate::model::{Dossier, MungerReport, PriceSnapshot};
use crate::store::{self, WorkspacePaths};

use super::{AcmeEvidenceKind, AcmeEvidenceToken, InlineEvidenceCard};

/// Parses clickable Acme evidence tokens such as `[report:AAPL]`, `[xbrl:AAPL]`,
/// `[xbrl]`, and `[dossier:AAPL]` from Alan's response, anchored to real `MungerReport`s.
pub fn parse_acme_evidence_tokens(
    raw: &str,
    default_ticker: &str,
    reports: &[MungerReport],
    dossiers: &HashMap<String, Option<Dossier>>,
) -> (String, Vec<AcmeEvidenceToken>) {
    let mut cleaned = String::with_capacity(raw.len());
    let mut tokens = Vec::new();
    let mut seen = BTreeSet::new();
    let mut rest = raw;

    while let Some(start) = rest.find('[') {
        cleaned.push_str(&rest[..start]);
        let after_open = &rest[start + 1..];
        if let Some(end) = after_open.find(']') {
            let inner = after_open[..end].trim();
            if let Some((kind, ticker)) = parse_bracket_token(inner, default_ticker) {
                let id = format!("{}:{ticker}", kind.prefix());
                if seen.insert(id.clone()) {
                    tokens.push(build_evidence_token(
                        kind.clone(),
                        &ticker,
                        reports,
                        dossiers,
                    ));
                }
                cleaned.push_str(&format!("[{}:{ticker}]", kind.prefix()));
            } else {
                cleaned.push_str(&rest[start..start + 1 + end + 1]);
            }
            rest = &after_open[end + 1..];
        } else {
            cleaned.push('[');
            rest = after_open;
        }
    }
    cleaned.push_str(rest);

    // Ensure any mentioned known ticker also carries its clickable [report:TICKER] / [xbrl:TICKER].
    for rep in reports {
        if contains_ticker_word(&cleaned, &rep.ticker) {
            let id = format!("report:{}", rep.ticker);
            if seen.insert(id) {
                tokens.push(build_evidence_token(
                    AcmeEvidenceKind::Report,
                    &rep.ticker,
                    reports,
                    dossiers,
                ));
            }
        }
    }

    (cleaned, tokens)
}

pub(super) fn parse_bracket_token(
    inner: &str,
    default_ticker: &str,
) -> Option<(AcmeEvidenceKind, String)> {
    let lower = inner.to_ascii_lowercase();
    if lower == "xbrl" && !default_ticker.trim().is_empty() {
        return Some((AcmeEvidenceKind::Xbrl, default_ticker.to_ascii_uppercase()));
    }
    if lower == "report" && !default_ticker.trim().is_empty() {
        return Some((
            AcmeEvidenceKind::Report,
            default_ticker.to_ascii_uppercase(),
        ));
    }
    if lower == "dossier" && !default_ticker.trim().is_empty() {
        return Some((
            AcmeEvidenceKind::Dossier,
            default_ticker.to_ascii_uppercase(),
        ));
    }
    let (prefix, sym) = inner.split_once(':')?;
    let sym = sym.trim().to_ascii_uppercase();
    if sym.is_empty()
        || sym.len() > 16
        || !sym
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return None;
    }
    match prefix.trim().to_ascii_lowercase().as_str() {
        "report" => Some((AcmeEvidenceKind::Report, sym)),
        "xbrl" => Some((AcmeEvidenceKind::Xbrl, sym)),
        "dossier" => Some((AcmeEvidenceKind::Dossier, sym)),
        _ => None,
    }
}

fn contains_ticker_word(haystack: &str, ticker: &str) -> bool {
    if ticker.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(ticker) {
        let abs = start + pos;
        let before_ok = haystack[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let after_ok = haystack[abs + ticker.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = abs + ticker.len();
    }
    false
}

fn build_evidence_token(
    kind: AcmeEvidenceKind,
    ticker: &str,
    reports: &[MungerReport],
    dossiers: &HashMap<String, Option<Dossier>>,
) -> AcmeEvidenceToken {
    let rep = reports
        .iter()
        .find(|r| r.ticker.eq_ignore_ascii_case(ticker));
    let dossier = dossiers.get(ticker).and_then(|d| d.as_ref());

    match kind {
        AcmeEvidenceKind::Report => {
            let summary = if let Some(r) = rep {
                let val = r.ttm_valuation.as_ref().or(r.fy_valuation.as_ref());
                let strike = val
                    .and_then(|v| v.strike_price.map(|s| format!("${}", s.round_dp(2))))
                    .unwrap_or_else(|| "—".into());
                let roic = r
                    .roic_5y_avg_pct
                    .map(|v| format!("{:.1}%", v))
                    .unwrap_or_else(|| "—".into());
                format!(
                    "{} ({}) · 分桶 {} · 状态 {} · 5Y ROIC均值 {roic} · 击球价 {strike} · 预警 {} 项",
                    r.name,
                    r.ticker,
                    r.bucket.code(),
                    r.status.label(),
                    r.warnings.len()
                )
            } else {
                format!("暂未在计算报告中找到 {ticker}。")
            };
            AcmeEvidenceToken {
                id: format!("report:{ticker}"),
                kind,
                ticker: ticker.to_string(),
                label: format!("[report:{ticker}]"),
                summary,
            }
        }
        AcmeEvidenceKind::Xbrl => {
            let summary = if let Some(r) = rep {
                let filing = r.latest_filing_end.as_deref().unwrap_or("—");
                let prov = r
                    .provenance_summary
                    .first()
                    .map(|p| format!("{} · {}", p.field, p.source_tag))
                    .unwrap_or_else(|| "SEC EDGAR XBRL 底表".into());
                let sha = r
                    .raw_sha256
                    .as_deref()
                    .map(|s| s.chars().take(12).collect::<String>())
                    .unwrap_or_else(|| "manual".into());
                format!(
                    "{} XBRL 底表 · 最近财报期 {filing} · 样本溯源 {prov} · SHA {sha} · 点击可直达「3 XBRL 底表」",
                    r.ticker
                )
            } else {
                format!("点击前往「3 XBRL 底表」查看 {ticker} 原始财务溯源。")
            };
            AcmeEvidenceToken {
                id: format!("xbrl:{ticker}"),
                kind,
                ticker: ticker.to_string(),
                label: format!("[xbrl:{ticker}]"),
                summary,
            }
        }
        AcmeEvidenceKind::Dossier => {
            let summary = if let Some(d) = dossier {
                let review = if d.human_judgment().pending_human_review {
                    "human_judgment 待人类答辩拍板"
                } else {
                    "已完成人类答辩"
                };
                format!(
                    "{} 审讯档案（更新 {} · {review}）：{}",
                    d.ticker, d.updated_at, d.three_sentence_business
                )
            } else {
                format!("尚无 workbench/dossiers/{ticker}.json 草稿，可要求 Alan 起草。")
            };
            AcmeEvidenceToken {
                id: format!("dossier:{ticker}"),
                kind,
                ticker: ticker.to_string(),
                label: format!("[dossier:{ticker}]"),
                summary,
            }
        }
    }
}

/// Resolves clickable [`AcmeEvidenceToken`]s into deterministic, deduplicated
/// [`InlineEvidenceCard`]s using saved computed reports, watchlist entries,
/// dossiers, and read-only DuckDB universe snapshots (zero LLM calls).
pub fn resolve_inline_evidence_cards(
    paths: &WorkspacePaths,
    tokens: &[AcmeEvidenceToken],
) -> Vec<InlineEvidenceCard> {
    if tokens.is_empty() {
        return Vec::new();
    }

    struct GroupedTicker {
        ticker: String,
        source_kind: AcmeEvidenceKind,
        has_dossier_token: bool,
    }

    let mut grouped: Vec<GroupedTicker> = Vec::new();
    let mut ticker_idx: HashMap<String, usize> = HashMap::new();
    for tok in tokens {
        let upper = tok.ticker.trim().to_ascii_uppercase();
        if upper.is_empty() {
            continue;
        }
        if let Some(&idx) = ticker_idx.get(&upper) {
            if tok.kind == AcmeEvidenceKind::Report {
                grouped[idx].source_kind = AcmeEvidenceKind::Report;
            } else if tok.kind == AcmeEvidenceKind::Xbrl
                && grouped[idx].source_kind == AcmeEvidenceKind::Dossier
            {
                grouped[idx].source_kind = AcmeEvidenceKind::Xbrl;
            }
            if tok.kind == AcmeEvidenceKind::Dossier {
                grouped[idx].has_dossier_token = true;
            }
        } else {
            ticker_idx.insert(upper.clone(), grouped.len());
            grouped.push(GroupedTicker {
                ticker: upper,
                source_kind: tok.kind.clone(),
                has_dossier_token: tok.kind == AcmeEvidenceKind::Dossier,
            });
        }
    }

    if grouped.is_empty() {
        return Vec::new();
    }

    let watchlist = store::load_watchlist(paths).ok();
    let mut lake_rows: HashMap<String, UniverseRow> = HashMap::new();
    let mut lake_loaded = false;

    let mut cards = Vec::with_capacity(grouped.len());
    for item in grouped {
        let ticker = &item.ticker;
        let wl_entry = watchlist.as_ref().and_then(|wl| {
            wl.companies
                .iter()
                .find(|c| c.ticker.eq_ignore_ascii_case(ticker))
        });

        let report = store::read_json::<MungerReport>(&paths.computed_report_path(ticker))
            .ok()
            .or_else(|| {
                wl_entry
                    .is_some()
                    .then(|| store::load_or_recompute_ticker(paths, ticker).ok())
                    .flatten()
            });

        let dossier = store::load_dossier(paths, ticker).ok().flatten();
        let has_dossier = dossier.is_some() || item.has_dossier_token;

        if let Some(rep) = report {
            let val = rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref());
            let fcf_yield =
                val.and_then(|v| v.strict_fcf_yield_mcap_pct.or(v.strict_fcf_yield_ev_pct));
            let name = wl_entry
                .map(|c| c.name.trim())
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .unwrap_or(rep.name);
            let bucket = wl_entry.map(|c| c.bucket).or(Some(rep.bucket));
            cards.push(InlineEvidenceCard {
                ticker: rep.ticker,
                name,
                bucket,
                currency: Some(rep.currency),
                latest_price: rep.price.as_ref().map(|p| p.price),
                strike_price: val.and_then(|v| v.strike_price),
                strike_gap_pct: val.and_then(|v| v.distance_to_strike_pct),
                roic_5y: rep.roic_5y_avg_pct,
                fcf_conversion_or_yield: fcf_yield,
                warning_count: rep.warnings.len(),
                source_kind: item.source_kind,
                has_dossier,
            });
            continue;
        }

        if !lake_loaded {
            lake_loaded = true;
            if let Ok(Some(db)) = LakeDb::open_read_only_if_exists(paths) {
                let all_tickers: Vec<String> = vec![ticker.clone()];
                if let Ok(rows) = db.load_universe_rows_by_tickers(&all_tickers) {
                    for r in rows {
                        lake_rows.insert(r.ticker.to_ascii_uppercase(), r);
                    }
                }
            }
        } else if !lake_rows.contains_key(ticker)
            && let Ok(Some(db)) = LakeDb::open_read_only_if_exists(paths)
            && let Ok(rows) = db.load_universe_rows_by_tickers(std::slice::from_ref(ticker))
        {
            for r in rows {
                lake_rows.insert(r.ticker.to_ascii_uppercase(), r);
            }
        }

        if let Some(row) = lake_rows.get(ticker) {
            cards.push(InlineEvidenceCard {
                ticker: row.ticker.clone(),
                name: wl_entry
                    .map(|c| c.name.trim())
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| row.name.clone()),
                bucket: wl_entry.map(|c| c.bucket).or(row.bucket_opt),
                currency: wl_entry
                    .map(|c| c.currency.clone())
                    .or(Some("USD".to_owned())),
                latest_price: row.latest_price,
                strike_price: row.strike_price,
                strike_gap_pct: row.distance_to_strike_pct,
                roic_5y: row.roic_5y_avg_pct,
                fcf_conversion_or_yield: row.strict_fcf_yield_pct,
                warning_count: row.warnings_count,
                source_kind: item.source_kind,
                has_dossier,
            });
            continue;
        }

        if let Some(company) = wl_entry {
            let price_snap = store::read_json::<PriceSnapshot>(&paths.price_path(ticker)).ok();
            cards.push(InlineEvidenceCard {
                ticker: company.ticker.clone(),
                name: company.name.clone(),
                bucket: Some(company.bucket),
                currency: Some(company.currency.clone()),
                latest_price: price_snap.map(|p| p.price),
                strike_price: None,
                strike_gap_pct: None,
                roic_5y: None,
                fcf_conversion_or_yield: None,
                warning_count: 0,
                source_kind: item.source_kind,
                has_dossier,
            });
            continue;
        }

        if let Some(d) = dossier {
            cards.push(InlineEvidenceCard {
                ticker: d.ticker,
                name: d.name,
                bucket: None,
                currency: None,
                latest_price: None,
                strike_price: None,
                strike_gap_pct: None,
                roic_5y: None,
                fcf_conversion_or_yield: None,
                warning_count: 0,
                source_kind: item.source_kind,
                has_dossier: true,
            });
        }
    }

    cards
}

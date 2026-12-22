//! Pure formatting, sorting, filtering, and memo-parsing helpers for `m3-nsh`.

mod notices;
mod progress;
mod research;

pub use self::notices::{
    TopbarMessageInputs, build_topbar_messages, format_data_source_error,
    resolve_sidebar_dock_notice_for,
};
pub use self::progress::{
    McpClientTarget, build_mcp_config_snippet, format_universe_sync_progress,
    format_update_progress,
};
pub use self::research::{apply_deep_research_event_compat, parse_research_memo};

use crate::stores::types::{InboxFilter, PaletteItem, SortCol, StatusQuickFilter, TodayPulse};
use crate::theme::{
    BG_WELL, BORDER_SUBTLE, CORAL_BG, CORAL_BORDER, CORAL_FG, EMERALD_BG, EMERALD_BORDER,
    EMERALD_FG, GOLD_FG, INK_MUTED, SKY_BG, SKY_BORDER, SKY_FG, SLATE_BG, SLATE_BORDER, SLATE_FG,
    VIOLET_BG, VIOLET_BORDER, VIOLET_FG,
};
use m3_core::budget::ThemeClusterMember;
use m3_core::i18n::UiLang;
use m3_core::lake_l1::{SignalInboxRow, SignalKind, SignalStatus};
use m3_core::lake_l2::BudgetStatusReport;
use m3_core::model::{
    AnnualMetricRow, Bucket, MungerReport, OhlcBar, StrikeZoneStatus, ValuationSnapshot,
    WarningSeverity, primary_circle_tag,
};
use rust_decimal::Decimal;
use std::{cmp::Ordering, collections::BTreeMap};

pub fn compute_today_pulse(reports: &[MungerReport]) -> TodayPulse {
    let mut strike_tickers = Vec::new();
    let mut red_core_tickers = Vec::new();
    let mut watch_count = 0usize;

    for r in reports {
        match r.bucket {
            Bucket::Core => {
                if r.status == StrikeZoneStatus::InStrikeZone {
                    strike_tickers.push(r.ticker.clone());
                }
                if r.status == StrikeZoneStatus::WarningBlocked
                    || r.warnings
                        .iter()
                        .any(|w| w.severity == WarningSeverity::Red)
                {
                    red_core_tickers.push(r.ticker.clone());
                }
            }
            Bucket::Watch => watch_count += 1,
            Bucket::Out | Bucket::TooHard => {}
        }
    }

    TodayPulse {
        strike_tickers,
        red_core_tickers,
        watch_count,
    }
}

pub fn collect_circle_tags(reports: &[MungerReport]) -> Vec<(String, usize)> {
    let mut map: BTreeMap<String, usize> = BTreeMap::new();
    for rep in reports {
        let tag = primary_circle_tag(&rep.circle);
        if !tag.is_empty() {
            *map.entry(tag).or_insert(0) += 1;
        }
    }
    let mut pairs: Vec<(String, usize)> = map.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    pairs
}

pub fn filter_reports_for_basket<'a>(
    reports: &'a [MungerReport],
    bucket: Bucket,
    circle_filter: Option<&str>,
    status_filter: StatusQuickFilter,
    sort_col: SortCol,
    sort_asc: bool,
) -> Vec<&'a MungerReport> {
    let mut rows: Vec<&'a MungerReport> = reports
        .iter()
        .filter(|r| r.bucket == bucket)
        .filter(|r| circle_filter.is_none_or(|t| primary_circle_tag(&r.circle) == t))
        .filter(|r| match status_filter {
            StatusQuickFilter::All => true,
            StatusQuickFilter::StrikeOnly => {
                r.bucket == Bucket::Core && r.status == StrikeZoneStatus::InStrikeZone
            }
            StatusQuickFilter::WarnedOnly => {
                r.status == StrikeZoneStatus::WarningBlocked
                    || r.warnings
                        .iter()
                        .any(|w| w.severity == WarningSeverity::Red)
            }
        })
        .collect();
    sort_reports(&mut rows, sort_col, sort_asc);
    rows
}

pub fn build_alan_interrogation_prompt_for(
    ticker: &str,
    name: &str,
    bucket: Bucket,
    lang: UiLang,
) -> String {
    match lang {
        UiLang::Zh => format!(
            "请作为我的芒格跨学科研究幕僚 Alan，执行 [{ticker} · {name}]（当前分桶: {}）的审讯工作流：\n\
            1) 先运行 `m3 report {ticker}` 与 `m3 dossier {ticker}` 获取确定性财务与现有草稿（严禁口算或改动数字）。\n\
            2) 基于 10-K/电话会更新三句话业务过滤、跨学科思维格栅与 5 年逆向事前验尸。\n\
            3) 针对我提出的质疑进行一轮费曼答辩追问；保留 workbench/dossiers/{ticker}.json 中的 human_judgment 待我本人拍板，严禁输出买卖指令。",
            bucket.code()
        ),
        UiLang::En => format!(
            "Act as Alan, my interdisciplinary research chief of staff, and run the interrogation workflow for [{ticker} · {name}] (tier: {}):\n\
            1) Run `m3 report {ticker}` and `m3 dossier {ticker}` first for deterministic financials and existing notes (never alter or fabricate numbers).\n\
            2) Update the 3-sentence business filter, multidisciplinary latticework, and 5-year pre-mortem from primary filings.\n\
            3) Press me with one Feynman interrogation round; preserve human_judgment in workbench/dossiers/{ticker}.json for my decision only and never emit trade orders.",
            bucket.code()
        ),
    }
}

pub fn dec_to_f64(d: Decimal) -> Option<f64> {
    d.to_string().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Computes `(y_min, y_max, max_volume)` for OHLC candlestick rendering.
pub fn compute_kline_domain(
    bars: &[OhlcBar],
    strike: Option<Decimal>,
    fv_high: Option<Decimal>,
) -> Option<(f64, f64, u64)> {
    if bars.is_empty() {
        return None;
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut max_vol: u64 = 1;
    for bar in bars {
        if let Some(l) = dec_to_f64(bar.low) {
            lo = lo.min(l);
        }
        if let Some(h) = dec_to_f64(bar.high) {
            hi = hi.max(h);
        }
        max_vol = max_vol.max(bar.volume);
    }
    if !lo.is_finite() || !hi.is_finite() || lo <= 0.0 || hi <= 0.0 {
        return None;
    }
    let orig_lo = lo;
    let orig_hi = hi;
    if let Some(s) = strike.and_then(dec_to_f64)
        && s > 0.0
        && s >= orig_lo * 0.42
        && s <= orig_hi * 2.2
    {
        lo = lo.min(s);
        hi = hi.max(s);
    }
    if let Some(fh) = fv_high.and_then(dec_to_f64)
        && fh > 0.0
        && fh >= orig_lo * 0.42
        && fh <= orig_hi * 2.2
    {
        lo = lo.min(fh);
        hi = hi.max(fh);
    }
    let span = (hi - lo).max(hi * 0.05);
    let pad = span * 0.08;
    Some(((lo - pad).max(0.01), hi + pad, max_vol))
}

pub fn currency_prefix(currency: &str) -> &'static str {
    match currency {
        "USD" => "$",
        "EUR" => "€",
        "HKD" => "HK$",
        "JPY" => "¥",
        "CNY" => "¥",
        _ => "",
    }
}

pub fn fmt_price(val: Option<Decimal>, currency: &str) -> String {
    match val {
        Some(v) => format!("{}{:.2}", currency_prefix(currency), v),
        None => "—".into(),
    }
}

pub fn fmt_money_compact(val: Decimal, currency: &str) -> String {
    let sign = if val < Decimal::ZERO { "-" } else { "" };
    let abs = val.abs();
    let pfx = currency_prefix(currency);
    let billion = Decimal::from(1_000_000_000i64);
    let million = Decimal::from(1_000_000i64);
    if abs >= billion {
        format!("{sign}{pfx}{:.2}B", abs / billion)
    } else if abs >= million {
        format!("{sign}{pfx}{:.1}M", abs / million)
    } else {
        format!("{sign}{pfx}{:.0}", abs)
    }
}

pub fn fmt_money_compact_opt(val: Option<Decimal>, currency: &str) -> String {
    match val {
        Some(v) => fmt_money_compact(v, currency),
        None => "—".into(),
    }
}

pub fn fmt_shares_compact(val: Decimal) -> String {
    let billion = Decimal::from(1_000_000_000i64);
    let million = Decimal::from(1_000_000i64);
    if val >= billion {
        format!("{:.2}B", val / billion)
    } else if val >= million {
        format!("{:.1}M", val / million)
    } else {
        format!("{:.0}", val)
    }
}

/// Returns `(formatted, polarity)` where `polarity` is `-1`, `0`, or `1`.
pub fn fmt_pct_clean(val: Option<Decimal>, signed: bool) -> (String, i8) {
    let Some(v) = val else {
        return ("—".into(), 0);
    };
    let threshold = Decimal::new(5, 3);
    if v.abs() < threshold {
        return ("0.00%".into(), 0);
    }
    let pol = if v > Decimal::ZERO { 1 } else { -1 };
    let text = if signed {
        format!("{:+.2}%", v)
    } else {
        format!("{:.2}%", v)
    };
    (text, pol)
}

fn civil_ymd_tuple_from_ms(ms: u64) -> (i64, i64, i64) {
    let days = (ms / 1000) as i64 / 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let yr = y + i64::from(m <= 2);
    (yr, m, d)
}

pub fn civil_ym_from_ms(ms: u64) -> String {
    let (yr, m, _) = civil_ymd_tuple_from_ms(ms);
    format!("{yr:04}-{m:02}")
}

pub fn civil_ymd_from_ms(ms: u64) -> String {
    let (yr, m, d) = civil_ymd_tuple_from_ms(ms);
    format!("{yr:04}-{m:02}-{d:02}")
}

pub fn fmt_volume_compact(vol: u64) -> String {
    if vol >= 1_000_000_000 {
        format!("{:.2}B", vol as f64 / 1_000_000_000.0)
    } else if vol >= 1_000_000 {
        format!("{:.2}M", vol as f64 / 1_000_000.0)
    } else if vol >= 1_000 {
        format!("{:.1}K", vol as f64 / 1_000.0)
    } else {
        format!("{vol}")
    }
}

pub fn fmt_time_cn_for(ms: Option<u64>, lang: UiLang) -> String {
    let Some(ms) = ms else {
        return lang.t("未同步", "Never").into();
    };
    let secs = (ms / 1000 + 8 * 3600) as i64;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let yr = y + i64::from(m <= 2);
    format!(
        "{yr:04}-{m:02}-{d:02} {:02}:{:02}",
        tod / 3600,
        (tod % 3600) / 60
    )
}

pub fn cmp_opt_dec(a: Option<Decimal>, b: Option<Decimal>, asc: bool) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            if asc {
                x.cmp(&y)
            } else {
                y.cmp(&x)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

pub fn sort_reports(rows: &mut [&MungerReport], col: SortCol, asc: bool) {
    rows.sort_by(|a, b| {
        let va = primary_val(a, true);
        let vb = primary_val(b, true);
        let ord = match col {
            SortCol::Default => {
                let rank = |bkt: Bucket| match bkt {
                    Bucket::Watch => 0,
                    Bucket::Core => 1,
                    Bucket::Out => 2,
                    Bucket::TooHard => 3,
                };
                rank(a.bucket).cmp(&rank(b.bucket))
            }
            SortCol::Ticker => {
                if asc {
                    a.ticker.cmp(&b.ticker)
                } else {
                    b.ticker.cmp(&a.ticker)
                }
            }
            SortCol::Price => cmp_opt_dec(
                a.price.as_ref().map(|p| p.price),
                b.price.as_ref().map(|p| p.price),
                asc,
            ),
            SortCol::Margin => cmp_opt_dec(
                va.and_then(|v| v.distance_to_strike_pct),
                vb.and_then(|v| v.distance_to_strike_pct),
                asc,
            ),
            SortCol::Roic => cmp_opt_dec(a.roic_5y_avg_pct, b.roic_5y_avg_pct, asc),
            SortCol::FcfYield => cmp_opt_dec(
                va.and_then(|v| v.strict_fcf_yield_mcap_pct),
                vb.and_then(|v| v.strict_fcf_yield_mcap_pct),
                asc,
            ),
            SortCol::ShareDelta => cmp_opt_dec(a.share_change_3y_pct, b.share_change_3y_pct, asc),
            SortCol::NetDebt => cmp_opt_dec(
                a.net_debt_to_owner_earnings,
                b.net_debt_to_owner_earnings,
                asc,
            ),
        };
        ord.then_with(|| a.ticker.cmp(&b.ticker))
    });
}

pub fn filter_palette_items<'a>(items: &'a [PaletteItem], query: &str) -> Vec<&'a PaletteItem> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return items.iter().collect();
    }
    let terms: Vec<&str> = q.split_whitespace().collect();
    items
        .iter()
        .filter(|it| {
            let hay = format!("{} {} {}", it.group, it.title, it.subtitle).to_ascii_lowercase();
            terms.iter().all(|t| hay.contains(t))
        })
        .collect()
}

pub fn primary_val(rep: &MungerReport, prefer_ttm: bool) -> Option<&ValuationSnapshot> {
    if prefer_ttm {
        rep.ttm_valuation.as_ref().or(rep.fy_valuation.as_ref())
    } else {
        rep.fy_valuation.as_ref().or(rep.ttm_valuation.as_ref())
    }
}

pub fn primary_row(rep: &MungerReport, prefer_ttm: bool) -> Option<&AnnualMetricRow> {
    if prefer_ttm {
        rep.ttm_row.as_ref().or_else(|| rep.annual_rows.last())
    } else {
        rep.annual_rows.last()
    }
}

pub fn filter_inbox_signals(
    signals: &[SignalInboxRow],
    filter: InboxFilter,
) -> Vec<&SignalInboxRow> {
    signals
        .iter()
        .filter(|s| match filter {
            InboxFilter::Unread => s.status == SignalStatus::Unread,
            InboxFilter::All => true,
            InboxFilter::Discovery => {
                s.kind == SignalKind::Discovery && s.status != SignalStatus::Archived
            }
            InboxFilter::Ripple => {
                s.kind == SignalKind::Ripple && s.status != SignalStatus::Archived
            }
            InboxFilter::StrikeAndRedFlag => {
                matches!(s.kind, SignalKind::Strike | SignalKind::RedFlag)
                    && s.status != SignalStatus::Archived
            }
            InboxFilter::Archived => s.status == SignalStatus::Archived,
        })
        .collect()
}

pub fn count_inbox_filter(signals: &[SignalInboxRow], filter: InboxFilter) -> usize {
    filter_inbox_signals(signals, filter).len()
}

pub fn resolve_active_inbox_signal<'a>(
    visible: &[&'a SignalInboxRow],
    selected_id: Option<&str>,
    cursor: usize,
) -> Option<(usize, &'a SignalInboxRow)> {
    if visible.is_empty() {
        return None;
    }
    if let Some(id) = selected_id
        && let Some((idx, sig)) = visible.iter().enumerate().find(|(_, s)| s.signal_id == id)
    {
        return Some((idx, *sig));
    }
    let idx = cursor.min(visible.len() - 1);
    Some((idx, visible[idx]))
}

pub fn step_inbox_selection(
    visible: &[&SignalInboxRow],
    selected_id: Option<&str>,
    cursor: usize,
    delta: isize,
) -> Option<(usize, String)> {
    if visible.is_empty() {
        return None;
    }
    let cur_idx = resolve_active_inbox_signal(visible, selected_id, cursor)
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    let next_idx = (cur_idx as isize + delta).clamp(0, (visible.len() - 1) as isize) as usize;
    Some((next_idx, visible[next_idx].signal_id.clone()))
}

pub fn signal_kind_badge_for(kind: SignalKind, lang: UiLang) -> (&'static str, u32, u32, u32) {
    match kind {
        SignalKind::Discovery => (
            lang.t("量化候选", "Quant Screen"),
            SKY_FG,
            SKY_BG,
            SKY_BORDER,
        ),
        SignalKind::Ripple => (
            lang.t("隐空间传导", "Ripple"),
            VIOLET_FG,
            VIOLET_BG,
            VIOLET_BORDER,
        ),
        SignalKind::Strike => (
            lang.t("击球区", "Strike"),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        ),
        SignalKind::RedFlag => (
            lang.t("红灯预警", "Red Flag"),
            CORAL_FG,
            CORAL_BG,
            CORAL_BORDER,
        ),
    }
}

pub fn signal_status_badge_for(
    status: SignalStatus,
    lang: UiLang,
) -> (&'static str, u32, u32, u32) {
    match status {
        SignalStatus::Unread => (lang.t("未读", "Unread"), SKY_FG, SKY_BG, SKY_BORDER),
        SignalStatus::Researching => (
            lang.t("Alan 研判", "Alan"),
            VIOLET_FG,
            VIOLET_BG,
            VIOLET_BORDER,
        ),
        SignalStatus::Watch => (
            lang.t("观察池", "Watch"),
            EMERALD_FG,
            EMERALD_BG,
            EMERALD_BORDER,
        ),
        SignalStatus::TooHard => ("TOO HARD", SLATE_FG, SLATE_BG, SLATE_BORDER),
        SignalStatus::Archived => (
            lang.t("已归档", "Archived"),
            INK_MUTED,
            BG_WELL,
            BORDER_SUBTLE,
        ),
    }
}

pub fn budget_watermark_summary_for(
    report: Option<&BudgetStatusReport>,
    lang: UiLang,
) -> (String, u32) {
    let prefix = lang.t("本月 AI 预算", "AI Budget");
    let Some(r) = report else {
        return (format!("{prefix} $0.00 / $10.00"), EMERALD_FG);
    };
    let used = r.usage.total_cost_usd.round_dp(2).normalize();
    let limit = r.config.monthly_budget_usd.round_dp(2).normalize();
    let exhausted = r.remaining_monthly_usd <= Decimal::ZERO || r.remaining_monthly_tokens == 0;
    let color = if exhausted {
        CORAL_FG
    } else if r.config.monthly_budget_usd > Decimal::ZERO
        && used * Decimal::from(10) >= r.config.monthly_budget_usd * Decimal::from(8)
    {
        GOLD_FG
    } else {
        EMERALD_FG
    };
    (format!("{prefix} ${used:.2} / ${limit:.2}"), color)
}

pub fn should_skip_auto_catchup(lake_present: bool) -> bool {
    let env_val = std::env::var("M3_NO_AUTO_CATCHUP").ok();
    should_skip_auto_catchup_with(cfg!(test), env_val.as_deref(), lake_present)
}

pub fn should_skip_auto_catchup_with(
    is_test: bool,
    no_auto_env: Option<&str>,
    lake_present: bool,
) -> bool {
    if is_test || !lake_present {
        return true;
    }
    no_auto_env.is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    })
}

pub fn format_theme_member_roic(member: &ThemeClusterMember) -> String {
    match member.roic_5y_avg_pct {
        Some(v) => format!("ROIC {v:.0}%"),
        None => "ROIC —".to_owned(),
    }
}

pub fn format_theme_member_distance(member: &ThemeClusterMember) -> String {
    fmt_pct_clean(member.distance_to_strike_pct, true).0
}

pub fn compact_sidebar_version_label(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('v');
    if let Some((base, rest)) = trimmed.split_once("-beta.")
        && let Some((_, build)) = rest.rsplit_once('.')
        && !build.is_empty()
    {
        return format!("v{base}-beta.{build}");
    }
    format!("v{trimmed}")
}

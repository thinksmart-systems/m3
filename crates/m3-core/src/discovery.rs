//! Deterministic, zero-LLM first-run discovery for empty and active workspaces (P1).
//!
//! Scans available verified SEC EDGAR lakehouse rows without requiring any LLM connection
//! or pre-populated watchlist, surfacing a small curated set of high-quality businesses
//! alongside one verifiable screening question, plain-language reasons to read, strongest
//! falsifiable doubt, and concrete next filing/material.
//!
//! Invariants:
//! - Strictly read-only: running discovery, searching, ignoring, or viewing demo fixtures
//!   never creates or mutates `workbench/watchlist.json`, `workbench/dossiers/`, or
//!   `workbench/journal.json`.
//! - Expensive but stable, well-documented businesses remain eligible as candidates
//!   (with an explicit valuation warning).
//! - Cheap businesses with incomplete or unverified financial data are never auto-promoted;
//!   they are surfaced separately with exact `data_gaps`.
//! - `Offline`, `Scanning`, `Ready`, and `EmptyNoMatches` are strictly distinct states.

use anyhow::Result;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::lake::{LakeDb, UniverseFilter, UniverseRow, UniverseSortBy, UniverseSummary};
use crate::model::serde_decimal;
use crate::store::WorkspacePaths;

pub use crate::discovery_excerpts::{
    DISCOVERY_NOTES_FILENAME, DeferralRecord, DiscoveryCandidateStatus, DiscoveryMode,
    DiscoveryNotesStore, DiscoveryOpenQuestion, ExcerptLookup, MissingExcerpt,
    PrimarySourceExcerpt, clear_discovery_deferral, defer_discovery_candidate,
    discovery_notes_path, load_discovery_notes, load_primary_source_excerpt,
    save_discovery_open_question,
};

const DEFAULT_DISCOVERY_LIMIT: usize = 5;
const MIN_COMPLETE_YEARS: usize = 3;
const MIN_QUALITY_ROIC_PCT: i64 = 12;
const MIN_QUALITY_SCORE: i64 = 50;
const MIN_GROSS_MARGIN_FALLBACK_PCT: i64 = 20;
const EXPENSIVE_FCF_YIELD_MAX_PCT: i64 = 4;
const CHEAP_FCF_YIELD_MIN_PCT: i64 = 8;
const HIGH_ROIC_STDDEV_PCT: i64 = 8;
const HIGH_SBC_TO_OCF_PCT: i64 = 10;
const ELEVATED_NET_DEBT_TO_OE: i64 = 2;

const DEFAULT_SCREEN_QUESTION: &str = "哪些非金融企业连续多年保持高资本回报与正向严苛股东盈余，且毛利波动较小——即使当前价格不便宜，也值得先读懂生意？";

/// Explicit scan/availability state for the first-run discovery surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiscoveryScanState {
    /// No initial filing scan has started yet (empty local lakehouse and no sync in progress).
    NotStarted,
    /// Background or initial scan is in progress; partial results (if any) may be displayed.
    Scanning {
        scanned_companies: usize,
        total_companies: Option<usize>,
    },
    /// Remote data source is unavailable and no scanned local dataset is ready.
    Offline { reason: String },
    /// Scan completed with one or more verified candidates matching the quality bar.
    Ready,
    /// Scan completed over available filings, and zero issuers qualified.
    EmptyNoMatches { scanned_companies: usize },
}

/// Read-only query and state hints supplied by CLI, desktop UI, or tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryOptions {
    /// Maximum number of curated candidates (and incomplete notes) to return.
    pub limit: usize,
    /// Optional case-insensitive search across ticker, company name, and SIC description.
    pub query: Option<String>,
    /// True when a background SEC/lakehouse scan is currently in progress.
    pub is_scanning: bool,
    /// Set when the caller detected an offline/network failure before local data was ready.
    pub offline_reason: Option<String>,
    /// Render the isolated read-only demo fixture without touching personal workspace files.
    pub demo: bool,
    /// Optional in-memory tickers to hide from candidates (read-only ignore; never persisted to watchlist).
    pub exclude_tickers: Vec<String>,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            limit: DEFAULT_DISCOVERY_LIMIT,
            query: None,
            is_scanning: false,
            offline_reason: None,
            demo: false,
            exclude_tickers: Vec::new(),
        }
    }
}

/// Source provenance for a discovery candidate or incomplete-data note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryEvidenceProvenance {
    pub cik: String,
    pub latest_filing_end: Option<String>,
    pub years_of_data: usize,
    pub raw_sha256: Option<String>,
    pub source: String,
}

/// Curated first-run discovery candidate backed by deterministic financial evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryCandidate {
    pub ticker: String,
    pub company_name: String,
    pub sic_description: Option<String>,
    #[serde(with = "serde_decimal")]
    pub quality_score: Decimal,
    pub why_worth_reading: String,
    pub strongest_doubt: String,
    pub next_material: String,
    pub valuation_note: String,
    pub is_expensive: bool,
    pub data_gaps: Vec<String>,
    pub evidence_provenance: DiscoveryEvidenceProvenance,
    pub actions: Vec<String>,
}

/// Issuer held back from candidate promotion because required financial evidence is incomplete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncompleteCandidateNote {
    pub ticker: String,
    pub company_name: String,
    pub cheap_signal_note: Option<String>,
    pub data_gaps: Vec<String>,
    pub evidence_provenance: DiscoveryEvidenceProvenance,
}

/// Coverage and freshness summary for the local discovery scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryCoverageSummary {
    pub total_companies: usize,
    pub parsed_financial_companies: usize,
    pub non_financial_companies: usize,
    pub priced_companies: usize,
    pub last_sec_sync_ms: Option<u64>,
    pub last_price_sync_ms: Option<u64>,
    pub coverage_gaps: Vec<String>,
}

/// Complete read-only P1 first-run discovery response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryFeed {
    pub state: DiscoveryScanState,
    pub demo_mode: bool,
    pub llm_required: bool,
    pub mutates_personal_watchlist: bool,
    pub coverage_summary: DiscoveryCoverageSummary,
    pub screen_question: String,
    pub candidates: Vec<DiscoveryCandidate>,
    pub incomplete_skipped: Vec<IncompleteCandidateNote>,
}

/// Builds a strictly read-only [`DiscoveryFeed`] from an optional [`LakeDb`] or existing lakehouse
/// on disk. Never creates `m3.duckdb`, `watchlist.json`, `dossiers/`, or `journal.json`.
pub fn build_discovery_feed(
    paths: &WorkspacePaths,
    lake_opt: Option<&LakeDb>,
    options: &DiscoveryOptions,
) -> Result<DiscoveryFeed> {
    if options.demo {
        return Ok(demo_discovery_feed(options));
    }

    if let Some(lake) = lake_opt {
        return build_discovery_feed_from_lake(lake, options);
    }

    match LakeDb::open_read_only_if_exists(paths)? {
        Some(lake) => build_discovery_feed_from_lake(&lake, options),
        None => Ok(build_discovery_feed_from_rows(
            &UniverseSummary::default(),
            &[],
            options,
            false,
        )),
    }
}

fn build_discovery_feed_from_lake(
    lake: &LakeDb,
    options: &DiscoveryOptions,
) -> Result<DiscoveryFeed> {
    let summary = lake.universe_summary()?;
    let filter = UniverseFilter {
        exclude_financials: true,
        query: options.query.clone(),
        sort_by: UniverseSortBy::QualityScore,
        sort_asc: false,
        limit: usize::MAX,
        ..UniverseFilter::default()
    };
    let rows = lake.screen_universe(&filter)?;
    Ok(build_discovery_feed_from_rows(
        &summary, &rows, options, false,
    ))
}

/// Pure, deterministic builder operating directly on in-memory lakehouse rows and summary.
/// Useful for unit tests, headless previews, and offline replay without touching disk.
pub fn build_discovery_feed_from_rows(
    summary: &UniverseSummary,
    rows: &[UniverseRow],
    options: &DiscoveryOptions,
    demo_mode: bool,
) -> DiscoveryFeed {
    let limit = options.limit.clamp(1, 50);
    let query_lower = options
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(str::to_ascii_lowercase);

    let mut candidate_pairs: Vec<(DiscoveryCandidate, Decimal)> = Vec::new();
    let mut incomplete_pairs: Vec<(IncompleteCandidateNote, bool, usize)> = Vec::new();

    for row in rows {
        if row.is_financial {
            continue;
        }
        if let Some(q) = query_lower.as_deref()
            && !matches_query(row, q)
        {
            continue;
        }
        let excluded = options
            .exclude_tickers
            .iter()
            .any(|t| t.eq_ignore_ascii_case(&row.ticker));
        if excluded {
            continue;
        }

        let blocking_gaps = collect_blocking_data_gaps(row);
        if !blocking_gaps.is_empty() {
            let cheap_note = detect_cheap_signal_note(row);
            let looks_cheap = cheap_note.is_some();
            incomplete_pairs.push((
                IncompleteCandidateNote {
                    ticker: row.ticker.clone(),
                    company_name: row.name.clone(),
                    cheap_signal_note: cheap_note,
                    data_gaps: blocking_gaps,
                    evidence_provenance: build_provenance(row, demo_mode),
                },
                looks_cheap,
                row.years_of_data,
            ));
            continue;
        }

        if qualifies_as_discovery_candidate(row) {
            let roic_key = row.roic_5y_avg_pct.unwrap_or(Decimal::ZERO);
            candidate_pairs.push((build_candidate(row, demo_mode), roic_key));
        }
    }

    candidate_pairs.sort_by(|(a, a_roic), (b, b_roic)| {
        b.quality_score
            .cmp(&a.quality_score)
            .then_with(|| b_roic.cmp(a_roic))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });
    candidate_pairs.truncate(limit);
    let candidates: Vec<DiscoveryCandidate> = candidate_pairs.into_iter().map(|(c, _)| c).collect();

    incomplete_pairs.sort_by(|(a, a_cheap, a_years), (b, b_cheap, b_years)| {
        b_cheap
            .cmp(a_cheap)
            .then_with(|| b_years.cmp(a_years))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });
    incomplete_pairs.truncate(limit);
    let incomplete_skipped: Vec<IncompleteCandidateNote> = incomplete_pairs
        .into_iter()
        .map(|(note, _, _)| note)
        .collect();

    let state = resolve_scan_state(summary, rows, &candidates, options, demo_mode);
    let coverage_summary = build_coverage_summary(summary, rows, &state, demo_mode);

    DiscoveryFeed {
        state,
        demo_mode,
        llm_required: false,
        mutates_personal_watchlist: false,
        coverage_summary,
        screen_question: DEFAULT_SCREEN_QUESTION.to_owned(),
        candidates,
        incomplete_skipped,
    }
}

/// Returns an isolated, read-only demo discovery feed inspired by `docs/munger-workflow.md`.
///
/// Includes:
/// 1. A stable, high-ROIC membership retailer trading at a high price (`QHMS`, still selected
///    with an explicit valuation warning).
/// 2. A seemingly cheap issuer with incomplete filings (`LPDG`, held back with explicit `data_gaps`).
///
/// Strictly isolated from personal `workbench/watchlist.json`, `dossiers/`, and `journal.json`.
pub fn demo_discovery_feed(options: &DiscoveryOptions) -> DiscoveryFeed {
    let summary = UniverseSummary {
        total_companies: 2,
        parsed_financial_companies: 2,
        non_financial_companies: 2,
        priced_count: 2,
        quality_pool_count: 1,
        strike_zone_count: 0,
        last_sec_sync_ms: Some(1_760_000_000_000),
        last_price_sync_ms: Some(1_760_000_000_000),
    };
    let rows = vec![
        UniverseRow {
            ticker: "QHMS".to_owned(),
            cik: "0009000001".to_owned(),
            name: "Qinghe Membership Warehouse (Demo)".to_owned(),
            exchange: "DEMO".to_owned(),
            sic: Some(5331),
            sic_description: Some("Variety & Membership Warehouse Retail".to_owned()),
            is_financial: false,
            latest_filing_end: Some("2025-12-31".to_owned()),
            years_of_data: 5,
            quality_score: Decimal::new(860, 1),
            in_price_pool: true,
            in_watchlist: false,
            bucket_opt: None,
            latest_price: Some(Decimal::from(80)),
            strike_price: Some(Decimal::from(45)),
            distance_to_strike_pct: Some(Decimal::new(778, 1)),
            strict_fcf_yield_pct: Some(Decimal::new(28, 1)),
            roic_5y_avg_pct: Some(Decimal::new(245, 1)),
            roic_5y_stddev_pct: Some(Decimal::new(19, 1)),
            gross_margin_5y_avg_pct: Some(Decimal::new(132, 1)),
            gross_margin_5y_stddev_pct: Some(Decimal::new(4, 1)),
            share_change_3y_pct: Some(Decimal::new(-18, 1)),
            sbc_to_ocf_pct: Some(Decimal::new(24, 1)),
            net_debt_to_oe: Some(Decimal::new(-8, 1)),
            strict_owner_earnings: Some(Decimal::from(3_200_000_000i64)),
            warnings_count: 0,
            warnings_json: "[]".to_owned(),
            raw_sha256: Some("demo-qhms-10k-2025-sha256".to_owned()),
        },
        UniverseRow {
            ticker: "LPDG".to_owned(),
            cik: "0009000002".to_owned(),
            name: "Low-Price Data-Gap Holdings (Demo)".to_owned(),
            exchange: "DEMO".to_owned(),
            sic: Some(3559),
            sic_description: Some("Special Industry Machinery".to_owned()),
            is_financial: false,
            latest_filing_end: None,
            years_of_data: 1,
            quality_score: Decimal::from(20),
            in_price_pool: false,
            in_watchlist: false,
            bucket_opt: None,
            latest_price: Some(Decimal::from(12)),
            strike_price: Some(Decimal::from(20)),
            distance_to_strike_pct: Some(Decimal::from(-40)),
            strict_fcf_yield_pct: Some(Decimal::new(142, 1)),
            roic_5y_avg_pct: None,
            roic_5y_stddev_pct: None,
            gross_margin_5y_avg_pct: None,
            gross_margin_5y_stddev_pct: None,
            share_change_3y_pct: None,
            sbc_to_ocf_pct: None,
            net_debt_to_oe: None,
            strict_owner_earnings: None,
            warnings_count: 1,
            warnings_json: r#"["missing_cash_flow_statements"]"#.to_owned(),
            raw_sha256: None,
        },
    ];
    build_discovery_feed_from_rows(&summary, &rows, options, true)
}

fn matches_query(row: &UniverseRow, query_lower: &str) -> bool {
    row.ticker.to_ascii_lowercase().contains(query_lower)
        || row.name.to_ascii_lowercase().contains(query_lower)
        || row
            .sic_description
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().contains(query_lower))
}

fn collect_blocking_data_gaps(row: &UniverseRow) -> Vec<String> {
    let mut gaps = Vec::new();
    if row.years_of_data < MIN_COMPLETE_YEARS {
        gaps.push(format!(
            "仅有 {} 年连续年报数据（初筛至少需要 {} 年完整年报以观察经营稳定性）",
            row.years_of_data, MIN_COMPLETE_YEARS
        ));
    }
    if row.roic_5y_avg_pct.is_none() {
        gaps.push("缺少 5 年平均 ROIC（投入资本回报率）计算所需的一手报表字段".to_owned());
    }
    if row.strict_owner_earnings.is_none() {
        gaps.push("缺少严苛股东盈余（OCF - CapEx - SBC）所需现金流明细".to_owned());
    }
    if row.gross_margin_5y_avg_pct.is_none() {
        gaps.push("缺少 5 年毛利率序列，无法核对定价权与成本结构稳定性".to_owned());
    }
    if row
        .latest_filing_end
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        gaps.push("缺少最近一期年报截止日期（latest_filing_end）".to_owned());
    }
    if row
        .raw_sha256
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        gaps.push("缺少一手 SEC 原始文件 SHA-256 溯源摘要，无法核对原件".to_owned());
    }
    gaps
}

fn detect_cheap_signal_note(row: &UniverseRow) -> Option<String> {
    let below_strike = row
        .distance_to_strike_pct
        .is_some_and(|d| d <= Decimal::ZERO)
        || match (row.latest_price, row.strike_price) {
            (Some(p), Some(s)) if s > Decimal::ZERO => p <= s,
            _ => false,
        };
    let high_yield = row
        .strict_fcf_yield_pct
        .is_some_and(|y| y >= Decimal::from(CHEAP_FCF_YIELD_MIN_PCT));

    if below_strike || high_yield {
        Some(
            "表面价格看似便宜，但关键财报资料不全；低价不会让未核验企业自动晋级为候选，需先补齐原件与多年数据。"
                .to_owned(),
        )
    } else {
        None
    }
}

fn qualifies_as_discovery_candidate(row: &UniverseRow) -> bool {
    let Some(roic) = row.roic_5y_avg_pct else {
        return false;
    };
    let Some(oe) = row.strict_owner_earnings else {
        return false;
    };
    if roic < Decimal::from(MIN_QUALITY_ROIC_PCT) || oe <= Decimal::ZERO {
        return false;
    }
    if row.quality_score >= Decimal::from(MIN_QUALITY_SCORE) {
        return true;
    }
    row.gross_margin_5y_avg_pct
        .is_some_and(|gm| gm >= Decimal::from(MIN_GROSS_MARGIN_FALLBACK_PCT))
}

fn is_currently_expensive(row: &UniverseRow) -> bool {
    if row
        .distance_to_strike_pct
        .is_some_and(|d| d > Decimal::ZERO)
    {
        return true;
    }
    if let (Some(price), Some(strike)) = (row.latest_price, row.strike_price)
        && strike > Decimal::ZERO
        && price > strike
    {
        return true;
    }
    row.strict_fcf_yield_pct
        .is_some_and(|y| y > Decimal::ZERO && y < Decimal::from(EXPENSIVE_FCF_YIELD_MAX_PCT))
}

fn build_candidate(row: &UniverseRow, demo_mode: bool) -> DiscoveryCandidate {
    let roic = row.roic_5y_avg_pct.unwrap_or(Decimal::ZERO).round_dp(1);
    let gm = row
        .gross_margin_5y_avg_pct
        .unwrap_or(Decimal::ZERO)
        .round_dp(1);
    let expensive = is_currently_expensive(row);

    let mut why = format!(
        "连续 {} 年已核验年报显示 5 年平均 ROIC 约 {}%、平均毛利率约 {}%，且严苛股东盈余为正。",
        row.years_of_data, roic, gm
    );
    if let Some(gm_std) = row.gross_margin_5y_stddev_pct
        && gm_std <= Decimal::from(3)
    {
        why.push_str(&format!(
            "毛利率 5 年波动仅 ±{}%，经营结构较为稳定。",
            gm_std.round_dp(1)
        ));
    }

    let strongest_doubt = build_strongest_doubt(row, expensive);
    let next_material = build_next_material(row);
    let valuation_note = build_valuation_note(row, expensive);
    let data_gaps = collect_non_blocking_gaps(row);

    DiscoveryCandidate {
        ticker: row.ticker.clone(),
        company_name: row.name.clone(),
        sic_description: row.sic_description.clone(),
        quality_score: row.quality_score.normalize(),
        why_worth_reading: why,
        strongest_doubt,
        next_material,
        valuation_note,
        is_expensive: expensive,
        data_gaps,
        evidence_provenance: build_provenance(row, demo_mode),
        actions: vec![
            "read_filing".to_owned(),
            "compare_peers".to_owned(),
            "search_universe".to_owned(),
            "read_later".to_owned(),
            "too_hard".to_owned(),
        ],
    }
}

fn build_strongest_doubt(row: &UniverseRow, expensive: bool) -> String {
    if let Some(sbc) = row.sbc_to_ocf_pct
        && sbc > Decimal::from(HIGH_SBC_TO_OCF_PCT)
    {
        return format!(
            "股权激励占经营现金流约 {}%：扣除真实稀释后，每股留存现金的增速是否被高估？",
            sbc.round_dp(1)
        );
    }
    if let Some(debt) = row.net_debt_to_oe
        && debt > Decimal::from(ELEVATED_NET_DEBT_TO_OE)
    {
        return format!(
            "净负债约为严苛股东盈余的 {} 倍：行业下行期是否会压缩资本配置弹性？",
            debt.round_dp(1)
        );
    }
    if let Some(roic_std) = row.roic_5y_stddev_pct
        && roic_std > Decimal::from(HIGH_ROIC_STDDEV_PCT)
    {
        return format!(
            "5 年 ROIC 波动幅度约 ±{}%：高回报是否依赖顺周期景气而非长期护城河？",
            roic_std.round_dp(1)
        );
    }
    if expensive {
        return "当前市场隐含预期较高：现有增长是来自老客户复购与内生护城河，还是仅靠新增投入或提价支撑？"
            .to_owned();
    }
    "过去的高资本回报能否在新增投入上延续？若主要竞争对手降价，客户为什么不会换一家？".to_owned()
}

fn build_next_material(row: &UniverseRow) -> String {
    let period = row.latest_filing_end.as_deref().unwrap_or("最新一期");
    match row.sic_description.as_deref() {
        Some(sic) if !sic.trim().is_empty() => format!(
            "展开 {} 年报（10-K 商业模式与 MD&A 原文），并对照「{}」同行的 ROIC 与毛利率。",
            period, sic
        ),
        _ => format!(
            "展开 {} 年报（10-K 商业模式与 MD&A 原文），并核对主营收入拆解与资本开支口径。",
            period
        ),
    }
}

fn build_valuation_note(row: &UniverseRow, expensive: bool) -> String {
    if row.latest_price.is_none() {
        return "财报初筛已先于行情完成；当前尚无最新报价，可先读懂生意再补行情。".to_owned();
    }
    if expensive {
        let mut note = "当前价格偏贵".to_owned();
        if let Some(dist) = row.distance_to_strike_pct
            && dist > Decimal::ZERO
        {
            note.push_str(&format!("（高于参考击球价约 +{}%）", dist.round_dp(1)));
        } else if let Some(fcf_y) = row.strict_fcf_yield_pct {
            note.push_str(&format!("（严苛 FCF 收益率约 {}%）", fcf_y.round_dp(1)));
        }
        note.push_str("；但经营稳定的好生意仍值得先读懂，待价格合适时再做决定。");
        return note;
    }
    if let Some(fcf_y) = row.strict_fcf_yield_pct {
        format!(
            "当前严苛 FCF 收益率约 {}%，已具备初步观察价值；仍须先确认看懂生意本身。",
            fcf_y.round_dp(1)
        )
    } else {
        "已同步报价，估值仅作参考，请先核对生意质量与一手年报。".to_owned()
    }
}

fn collect_non_blocking_gaps(row: &UniverseRow) -> Vec<String> {
    let mut gaps = Vec::new();
    if row.latest_price.is_none() {
        gaps.push("尚未同步最新行情报价（不影响财报初筛）".to_owned());
    }
    if row
        .sic_description
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        gaps.push("缺少 SIC 行业分类说明，同行比较范围可能受限".to_owned());
    }
    if row.warnings_count > 0 {
        gaps.push(format!(
            "存在 {} 条财报口径提示，阅读原件时请逐条核对",
            row.warnings_count
        ));
    }
    gaps
}

fn build_provenance(row: &UniverseRow, demo_mode: bool) -> DiscoveryEvidenceProvenance {
    DiscoveryEvidenceProvenance {
        cik: row.cik.clone(),
        latest_filing_end: row.latest_filing_end.clone(),
        years_of_data: row.years_of_data,
        raw_sha256: row.raw_sha256.clone(),
        source: if demo_mode {
            "Isolated Demo Fixture (Read-Only)".to_owned()
        } else {
            "SEC EDGAR XBRL (Company Facts)".to_owned()
        },
    }
}

fn resolve_scan_state(
    summary: &UniverseSummary,
    rows: &[UniverseRow],
    candidates: &[DiscoveryCandidate],
    options: &DiscoveryOptions,
    demo_mode: bool,
) -> DiscoveryScanState {
    if demo_mode {
        return if candidates.is_empty() {
            DiscoveryScanState::EmptyNoMatches {
                scanned_companies: rows.len(),
            }
        } else {
            DiscoveryScanState::Ready
        };
    }

    if let Some(reason) = options
        .offline_reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        && rows.is_empty()
        && summary.parsed_financial_companies == 0
    {
        return DiscoveryScanState::Offline {
            reason: reason.to_owned(),
        };
    }

    if options.is_scanning {
        return DiscoveryScanState::Scanning {
            scanned_companies: summary.parsed_financial_companies.max(rows.len()),
            total_companies: (summary.total_companies > 0).then_some(summary.total_companies),
        };
    }

    if summary.parsed_financial_companies == 0 && rows.is_empty() {
        if summary.last_sec_sync_ms.is_some() {
            return DiscoveryScanState::EmptyNoMatches {
                scanned_companies: 0,
            };
        }
        return DiscoveryScanState::NotStarted;
    }

    if candidates.is_empty() {
        return DiscoveryScanState::EmptyNoMatches {
            scanned_companies: summary.parsed_financial_companies.max(rows.len()),
        };
    }

    DiscoveryScanState::Ready
}

fn build_coverage_summary(
    summary: &UniverseSummary,
    rows: &[UniverseRow],
    state: &DiscoveryScanState,
    demo_mode: bool,
) -> DiscoveryCoverageSummary {
    let parsed = summary.parsed_financial_companies.max(rows.len());
    let non_fin = summary
        .non_financial_companies
        .max(rows.iter().filter(|r| !r.is_financial).count());
    let priced = summary
        .priced_count
        .max(rows.iter().filter(|r| r.latest_price.is_some()).count());

    let mut coverage_gaps = Vec::new();
    match state {
        DiscoveryScanState::NotStarted => {
            coverage_gaps.push(
                "尚未开始首次美股财报扫描；点击开始同步或运行 `m3 universe sync` 后将自动展示已核验候选。"
                    .to_owned(),
            );
        }
        DiscoveryScanState::Offline { reason } => {
            coverage_gaps.push(format!("当前离线或无法连接数据源：{reason}"));
        }
        DiscoveryScanState::Scanning {
            scanned_companies,
            total_companies,
        } => {
            if let Some(total) = total_companies {
                coverage_gaps.push(format!(
                    "资料仍在扫描中（已解析 {scanned_companies}/{total} 家），可先搜索全库或稍后刷新。"
                ));
            } else {
                coverage_gaps.push(
                    "尚未完成首次美股财报扫描；运行 `m3 universe sync` 后将自动展示已核验候选。"
                        .to_owned(),
                );
            }
        }
        DiscoveryScanState::Ready | DiscoveryScanState::EmptyNoMatches { .. } => {
            if parsed > 0 && priced == 0 {
                coverage_gaps.push("尚未同步最新行情报价；财报初筛已先于行情完成。".to_owned());
            }
            if !demo_mode && summary.total_companies > parsed {
                coverage_gaps.push(format!(
                    "仍有 {} 家公司尚未完成财报解析，结果范围受当前已扫描集合限制。",
                    summary.total_companies.saturating_sub(parsed)
                ));
            }
        }
    }

    DiscoveryCoverageSummary {
        total_companies: summary.total_companies.max(parsed),
        parsed_financial_companies: parsed,
        non_financial_companies: non_fin,
        priced_companies: priced,
        last_sec_sync_ms: summary.last_sec_sync_ms,
        last_price_sync_ms: summary.last_price_sync_ms,
        coverage_gaps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn empty_temp_paths(label: &str) -> WorkspacePaths {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3_discovery_test_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        WorkspacePaths::from_root(root)
    }

    fn stable_expensive_row() -> UniverseRow {
        UniverseRow {
            ticker: "COST".to_owned(),
            cik: "0000909832".to_owned(),
            name: "Costco Wholesale Corp.".to_owned(),
            exchange: "NASDAQ".to_owned(),
            sic: Some(5331),
            sic_description: Some("Variety Stores".to_owned()),
            is_financial: false,
            latest_filing_end: Some("2025-08-31".to_owned()),
            years_of_data: 5,
            quality_score: Decimal::new(885, 1),
            in_price_pool: true,
            in_watchlist: false,
            bucket_opt: None,
            latest_price: Some(Decimal::from(920)),
            strike_price: Some(Decimal::from(520)),
            distance_to_strike_pct: Some(Decimal::new(769, 1)),
            strict_fcf_yield_pct: Some(Decimal::new(19, 1)),
            roic_5y_avg_pct: Some(Decimal::new(264, 1)),
            roic_5y_stddev_pct: Some(Decimal::new(21, 1)),
            gross_margin_5y_avg_pct: Some(Decimal::new(126, 1)),
            gross_margin_5y_stddev_pct: Some(Decimal::new(3, 1)),
            share_change_3y_pct: Some(Decimal::new(-4, 1)),
            sbc_to_ocf_pct: Some(Decimal::new(62, 1)),
            net_debt_to_oe: Some(Decimal::new(-5, 1)),
            strict_owner_earnings: Some(Decimal::from(5_800_000_000i64)),
            warnings_count: 0,
            warnings_json: "[]".to_owned(),
            raw_sha256: Some("sha256-cost-10k-2025".to_owned()),
        }
    }

    fn cheap_incomplete_row() -> UniverseRow {
        UniverseRow {
            ticker: "CHEP".to_owned(),
            cik: "0001234567".to_owned(),
            name: "Cheap Incomplete Corp.".to_owned(),
            exchange: "NYSE".to_owned(),
            sic: Some(3559),
            sic_description: Some("Industrial Equipment".to_owned()),
            is_financial: false,
            latest_filing_end: None,
            years_of_data: 1,
            quality_score: Decimal::from(35),
            in_price_pool: false,
            in_watchlist: false,
            bucket_opt: None,
            latest_price: Some(Decimal::from(10)),
            strike_price: Some(Decimal::from(18)),
            distance_to_strike_pct: Some(Decimal::new(-444, 1)),
            strict_fcf_yield_pct: Some(Decimal::new(155, 1)),
            roic_5y_avg_pct: None,
            roic_5y_stddev_pct: None,
            gross_margin_5y_avg_pct: None,
            gross_margin_5y_stddev_pct: None,
            share_change_3y_pct: None,
            sbc_to_ocf_pct: None,
            net_debt_to_oe: None,
            strict_owner_earnings: None,
            warnings_count: 2,
            warnings_json: r#"["incomplete_filing_history"]"#.to_owned(),
            raw_sha256: None,
        }
    }

    #[test]
    fn p1_expensive_stable_business_selected_while_cheap_incomplete_reports_gaps() {
        let summary = UniverseSummary {
            total_companies: 2,
            parsed_financial_companies: 2,
            non_financial_companies: 2,
            priced_count: 2,
            quality_pool_count: 1,
            strike_zone_count: 0,
            last_sec_sync_ms: Some(1_760_000_000_000),
            last_price_sync_ms: Some(1_760_000_000_000),
        };
        let rows = vec![stable_expensive_row(), cheap_incomplete_row()];
        let feed =
            build_discovery_feed_from_rows(&summary, &rows, &DiscoveryOptions::default(), false);

        assert_eq!(feed.state, DiscoveryScanState::Ready);
        assert!(!feed.llm_required);
        assert!(!feed.mutates_personal_watchlist);
        assert!(!feed.screen_question.is_empty());

        // Stable, expensive business IS selected with plain-language reason, doubt, next material, and valuation warning.
        assert_eq!(feed.candidates.len(), 1);
        let c = &feed.candidates[0];
        assert_eq!(c.ticker, "COST");
        assert!(c.is_expensive);
        assert!(c.why_worth_reading.contains("ROIC"));
        assert!(!c.strongest_doubt.is_empty());
        assert!(c.next_material.contains("2025-08-31"));
        assert!(c.valuation_note.contains("偏贵"));
        assert_eq!(
            c.evidence_provenance.raw_sha256.as_deref(),
            Some("sha256-cost-10k-2025")
        );

        // Cheap, incomplete business is NOT auto-promoted and reports explicit data gaps.
        assert_eq!(feed.incomplete_skipped.len(), 1);
        let inc = &feed.incomplete_skipped[0];
        assert_eq!(inc.ticker, "CHEP");
        assert!(inc.cheap_signal_note.is_some());
        assert!(inc.data_gaps.len() >= 4);
        assert!(inc.data_gaps.iter().any(|g| g.contains("年报")));
        assert!(inc.data_gaps.iter().any(|g| g.contains("ROIC")));
        assert!(inc.data_gaps.iter().any(|g| g.contains("SHA-256")));
    }

    #[test]
    fn p1_offline_scanning_and_empty_no_matches_are_strictly_distinct_states() {
        let empty_summary = UniverseSummary::default();

        // 1. Offline
        let offline = build_discovery_feed_from_rows(
            &empty_summary,
            &[],
            &DiscoveryOptions {
                offline_reason: Some("DNS lookup failed (offline)".to_owned()),
                ..DiscoveryOptions::default()
            },
            false,
        );
        assert_eq!(
            offline.state,
            DiscoveryScanState::Offline {
                reason: "DNS lookup failed (offline)".to_owned()
            }
        );
        assert!(offline.candidates.is_empty());

        // 2. Scanning (still in progress)
        let scanning = build_discovery_feed_from_rows(
            &UniverseSummary {
                total_companies: 4000,
                parsed_financial_companies: 120,
                ..UniverseSummary::default()
            },
            &[],
            &DiscoveryOptions {
                is_scanning: true,
                ..DiscoveryOptions::default()
            },
            false,
        );
        assert_eq!(
            scanning.state,
            DiscoveryScanState::Scanning {
                scanned_companies: 120,
                total_companies: Some(4000),
            }
        );

        // 3. Scanned & EmptyNoMatches (zero candidates — explicitly allowed)
        let empty_matches = build_discovery_feed_from_rows(
            &UniverseSummary {
                total_companies: 1,
                parsed_financial_companies: 1,
                non_financial_companies: 1,
                last_sec_sync_ms: Some(1_760_000_000_000),
                ..UniverseSummary::default()
            },
            &[cheap_incomplete_row()],
            &DiscoveryOptions::default(),
            false,
        );
        assert_eq!(
            empty_matches.state,
            DiscoveryScanState::EmptyNoMatches {
                scanned_companies: 1
            }
        );
        assert!(empty_matches.candidates.is_empty());
        assert_eq!(empty_matches.incomplete_skipped.len(), 1);
    }

    #[test]
    fn p1_empty_workspace_discovery_ignore_and_demo_never_mutate_personal_files() {
        let paths = empty_temp_paths("readonly");

        // Fresh empty workspace with no running sync -> honest NotStarted (NEVER false Scanning!).
        let feed_empty = build_discovery_feed(&paths, None, &DiscoveryOptions::default()).unwrap();
        assert_eq!(feed_empty.state, DiscoveryScanState::NotStarted);

        // Explicitly signaling an active sync returns Scanning.
        let feed_scanning = build_discovery_feed(
            &paths,
            None,
            &DiscoveryOptions {
                is_scanning: true,
                ..DiscoveryOptions::default()
            },
        )
        .unwrap();
        assert!(matches!(
            feed_scanning.state,
            DiscoveryScanState::Scanning { .. }
        ));

        // Demo mode returns curated expensive-good + cheap-incomplete fixture.
        let feed_demo = build_discovery_feed(
            &paths,
            None,
            &DiscoveryOptions {
                demo: true,
                ..DiscoveryOptions::default()
            },
        )
        .unwrap();
        assert!(feed_demo.demo_mode);
        assert_eq!(feed_demo.state, DiscoveryScanState::Ready);
        assert_eq!(feed_demo.candidates.len(), 1);
        assert!(feed_demo.candidates[0].is_expensive);
        assert_eq!(feed_demo.incomplete_skipped.len(), 1);

        // Ignoring the demo candidate in-memory yields EmptyNoMatches without touching disk.
        let feed_ignored = build_discovery_feed(
            &paths,
            None,
            &DiscoveryOptions {
                demo: true,
                exclude_tickers: vec!["QHMS".to_owned()],
                ..DiscoveryOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            feed_ignored.state,
            DiscoveryScanState::EmptyNoMatches {
                scanned_companies: 2
            }
        );
        assert!(feed_ignored.candidates.is_empty());

        // Personal workbench files must NOT exist after discovery, demo, or ignore.
        assert!(!paths.watchlist_path().exists());
        assert!(!paths.dossiers_dir().exists());
        assert!(!paths.journal_path().exists());
        assert!(!paths.lake_db_path().exists());

        // Personal workbench files must remain absent even when an existing DuckDB lakehouse is opened read-only.
        let lake = LakeDb::open(&paths).unwrap();
        drop(lake);
        assert!(paths.lake_db_path().exists());
        let feed_with_db =
            build_discovery_feed(&paths, None, &DiscoveryOptions::default()).unwrap();
        assert_eq!(feed_with_db.state, DiscoveryScanState::NotStarted);
        assert!(!paths.watchlist_path().exists());
        assert!(!paths.dossiers_dir().exists());
        assert!(!paths.journal_path().exists());

        let _ = fs::remove_dir_all(&paths.repo_root);
    }
}

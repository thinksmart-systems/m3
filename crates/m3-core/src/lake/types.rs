use crate::model::{Bucket, ValuationAssumptions, WarningFlag, serde_decimal, serde_decimal_opt};
use anyhow::Result;
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
    sync::atomic::AtomicU64,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncWatermark {
    pub source_key: String,
    pub cursor: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub synced_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UniverseSortBy {
    #[default]
    QualityScore,
    Roic5yAvg,
    StrictFcfYield,
    DistanceToStrike,
    ShareChange3y,
    SbcToOcf,
    LatestPrice,
    StrikePrice,
    WarningsCount,
    Ticker,
    Name,
    Sic,
    StrictOwnerEarnings,
}

impl FromStr for UniverseSortBy {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "quality" | "quality_score" => Ok(Self::QualityScore),
            "roic" | "roic_5y" | "roic_5y_avg" | "roic_5y_avg_pct" => Ok(Self::Roic5yAvg),
            "fcf" | "fcf_yield" | "strict_fcf_yield" | "strict_fcf_yield_pct" => {
                Ok(Self::StrictFcfYield)
            }
            "distance" | "distance_to_strike" | "distance_to_strike_pct" => {
                Ok(Self::DistanceToStrike)
            }
            "share_change" | "share_change_3y" | "share_change_3y_pct" => Ok(Self::ShareChange3y),
            "sbc" | "sbc_ocf" | "sbc_to_ocf" | "sbc_to_ocf_pct" => Ok(Self::SbcToOcf),
            "price" | "latest_price" => Ok(Self::LatestPrice),
            "strike" | "strike_price" => Ok(Self::StrikePrice),
            "warnings" | "warnings_count" => Ok(Self::WarningsCount),
            "ticker" => Ok(Self::Ticker),
            "name" => Ok(Self::Name),
            "sic" => Ok(Self::Sic),
            "oe" | "strict_oe" | "strict_owner_earnings" => Ok(Self::StrictOwnerEarnings),
            other => anyhow::bail!(
                "unknown sort column '{other}'; expected quality|roic|fcf_yield|distance|share_change|sbc_ocf|price|strike|warnings|ticker|name|sic|oe"
            ),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UniverseFilter {
    #[serde(default, with = "serde_decimal_opt")]
    pub min_roic_5y: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub max_sbc_to_ocf: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub max_share_change_3y: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub max_net_debt_to_oe: Option<Decimal>,
    #[serde(default)]
    pub min_years_of_data: Option<usize>,
    pub exclude_financials: bool,
    pub positive_strict_oe_only: bool,
    pub in_price_pool_only: bool,
    pub strike_zone_only: bool,
    #[serde(default)]
    pub query: Option<String>,
    pub sort_by: UniverseSortBy,
    pub sort_asc: bool,
    pub limit: usize,
}

impl Default for UniverseFilter {
    fn default() -> Self {
        Self {
            min_roic_5y: None,
            max_sbc_to_ocf: None,
            max_share_change_3y: None,
            max_net_debt_to_oe: None,
            min_years_of_data: None,
            exclude_financials: true,
            positive_strict_oe_only: false,
            in_price_pool_only: false,
            strike_zone_only: false,
            query: None,
            sort_by: UniverseSortBy::QualityScore,
            sort_asc: false,
            limit: 200,
        }
    }
}

pub(crate) type AssumptionsStateMap = HashMap<String, (String, u64)>;

pub(crate) struct PriceSyncCommit<'a> {
    pub(crate) prices: &'a [LakePriceDailyRow],
    pub(crate) updated_rows: &'a [QuoteSnapshotUpdate],
    pub(crate) expected_assumptions_digests: &'a HashMap<String, String>,
    pub(crate) expected_assumptions_revs: &'a HashMap<String, u64>,
    pub(crate) watermarks: &'a [SyncWatermark],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UniverseRow {
    pub ticker: String,
    pub cik: String,
    pub name: String,
    pub exchange: String,
    pub sic: Option<u32>,
    pub sic_description: Option<String>,
    pub is_financial: bool,
    pub latest_filing_end: Option<String>,
    pub years_of_data: usize,
    #[serde(with = "serde_decimal")]
    pub quality_score: Decimal,
    pub in_price_pool: bool,
    pub in_watchlist: bool,
    pub bucket_opt: Option<Bucket>,
    #[serde(default, with = "serde_decimal_opt")]
    pub latest_price: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strike_price: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub distance_to_strike_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strict_fcf_yield_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub roic_5y_avg_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub roic_5y_stddev_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub gross_margin_5y_avg_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub gross_margin_5y_stddev_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub share_change_3y_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub sbc_to_ocf_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub net_debt_to_oe: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strict_owner_earnings: Option<Decimal>,
    pub warnings_count: usize,
    pub warnings_json: String,
    pub raw_sha256: Option<String>,
}

impl UniverseRow {
    pub fn parsed_warnings(&self) -> Vec<WarningFlag> {
        if self.warnings_json.trim().is_empty() {
            return Vec::new();
        }
        serde_json::from_str(&self.warnings_json).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LakeAnnualRow {
    pub cik: String,
    pub ticker: String,
    pub fiscal_year: i32,
    pub label: String,
    pub period_end: String,
    pub filed: Option<String>,
    #[serde(with = "serde_decimal")]
    pub revenue: Decimal,
    #[serde(with = "serde_decimal")]
    pub gross_profit: Decimal,
    #[serde(default, with = "serde_decimal_opt")]
    pub gross_margin_pct: Option<Decimal>,
    #[serde(with = "serde_decimal")]
    pub ebit: Decimal,
    #[serde(default, with = "serde_decimal_opt")]
    pub nopat: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub invested_capital: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub roic_pct: Option<Decimal>,
    pub roic_note: Option<String>,
    #[serde(default, with = "serde_decimal_opt")]
    pub roic_total_capital_pct: Option<Decimal>,
    #[serde(with = "serde_decimal")]
    pub ocf: Decimal,
    #[serde(with = "serde_decimal")]
    pub capex: Decimal,
    #[serde(with = "serde_decimal")]
    pub fcf: Decimal,
    #[serde(default, with = "serde_decimal_opt")]
    pub sbc: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strict_owner_earnings: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub sbc_to_ocf_pct: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub buybacks: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub cash_and_st: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub total_debt: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub net_debt: Option<Decimal>,
    #[serde(with = "serde_decimal")]
    pub equity: Decimal,
    #[serde(with = "serde_decimal")]
    pub diluted_shares: Decimal,
    #[serde(with = "serde_decimal")]
    pub ending_shares: Decimal,
    pub raw_sha256: String,
    pub provenance_json: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UniverseSummary {
    pub total_companies: usize,
    pub parsed_financial_companies: usize,
    pub non_financial_companies: usize,
    pub quality_pool_count: usize,
    pub priced_count: usize,
    pub strike_zone_count: usize,
    pub last_sec_sync_ms: Option<u64>,
    pub last_price_sync_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerComparison {
    pub target: UniverseRow,
    pub sic_group: String,
    pub peer_count: usize,
    #[serde(default, with = "serde_decimal_opt")]
    pub roic_percentile: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub gross_margin_percentile: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub strict_fcf_yield_percentile: Option<Decimal>,
    pub top_peers: Vec<UniverseRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UniverseDrawerDetails {
    pub row: UniverseRow,
    pub annuals: Vec<LakeAnnualRow>,
    pub peers: Option<PeerComparison>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UniverseViewSnapshot {
    pub summary: UniverseSummary,
    pub rows: Vec<UniverseRow>,
    pub selected_details: Option<UniverseDrawerDetails>,
    pub strike_zone_ciks: HashSet<String>,
}

pub(crate) struct PrevSecLakeSnapshot {
    pub all_ciks: HashSet<String>,
    pub parsed_ciks: HashSet<String>,
    pub ttm_ciks: HashSet<String>,
    pub classified_sic_ciks: HashSet<String>,
    pub sic_map: HashMap<String, (Option<u32>, Option<String>)>,
    pub parsed_rows: HashMap<String, UniverseRow>,
    pub extractor_versions: HashMap<String, u32>,
    pub annual_period_ends: HashMap<String, Vec<String>>,
    pub ttm_period_ends: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct LakeCompanyRow {
    pub cik: String,
    pub ticker: String,
    pub name: String,
    pub exchange: String,
    pub sic: Option<u32>,
    pub sic_description: Option<String>,
    pub is_financial: bool,
    pub is_active: bool,
}

#[derive(Debug, Clone)]
pub struct LakeTtmRow {
    pub cik: String,
    pub ticker: String,
    pub label: String,
    pub period_end: String,
    pub revenue: Decimal,
    pub gross_profit: Decimal,
    pub gross_margin_pct: Option<Decimal>,
    pub ebit: Decimal,
    pub nopat: Option<Decimal>,
    pub invested_capital: Option<Decimal>,
    pub roic_pct: Option<Decimal>,
    pub roic_note: Option<String>,
    pub roic_total_capital_pct: Option<Decimal>,
    pub ocf: Decimal,
    pub capex: Decimal,
    pub fcf: Decimal,
    pub sbc: Option<Decimal>,
    pub strict_owner_earnings: Option<Decimal>,
    pub sbc_to_ocf_pct: Option<Decimal>,
    pub buybacks: Option<Decimal>,
    pub cash_and_st: Option<Decimal>,
    pub total_debt: Option<Decimal>,
    pub net_debt: Option<Decimal>,
    pub equity: Decimal,
    pub diluted_shares: Decimal,
    pub ytd_period_label: String,
    pub ytd_start: String,
    pub ytd_end: String,
    pub ytd_revenue: Option<Decimal>,
    pub ytd_ocf: Option<Decimal>,
    pub ytd_capex: Option<Decimal>,
    pub ytd_sbc: Option<Decimal>,
    pub ytd_buybacks: Option<Decimal>,
    pub latest_quarter_label: Option<String>,
    pub latest_quarter_ocf: Option<Decimal>,
    pub latest_quarter_capex: Option<Decimal>,
    pub raw_sha256: String,
    pub provenance_json: String,
}

#[derive(Debug, Clone)]
pub struct LakePriceDailyRow {
    pub symbol: String,
    pub trade_date: String,
    pub price: Decimal,
    pub previous_close: Option<Decimal>,
    pub currency: String,
    pub exchange: String,
    pub market_time_ms: Option<u64>,
    pub fetched_at_ms: u64,
    pub source_url: String,
}

#[derive(Debug, Clone)]
pub struct QuoteSnapshotUpdate {
    pub cik: String,
    pub expected_ticker: String,
    pub expected_raw_sha256: Option<String>,
    pub expected_latest_filing_end: Option<String>,
    pub expected_basis_period_end: Option<String>,
    pub quote_market_time_ms: Option<u64>,
    pub quote_fetched_at_ms: u64,
    pub latest_price: Option<Decimal>,
    pub strike_price: Option<Decimal>,
    pub distance_to_strike_pct: Option<Decimal>,
    pub strict_fcf_yield_pct: Option<Decimal>,
}

pub(super) mod lake_decimal {
    use super::*;

    pub fn serialize<S>(value: &Decimal, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.normalize().to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Decimal, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = Box::<serde_json::value::RawValue>::deserialize(deserializer)?;
        crate::model::parse_raw_json_decimal_token(raw.get())
            .map_err(de::Error::custom)?
            .ok_or_else(|| de::Error::custom("expected non-null decimal value"))
    }
}

pub(super) mod lake_decimal_opt {
    use super::*;

    pub fn serialize<S>(value: &Option<Decimal>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(v) => serializer.serialize_str(&v.normalize().to_string()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Decimal>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw_opt = Option::<Box<serde_json::value::RawValue>>::deserialize(deserializer)?;
        let Some(raw) = raw_opt else {
            return Ok(None);
        };
        crate::model::parse_raw_json_decimal_token(raw.get()).map_err(de::Error::custom)
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct AnnualExactDecimals {
    #[serde(with = "lake_decimal")]
    pub(super) revenue: Decimal,
    #[serde(with = "lake_decimal")]
    pub(super) gross_profit: Decimal,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) gross_margin_pct: Option<Decimal>,
    #[serde(with = "lake_decimal")]
    pub(super) ebit: Decimal,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) nopat: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) invested_capital: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) roic_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) roic_total_capital_pct: Option<Decimal>,
    #[serde(with = "lake_decimal")]
    pub(super) ocf: Decimal,
    #[serde(with = "lake_decimal")]
    pub(super) capex: Decimal,
    #[serde(with = "lake_decimal")]
    pub(super) fcf: Decimal,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) sbc: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) strict_owner_earnings: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) sbc_to_ocf_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) buybacks: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) cash_and_st: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) total_debt: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) net_debt: Option<Decimal>,
    #[serde(with = "lake_decimal")]
    pub(super) equity: Decimal,
    #[serde(with = "lake_decimal")]
    pub(super) diluted_shares: Decimal,
    #[serde(with = "lake_decimal")]
    pub(super) ending_shares: Decimal,
}

#[derive(Serialize, Deserialize)]
pub(super) struct TtmExactDecimals {
    #[serde(with = "lake_decimal")]
    pub(super) revenue: Decimal,
    #[serde(with = "lake_decimal")]
    pub(super) gross_profit: Decimal,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) gross_margin_pct: Option<Decimal>,
    #[serde(with = "lake_decimal")]
    pub(super) ebit: Decimal,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) nopat: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) invested_capital: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) roic_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) roic_total_capital_pct: Option<Decimal>,
    #[serde(with = "lake_decimal")]
    pub(super) ocf: Decimal,
    #[serde(with = "lake_decimal")]
    pub(super) capex: Decimal,
    #[serde(with = "lake_decimal")]
    pub(super) fcf: Decimal,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) sbc: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) strict_owner_earnings: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) sbc_to_ocf_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) buybacks: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) cash_and_st: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) total_debt: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) net_debt: Option<Decimal>,
    #[serde(with = "lake_decimal")]
    pub(super) equity: Decimal,
    #[serde(with = "lake_decimal")]
    pub(super) diluted_shares: Decimal,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) ytd_revenue: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) ytd_ocf: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) ytd_capex: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) ytd_sbc: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) ytd_buybacks: Option<Decimal>,
    #[serde(default)]
    pub(super) latest_quarter_label: Option<String>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) latest_quarter_ocf: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) latest_quarter_capex: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParquetFileManifestEntry {
    pub file: String,
    #[serde(default)]
    pub rel_path: String,
    pub rows: usize,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParquetExportManifest {
    pub schema_version: u32,
    pub generation_id: String,
    #[serde(default)]
    pub generation_dir: String,
    pub exported_at_ms: u64,
    pub files: Vec<ParquetFileManifestEntry>,
}

pub(super) static PARQUET_GEN_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) const STRIKE_SIGNAL_MAX_AGE_DAYS: i64 = 7;
pub(super) const STRIKE_SIGNAL_MAX_FUTURE_SKEW_MS: u64 = 36 * 3_600_000;
pub(crate) const WM_SEC_EXTRACTOR_VERSION: &str = "sec_extractor_version";
pub(crate) const WM_SEC_GENERATION: &str = "sec_lake_generation";
pub(crate) const WM_SEC_INPUT_GEN: &str = "sec_input_generation";
pub(crate) const WM_ASSUMPTIONS_REV: &str = "assumptions_revision";
pub(crate) const SEC_LAKE_EXTRACTOR_VERSION: &str = "14";
pub(crate) const SEC_LAKE_EXTRACTOR_VERSION_NUM: u32 = 14;

pub(crate) struct SecGenerationExpectations<'a> {
    pub expected_prev_sec_gen: Option<Option<(u64, u64)>>,
    pub expected_prev_assumptions_rev: Option<u64>,
    pub batch_synced_at_ms: u64,
    pub post_parse_watchlist: Option<Option<&'a crate::model::WatchlistFile>>,
    pub recompute_prices_top: Option<usize>,
    pub refreshed_disk_quotes: &'a HashMap<String, crate::model::PriceSnapshot>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SecSnapshotMeta {
    pub quote_market_time_ms: Option<u64>,
    pub quote_fetched_at_ms: Option<u64>,
    pub assumptions_digest: Option<String>,
    pub assumptions: Option<ValuationAssumptions>,
    pub extractor_version: u32,
    pub quality_score_override: Option<Decimal>,
}

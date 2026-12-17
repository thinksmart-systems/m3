use super::{
    AnnualExactDecimals, LakeAnnualRow, TtmExactDecimals, UniverseExactDecimals, UniverseFilter,
    UniverseRow, UniverseSortBy, decode_universe_exact_bytes, encode_universe_exact,
};
use crate::model::{AnnualMetricRow, Bucket};
use anyhow::Result;
use duckdb::{ToSql, types::ValueRef};
use rust_decimal::Decimal;
use std::cmp::Ordering;

pub(super) fn universe_primary_sort_sql(sort_by: UniverseSortBy, sort_asc: bool) -> String {
    let dir = if sort_asc { "ASC" } else { "DESC" };
    match sort_by {
        UniverseSortBy::QualityScore => format!("quality_score {dir} NULLS LAST"),
        UniverseSortBy::Roic5yAvg => format!("roic_5y_avg_pct {dir} NULLS LAST"),
        UniverseSortBy::StrictFcfYield => format!("strict_fcf_yield_pct {dir} NULLS LAST"),
        UniverseSortBy::DistanceToStrike => format!("distance_to_strike_pct {dir} NULLS LAST"),
        UniverseSortBy::ShareChange3y => format!("share_change_3y_pct {dir} NULLS LAST"),
        UniverseSortBy::SbcToOcf => format!("sbc_to_ocf_pct {dir} NULLS LAST"),
        UniverseSortBy::LatestPrice => format!("latest_price {dir} NULLS LAST"),
        UniverseSortBy::StrikePrice => format!("strike_price {dir} NULLS LAST"),
        UniverseSortBy::WarningsCount => format!("warnings_count {dir} NULLS LAST"),
        UniverseSortBy::Ticker => format!("ticker {dir}"),
        UniverseSortBy::Name => format!("name {dir}"),
        UniverseSortBy::Sic => format!("sic {dir} NULLS LAST"),
        UniverseSortBy::StrictOwnerEarnings => {
            format!("strict_owner_earnings {dir} NULLS LAST")
        }
    }
}

pub(super) fn universe_sort_sql(sort_by: UniverseSortBy, sort_asc: bool) -> String {
    let primary = universe_primary_sort_sql(sort_by, sort_asc);
    format!("{primary}, quality_score DESC, ticker ASC")
}

#[derive(PartialEq, Eq)]
pub(super) enum SqlPrimaryTieKey<'a> {
    Dec(&'static str, Option<Decimal>),
    Int(&'static str, Option<i32>),
    Str(&'static str, &'a str),
}

pub(super) fn sql_primary_tie_key(
    row: &UniverseRow,
    sort_by: UniverseSortBy,
) -> SqlPrimaryTieKey<'_> {
    match sort_by {
        UniverseSortBy::QualityScore => {
            SqlPrimaryTieKey::Dec("quality_score", duckdb_dec(row.quality_score, 6, 30))
        }
        UniverseSortBy::Roic5yAvg => {
            SqlPrimaryTieKey::Dec("roic_5y_avg_pct", opt_ratio_dec(row.roic_5y_avg_pct))
        }
        UniverseSortBy::StrictFcfYield => SqlPrimaryTieKey::Dec(
            "strict_fcf_yield_pct",
            opt_ratio_dec(row.strict_fcf_yield_pct),
        ),
        UniverseSortBy::DistanceToStrike => SqlPrimaryTieKey::Dec(
            "distance_to_strike_pct",
            opt_ratio_dec(row.distance_to_strike_pct),
        ),
        UniverseSortBy::ShareChange3y => SqlPrimaryTieKey::Dec(
            "share_change_3y_pct",
            opt_ratio_dec(row.share_change_3y_pct),
        ),
        UniverseSortBy::SbcToOcf => {
            SqlPrimaryTieKey::Dec("sbc_to_ocf_pct", opt_ratio_dec(row.sbc_to_ocf_pct))
        }
        UniverseSortBy::LatestPrice => {
            SqlPrimaryTieKey::Dec("latest_price", opt_money_dec(row.latest_price))
        }
        UniverseSortBy::StrikePrice => {
            SqlPrimaryTieKey::Dec("strike_price", opt_money_dec(row.strike_price))
        }
        UniverseSortBy::WarningsCount => SqlPrimaryTieKey::Int(
            "warnings_count",
            Some(i32::try_from(row.warnings_count).unwrap_or(i32::MAX)),
        ),
        UniverseSortBy::Ticker => SqlPrimaryTieKey::Str("ticker", &row.ticker),
        UniverseSortBy::Name => SqlPrimaryTieKey::Str("name", &row.name),
        UniverseSortBy::Sic => {
            SqlPrimaryTieKey::Int("sic", row.sic.and_then(|v| i32::try_from(v).ok()))
        }
        UniverseSortBy::StrictOwnerEarnings => SqlPrimaryTieKey::Dec(
            "strict_owner_earnings",
            opt_money_dec(row.strict_owner_earnings),
        ),
    }
}

pub(super) fn is_sql_primary_clamped(row: &UniverseRow, sort_by: UniverseSortBy) -> bool {
    match sort_by {
        UniverseSortBy::QualityScore => duckdb_dec(row.quality_score, 6, 30).is_none(),
        UniverseSortBy::Roic5yAvg => {
            row.roic_5y_avg_pct.is_some() && opt_ratio_dec(row.roic_5y_avg_pct).is_none()
        }
        UniverseSortBy::StrictFcfYield => {
            row.strict_fcf_yield_pct.is_some() && opt_ratio_dec(row.strict_fcf_yield_pct).is_none()
        }
        UniverseSortBy::DistanceToStrike => {
            row.distance_to_strike_pct.is_some()
                && opt_ratio_dec(row.distance_to_strike_pct).is_none()
        }
        UniverseSortBy::ShareChange3y => {
            row.share_change_3y_pct.is_some() && opt_ratio_dec(row.share_change_3y_pct).is_none()
        }
        UniverseSortBy::SbcToOcf => {
            row.sbc_to_ocf_pct.is_some() && opt_ratio_dec(row.sbc_to_ocf_pct).is_none()
        }
        UniverseSortBy::LatestPrice => {
            row.latest_price.is_some() && opt_money_dec(row.latest_price).is_none()
        }
        UniverseSortBy::StrikePrice => {
            row.strike_price.is_some() && opt_money_dec(row.strike_price).is_none()
        }
        UniverseSortBy::StrictOwnerEarnings => {
            row.strict_owner_earnings.is_some()
                && opt_money_dec(row.strict_owner_earnings).is_none()
        }
        UniverseSortBy::WarningsCount
        | UniverseSortBy::Ticker
        | UniverseSortBy::Name
        | UniverseSortBy::Sic => false,
    }
}

pub(super) fn sql_primary_tie_filter(
    row: &UniverseRow,
    sort_by: UniverseSortBy,
) -> (String, Option<Box<dyn ToSql>>) {
    match sql_primary_tie_key(row, sort_by) {
        SqlPrimaryTieKey::Dec(col, Some(val)) => (format!("{col} = ?"), Some(Box::new(val))),
        SqlPrimaryTieKey::Dec(col, None) => (format!("{col} IS NULL"), None),
        SqlPrimaryTieKey::Int(col, Some(val)) => (format!("{col} = ?"), Some(Box::new(val))),
        SqlPrimaryTieKey::Int(col, None) => (format!("{col} IS NULL"), None),
        SqlPrimaryTieKey::Str(col, s) => (format!("{col} = ?"), Some(Box::new(s.to_owned()))),
    }
}

pub(super) fn rows_might_tie_on_sql_primary(
    a: &UniverseRow,
    b: &UniverseRow,
    sort_by: UniverseSortBy,
) -> bool {
    sql_primary_tie_key(a, sort_by) == sql_primary_tie_key(b, sort_by)
}

pub(super) fn row_matches_exact_filter(row: &UniverseRow, filter: &UniverseFilter) -> bool {
    if filter.exclude_financials && row.is_financial {
        return false;
    }
    if filter.positive_strict_oe_only
        && !row
            .strict_owner_earnings
            .is_some_and(|oe| oe > Decimal::ZERO)
    {
        return false;
    }
    if filter.in_price_pool_only && !row.in_price_pool {
        return false;
    }
    if filter.strike_zone_only
        && (!row.in_price_pool
            || row.latest_price.is_none()
            || row.strike_price.is_none()
            || !row
                .distance_to_strike_pct
                .is_some_and(|d| d <= Decimal::ZERO))
    {
        return false;
    }
    if let Some(min_years) = filter.min_years_of_data
        && row.years_of_data < min_years
    {
        return false;
    }
    if let Some(min_roic) = filter.min_roic_5y
        && !row.roic_5y_avg_pct.is_some_and(|v| v >= min_roic)
    {
        return false;
    }
    if let Some(max_sbc) = filter.max_sbc_to_ocf
        && !row.sbc_to_ocf_pct.is_some_and(|v| v <= max_sbc)
    {
        return false;
    }
    if let Some(max_share) = filter.max_share_change_3y
        && !row.share_change_3y_pct.is_some_and(|v| v <= max_share)
    {
        return false;
    }
    if let Some(max_nd) = filter.max_net_debt_to_oe
        && !row.net_debt_to_oe.is_some_and(|v| v <= max_nd)
    {
        return false;
    }
    true
}

pub(super) fn cmp_opt_ord<T: Ord>(a: Option<T>, b: Option<T>, asc: bool) -> Ordering {
    match (a, b) {
        (Some(va), Some(vb)) => {
            if asc {
                va.cmp(&vb)
            } else {
                vb.cmp(&va)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

pub(super) fn cmp_opt_desc<T: Ord>(a: Option<T>, b: Option<T>) -> Ordering {
    cmp_opt_ord(a, b, false)
}

pub(super) fn sort_universe_rows(
    rows: &mut [UniverseRow],
    sort_by: UniverseSortBy,
    sort_asc: bool,
) {
    rows.sort_by(|a, b| {
        let primary = match sort_by {
            UniverseSortBy::QualityScore => {
                if sort_asc {
                    a.quality_score.cmp(&b.quality_score)
                } else {
                    b.quality_score.cmp(&a.quality_score)
                }
            }
            UniverseSortBy::Roic5yAvg => {
                cmp_opt_ord(a.roic_5y_avg_pct, b.roic_5y_avg_pct, sort_asc)
            }
            UniverseSortBy::StrictFcfYield => {
                cmp_opt_ord(a.strict_fcf_yield_pct, b.strict_fcf_yield_pct, sort_asc)
            }
            UniverseSortBy::DistanceToStrike => {
                cmp_opt_ord(a.distance_to_strike_pct, b.distance_to_strike_pct, sort_asc)
            }
            UniverseSortBy::ShareChange3y => {
                cmp_opt_ord(a.share_change_3y_pct, b.share_change_3y_pct, sort_asc)
            }
            UniverseSortBy::SbcToOcf => cmp_opt_ord(a.sbc_to_ocf_pct, b.sbc_to_ocf_pct, sort_asc),
            UniverseSortBy::LatestPrice => cmp_opt_ord(a.latest_price, b.latest_price, sort_asc),
            UniverseSortBy::StrikePrice => cmp_opt_ord(a.strike_price, b.strike_price, sort_asc),
            UniverseSortBy::WarningsCount => {
                if sort_asc {
                    a.warnings_count.cmp(&b.warnings_count)
                } else {
                    b.warnings_count.cmp(&a.warnings_count)
                }
            }
            UniverseSortBy::Ticker => {
                if sort_asc {
                    a.ticker.cmp(&b.ticker)
                } else {
                    b.ticker.cmp(&a.ticker)
                }
            }
            UniverseSortBy::Name => {
                if sort_asc {
                    a.name.cmp(&b.name)
                } else {
                    b.name.cmp(&a.name)
                }
            }
            UniverseSortBy::Sic => cmp_opt_ord(a.sic, b.sic, sort_asc),
            UniverseSortBy::StrictOwnerEarnings => {
                cmp_opt_ord(a.strict_owner_earnings, b.strict_owner_earnings, sort_asc)
            }
        };
        primary
            .then_with(|| b.quality_score.cmp(&a.quality_score))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });
}

pub(super) fn compute_exact_percentile<I: Iterator<Item = Decimal>>(
    target: Option<Decimal>,
    peers: I,
) -> Option<Decimal> {
    let target_val = target?;
    let mut le_count = 0usize;
    let mut total = 0usize;
    for v in peers {
        total += 1;
        if v <= target_val {
            le_count += 1;
        }
    }
    if total == 0 {
        return None;
    }
    let pct = (Decimal::from(le_count) * Decimal::from(100)) / Decimal::from(total);
    Some(pct.round_dp(2))
}

pub(super) fn annual_to_metric_row(a: LakeAnnualRow) -> AnnualMetricRow {
    AnnualMetricRow {
        label: a.label,
        period_end: a.period_end,
        revenue: a.revenue,
        gross_profit: a.gross_profit,
        gross_margin_pct: a.gross_margin_pct,
        ebit: a.ebit,
        nopat: a.nopat,
        invested_capital: a.invested_capital,
        roic_pct: a.roic_pct,
        roic_note: a.roic_note,
        roic_total_capital_pct: a.roic_total_capital_pct,
        ocf: a.ocf,
        capex: a.capex,
        fcf: a.fcf,
        sbc: a.sbc,
        strict_owner_earnings: a.strict_owner_earnings,
        sbc_to_ocf_pct: a.sbc_to_ocf_pct,
        buybacks: a.buybacks,
        cash_and_st: a.cash_and_st,
        total_debt: a.total_debt,
        net_debt: a.net_debt,
        equity: a.equity,
        diluted_shares: a.diluted_shares,
    }
}

pub(super) fn read_ttm_metric_row(
    row: &duckdb::Row<'_>,
) -> duckdb::Result<(String, AnnualMetricRow, String)> {
    let cik: String = row.get(0)?;
    let label: String = row.get(1)?;
    let period_end: String = row.get(2)?;
    let exact_json: String = row.get(24)?;
    let provenance_json: String = row.get(25)?;
    let exact_opt: Option<TtmExactDecimals> = (!exact_json.is_empty())
        .then(|| serde_json::from_str(&exact_json).ok())
        .flatten();

    let metric = if let Some(ex) = exact_opt {
        AnnualMetricRow {
            label,
            period_end,
            revenue: ex.revenue,
            gross_profit: ex.gross_profit,
            gross_margin_pct: ex.gross_margin_pct,
            ebit: ex.ebit,
            nopat: ex.nopat,
            invested_capital: ex.invested_capital,
            roic_pct: ex.roic_pct,
            roic_note: row.get(10)?,
            roic_total_capital_pct: ex.roic_total_capital_pct,
            ocf: ex.ocf,
            capex: ex.capex,
            fcf: ex.fcf,
            sbc: ex.sbc,
            strict_owner_earnings: ex.strict_owner_earnings,
            sbc_to_ocf_pct: ex.sbc_to_ocf_pct,
            buybacks: ex.buybacks,
            cash_and_st: ex.cash_and_st,
            total_debt: ex.total_debt,
            net_debt: ex.net_debt,
            equity: ex.equity,
            diluted_shares: ex.diluted_shares,
        }
    } else {
        let nopat: Option<Decimal> = row.get(7)?;
        let invested_capital: Option<Decimal> = row.get(8)?;
        let sbc: Option<Decimal> = row.get(15)?;
        let strict_owner_earnings: Option<Decimal> = row.get(16)?;
        let buybacks: Option<Decimal> = row.get(18)?;
        let total_debt: Option<Decimal> = row.get(20)?;
        let net_debt: Option<Decimal> = row.get(21)?;
        AnnualMetricRow {
            label,
            period_end,
            revenue: row.get(3)?,
            gross_profit: row.get(4)?,
            gross_margin_pct: row.get(5)?,
            ebit: row.get(6)?,
            nopat,
            invested_capital,
            roic_pct: row.get(9)?,
            roic_note: row.get(10)?,
            roic_total_capital_pct: row.get(11)?,
            ocf: row.get(12)?,
            capex: row.get(13)?,
            fcf: row.get(14)?,
            sbc,
            strict_owner_earnings,
            sbc_to_ocf_pct: row.get(17)?,
            buybacks,
            cash_and_st: row.get(19)?,
            total_debt,
            net_debt,
            equity: row.get(22)?,
            diluted_shares: row.get(23)?,
        }
    };
    Ok((cik, metric, provenance_json))
}

pub(super) fn serialize_universe_exact(
    u: &UniverseRow,
    quote_market_time_ms: Option<u64>,
) -> Result<String> {
    let exact = UniverseExactDecimals {
        quality_score: u.quality_score,
        latest_price: u.latest_price,
        strike_price: u.strike_price,
        distance_to_strike_pct: u.distance_to_strike_pct,
        strict_fcf_yield_pct: u.strict_fcf_yield_pct,
        quote_market_time_ms,
        roic_5y_avg_pct: u.roic_5y_avg_pct,
        roic_5y_stddev_pct: u.roic_5y_stddev_pct,
        gross_margin_5y_avg_pct: u.gross_margin_5y_avg_pct,
        gross_margin_5y_stddev_pct: u.gross_margin_5y_stddev_pct,
        share_change_3y_pct: u.share_change_3y_pct,
        sbc_to_ocf_pct: u.sbc_to_ocf_pct,
        net_debt_to_oe: u.net_debt_to_oe,
        strict_owner_earnings: u.strict_owner_earnings,
    };
    Ok(encode_universe_exact(&exact))
}

pub(crate) fn read_universe_row(row: &duckdb::Row<'_>) -> duckdb::Result<UniverseRow> {
    let sic_opt: Option<i32> = row.get(4)?;
    let years_i32: i32 = row.get(8)?;
    let bucket_opt = match row.get_ref(12)? {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok().and_then(str_to_bucket),
        _ => None,
    };
    let warn_i32: i32 = row.get(25)?;
    let exact_opt: Option<UniverseExactDecimals> = match row.get_ref(28)? {
        ValueRef::Text(bytes) if !bytes.is_empty() => decode_universe_exact_bytes(bytes),
        _ => None,
    };

    let (
        quality_score,
        latest_price,
        strike_price,
        distance_to_strike_pct,
        strict_fcf_yield_pct,
        roic_5y_avg_pct,
        roic_5y_stddev_pct,
        gross_margin_5y_avg_pct,
        gross_margin_5y_stddev_pct,
        share_change_3y_pct,
        sbc_to_ocf_pct,
        net_debt_to_oe,
        strict_owner_earnings,
    ) = if let Some(ex) = exact_opt {
        (
            ex.quality_score,
            ex.latest_price,
            ex.strike_price,
            ex.distance_to_strike_pct,
            ex.strict_fcf_yield_pct,
            ex.roic_5y_avg_pct,
            ex.roic_5y_stddev_pct,
            ex.gross_margin_5y_avg_pct,
            ex.gross_margin_5y_stddev_pct,
            ex.share_change_3y_pct,
            ex.sbc_to_ocf_pct,
            ex.net_debt_to_oe,
            ex.strict_owner_earnings,
        )
    } else {
        (
            row.get(9)?,
            row.get(13)?,
            row.get(14)?,
            row.get(15)?,
            row.get(16)?,
            row.get(17)?,
            row.get(18)?,
            row.get(19)?,
            row.get(20)?,
            row.get(21)?,
            row.get(22)?,
            row.get(23)?,
            row.get(24)?,
        )
    };

    Ok(UniverseRow {
        ticker: row.get(0)?,
        cik: row.get(1)?,
        name: row.get(2)?,
        exchange: row.get(3)?,
        sic: sic_opt.and_then(|v| u32::try_from(v).ok()),
        sic_description: row.get(5)?,
        is_financial: row.get(6)?,
        latest_filing_end: row.get(7)?,
        years_of_data: usize::try_from(years_i32.max(0)).unwrap_or(0),
        quality_score,
        in_price_pool: row.get(10)?,
        in_watchlist: row.get(11)?,
        bucket_opt,
        latest_price,
        strike_price,
        distance_to_strike_pct,
        strict_fcf_yield_pct,
        roic_5y_avg_pct,
        roic_5y_stddev_pct,
        gross_margin_5y_avg_pct,
        gross_margin_5y_stddev_pct,
        share_change_3y_pct,
        sbc_to_ocf_pct,
        net_debt_to_oe,
        strict_owner_earnings,
        warnings_count: usize::try_from(warn_i32.max(0)).unwrap_or(0),
        warnings_json: row.get(26)?,
        raw_sha256: row.get(27)?,
    })
}

pub(super) fn read_annual_row(row: &duckdb::Row<'_>) -> duckdb::Result<LakeAnnualRow> {
    let exact_json: String = row.get(30)?;
    let exact_opt: Option<AnnualExactDecimals> = (!exact_json.is_empty())
        .then(|| serde_json::from_str(&exact_json).ok())
        .flatten();

    let (
        revenue,
        gross_profit,
        gross_margin_pct,
        ebit,
        nopat,
        invested_capital,
        roic_pct,
        roic_total_capital_pct,
        ocf,
        capex,
        fcf,
        sbc,
        strict_owner_earnings,
        sbc_to_ocf_pct,
        buybacks,
        cash_and_st,
        total_debt,
        net_debt,
        equity,
        diluted_shares,
        ending_shares,
    ) = if let Some(ex) = exact_opt {
        (
            ex.revenue,
            ex.gross_profit,
            ex.gross_margin_pct,
            ex.ebit,
            ex.nopat,
            ex.invested_capital,
            ex.roic_pct,
            ex.roic_total_capital_pct,
            ex.ocf,
            ex.capex,
            ex.fcf,
            ex.sbc,
            ex.strict_owner_earnings,
            ex.sbc_to_ocf_pct,
            ex.buybacks,
            ex.cash_and_st,
            ex.total_debt,
            ex.net_debt,
            ex.equity,
            ex.diluted_shares,
            ex.ending_shares,
        )
    } else {
        let nopat_sql: Option<Decimal> = row.get(10)?;
        let ic_sql: Option<Decimal> = row.get(11)?;
        let sbc_sql: Option<Decimal> = row.get(18)?;
        let oe_sql: Option<Decimal> = row.get(19)?;
        let buybacks_sql: Option<Decimal> = row.get(21)?;
        let debt_sql: Option<Decimal> = row.get(23)?;
        let net_debt_sql: Option<Decimal> = row.get(24)?;
        (
            row.get(6)?,
            row.get(7)?,
            row.get(8)?,
            row.get(9)?,
            nopat_sql,
            ic_sql,
            row.get(12)?,
            row.get(14)?,
            row.get(15)?,
            row.get(16)?,
            row.get(17)?,
            sbc_sql,
            oe_sql,
            row.get(20)?,
            buybacks_sql,
            row.get(22)?,
            debt_sql,
            net_debt_sql,
            row.get(25)?,
            row.get(26)?,
            row.get(27)?,
        )
    };

    Ok(LakeAnnualRow {
        cik: row.get(0)?,
        ticker: row.get(1)?,
        fiscal_year: row.get(2)?,
        label: row.get(3)?,
        period_end: row.get(4)?,
        filed: row.get(5)?,
        revenue,
        gross_profit,
        gross_margin_pct,
        ebit,
        nopat,
        invested_capital,
        roic_pct,
        roic_note: row.get(13)?,
        roic_total_capital_pct,
        ocf,
        capex,
        fcf,
        sbc,
        strict_owner_earnings,
        sbc_to_ocf_pct,
        buybacks,
        cash_and_st,
        total_debt,
        net_debt,
        equity,
        diluted_shares,
        ending_shares,
        raw_sha256: row.get(28)?,
        provenance_json: row.get(29)?,
    })
}

pub(super) fn bucket_to_str(b: Bucket) -> &'static str {
    match b {
        Bucket::Core => "core",
        Bucket::Watch => "watch",
        Bucket::Out => "out",
        Bucket::TooHard => "too_hard",
    }
}

pub(super) fn str_to_bucket(s: &str) -> Option<Bucket> {
    match s.trim().to_ascii_lowercase().as_str() {
        "core" | "in" => Some(Bucket::Core),
        "watch" => Some(Bucket::Watch),
        "out" => Some(Bucket::Out),
        "too_hard" => Some(Bucket::TooHard),
        _ => None,
    }
}

pub(crate) fn escape_sql_literal(s: &str) -> String {
    s.replace('\'', "''")
}

pub(super) fn duckdb_dec(d: Decimal, scale: u32, max_int_digits: u32) -> Option<Decimal> {
    let rounded = d.round_dp(scale);
    if let Some(pow) = 10i128.checked_pow(max_int_digits)
        && let Ok(limit) = Decimal::try_from_i128_with_scale(pow, 0)
        && rounded.abs() >= limit
    {
        return None;
    }
    Some(rounded)
}

pub(crate) fn round_for_sql(d: Decimal, scale: u32) -> Decimal {
    d.round_dp(scale)
}

pub(super) fn money_dec(d: Decimal) -> Decimal {
    duckdb_dec(d, 6, 30).unwrap_or(Decimal::ZERO)
}

pub(super) fn opt_money_dec(d: Option<Decimal>) -> Option<Decimal> {
    d.and_then(|v| duckdb_dec(v, 6, 30))
}

pub(super) fn opt_ratio_dec(d: Option<Decimal>) -> Option<Decimal> {
    d.and_then(|v| duckdb_dec(v, 10, 26))
}

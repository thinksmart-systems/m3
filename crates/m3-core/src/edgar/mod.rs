#![deny(clippy::float_arithmetic)]

use crate::{
    domain_types::{Cik, Ticker},
    model::RawCompanyFactsSummary,
    store,
};
use anyhow::{Context, Result, ensure};
use reqwest::blocking::Client;
use rust_decimal::Decimal;
use serde_json::Value;
use std::{fs, path::Path, time::Duration};

pub const SEC_FACTS_SCHEMA_VERSION: u32 = 1;
pub const SEC_EXTRACTOR_VERSION: u32 = 14;
pub(crate) const UNRESOLVED_CANONICAL_TICKER: &str = "__UNRESOLVED__";
pub(crate) const MAX_ANNUAL_YEARS: usize = 8;

mod cash;
mod debt;
mod extract;
pub mod rate_limit;
mod tags;
mod ttm;

#[cfg(test)]
mod tests;

pub use extract::parse_companyfacts_bytes;
pub(crate) use extract::{hex_digest, is_annual_period_coverage_regression};

#[derive(Debug, Clone)]
pub(super) struct FactItem {
    pub(super) tag: String,
    pub(super) start: Option<String>,
    pub(super) end: String,
    pub(super) end_days: i64,
    pub(super) duration_days: Option<i64>,
    pub(super) val: Decimal,
    pub(super) filed: String,
    pub(super) fp: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct PickedValue {
    pub(super) val: Decimal,
    pub(super) tag: String,
    pub(super) filed: String,
    pub(super) period_end: String,
    pub(super) note: Option<String>,
}

pub const DEFAULT_SEC_USER_AGENT: &str = "ThinkSmart-M3/0.6 (contact@thinksmart.systems)";

static WARN_DEFAULT_SEC_UA: std::sync::Once = std::sync::Once::new();

pub fn sec_user_agent() -> String {
    if let Ok(raw) = std::env::var("M3_SEC_USER_AGENT") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    WARN_DEFAULT_SEC_UA.call_once(|| {
        tracing::warn!(
            default_user_agent = DEFAULT_SEC_USER_AGENT,
            "M3_SEC_USER_AGENT is unset; using fallback ThinkSmart-M3 contact User-Agent. \
             Set M3_SEC_USER_AGENT=\"YourName your@email.com\" for SEC EDGAR Fair Access compliance."
        );
    });
    DEFAULT_SEC_USER_AGENT.to_owned()
}

pub fn sec_http_client() -> Result<Client> {
    Client::builder()
        .user_agent(sec_user_agent())
        .timeout(Duration::from_secs(20))
        .build()
        .context("failed to build SEC HTTP client")
}

pub(crate) fn has_share_magnitude_mismatch(a: Decimal, b: Decimal) -> bool {
    a > Decimal::ZERO
        && b > Decimal::ZERO
        && (a >= b * Decimal::from(4) || b >= a * Decimal::from(4))
}

/// Parses a strict Gregorian `YYYY-MM-DD` date into days since Unix epoch (`1970-01-01`).
///
/// Rejects impossible calendar dates such as `2025-02-31` or `2025-02-29`.
pub fn parse_date_days(iso: &str) -> Result<i64> {
    use chrono::{Datelike as _, NaiveDate};

    const UNIX_EPOCH_CE_DAYS: i64 = 719_163;

    let parts: Vec<&str> = iso.trim().split('-').collect();
    ensure!(parts.len() == 3, "invalid ISO date: {iso}");
    let year: i32 = parts[0]
        .parse()
        .with_context(|| format!("bad year in {iso}"))?;
    let month: u32 = parts[1]
        .parse()
        .with_context(|| format!("bad month in {iso}"))?;
    let day: u32 = parts[2]
        .parse()
        .with_context(|| format!("bad day in {iso}"))?;
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .with_context(|| format!("invalid calendar date: {iso}"))?;
    Ok(i64::from(date.num_days_from_ce()) - UNIX_EPOCH_CE_DAYS)
}

/// Parses and normalizes a raw SEC CIK input (tolerating optional `CIK` prefixes or punctuation)
/// into a validated 10-digit [`Cik`] newtype.
pub fn parse_cik(raw: &str) -> Result<Cik> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    Cik::parse(&digits).map_err(|_| anyhow::anyhow!("invalid CIK: {raw}"))
}

pub fn normalize_cik(raw: &str) -> Result<String> {
    parse_cik(raw).map(Cik::into_inner)
}

const SEC_COMPANY_TICKERS_V1_URL: &str = "https://www.sec.gov/files/company_tickers.json";

pub(crate) fn ensure_v1_tickers_cache(
    client: &Client,
    cache_path: &Path,
    refresh: bool,
) -> Result<Vec<u8>> {
    ensure_v1_tickers_cache_with_url(client, cache_path, refresh, SEC_COMPANY_TICKERS_V1_URL)
}

pub(crate) fn ensure_v1_tickers_cache_with_url(
    client: &Client,
    cache_path: &Path,
    refresh: bool,
    url: &str,
) -> Result<Vec<u8>> {
    if cache_path.exists() && !refresh {
        return fs::read(cache_path).with_context(|| format!("read {}", cache_path.display()));
    }
    let resp = rate_limit::send_sec_get(client, url, "SEC company_tickers.json")?;
    let raw = resp
        .bytes()
        .context("read SEC company_tickers body")?
        .to_vec();
    validate_company_tickers_v1_json(&raw)?;
    store::write_atomic(cache_path, &raw)?;
    Ok(raw)
}

pub(crate) fn canonical_ticker_for_cik_from_v1_bytes(
    bytes: &[u8],
    norm_cik: &str,
) -> Option<String> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let map = root.as_object()?;
    let mut entries: Vec<(usize, String, String)> = Vec::new();
    for (idx_key, entry) in map {
        let entry_cik = if let Some(n) = entry["cik_str"].as_u64() {
            format!("{n:010}")
        } else if let Some(s) = entry["cik_str"].as_str() {
            let Ok(n) = normalize_cik(s) else {
                continue;
            };
            n
        } else {
            continue;
        };
        if entry_cik != norm_cik {
            continue;
        }
        let Some(ticker) = entry["ticker"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_uppercase())
        else {
            continue;
        };
        let title = entry["title"]
            .as_str()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let rank = idx_key.parse::<usize>().unwrap_or(usize::MAX);
        entries.push((rank, ticker, title));
    }
    if entries.is_empty() {
        return None;
    }
    entries.sort_by_key(|(rank, _, _)| *rank);
    let siblings: Vec<String> = entries.iter().map(|(_, t, _)| t.clone()).collect();
    entries
        .into_iter()
        .min_by_key(|(rank, ticker, title)| {
            (
                u8::from(crate::calculator::is_non_common_ticker(ticker, &siblings)),
                u8::from(ticker.contains('-') || ticker.contains('.')),
                u8::from(!crate::calculator::ticker_matches_issuer_name(
                    ticker, title,
                )),
                *rank,
            )
        })
        .map(|(_, ticker, _)| ticker)
}

pub(crate) fn find_cik_in_company_tickers_json(root: &Value, ticker: &str) -> Result<Option<Cik>> {
    let map = root
        .as_object()
        .context("company_tickers.json must be JSON object")?;

    let lookup_exact = |needle: &str| -> Result<Option<Cik>> {
        for entry in map.values() {
            if entry["ticker"]
                .as_str()
                .is_some_and(|t| t.eq_ignore_ascii_case(needle))
            {
                if let Some(cik_num) = entry["cik_str"].as_u64() {
                    return parse_cik(&cik_num.to_string()).map(Some);
                }
                if let Some(cik_str) = entry["cik_str"].as_str() {
                    return parse_cik(cik_str).map(Some);
                }
            }
        }
        Ok(None)
    };

    if let Some(found) = lookup_exact(ticker)? {
        return Ok(Some(found));
    }
    // SEC `company_tickers.json` lists US dual-class tickers with hyphens (`BRK-B`, `BF-B`,
    // `HEI-A`) while market feeds and users often write dots (`BRK.B`, `BF.B`, `HEI.A`).
    if ticker.contains('.') {
        let hyphenated = ticker.replace('.', "-");
        if let Some(found) = lookup_exact(&hyphenated)? {
            return Ok(Some(found));
        }
    } else if ticker.contains('-') {
        let dotted = ticker.replace('-', ".");
        if let Some(found) = lookup_exact(&dotted)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Looks up the canonical 10-digit SEC [`Cik`] for a validated [`Ticker`].
pub fn lookup_cik_for_ticker(
    client: &Client,
    cache_path: &Path,
    ticker: &Ticker,
    refresh: bool,
) -> Result<Cik> {
    let bytes = ensure_v1_tickers_cache(client, cache_path, refresh)?;
    let root = validate_company_tickers_v1_json(&bytes)?;
    if let Some(cik) = find_cik_in_company_tickers_json(&root, ticker.as_str())? {
        return Ok(cik);
    }
    if !refresh {
        return lookup_cik_for_ticker(client, cache_path, ticker, true);
    }
    anyhow::bail!("ticker {ticker} not found in SEC company_tickers.json")
}

pub fn lookup_cik_by_ticker(
    client: &Client,
    cache_path: &Path,
    ticker: &str,
    refresh: bool,
) -> Result<String> {
    let typed = Ticker::parse(ticker).with_context(|| format!("invalid ticker: {ticker}"))?;
    lookup_cik_for_ticker(client, cache_path, &typed, refresh).map(Cik::into_inner)
}

fn validate_company_tickers_v1_json(bytes: &[u8]) -> Result<Value> {
    let root: Value = serde_json::from_slice(bytes).context("parse company_tickers.json")?;
    let map = root
        .as_object()
        .context("company_tickers.json must be JSON object")?;
    let has_valid_entry = map.values().any(|entry| {
        let has_ticker = entry["ticker"]
            .as_str()
            .is_some_and(|t| !t.trim().is_empty());
        let has_cik = entry["cik_str"].as_u64().is_some()
            || entry["cik_str"]
                .as_str()
                .is_some_and(|s| normalize_cik(s).is_ok());
        has_ticker && has_cik
    });
    ensure!(
        has_valid_entry,
        "SEC company_tickers.json contains no valid ticker/CIK entries"
    );
    Ok(root)
}

pub(crate) fn fetch_and_extract_from_url(
    client: &Client,
    ticker: &str,
    norm_cik: &str,
    url: &str,
    raw_cache_path: &Path,
    fetched_at_ms: u64,
) -> Result<RawCompanyFactsSummary> {
    fetch_and_extract_from_url_with_policy(
        client,
        ticker,
        norm_cik,
        url,
        raw_cache_path,
        fetched_at_ms,
        rate_limit::shared_sec_limiter(),
        &rate_limit::RetryPolicy::DEFAULT,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn fetch_and_extract_from_url_with_policy(
    client: &Client,
    ticker: &str,
    norm_cik: &str,
    url: &str,
    raw_cache_path: &Path,
    fetched_at_ms: u64,
    limiter: &rate_limit::SecRateLimiter,
    policy: &rate_limit::RetryPolicy,
) -> Result<RawCompanyFactsSummary> {
    let context_label = format!("SEC XBRL for {ticker} ({norm_cik}) ({url})");
    let resp = rate_limit::send_sec_get_with_policy(client, url, &context_label, limiter, policy)?;
    let raw_bytes = resp
        .bytes()
        .with_context(|| format!("read SEC XBRL bytes for {ticker}"))?
        .to_vec();
    let summary = parse_companyfacts_bytes(&raw_bytes, ticker, norm_cik, url, fetched_at_ms)?;

    store::write_atomic(raw_cache_path, &raw_bytes)?;
    Ok(summary)
}

/// Fetches and extracts SEC EDGAR XBRL company facts using validated [`Ticker`] and [`Cik`]
/// domain types.
#[tracing::instrument(skip(client, raw_cache_path), fields(ticker = %ticker, cik = %cik))]
pub fn fetch_and_extract_typed(
    client: &Client,
    ticker: &Ticker,
    cik: &Cik,
    raw_cache_path: &Path,
    fetched_at_ms: u64,
) -> Result<RawCompanyFactsSummary> {
    let url = format!("https://data.sec.gov/api/xbrl/companyfacts/CIK{cik}.json");
    fetch_and_extract_from_url(
        client,
        ticker.as_str(),
        cik.as_str(),
        &url,
        raw_cache_path,
        fetched_at_ms,
    )
}

#[tracing::instrument(skip(client, raw_cache_path), fields(ticker = %ticker, cik = %cik))]
pub fn fetch_and_extract(
    client: &Client,
    ticker: &str,
    cik: &str,
    raw_cache_path: &Path,
    fetched_at_ms: u64,
) -> Result<RawCompanyFactsSummary> {
    let typed_ticker =
        Ticker::parse(ticker).with_context(|| format!("invalid ticker: {ticker}"))?;
    let typed_cik = parse_cik(cik)?;
    fetch_and_extract_typed(
        client,
        &typed_ticker,
        &typed_cik,
        raw_cache_path,
        fetched_at_ms,
    )
}

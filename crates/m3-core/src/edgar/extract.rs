use super::cash::{CashExtraction, extract_cash_and_st};
use super::debt::extract_total_debt;
use super::tags::*;
use super::ttm::build_ttm;
use super::{
    FactItem, MAX_ANNUAL_YEARS, PickedValue, SEC_EXTRACTOR_VERSION, SEC_FACTS_SCHEMA_VERSION,
    has_share_magnitude_mismatch, normalize_cik, parse_date_days,
};
use crate::model::{AnnualFinancials, FieldProvenance, RawCompanyFactsSummary};
use anyhow::{Context, Result, ensure};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};

#[derive(Deserialize)]
struct RawCompanyFactsDoc<'a> {
    #[serde(rename = "entityName", default)]
    entity_name: Option<String>,
    #[serde(borrow, default)]
    facts: Option<HashMap<String, Option<HashMap<String, RawTagObj<'a>>>>>,
}

#[derive(Deserialize)]
pub(super) struct RawTagObj<'a> {
    #[serde(borrow, default)]
    units: HashMap<String, Option<Vec<RawFactEntry<'a>>>>,
}

#[derive(Deserialize)]
struct RawFactEntry<'a> {
    #[serde(default)]
    start: Option<String>,
    #[serde(default)]
    end: Option<String>,
    #[serde(borrow, default)]
    val: Option<&'a RawValue>,
    #[serde(default)]
    form: Option<String>,
    #[serde(default)]
    filed: Option<String>,
    #[serde(default)]
    fp: Option<String>,
}

pub(super) type FactNamespace<'a> = HashMap<String, RawTagObj<'a>>;

pub(super) fn parse_raw_decimal(raw: &RawValue) -> Option<Decimal> {
    crate::model::parse_raw_json_decimal_token(raw.get())
        .ok()
        .flatten()
}

pub fn parse_companyfacts_bytes(
    raw_bytes: &[u8],
    ticker: &str,
    cik: &str,
    source_url: &str,
    fetched_at_ms: u64,
) -> Result<RawCompanyFactsSummary> {
    let sha256 = hex_digest(raw_bytes);
    let root: RawCompanyFactsDoc<'_> =
        serde_json::from_slice(raw_bytes).context("parse companyfacts JSON")?;
    let entity_name = root
        .entity_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ticker.to_owned());
    let facts = root.facts.context("companyfacts missing facts object")?;
    let us_gaap = facts.get("us-gaap").and_then(|opt| opt.as_ref());
    let dei = facts.get("dei").and_then(|opt| opt.as_ref());

    let annual_ends = discover_annual_periods(us_gaap, MAX_ANNUAL_YEARS)?;
    ensure!(
        !annual_ends.is_empty(),
        "no annual 10-K revenue periods discovered for {ticker}"
    );

    let mut annuals = Vec::with_capacity(annual_ends.len());
    for (period_end, end_days) in &annual_ends {
        if let Some(row) = build_annual_row(us_gaap, dei, period_end, *end_days)? {
            annuals.push(row);
        }
    }
    ensure!(
        !annuals.is_empty(),
        "could not extract complete annual periods for {ticker}"
    );

    let ttm = build_ttm(us_gaap, dei, annuals.last())?;

    Ok(RawCompanyFactsSummary {
        schema_version: SEC_FACTS_SCHEMA_VERSION,
        extractor_version: SEC_EXTRACTOR_VERSION,
        ticker: ticker.to_owned(),
        entity_name,
        cik: normalize_cik(cik)?,
        source_url: source_url.to_owned(),
        raw_sha256: sha256,
        fetched_at_ms,
        annuals,
        ttm,
        manual_note: None,
    })
}

pub(crate) fn hex_digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub(super) fn period_ends_match_allowing_calendar_shift(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (parse_date_days(a), parse_date_days(b)) {
        (Ok(da), Ok(db)) => (da - db).abs() <= 15,
        _ => false,
    }
}

/// Detect coverage regressions across period keys (annual `period_end`s and TTM `period_end`),
/// not merely counts, so losing an intermediate fiscal year while adding a newer year is rejected.
/// Only an oldest period `< new_min` is permitted to drop when `new_period_ends` saturates
/// the `MAX_ANNUAL_YEARS` sliding window on a newer filing.
pub(crate) fn is_annual_period_coverage_regression(
    prev_period_ends: &[String],
    prev_ttm_end: Option<&str>,
    new_period_ends: &[String],
    new_ttm_end: Option<&str>,
    new_latest_end: Option<&str>,
) -> bool {
    if prev_period_ends.is_empty() {
        return false;
    }
    if new_period_ends.is_empty() || new_period_ends.len() < prev_period_ends.len() {
        return true;
    }
    let prev_max = prev_period_ends.iter().map(String::as_str).max();
    let new_max = new_latest_end.or_else(|| new_period_ends.iter().map(String::as_str).max());
    if let (Some(p), Some(n)) = (prev_max, new_max)
        && n < p
    {
        return true;
    }
    let new_min = new_period_ends.iter().map(String::as_str).min();
    let window_rolled_forward = new_period_ends.len() >= MAX_ANNUAL_YEARS && new_max > prev_max;
    for prev_end in prev_period_ends {
        let preserved = new_period_ends
            .iter()
            .any(|n| period_ends_match_allowing_calendar_shift(prev_end, n));
        if preserved {
            continue;
        }
        let rolled_off_oldest =
            window_rolled_forward && new_min.is_some_and(|min_end| prev_end.as_str() < min_end);
        if !rolled_off_oldest {
            return true;
        }
    }
    if let Some(p_ttm) = prev_ttm_end {
        if let Some(n_ttm) = new_ttm_end {
            if n_ttm < p_ttm {
                return true;
            }
        } else if new_max.is_none_or(|n| n <= p_ttm) {
            return true;
        }
    }
    false
}

pub(super) fn collect_items(
    ns: Option<&FactNamespace<'_>>,
    tags: &[&str],
    unit_key: &str,
    allowed_forms: &[&str],
) -> Vec<FactItem> {
    let Some(ns_map) = ns else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for tag in tags {
        let Some(tag_obj) = ns_map.get(*tag) else {
            continue;
        };
        let Some(Some(units)) = tag_obj.units.get(unit_key) else {
            continue;
        };
        for item in units {
            let Some(form) = item.form.as_deref() else {
                continue;
            };
            if !allowed_forms.contains(&form) {
                continue;
            }
            let Some(end) = item.end.as_deref() else {
                continue;
            };
            let Ok(end_days) = parse_date_days(end) else {
                continue;
            };
            let start = item.start.clone();
            let duration_days = match &start {
                Some(s) => match parse_date_days(s) {
                    Ok(sd) => Some(end_days - sd),
                    Err(_) => continue,
                },
                None => None,
            };
            let Some(val) = item.val.and_then(parse_raw_decimal) else {
                continue;
            };
            out.push(FactItem {
                tag: (*tag).to_owned(),
                start,
                end: end.to_owned(),
                end_days,
                duration_days,
                val,
                filed: item.filed.clone().unwrap_or_default(),
                fp: item.fp.clone(),
            });
        }
    }
    out
}

pub(super) fn discover_annual_periods(
    us_gaap: Option<&FactNamespace<'_>>,
    max_years: usize,
) -> Result<Vec<(String, i64)>> {
    let forms = &["10-K", "10-K/A"];
    let items = collect_items(us_gaap, REV_TAGS, "USD", forms);
    let mut by_bucket: BTreeMap<i64, (String, i64)> = BTreeMap::new();
    for item in items {
        let Some(dur) = item.duration_days else {
            continue;
        };
        if !(330..=395).contains(&dur) {
            continue;
        }
        // Group 52/53-week fiscal end dates within +-15 days into one period.
        let existing_key = by_bucket
            .keys()
            .copied()
            .find(|k| (k - item.end_days).abs() <= 15);
        match existing_key {
            Some(k) => {
                if item.end_days > by_bucket[&k].1 {
                    by_bucket.insert(k, (item.end.clone(), item.end_days));
                }
            }
            None => {
                by_bucket.insert(item.end_days, (item.end.clone(), item.end_days));
            }
        }
    }
    let mut periods: Vec<(String, i64)> = by_bucket.into_values().collect();
    periods.sort_by_key(|(_, d)| *d);
    if periods.len() > max_years {
        periods = periods.split_off(periods.len() - max_years);
    }
    Ok(periods)
}

#[derive(Clone, Copy)]
pub(super) struct PeriodWindow {
    pub(super) target_end_days: i64,
    pub(super) min_dur: i64,
    pub(super) max_dur: i64,
    pub(super) max_end_delta: i64,
}

pub(super) fn pick_flow_for_period(
    ns: Option<&FactNamespace<'_>>,
    tags: &[&str],
    unit_key: &str,
    forms: &[&str],
    window: PeriodWindow,
) -> Option<PickedValue> {
    for tag in tags {
        let items = collect_items(ns, &[tag], unit_key, forms);
        let best = items
            .into_iter()
            .filter(|it| {
                it.duration_days
                    .is_some_and(|d| (window.min_dur..=window.max_dur).contains(&d))
                    && (it.end_days - window.target_end_days).abs() <= window.max_end_delta
            })
            .max_by(|a, b| {
                // Prefer exact period end match first, then latest filing date (restatements).
                let da = (a.end_days - window.target_end_days).abs();
                let db = (b.end_days - window.target_end_days).abs();
                db.cmp(&da).then_with(|| a.filed.cmp(&b.filed))
            });
        if let Some(it) = best {
            return Some(PickedValue {
                val: it.val,
                tag: it.tag,
                filed: it.filed,
                period_end: it.end,
                note: None,
            });
        }
    }
    None
}

pub(super) fn pick_instant_for_period(
    ns: Option<&FactNamespace<'_>>,
    tags: &[&str],
    unit_key: &str,
    forms: &[&str],
    target_end_days: i64,
    max_end_delta: i64,
) -> Option<PickedValue> {
    pick_instant_bounded(
        ns,
        tags,
        unit_key,
        forms,
        target_end_days,
        max_end_delta,
        None,
    )
}

pub(super) fn pick_instant_bounded(
    ns: Option<&FactNamespace<'_>>,
    tags: &[&str],
    unit_key: &str,
    forms: &[&str],
    target_end_days: i64,
    max_end_delta: i64,
    max_allowed: Option<Decimal>,
) -> Option<PickedValue> {
    for tag in tags {
        let items: Vec<FactItem> = collect_items(ns, &[tag], unit_key, forms)
            .into_iter()
            .filter(|it| {
                it.start.is_none() && (it.end_days - target_end_days).abs() <= max_end_delta
            })
            .collect();
        let best_cmp = |a: &&FactItem, b: &&FactItem| {
            let da = (a.end_days - target_end_days).abs();
            let db = (b.end_days - target_end_days).abs();
            db.cmp(&da).then_with(|| a.filed.cmp(&b.filed))
        };
        let best = max_allowed
            .and_then(|ceil| items.iter().filter(|it| it.val <= ceil).max_by(best_cmp))
            .or_else(|| items.iter().max_by(best_cmp))
            .cloned();
        if let Some(it) = best {
            return Some(PickedValue {
                val: it.val,
                tag: it.tag,
                filed: it.filed,
                period_end: it.end,
                note: None,
            });
        }
    }
    None
}

pub(super) fn build_annual_row(
    us_gaap: Option<&FactNamespace<'_>>,
    dei: Option<&FactNamespace<'_>>,
    period_end: &str,
    end_days: i64,
) -> Result<Option<AnnualFinancials>> {
    let forms = &["10-K", "10-K/A"];
    let annual_win = PeriodWindow {
        target_end_days: end_days,
        min_dur: 330,
        max_dur: 395,
        max_end_delta: 15,
    };
    let Some(rev) = pick_flow_for_period(us_gaap, REV_TAGS, "USD", forms, annual_win) else {
        return Ok(None);
    };
    let Some(ebit) = pick_flow_for_period(us_gaap, EBIT_TAGS, "USD", forms, annual_win) else {
        return Ok(None);
    };
    let Some(ocf) = pick_flow_for_period(us_gaap, OCF_TAGS, "USD", forms, annual_win) else {
        return Ok(None);
    };
    let Some(capex_raw) = pick_flow_for_period(us_gaap, CAPEX_TAGS, "USD", forms, annual_win)
    else {
        return Ok(None);
    };

    let gross_profit = if let Some(gp) =
        pick_flow_for_period(us_gaap, GROSS_PROFIT_TAGS, "USD", forms, annual_win)
    {
        gp
    } else if let Some(cost) = pick_flow_for_period(us_gaap, COST_TAGS, "USD", forms, annual_win) {
        PickedValue {
            val: rev.val - cost.val,
            tag: format!("derived({} - {})", rev.tag, cost.tag),
            filed: cost.filed,
            period_end: period_end.to_owned(),
            note: Some("derived_from_cost_of_revenue".to_owned()),
        }
    } else {
        return Ok(None);
    };

    let tax_expense =
        pick_flow_for_period(us_gaap, TAX_TAGS, "USD", forms, annual_win).unwrap_or(PickedValue {
            val: Decimal::ZERO,
            tag: "absent".to_owned(),
            filed: String::new(),
            period_end: period_end.to_owned(),
            note: Some("absent_in_xbrl_assumed_zero".to_owned()),
        });
    let pretax_income = pick_flow_for_period(us_gaap, PRETAX_TAGS, "USD", forms, annual_win)
        .unwrap_or(PickedValue {
            val: ebit.val,
            tag: "fallback_ebit".to_owned(),
            filed: ebit.filed.clone(),
            period_end: period_end.to_owned(),
            note: Some("pretax_absent_used_ebit".to_owned()),
        });
    let sbc =
        pick_flow_for_period(us_gaap, SBC_TAGS, "USD", forms, annual_win).unwrap_or(PickedValue {
            val: Decimal::ZERO,
            tag: "absent".to_owned(),
            filed: String::new(),
            period_end: period_end.to_owned(),
            note: Some("absent_in_xbrl_assumed_zero".to_owned()),
        });
    let buybacks_raw = pick_flow_for_period(us_gaap, BUYBACK_TAGS, "USD", forms, annual_win)
        .unwrap_or(PickedValue {
            val: Decimal::ZERO,
            tag: "absent".to_owned(),
            filed: String::new(),
            period_end: period_end.to_owned(),
            note: Some("absent_in_xbrl_assumed_zero".to_owned()),
        });

    let Some(equity) = pick_instant_for_period(us_gaap, EQUITY_TAGS, "USD", forms, end_days, 15)
    else {
        return Ok(None);
    };

    let (cash_and_st, cash_val_opt) =
        match extract_cash_and_st(us_gaap, forms, end_days, period_end) {
            CashExtraction::Present(p) => {
                let val = Some(p.val);
                (p, val)
            }
            CashExtraction::Ambiguous(p) => (p, None),
            CashExtraction::Missing => return Ok(None),
        };
    let total_debt = extract_total_debt(us_gaap, forms, end_days, period_end);

    let ending_shares = pick_instant_for_period(
        us_gaap,
        ENDING_SHARES_GAAP_TAGS,
        "shares",
        forms,
        end_days,
        20,
    )
    .or_else(|| {
        pick_instant_for_period(dei, ENDING_SHARES_DEI_TAGS, "shares", forms, end_days, 45)
    });

    let Some(diluted_shares) =
        pick_flow_for_period(us_gaap, DILUTED_SHARES_TAGS, "shares", forms, annual_win)
            .or_else(|| ending_shares.clone())
    else {
        return Ok(None);
    };

    let ending_shares_found = ending_shares.is_some();
    let ending_shares = ending_shares.unwrap_or_else(|| diluted_shares.clone());
    let mut diluted_prov = prov("diluted_shares", &diluted_shares);
    if ending_shares_found && has_share_magnitude_mismatch(diluted_shares.val, ending_shares.val) {
        diluted_prov.note = Some(format!(
            "share_basis_magnitude_mismatch:diluted={},ending={}",
            diluted_shares.val, ending_shares.val
        ));
    }

    let fiscal_year = period_end
        .get(..4)
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);

    let provenance = vec![
        prov("revenue", &rev),
        prov("gross_profit", &gross_profit),
        prov("ebit", &ebit),
        prov("tax_expense", &tax_expense),
        prov("pretax_income", &pretax_income),
        prov("ocf", &ocf),
        prov("capex", &capex_raw),
        prov("sbc", &sbc),
        prov("buybacks", &buybacks_raw),
        prov("cash_and_st", &cash_and_st),
        prov("total_debt", &total_debt),
        prov("equity", &equity),
        diluted_prov,
        prov("ending_shares", &ending_shares),
    ];

    let filed = provenance
        .iter()
        .filter_map(|p| p.filed.as_deref())
        .filter(|s| !s.is_empty())
        .max()
        .map(str::to_owned);

    Ok(Some(AnnualFinancials {
        fiscal_year,
        period_end: period_end.to_owned(),
        filed,
        revenue: rev.val,
        gross_profit: gross_profit.val,
        ebit: ebit.val,
        tax_expense: tax_expense.val,
        pretax_income: pretax_income.val,
        ocf: ocf.val,
        capex: capex_raw.val.abs(),
        sbc: sbc.val.abs(),
        buybacks: buybacks_raw.val.abs(),
        cash_and_st: cash_val_opt,
        total_debt: total_debt.val,
        equity: equity.val,
        diluted_shares: diluted_shares.val,
        ending_shares: ending_shares.val,
        provenance,
    }))
}

pub(super) fn prov(field: &str, picked: &PickedValue) -> FieldProvenance {
    FieldProvenance {
        field: field.to_owned(),
        source_tag: picked.tag.clone(),
        filed: (!picked.filed.is_empty()).then(|| picked.filed.clone()),
        period_end: picked.period_end.clone(),
        note: picked.note.clone(),
    }
}

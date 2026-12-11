use super::cash::{CashExtraction, extract_cash_and_st, has_positive_instant_any};
use super::debt::extract_total_debt;
use super::extract::{
    FactNamespace, PeriodWindow, collect_items, pick_flow_for_period, pick_instant_for_period, prov,
};
use super::tags::*;
use super::{PickedValue, has_share_magnitude_mismatch, parse_date_days};
use crate::model::{AnnualFinancials, FieldProvenance, TtmFinancials, YtdPeriodFinancials};
use anyhow::Result;
use rust_decimal::Decimal;

pub(super) fn build_ttm(
    us_gaap: Option<&FactNamespace<'_>>,
    dei: Option<&FactNamespace<'_>>,
    latest_annual: Option<&AnnualFinancials>,
) -> Result<Option<TtmFinancials>> {
    let Some(annual) = latest_annual else {
        return Ok(None);
    };
    let annual_end_days = parse_date_days(&annual.period_end)?;
    let q_forms = &["10-Q", "10-Q/A"];
    let ocf_q = collect_items(us_gaap, OCF_TAGS, "USD", q_forms);

    // Find the newest 10-Q period whose start begins right after the latest 10-K period_end.
    let newest_q = ocf_q
        .iter()
        .filter(|it| {
            let Some(start_str) = &it.start else {
                return false;
            };
            let Ok(start_days) = parse_date_days(start_str) else {
                return false;
            };
            let Some(dur) = it.duration_days else {
                return false;
            };
            it.end_days > annual_end_days + 45
                && (start_days - annual_end_days).abs() <= 15
                && (70..=310).contains(&dur)
        })
        .max_by(|a, b| {
            a.end_days
                .cmp(&b.end_days)
                .then_with(|| a.filed.cmp(&b.filed))
        });

    let Some(curr_q) = newest_q else {
        return Ok(None);
    };
    let curr_end = curr_q.end.clone();
    let curr_end_days = curr_q.end_days;
    let curr_start = curr_q.start.clone().unwrap_or_default();
    let curr_start_days = parse_date_days(&curr_start)?;
    let curr_dur = curr_q.duration_days.unwrap_or(90);

    // Matching prior-year YTD (~365 days earlier, similar duration).
    let prior_end_target = curr_end_days - 365;
    let prior_dur_min = curr_dur - 15;
    let prior_dur_max = curr_dur + 15;

    let pick_ytd = |tags: &[&str], abs_val: bool, default_zero: bool| -> Option<PickedValue> {
        let cur = pick_ytd_exact(us_gaap, tags, curr_start_days, curr_end_days, curr_dur);
        let cur = match cur {
            Some(v) => v,
            None if default_zero => PickedValue {
                val: Decimal::ZERO,
                tag: "absent".to_owned(),
                filed: String::new(),
                period_end: curr_end.clone(),
                note: Some("absent_in_10q_assumed_zero".to_owned()),
            },
            None => return None,
        };
        let prev = pick_flow_for_period(
            us_gaap,
            tags,
            "USD",
            &["10-Q", "10-Q/A"],
            PeriodWindow {
                target_end_days: prior_end_target,
                min_dur: prior_dur_min,
                max_dur: prior_dur_max,
                max_end_delta: 15,
            },
        );
        let prev = match prev {
            Some(v) => v,
            None if default_zero => PickedValue {
                val: Decimal::ZERO,
                tag: "absent".to_owned(),
                filed: String::new(),
                period_end: curr_end.clone(),
                note: Some("prior_ytd_absent_assumed_zero".to_owned()),
            },
            None => return None,
        };
        let cv = if abs_val { cur.val.abs() } else { cur.val };
        let pv = if abs_val { prev.val.abs() } else { prev.val };
        let tag = if cur.tag == "absent" || prev.tag == "absent" {
            "absent".to_owned()
        } else if cur.tag == prev.tag {
            cur.tag.clone()
        } else {
            format!("{} / prior:{}", cur.tag, prev.tag)
        };
        Some(PickedValue {
            val: cv - pv,
            tag,
            filed: cur.filed.clone(),
            period_end: curr_end.clone(),
            note: Some(format!(
                "ytd_curr={cv}(end={},filed={});ytd_prev={pv}(end={},filed={},tag={})",
                cur.period_end, cur.filed, prev.period_end, prev.filed, prev.tag
            )),
        })
    };

    let pick_curr_ytd = |tags: &[&str], abs_val: bool, default_zero: bool| -> Option<PickedValue> {
        match pick_ytd_exact(us_gaap, tags, curr_start_days, curr_end_days, curr_dur) {
            Some(mut v) => {
                if abs_val {
                    v.val = v.val.abs();
                }
                Some(v)
            }
            None if default_zero => Some(PickedValue {
                val: Decimal::ZERO,
                tag: "absent".to_owned(),
                filed: String::new(),
                period_end: curr_end.clone(),
                note: Some("absent_in_10q_assumed_zero".to_owned()),
            }),
            None => None,
        }
    };

    let Some(rev_delta) = pick_ytd(REV_TAGS, false, false) else {
        return Ok(None);
    };
    let Some(ebit_delta) = pick_ytd(EBIT_TAGS, false, false) else {
        return Ok(None);
    };
    let Some(ocf_delta) = pick_ytd(OCF_TAGS, false, false) else {
        return Ok(None);
    };
    let Some(capex_delta) = pick_ytd(CAPEX_TAGS, true, false) else {
        return Ok(None);
    };

    let gp_delta = if let Some(gp) = pick_ytd(GROSS_PROFIT_TAGS, false, false) {
        gp
    } else if let Some(cost) = pick_ytd(COST_TAGS, false, false) {
        PickedValue {
            val: rev_delta.val - cost.val,
            tag: format!("derived({} - {})", rev_delta.tag, cost.tag),
            filed: cost.filed,
            period_end: curr_end.clone(),
            note: Some(format!(
                "derived_from_cost_of_revenue;rev=[{}];cost=[{}]",
                rev_delta.note.as_deref().unwrap_or(""),
                cost.note.as_deref().unwrap_or("")
            )),
        }
    } else {
        return Ok(None);
    };

    let tax_delta = pick_ytd(TAX_TAGS, false, true).unwrap_or(PickedValue {
        val: Decimal::ZERO,
        tag: "absent".to_owned(),
        filed: String::new(),
        period_end: curr_end.clone(),
        note: None,
    });
    let pretax_delta = pick_ytd(PRETAX_TAGS, false, false).unwrap_or_else(|| PickedValue {
        val: ebit_delta.val,
        tag: "fallback_ebit".to_owned(),
        filed: ebit_delta.filed.clone(),
        period_end: curr_end.clone(),
        note: Some(format!(
            "pretax_absent_used_ebit;{}",
            ebit_delta.note.as_deref().unwrap_or("")
        )),
    });
    let sbc_delta = pick_ytd(SBC_TAGS, true, true).unwrap_or(PickedValue {
        val: Decimal::ZERO,
        tag: "absent".to_owned(),
        filed: String::new(),
        period_end: curr_end.clone(),
        note: None,
    });
    let buybacks_delta = pick_ytd(BUYBACK_TAGS, true, true).unwrap_or(PickedValue {
        val: Decimal::ZERO,
        tag: "absent".to_owned(),
        filed: String::new(),
        period_end: curr_end.clone(),
        note: None,
    });

    // Current YTD figures and explicit operand provenance (independent from prior-year YTD / FY).
    let curr_ytd_rev_picked = pick_curr_ytd(REV_TAGS, false, true).unwrap_or(PickedValue {
        val: Decimal::ZERO,
        tag: "absent".to_owned(),
        filed: String::new(),
        period_end: curr_end.clone(),
        note: Some("absent_in_10q_assumed_zero".to_owned()),
    });
    let curr_ytd_ocf_picked = pick_curr_ytd(OCF_TAGS, false, true).unwrap_or(PickedValue {
        val: Decimal::ZERO,
        tag: "absent".to_owned(),
        filed: String::new(),
        period_end: curr_end.clone(),
        note: Some("absent_in_10q_assumed_zero".to_owned()),
    });
    let curr_ytd_capex_picked = pick_curr_ytd(CAPEX_TAGS, true, true).unwrap_or(PickedValue {
        val: Decimal::ZERO,
        tag: "absent".to_owned(),
        filed: String::new(),
        period_end: curr_end.clone(),
        note: Some("absent_in_10q_assumed_zero".to_owned()),
    });
    let curr_ytd_sbc_picked = pick_curr_ytd(SBC_TAGS, true, true).unwrap_or(PickedValue {
        val: Decimal::ZERO,
        tag: "absent".to_owned(),
        filed: String::new(),
        period_end: curr_end.clone(),
        note: Some("absent_in_10q_assumed_zero".to_owned()),
    });
    let curr_ytd_buybacks_picked = pick_curr_ytd(BUYBACK_TAGS, true, true).unwrap_or(PickedValue {
        val: Decimal::ZERO,
        tag: "absent".to_owned(),
        filed: String::new(),
        period_end: curr_end.clone(),
        note: Some("absent_in_10q_assumed_zero".to_owned()),
    });

    let ytd_rev = curr_ytd_rev_picked.val;
    let ytd_ocf = curr_ytd_ocf_picked.val;
    let ytd_capex = curr_ytd_capex_picked.val;
    let ytd_sbc = curr_ytd_sbc_picked.val;
    let ytd_buybacks = curr_ytd_buybacks_picked.val;

    // Derive standalone latest quarter from current YTD minus prior-quarter YTD when curr_dur > 110 days.
    let (lq_label, lq_ocf, lq_capex, lq_sbc, lq_buybacks) = if curr_dur <= 110 {
        (
            Some(curr_q.fp.clone().unwrap_or_else(|| "Q1".to_owned())),
            (curr_ytd_ocf_picked.tag != "absent").then_some(ytd_ocf),
            (curr_ytd_capex_picked.tag != "absent").then_some(ytd_capex),
            (curr_ytd_sbc_picked.tag != "absent").then_some(ytd_sbc),
            (curr_ytd_buybacks_picked.tag != "absent").then_some(ytd_buybacks),
        )
    } else if let Some(prev_q_end_days) =
        find_previous_ytd_end(us_gaap, curr_start_days, curr_end_days)
    {
        let prev_dur = prev_q_end_days - curr_start_days;
        let p_ocf = (curr_ytd_ocf_picked.tag != "absent")
            .then(|| {
                pick_ytd_exact(
                    us_gaap,
                    OCF_TAGS,
                    curr_start_days,
                    prev_q_end_days,
                    prev_dur,
                )
                .map(|v| ytd_ocf - v.val)
            })
            .flatten();
        let p_capex = (curr_ytd_capex_picked.tag != "absent")
            .then(|| {
                pick_ytd_exact(
                    us_gaap,
                    CAPEX_TAGS,
                    curr_start_days,
                    prev_q_end_days,
                    prev_dur,
                )
                .map(|v| ytd_capex - v.val.abs())
            })
            .flatten();
        let p_sbc = (curr_ytd_sbc_picked.tag != "absent")
            .then(|| {
                pick_ytd_exact(
                    us_gaap,
                    SBC_TAGS,
                    curr_start_days,
                    prev_q_end_days,
                    prev_dur,
                )
                .map(|v| ytd_sbc - v.val.abs())
            })
            .flatten();
        let p_buybacks = (curr_ytd_buybacks_picked.tag != "absent")
            .then(|| {
                pick_ytd_exact(
                    us_gaap,
                    BUYBACK_TAGS,
                    curr_start_days,
                    prev_q_end_days,
                    prev_dur,
                )
                .map(|v| ytd_buybacks - v.val.abs())
            })
            .flatten();
        (
            Some(curr_q.fp.clone().unwrap_or_else(|| "LatestQ".to_owned())),
            p_ocf,
            p_capex,
            p_sbc,
            p_buybacks,
        )
    } else {
        (None, None, None, None, None)
    };

    let carry_annual_picked = |val: Decimal, annual_field: &str| -> PickedValue {
        let p = annual.provenance.iter().find(|p| p.field == annual_field);
        PickedValue {
            val,
            tag: p
                .map(|item| item.source_tag.clone())
                .unwrap_or_else(|| "annual_fallback".to_owned()),
            filed: p.and_then(|item| item.filed.clone()).unwrap_or_default(),
            period_end: annual.period_end.clone(),
            note: Some(format!(
                "carried_from_latest_annual(end={})",
                annual.period_end
            )),
        }
    };

    let all_q_forms = &["10-Q", "10-Q/A"];
    let annual_cash_prov = annual.provenance.iter().find(|p| p.field == "cash_and_st");
    let annual_cash_absent = annual_cash_prov.is_some_and(|p| p.source_tag == "absent");
    let (cash_picked, ttm_cash_and_st, ttm_cash_prov) =
        match extract_cash_and_st(us_gaap, all_q_forms, curr_end_days, &curr_end) {
            CashExtraction::Present(p) => {
                let v = Some(p.val);
                let p_prov = prov("ttm_cash_and_st", &p);
                (p, v, p_prov)
            }
            CashExtraction::Ambiguous(p) => {
                let p_prov = FieldProvenance {
                    field: "ttm_cash_and_st".to_owned(),
                    source_tag: "absent".to_owned(),
                    filed: (!p.filed.is_empty()).then_some(p.filed.clone()),
                    period_end: curr_end.clone(),
                    note: p.note.clone(),
                };
                (p, None, p_prov)
            }
            CashExtraction::Missing => match annual.cash_and_st.filter(|_| !annual_cash_absent) {
                Some(ann_cash) => {
                    let carried = carry_annual_picked(ann_cash, "cash_and_st");
                    let p_prov = prov("ttm_cash_and_st", &carried);
                    (carried, Some(ann_cash), p_prov)
                }
                None => {
                    let abs = PickedValue {
                        val: Decimal::ZERO,
                        tag: "absent".to_owned(),
                        filed: String::new(),
                        period_end: curr_end.clone(),
                        note: Some("carried_absent_cash_from_annual".to_owned()),
                    };
                    let p_prov = prov("ttm_cash_and_st", &abs);
                    (abs, None, p_prov)
                }
            },
        };
    let _ = cash_picked;

    let debt_picked = extract_total_debt(us_gaap, all_q_forms, curr_end_days, &curr_end);
    // Refuse to carry stale FY annual total_debt into TTM whenever the quarterly filing itself
    // discloses debt schedule/carrying/incomplete components that cannot verify total debt or
    // contradict carrying annual debt forward (e.g. QXO-style large quarterly debt changes).
    let quarterly_carrying = has_positive_instant_any(
        us_gaap,
        DEBT_CARRYING_AMOUNT_TAGS,
        all_q_forms,
        curr_end_days,
    );
    let quarterly_has_contradictory_schedule =
        quarterly_carrying.as_ref().is_some_and(|(_, val)| {
            if debt_picked.tag == "absent" {
                *val > Decimal::ZERO
            } else {
                *val > debt_picked.val * Decimal::new(115, 2)
            }
        });
    let quarterly_incomplete_or_contradicts = quarterly_has_contradictory_schedule
        || (debt_picked.tag == "absent"
            && debt_picked.note.as_deref() != Some("absent_in_xbrl_assumed_zero"))
        || (debt_picked.tag == "absent"
            && (has_positive_instant_any(
                us_gaap,
                DEBT_MATURITY_12M_TAGS,
                all_q_forms,
                curr_end_days,
            )
            .is_some()
                || has_positive_instant_any(
                    us_gaap,
                    DEBT_NONCURRENT_MATURITY_TAGS,
                    all_q_forms,
                    curr_end_days,
                )
                .is_some()
                || has_positive_instant_any(
                    us_gaap,
                    DEBT_NOTES_PAYABLE_CURRENT_TAGS,
                    all_q_forms,
                    curr_end_days,
                )
                .is_some()));
    let total_debt = if quarterly_incomplete_or_contradicts {
        Decimal::ZERO
    } else if debt_picked.tag == "absent" {
        annual.total_debt
    } else {
        debt_picked.val
    };

    let equity_picked =
        pick_instant_for_period(us_gaap, EQUITY_TAGS, "USD", all_q_forms, curr_end_days, 15)
            .unwrap_or_else(|| carry_annual_picked(annual.equity, "equity"));
    let equity = equity_picked.val;

    let ending_picked = pick_instant_for_period(
        us_gaap,
        ENDING_SHARES_GAAP_TAGS,
        "shares",
        all_q_forms,
        curr_end_days,
        20,
    )
    .or_else(|| {
        pick_instant_for_period(
            dei,
            ENDING_SHARES_DEI_TAGS,
            "shares",
            all_q_forms,
            curr_end_days,
            45,
        )
    })
    .unwrap_or_else(|| carry_annual_picked(annual.ending_shares, "ending_shares"));
    let ending_shares = ending_picked.val;

    let diluted_picked = pick_flow_for_period(
        us_gaap,
        DILUTED_SHARES_TAGS,
        "shares",
        all_q_forms,
        PeriodWindow {
            target_end_days: curr_end_days,
            min_dur: 65,
            max_dur: 115,
            max_end_delta: 15,
        },
    )
    .or_else(|| {
        pick_ytd_exact(
            us_gaap,
            DILUTED_SHARES_TAGS,
            curr_start_days,
            curr_end_days,
            curr_dur,
        )
    })
    .unwrap_or_else(|| carry_annual_picked(annual.diluted_shares, "diluted_shares"));
    let diluted_shares = diluted_picked.val;

    let fp_label = curr_q.fp.clone().unwrap_or_else(|| "YTD".to_owned());
    let year_prefix = curr_end.get(..4).unwrap_or(curr_end.as_str());
    let latest_ytd = YtdPeriodFinancials {
        period_label: format!("{year_prefix} {fp_label} YTD"),
        start: curr_start,
        end: curr_end.clone(),
        filed: (!curr_q.filed.is_empty()).then(|| curr_q.filed.clone()),
        revenue: (curr_ytd_rev_picked.tag != "absent").then_some(ytd_rev),
        ocf: (curr_ytd_ocf_picked.tag != "absent").then_some(ytd_ocf),
        capex: (curr_ytd_capex_picked.tag != "absent").then_some(ytd_capex),
        sbc: (curr_ytd_sbc_picked.tag != "absent").then_some(ytd_sbc),
        buybacks: (curr_ytd_buybacks_picked.tag != "absent").then_some(ytd_buybacks),
        latest_quarter_label: lq_label,
        latest_quarter_ocf: lq_ocf,
        latest_quarter_capex: lq_capex,
        latest_quarter_sbc: lq_sbc,
        latest_quarter_buybacks: lq_buybacks,
    };

    let annual_tax_absent = annual
        .provenance
        .iter()
        .any(|p| p.field == "tax_expense" && p.source_tag == "absent");
    let annual_sbc_absent = annual
        .provenance
        .iter()
        .any(|p| p.field == "sbc" && p.source_tag == "absent");
    let annual_buybacks_absent = annual
        .provenance
        .iter()
        .any(|p| p.field == "buybacks" && p.source_tag == "absent");
    let annual_debt_prov = annual.provenance.iter().find(|p| p.field == "total_debt");

    let ttm_tax_prov = if tax_delta.tag == "absent" || annual_tax_absent {
        FieldProvenance {
            field: "ttm_tax_expense".to_owned(),
            source_tag: "absent".to_owned(),
            filed: None,
            period_end: curr_end.clone(),
            note: Some(format!(
                "absent_in_xbrl(annual_absent={annual_tax_absent};delta={})",
                tax_delta.note.as_deref().unwrap_or("")
            )),
        }
    } else {
        prov("ttm_tax_expense", &tax_delta)
    };
    let ttm_sbc_prov = if sbc_delta.tag == "absent" || annual_sbc_absent {
        FieldProvenance {
            field: "ttm_sbc".to_owned(),
            source_tag: "absent".to_owned(),
            filed: None,
            period_end: curr_end.clone(),
            note: Some(format!(
                "absent_in_xbrl(annual_absent={annual_sbc_absent};delta={})",
                sbc_delta.note.as_deref().unwrap_or("")
            )),
        }
    } else {
        prov("ttm_sbc", &sbc_delta)
    };
    let ttm_buybacks_prov = if buybacks_delta.tag == "absent" || annual_buybacks_absent {
        FieldProvenance {
            field: "ttm_buybacks".to_owned(),
            source_tag: "absent".to_owned(),
            filed: None,
            period_end: curr_end.clone(),
            note: Some(format!(
                "absent_in_xbrl(annual_absent={annual_buybacks_absent};delta={})",
                buybacks_delta.note.as_deref().unwrap_or("")
            )),
        }
    } else {
        prov("ttm_buybacks", &buybacks_delta)
    };
    let ttm_debt_prov = if quarterly_incomplete_or_contradicts {
        FieldProvenance {
            field: "ttm_total_debt".to_owned(),
            source_tag: "absent".to_owned(),
            filed: None,
            period_end: curr_end.clone(),
            note: Some(format!(
                "quarterly_debt_incomplete_or_contradicts_annual({})",
                debt_picked.note.as_deref().unwrap_or("carrying_schedule")
            )),
        }
    } else if debt_picked.tag != "absent" {
        prov("ttm_total_debt", &debt_picked)
    } else if annual_debt_prov.is_some_and(|p| p.source_tag == "absent") {
        FieldProvenance {
            field: "ttm_total_debt".to_owned(),
            source_tag: "absent".to_owned(),
            filed: None,
            period_end: curr_end.clone(),
            note: Some("absent_in_xbrl".to_owned()),
        }
    } else {
        FieldProvenance {
            field: "ttm_total_debt".to_owned(),
            source_tag: annual_debt_prov
                .map(|p| p.source_tag.clone())
                .unwrap_or_else(|| "absent".to_owned()),
            filed: annual_debt_prov.and_then(|p| p.filed.clone()),
            period_end: annual_debt_prov
                .map(|p| p.period_end.clone())
                .unwrap_or_else(|| annual.period_end.clone()),
            note: Some("carried_from_latest_annual".to_owned()),
        }
    };

    let mut ttm_diluted_prov = prov("ttm_diluted_shares", &diluted_picked);
    if has_share_magnitude_mismatch(diluted_shares, ending_shares)
        || has_share_magnitude_mismatch(diluted_shares, annual.diluted_shares)
    {
        let existing_note = ttm_diluted_prov.note.take().unwrap_or_default();
        ttm_diluted_prov.note = Some(format!(
            "share_basis_magnitude_mismatch:diluted={diluted_shares},ending={ending_shares},annual_diluted={};{existing_note}",
            annual.diluted_shares
        ));
    }

    Ok(Some(TtmFinancials {
        as_of_end: curr_end.clone(),
        label: format!("TTM ({curr_end})"),
        revenue: annual.revenue + rev_delta.val,
        gross_profit: annual.gross_profit + gp_delta.val,
        ebit: annual.ebit + ebit_delta.val,
        tax_expense: annual.tax_expense + tax_delta.val,
        pretax_income: annual.pretax_income + pretax_delta.val,
        ocf: annual.ocf + ocf_delta.val,
        capex: annual.capex + capex_delta.val,
        sbc: annual.sbc + sbc_delta.val,
        buybacks: annual.buybacks + buybacks_delta.val,
        cash_and_st: ttm_cash_and_st,
        total_debt,
        equity,
        diluted_shares,
        ending_shares,
        latest_ytd,
        provenance: vec![
            prov("ttm_revenue", &rev_delta),
            prov("ttm_gross_profit", &gp_delta),
            prov("ttm_ebit", &ebit_delta),
            ttm_tax_prov,
            prov("ttm_pretax_income", &pretax_delta),
            prov("ttm_ocf", &ocf_delta),
            prov("ttm_capex", &capex_delta),
            ttm_sbc_prov,
            ttm_buybacks_prov,
            prov("ytd_revenue", &curr_ytd_rev_picked),
            prov("ytd_ocf", &curr_ytd_ocf_picked),
            prov("ytd_capex", &curr_ytd_capex_picked),
            prov("ytd_sbc", &curr_ytd_sbc_picked),
            prov("ytd_buybacks", &curr_ytd_buybacks_picked),
            ttm_cash_prov,
            ttm_debt_prov,
            prov("ttm_equity", &equity_picked),
            ttm_diluted_prov,
            prov("ttm_ending_shares", &ending_picked),
        ],
    }))
}

fn pick_ytd_exact(
    us_gaap: Option<&FactNamespace<'_>>,
    tags: &[&str],
    start_days: i64,
    end_days: i64,
    dur_days: i64,
) -> Option<PickedValue> {
    for tag in tags {
        let items = collect_items(us_gaap, &[tag], "USD", &["10-Q", "10-Q/A"])
            .into_iter()
            .chain(collect_items(
                us_gaap,
                &[tag],
                "shares",
                &["10-Q", "10-Q/A"],
            ));
        let best = items
            .filter(|it| {
                let Some(s) = &it.start else {
                    return false;
                };
                let Ok(sd) = parse_date_days(s) else {
                    return false;
                };
                let Some(d) = it.duration_days else {
                    return false;
                };
                (sd - start_days).abs() <= 7
                    && (it.end_days - end_days).abs() <= 7
                    && (d - dur_days).abs() <= 10
            })
            .max_by(|a, b| a.filed.cmp(&b.filed));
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

fn find_previous_ytd_end(
    us_gaap: Option<&FactNamespace<'_>>,
    start_days: i64,
    curr_end_days: i64,
) -> Option<i64> {
    let ocf_q = collect_items(us_gaap, OCF_TAGS, "USD", &["10-Q", "10-Q/A"]);
    ocf_q
        .into_iter()
        .filter_map(|it| {
            let sd = parse_date_days(it.start.as_deref()?).ok()?;
            let gap = curr_end_days - it.end_days;
            if (sd - start_days).abs() <= 7 && (70..=115).contains(&gap) {
                Some(it.end_days)
            } else {
                None
            }
        })
        .max()
}

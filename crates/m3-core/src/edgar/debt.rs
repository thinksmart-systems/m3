use super::PickedValue;
use super::cash::has_positive_instant_any;
use super::extract::{FactNamespace, pick_instant_for_period};
use super::tags::*;
use rust_decimal::Decimal;

pub(super) fn extract_total_debt(
    us_gaap: Option<&FactNamespace<'_>>,
    forms: &[&str],
    end_days: i64,
    period_end: &str,
) -> PickedValue {
    let lt_noncurrent =
        pick_instant_for_period(us_gaap, LT_DEBT_NONCURRENT_TAGS, "USD", forms, end_days, 15);
    let lt_combined =
        pick_instant_for_period(us_gaap, LT_DEBT_COMBINED_TAGS, "USD", forms, end_days, 15);
    let lt_current =
        pick_instant_for_period(us_gaap, LT_DEBT_CURRENT_TAGS, "USD", forms, end_days, 15);
    let cp = pick_instant_for_period(us_gaap, COMMERCIAL_PAPER_TAGS, "USD", forms, end_days, 15);
    let stb_parent = pick_instant_for_period(
        us_gaap,
        ST_BORROWINGS_PARENT_TAGS,
        "USD",
        forms,
        end_days,
        15,
    );
    let other_stb = pick_instant_for_period(
        us_gaap,
        &["OtherShortTermBorrowings"],
        "USD",
        forms,
        end_days,
        15,
    );
    let st_bank_loans = pick_instant_for_period(
        us_gaap,
        &["ShortTermBankLoansAndNotesPayable"],
        "USD",
        forms,
        end_days,
        15,
    );
    let debt_current =
        pick_instant_for_period(us_gaap, DEBT_CURRENT_TAGS, "USD", forms, end_days, 15);
    let loc = pick_instant_for_period(us_gaap, DEBT_LOC_TAGS, "USD", forms, end_days, 15);
    let ltlp = pick_instant_for_period(
        us_gaap,
        &["LongTermLoansPayable"],
        "USD",
        forms,
        end_days,
        15,
    );
    let other_lt_combined = pick_instant_for_period(
        us_gaap,
        &["LongTermDebtAndCapitalLeaseObligations"],
        "USD",
        forms,
        end_days,
        15,
    );
    let carrying = pick_instant_for_period(
        us_gaap,
        DEBT_CARRYING_AMOUNT_TAGS,
        "USD",
        forms,
        end_days,
        15,
    );
    let discount_net = pick_instant_for_period(
        us_gaap,
        DEBT_DISCOUNT_ISSUANCE_TAGS,
        "USD",
        forms,
        end_days,
        15,
    );

    let push_st_borrowings = |total: &mut Decimal,
                              parts: &mut Vec<String>,
                              latest_filed: &mut String,
                              included_lt_curr: Option<Decimal>| {
        let is_dup_ltc =
            |val: Decimal| included_lt_curr.is_some_and(|ltc| ltc > Decimal::ZERO && val == ltc);
        // ShortTermBorrowings is the consolidated ST balance-sheet parent covering CommercialPaper,
        // OtherShortTermBorrowings, and ShortTermBankLoansAndNotesPayable unless clearly disjoint.
        if let Some(stb) = stb_parent.as_ref() {
            if !is_dup_ltc(stb.val) {
                *total += stb.val;
                parts.push(stb.tag.clone());
                if stb.filed > *latest_filed {
                    *latest_filed = stb.filed.clone();
                }
            }
            if let Some(c) = cp.as_ref()
                && c.val > Decimal::ZERO
                && !is_dup_ltc(c.val)
                && stb.val < c.val * Decimal::new(95, 2)
            {
                *total += c.val;
                parts.push(c.tag.clone());
                if c.filed > *latest_filed {
                    *latest_filed = c.filed.clone();
                }
            }
        } else {
            for p in [&cp, &other_stb, &st_bank_loans].into_iter().flatten() {
                if is_dup_ltc(p.val) {
                    continue;
                }
                *total += p.val;
                parts.push(p.tag.clone());
                if p.filed > *latest_filed {
                    *latest_filed = p.filed.clone();
                }
            }
        }
    };

    let push_disjoint_current =
        |total: &mut Decimal, parts: &mut Vec<String>, latest_filed: &mut String| {
            // DebtCurrent already aggregates current maturities of LT debt, CP, and ST borrowings.
            // Prefer DebtCurrent if present; otherwise combine lt_current + disjoint ST borrowings.
            if let Some(dc) = debt_current.as_ref() {
                *total += dc.val;
                parts.push(dc.tag.clone());
                if dc.filed > *latest_filed {
                    *latest_filed = dc.filed.clone();
                }
            } else {
                let ltc_val = lt_current.as_ref().map(|p| {
                    *total += p.val;
                    parts.push(p.tag.clone());
                    if p.filed > *latest_filed {
                        *latest_filed = p.filed.clone();
                    }
                    p.val
                });
                push_st_borrowings(total, parts, latest_filed, ltc_val);
            }
        };

    let cur_est = {
        let mut cur_t = Decimal::ZERO;
        let mut cur_p = Vec::new();
        let mut cur_f = String::new();
        push_disjoint_current(&mut cur_t, &mut cur_p, &mut cur_f);
        cur_t
    };

    let disjoint_loc_for = |lt: &PickedValue| -> Option<&PickedValue> {
        let l = loc
            .as_ref()
            .filter(|p| p.val > Decimal::ZERO && p.val != lt.val)?;
        let lt_is_loans_payable = lt.tag == "LongTermLoansPayable"
            || lt.tag.ends_with(":LongTermLoansPayable")
            || ltlp.as_ref().is_some_and(|p| p.val == lt.val);
        let carrying_needs_loc = carrying.as_ref().is_some_and(|ca| {
            let base = lt.val + cur_est;
            ca.val > base
                && (ca.val - (base + l.val)).abs() < (ca.val - base).abs()
                && (base + l.val) <= ca.val * Decimal::new(110, 2)
        });
        (lt_is_loans_payable || carrying_needs_loc).then_some(l)
    };

    let max_bs_component = [
        lt_noncurrent.as_ref().map(|p| p.val),
        other_lt_combined.as_ref().map(|p| p.val),
        debt_current.as_ref().map(|p| p.val),
        lt_current.as_ref().map(|p| p.val),
        cp.as_ref().map(|p| p.val),
        stb_parent.as_ref().map(|p| p.val),
        other_stb.as_ref().map(|p| p.val),
        st_bank_loans.as_ref().map(|p| p.val),
        loc.as_ref().map(|p| p.val),
    ]
    .into_iter()
    .flatten()
    .max()
    .unwrap_or(Decimal::ZERO);

    // Prefer consolidated balance-sheet carrying debt totals first when explicitly reported
    // (e.g. AMD DebtLongtermAndShorttermCombinedAmount = $3.222B; XYL $1.942B carrying below
    // $1.954B footnote principal due to $12M unamortized discount; HON $28.687B = LT+current LT
    // needing disjoint ShortTermBorrowings $5.893B -> $34.580B; while rejecting sub-component
    // lease aggregates smaller than verified debt components as in ON FY25).
    if let Some(agg) = pick_instant_for_period(
        us_gaap,
        DEBT_TOTAL_AGGREGATE_TAGS,
        "USD",
        forms,
        end_days,
        15,
    ) {
        let agg_contradicts_carrying = carrying.as_ref().is_some_and(|ca| {
            (agg.val == Decimal::ZERO && ca.val > Decimal::ZERO)
                || (agg.val > Decimal::ZERO && ca.val > agg.val * Decimal::new(115, 2))
        });
        let lt_combined_compatible_with_agg = lt_combined.as_ref().is_none_or(|ltc| {
            agg.val >= ltc.val
                || ltc.val <= agg.val * Decimal::new(105, 2)
                || discount_net.as_ref().is_some_and(|d| {
                    d.val.abs() > Decimal::ZERO
                        && (ltc.val - d.val.abs() - agg.val).abs()
                            <= agg.val * Decimal::new(2, 2) + Decimal::from(1000)
                })
        });
        if agg.val >= max_bs_component
            && lt_combined_compatible_with_agg
            && !agg_contradicts_carrying
        {
            if let Some(lt_lease) = other_lt_combined.as_ref()
                && let Some(ltc) = lt_current.as_ref()
                && ltc.val > Decimal::ZERO
                && (agg.val - (lt_lease.val + ltc.val)).abs() <= Decimal::from(1000)
            {
                let mut st_only = Decimal::ZERO;
                let mut st_parts = Vec::new();
                let mut latest_filed = agg.filed.clone();
                push_st_borrowings(
                    &mut st_only,
                    &mut st_parts,
                    &mut latest_filed,
                    Some(ltc.val),
                );
                if st_only > Decimal::ZERO
                    && carrying
                        .as_ref()
                        .is_none_or(|ca| agg.val + st_only <= ca.val * Decimal::new(105, 2))
                {
                    let mut all_parts = vec![agg.tag];
                    all_parts.extend(st_parts);
                    return PickedValue {
                        val: agg.val + st_only,
                        tag: all_parts.join(" + "),
                        filed: latest_filed,
                        period_end: period_end.to_owned(),
                        note: None,
                    };
                }
            }
            return PickedValue {
                val: agg.val,
                tag: agg.tag,
                filed: agg.filed,
                period_end: period_end.to_owned(),
                note: None,
            };
        }
    }

    // Check current and noncurrent debt coverage independently.
    let maturity_12m =
        pick_instant_for_period(us_gaap, DEBT_MATURITY_12M_TAGS, "USD", forms, end_days, 15)
            .filter(|p| p.val > Decimal::ZERO);
    let maturity_12m_pos = maturity_12m.is_some();
    let stb_matches_maturity_12m = maturity_12m.as_ref().is_some_and(|m| {
        stb_parent
            .as_ref()
            .is_some_and(|stb| (stb.val - m.val).abs() <= Decimal::from(1000))
    });
    let notes_curr_pos =
        has_positive_instant_any(us_gaap, DEBT_NOTES_PAYABLE_CURRENT_TAGS, forms, end_days)
            .is_some();
    let missing_current_lt = debt_current.is_none()
        && lt_current.is_none()
        && ((maturity_12m_pos && !stb_matches_maturity_12m) || notes_curr_pos);

    let has_partial =
        has_positive_instant_any(us_gaap, DEBT_PARTIAL_INCOMPLETE_TAGS, forms, end_days).is_some();
    let has_loc = loc.as_ref().is_some_and(|p| p.val > Decimal::ZERO);
    let has_noncurrent_maturities =
        has_positive_instant_any(us_gaap, DEBT_NONCURRENT_MATURITY_TAGS, forms, end_days).is_some();
    let disjoint_loc_nc = lt_noncurrent.as_ref().and_then(disjoint_loc_for);
    let lt_noncurrent_is_partial = lt_noncurrent.as_ref().is_some_and(|lt| {
        let is_partial_tag = LT_DEBT_PARTIAL_FALLBACK_TAGS
            .iter()
            .any(|t| lt.tag == *t || lt.tag.ends_with(&format!(":{t}")));
        if !is_partial_tag {
            return false;
        }
        let base_nc_with_loc = lt.val + disjoint_loc_nc.map_or(Decimal::ZERO, |p| p.val);
        has_partial
            || (has_loc && disjoint_loc_nc.is_none())
            || lt_combined
                .as_ref()
                .is_some_and(|c| c.val > base_nc_with_loc + cur_est)
            || carrying
                .as_ref()
                .is_some_and(|ca| ca.val > (base_nc_with_loc + cur_est) * Decimal::new(115, 2))
    });
    let usable_lt_noncurrent = if lt_noncurrent_is_partial {
        None
    } else {
        lt_noncurrent.clone()
    };
    let missing_noncurrent_lt = usable_lt_noncurrent.is_none()
        && (has_partial || has_loc || has_noncurrent_maturities || lt_noncurrent_is_partial);

    let mut total = Decimal::ZERO;
    let mut parts = Vec::new();
    let mut latest_filed = String::new();

    if let Some(lt) = usable_lt_noncurrent
        && !missing_current_lt
    {
        total += lt.val;
        parts.push(lt.tag);
        latest_filed = latest_filed.max(lt.filed);
        if let Some(l) = disjoint_loc_nc {
            total += l.val;
            parts.push(l.tag.clone());
            latest_filed = latest_filed.max(l.filed.clone());
        }
        push_disjoint_current(&mut total, &mut parts, &mut latest_filed);
    } else if let Some(lt) = lt_combined {
        // LongTermDebt / LongTermDebtAndCapitalLeaseObligations may exclude current maturities on
        // balance sheets (e.g. TSLA, ADBE, LAKE) or include them in footnotes (e.g. TDG, TMO, CE).
        // Verify whether current maturities are already included before choosing current addition.
        let disjoint_loc_c = disjoint_loc_for(&lt);
        let explicitly_includes_current = lt.tag
            == "LongTermDebtAndCapitalLeaseObligationsIncludingCurrentMaturities"
            || lt
                .tag
                .ends_with(":LongTermDebtAndCapitalLeaseObligationsIncludingCurrentMaturities");
        let matches_nc_plus_cur = lt_noncurrent.as_ref().is_some_and(|nc| {
            lt_current.as_ref().is_some_and(|lc| {
                lc.val > Decimal::ZERO && (lt.val - (nc.val + lc.val)).abs() <= Decimal::from(1000)
            })
        });
        let exceeds_other_combined_by_cur = other_lt_combined.as_ref().is_some_and(|other| {
            other.val > Decimal::ZERO
                && cur_est > Decimal::ZERO
                && lt.tag != other.tag
                && lt.val > other.val
                && (lt.val - other.val) * Decimal::from(2) >= cur_est
        });
        let carrying_confirms_included = carrying.as_ref().and_then(|ca| {
            if cur_est <= Decimal::ZERO {
                return None;
            }
            let diff_without = (ca.val - lt.val).abs();
            let diff_with = (ca.val - (lt.val + cur_est)).abs();
            if ca.val > lt.val
                && diff_with < diff_without
                && (lt.val + cur_est) <= ca.val * Decimal::new(108, 2)
            {
                Some(false)
            } else if diff_without <= diff_with && diff_without <= ca.val * Decimal::new(10, 2) {
                Some(true)
            } else {
                None
            }
        });
        let lt_already_includes_current = explicitly_includes_current
            || matches_nc_plus_cur
            || exceeds_other_combined_by_cur
            || carrying_confirms_included.unwrap_or(false);

        let bs_carrying_from_other = other_lt_combined
            .as_ref()
            .zip(lt_current.as_ref())
            .filter(|(other_lt, ltc)| {
                let sum = other_lt.val + ltc.val;
                sum > Decimal::ZERO
                    && lt.val > sum
                    && discount_net.as_ref().is_some_and(|d| {
                        d.val.abs() > Decimal::ZERO
                            && (lt.val - d.val.abs() - sum).abs() <= Decimal::from(1000)
                    })
            })
            .map(|(other_lt, ltc)| (other_lt, ltc, other_lt.val + ltc.val));

        if let Some((other_lt, ltc, carrying_sum)) = bs_carrying_from_other {
            total += carrying_sum;
            parts.push(other_lt.tag.clone());
            parts.push(ltc.tag.clone());
            latest_filed = latest_filed
                .max(other_lt.filed.clone())
                .max(ltc.filed.clone());
            push_st_borrowings(&mut total, &mut parts, &mut latest_filed, Some(ltc.val));
        } else {
            total += lt.val;
            parts.push(lt.tag);
            latest_filed = latest_filed.max(lt.filed);
            if let Some(l) = disjoint_loc_c {
                total += l.val;
                parts.push(l.tag.clone());
                latest_filed = latest_filed.max(l.filed.clone());
            }
            if lt_already_includes_current {
                push_st_borrowings(
                    &mut total,
                    &mut parts,
                    &mut latest_filed,
                    lt_current.as_ref().map(|p| p.val),
                );
            } else {
                push_disjoint_current(&mut total, &mut parts, &mut latest_filed);
            }
        }
    } else if missing_current_lt || missing_noncurrent_lt {
        let note = match (missing_current_lt, missing_noncurrent_lt) {
            (true, true) => "incomplete_current_and_noncurrent_debt_coverage",
            (true, false) => "missing_current_portion_of_lt_debt_with_nonzero_maturities",
            (false, true) => "missing_noncurrent_debt_with_partial_loc_or_maturities",
            _ => "incomplete_debt_coverage",
        };
        return PickedValue {
            val: Decimal::ZERO,
            tag: "absent".to_owned(),
            filed: String::new(),
            period_end: period_end.to_owned(),
            note: Some(note.to_owned()),
        };
    } else {
        push_disjoint_current(&mut total, &mut parts, &mut latest_filed);
        if carrying
            .as_ref()
            .is_some_and(|ca| ca.val > Decimal::ZERO && ca.val > total * Decimal::new(115, 2))
        {
            return PickedValue {
                val: Decimal::ZERO,
                tag: "absent".to_owned(),
                filed: String::new(),
                period_end: period_end.to_owned(),
                note: Some("missing_noncurrent_debt_below_carrying_amount".to_owned()),
            };
        }
    }

    if parts.is_empty() {
        PickedValue {
            val: Decimal::ZERO,
            tag: "absent".to_owned(),
            filed: String::new(),
            period_end: period_end.to_owned(),
            note: Some("absent_in_xbrl_assumed_zero".to_owned()),
        }
    } else {
        PickedValue {
            val: total,
            tag: parts.join(" + "),
            filed: latest_filed,
            period_end: period_end.to_owned(),
            note: None,
        }
    }
}

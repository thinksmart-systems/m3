use super::PickedValue;
use super::extract::{FactNamespace, collect_items, pick_instant_bounded, pick_instant_for_period};
use super::tags::*;
use rust_decimal::Decimal;

pub(super) enum CashExtraction {
    Present(PickedValue),
    Ambiguous(PickedValue),
    Missing,
}

enum GenericMarketableClass {
    Current(PickedValue),
    NoncurrentExcluded,
    Missing,
    Ambiguous(String),
}

fn sum_known_current_assets_excl_ms(
    us_gaap: Option<&FactNamespace<'_>>,
    forms: &[&str],
    end_days: i64,
    cash_val: Decimal,
    cash_is_unrestricted: bool,
) -> (Decimal, Decimal) {
    let rc_curr = if cash_is_unrestricted {
        pick_instant_for_period(
            us_gaap,
            RESTRICTED_CASH_CURRENT_TAGS,
            "USD",
            forms,
            end_days,
            15,
        )
        .map_or(Decimal::ZERO, |p| p.val)
    } else {
        Decimal::ZERO
    };
    let ar = pick_instant_for_period(us_gaap, AR_CURRENT_TAGS, "USD", forms, end_days, 15)
        .map_or(Decimal::ZERO, |p| p.val);
    let inv = pick_instant_for_period(us_gaap, INVENTORY_TAGS, "USD", forms, end_days, 15)
        .map_or(Decimal::ZERO, |p| p.val);
    let prepaid_and_other = pick_instant_for_period(
        us_gaap,
        PREPAID_AND_OTHER_CURRENT_TAGS,
        "USD",
        forms,
        end_days,
        15,
    )
    .map_or_else(
        || {
            let prepaid =
                pick_instant_for_period(us_gaap, PREPAID_CURRENT_TAGS, "USD", forms, end_days, 15)
                    .map_or(Decimal::ZERO, |p| p.val);
            let other = pick_instant_for_period(
                us_gaap,
                OTHER_CURRENT_ONLY_TAGS,
                "USD",
                forms,
                end_days,
                15,
            )
            .map_or(Decimal::ZERO, |p| p.val);
            prepaid + other
        },
        |p| p.val,
    );
    let core_without_ms = cash_val + rc_curr + ar + inv + prepaid_and_other;
    let extra: Decimal = EXTRA_CURRENT_ASSET_GROUPS
        .iter()
        .filter_map(|group| pick_instant_for_period(us_gaap, group, "USD", forms, end_days, 15))
        .map(|p| p.val)
        .sum();
    (core_without_ms, core_without_ms + extra)
}

fn current_assets_reconcile_with_addition(
    assets_current: Decimal,
    core_without_ms: Decimal,
    full_without_ms: Decimal,
    addition: Decimal,
    tol: Decimal,
) -> bool {
    let half_add = addition / Decimal::from(2);
    let core_with = (assets_current - (core_without_ms + addition)).abs() <= tol
        && (assets_current - core_without_ms).abs() > half_add;
    let full_with = (assets_current - (full_without_ms + addition)).abs() <= tol
        && (assets_current - full_without_ms).abs() > half_add;
    (core_with && (assets_current - full_without_ms).abs() > tol) || full_with
}

fn sum_known_noncurrent_assets(
    us_gaap: Option<&FactNamespace<'_>>,
    forms: &[&str],
    end_days: i64,
) -> Decimal {
    let base: Decimal = NONCURRENT_ASSET_GROUPS
        .iter()
        .filter_map(|group| pick_instant_for_period(us_gaap, group, "USD", forms, end_days, 15))
        .map(|p| p.val)
        .sum();
    let intangibles =
        pick_instant_for_period(us_gaap, INTANGIBLE_EXCL_GW_TAGS, "USD", forms, end_days, 15)
            .map_or_else(
                || {
                    let finite = pick_instant_for_period(
                        us_gaap,
                        INTANGIBLE_FINITE_TAGS,
                        "USD",
                        forms,
                        end_days,
                        15,
                    )
                    .map_or(Decimal::ZERO, |p| p.val);
                    let indef = pick_instant_for_period(
                        us_gaap,
                        INTANGIBLE_INDEF_TAGS,
                        "USD",
                        forms,
                        end_days,
                        15,
                    )
                    .map_or(Decimal::ZERO, |p| p.val);
                    finite + indef
                },
                |p| p.val,
            );
    base + intangibles
}

fn classify_generic_marketable_securities(
    us_gaap: Option<&FactNamespace<'_>>,
    forms: &[&str],
    end_days: i64,
    cash_val: Decimal,
    cash_is_unrestricted: bool,
) -> GenericMarketableClass {
    let Some(ms) = pick_instant_for_period(
        us_gaap,
        GENERIC_MARKETABLE_SECURITIES_TAGS,
        "USD",
        forms,
        end_days,
        15,
    ) else {
        return GenericMarketableClass::Missing;
    };
    if ms.val <= Decimal::ZERO {
        return GenericMarketableClass::NoncurrentExcluded;
    }

    let period_forms = &["10-K", "10-K/A", "10-Q", "10-Q/A"];
    let nc_opt = has_positive_instant_any(
        us_gaap,
        NONCURRENT_MARKETABLE_SECURITIES_TAGS,
        period_forms,
        end_days,
    );
    let assets_current =
        pick_instant_for_period(us_gaap, ASSETS_CURRENT_TAGS, "USD", forms, end_days, 15);
    let tol = assets_current
        .as_ref()
        .map_or(ms.val.abs(), |ac| ac.val.abs())
        / Decimal::from(500);
    let tol = tol.max(Decimal::from(1000));

    if let Some((nc_tag, nc_val)) = nc_opt {
        if ms.val <= nc_val + tol {
            return GenericMarketableClass::NoncurrentExcluded;
        }
        let current_rem = ms.val - nc_val;
        if let Some(ref ac) = assets_current {
            let (core_without_ms, full_without_ms) = sum_known_current_assets_excl_ms(
                us_gaap,
                forms,
                end_days,
                cash_val,
                cash_is_unrestricted,
            );
            if (ac.val - core_without_ms).abs() > tol
                && current_assets_reconcile_with_addition(
                    ac.val,
                    core_without_ms,
                    full_without_ms,
                    current_rem,
                    tol,
                )
            {
                return GenericMarketableClass::Current(PickedValue {
                    val: current_rem,
                    tag: format!("derived({} - {nc_tag})", ms.tag),
                    filed: ms.filed,
                    period_end: ms.period_end,
                    note: Some("generic_marketable_securities_net_of_noncurrent".to_owned()),
                });
            }
        }
        return GenericMarketableClass::Ambiguous(
            "ambiguous_marketable_securities_mixed_current_noncurrent".to_owned(),
        );
    }

    let Some(assets_current) = assets_current else {
        return GenericMarketableClass::Ambiguous(
            "ambiguous_marketable_securities_without_assets_current".to_owned(),
        );
    };

    let (core_without_ms, full_without_ms) =
        sum_known_current_assets_excl_ms(us_gaap, forms, end_days, cash_val, cash_is_unrestricted);
    let core_excl = (assets_current.val - core_without_ms).abs() <= tol;
    let full_excl = (assets_current.val - full_without_ms).abs() <= tol;
    let core_with = (assets_current.val - (core_without_ms + ms.val)).abs() <= tol
        && (assets_current.val - core_without_ms).abs() > ms.val / Decimal::from(2);

    if core_excl || (full_excl && !core_with) || core_without_ms + ms.val > assets_current.val + tol
    {
        return GenericMarketableClass::NoncurrentExcluded;
    }
    if current_assets_reconcile_with_addition(
        assets_current.val,
        core_without_ms,
        full_without_ms,
        ms.val,
        tol,
    ) {
        return GenericMarketableClass::Current(ms);
    }

    if let Some(assets) =
        pick_instant_for_period(us_gaap, ASSETS_TOTAL_TAGS, "USD", forms, end_days, 15)
    {
        let expected_nc = assets.val - assets_current.val;
        let known_nc = sum_known_noncurrent_assets(us_gaap, forms, end_days);
        if (expected_nc - known_nc) < (ms.val - tol) {
            return GenericMarketableClass::Current(ms);
        }
    }

    GenericMarketableClass::Ambiguous(
        "ambiguous_marketable_securities_unreconciled_current_assets".to_owned(),
    )
}

fn resolve_restricted_cash_for_combined(
    us_gaap: Option<&FactNamespace<'_>>,
    forms: &[&str],
    end_days: i64,
) -> Option<(Decimal, String)> {
    let rc_curr = pick_instant_for_period(
        us_gaap,
        RESTRICTED_CASH_CURRENT_TAGS,
        "USD",
        forms,
        end_days,
        15,
    );
    let rc_noncurr = pick_instant_for_period(
        us_gaap,
        RESTRICTED_CASH_NONCURRENT_TAGS,
        "USD",
        forms,
        end_days,
        15,
    );
    let rc_total = pick_instant_for_period(
        us_gaap,
        RESTRICTED_CASH_TOTAL_TAGS,
        "USD",
        forms,
        end_days,
        15,
    );
    match (&rc_curr, &rc_noncurr) {
        (Some(c), Some(n)) => Some((c.val + n.val, format!("{} + {}", c.tag, n.tag))),
        (Some(p), None) | (None, Some(p)) => match rc_total {
            Some(tot) if tot.val >= p.val => Some((tot.val, tot.tag)),
            _ => Some((p.val, p.tag.clone())),
        },
        (None, None) => rc_total.map(|r| (r.val, r.tag)),
    }
}

fn combine_disjoint_cash_and_equiv(
    us_gaap: Option<&FactNamespace<'_>>,
    forms: &[&str],
    end_days: i64,
    period_end: &str,
    cash_only: PickedValue,
    equiv: PickedValue,
    combined_rc_and_restricted: Option<(Decimal, Option<Decimal>)>,
) -> PickedValue {
    let sum_val = cash_only.val + equiv.val;
    let should_combine = if let Some((crc_val, rc_opt)) = combined_rc_and_restricted {
        let rc_val = rc_opt.unwrap_or(Decimal::ZERO);
        let net_rc = crc_val - rc_val;
        let tol = (crc_val.abs().max(sum_val) / Decimal::from(500)).max(Decimal::from(1000));
        (net_rc - sum_val).abs() <= tol
            && (net_rc - cash_only.val).abs() > equiv.val / Decimal::from(2)
    } else if cash_only.filed == equiv.filed
        && let Some(ac) =
            pick_instant_for_period(us_gaap, ASSETS_CURRENT_TAGS, "USD", forms, end_days, 15)
    {
        let (core_co, full_co) =
            sum_known_current_assets_excl_ms(us_gaap, forms, end_days, cash_only.val, true);
        let st_known =
            pick_instant_for_period(us_gaap, ST_INVESTMENT_TAGS, "USD", forms, end_days, 15)
                .map_or(Decimal::ZERO, |s| s.val);
        let tol = (ac.val.abs() / Decimal::from(500)).max(Decimal::from(1000));
        let already_reconciled = (ac.val - (core_co + st_known)).abs() <= tol
            || (ac.val - (full_co + st_known)).abs() <= tol;
        let reconciles_with_equiv = ((ac.val - (core_co + equiv.val + st_known)).abs() <= tol
            || (ac.val - (full_co + equiv.val + st_known)).abs() <= tol)
            && (ac.val - (core_co + st_known)).abs() > equiv.val / Decimal::from(2);
        !already_reconciled && reconciles_with_equiv
    } else {
        false
    };

    if should_combine {
        PickedValue {
            val: sum_val,
            tag: format!("{} + {}", cash_only.tag, equiv.tag),
            filed: cash_only.filed.max(equiv.filed),
            period_end: period_end.to_owned(),
            note: Some("disjoint_cash_and_equivalents".to_owned()),
        }
    } else {
        cash_only
    }
}

fn current_assets_tol(ac_val: Decimal) -> Decimal {
    (ac_val.abs() / Decimal::from(500)).max(Decimal::from(1000))
}

struct CashPeriodCtx<'a> {
    us_gaap: Option<&'a FactNamespace<'a>>,
    forms: &'a [&'a str],
    end_days: i64,
    period_end: &'a str,
    ac_opt: Option<&'a PickedValue>,
}

fn verify_mmf_overlap_st_split(
    ctx: &CashPeriodCtx<'_>,
    cash: &PickedValue,
    st_val: &PickedValue,
    mmf: &PickedValue,
) -> Option<PickedValue> {
    if mmf.val <= Decimal::ZERO || mmf.val > cash.val || st_val.val <= mmf.val {
        return None;
    }
    let st_outside = st_val.val - mmf.val;
    if let Some(ac) = ctx.ac_opt
        && cash.val + st_outside > ac.val + current_assets_tol(ac.val)
    {
        return None;
    }
    let cash_only = pick_instant_for_period(
        ctx.us_gaap,
        &[CASH_ONLY_TAG],
        "USD",
        ctx.forms,
        ctx.end_days,
        15,
    )?;
    let deposits_curr = pick_instant_for_period(
        ctx.us_gaap,
        DEPOSITS_ASSETS_CURRENT_TAGS,
        "USD",
        ctx.forms,
        ctx.end_days,
        15,
    )
    .map_or(Decimal::ZERO, |p| p.val);
    let cash_tol = current_assets_tol(cash.val);
    if (cash_only.val + deposits_curr + mmf.val - cash.val).abs() > cash_tol {
        return None;
    }
    let other_curr = pick_instant_for_period(
        ctx.us_gaap,
        PREPAID_AND_OTHER_CURRENT_TAGS,
        "USD",
        ctx.forms,
        ctx.end_days,
        15,
    )
    .or_else(|| {
        pick_instant_for_period(
            ctx.us_gaap,
            OTHER_CURRENT_ONLY_TAGS,
            "USD",
            ctx.forms,
            ctx.end_days,
            15,
        )
    })
    .map_or(Decimal::ZERO, |p| p.val);
    if other_curr < st_outside {
        return None;
    }
    Some(PickedValue {
        val: cash.val + st_outside,
        tag: format!("{} + derived({} - {})", cash.tag, st_val.tag, mmf.tag),
        filed: cash
            .filed
            .as_str()
            .max(st_val.filed.as_str())
            .max(mmf.filed.as_str())
            .to_owned(),
        period_end: ctx.period_end.to_owned(),
        note: Some("st_investments_net_of_mmf_in_cash".to_owned()),
    })
}

/// Selects the authoritative short-term investment candidate for a period, prioritizing the
/// reported aggregate (`ShortTermInvestments`) over partial component tags and reconciling
/// disjoint components against `AssetsCurrent` while preserving selected provenance.
fn select_best_st_investment_candidate(
    ctx: &CashPeriodCtx<'_>,
    cash: &PickedValue,
    cash_is_unrestricted: bool,
    ac_ceiling: Option<Decimal>,
) -> Option<PickedValue> {
    let mut candidates: Vec<PickedValue> = Vec::with_capacity(ST_INVESTMENT_TAGS.len());
    for tag in ST_INVESTMENT_TAGS {
        if let Some(cand) = pick_instant_bounded(
            ctx.us_gaap,
            &[tag],
            "USD",
            ctx.forms,
            ctx.end_days,
            15,
            ac_ceiling,
        ) && cand.val >= Decimal::ZERO
        {
            candidates.push(cand);
        }
    }
    if candidates.is_empty() {
        return None;
    }

    let (core_without_ms, full_without_ms) = if ctx.ac_opt.is_some() {
        sum_known_current_assets_excl_ms(
            ctx.us_gaap,
            ctx.forms,
            ctx.end_days,
            cash.val,
            cash_is_unrestricted,
        )
    } else {
        (Decimal::ZERO, Decimal::ZERO)
    };

    let fits_and_reconciles = |val: Decimal| -> bool {
        let Some(ac) = ctx.ac_opt else {
            return false;
        };
        let tol = current_assets_tol(ac.val);
        cash.val + val <= ac.val + tol
            && full_without_ms + val <= ac.val + tol
            && current_assets_reconcile_with_addition(
                ac.val,
                core_without_ms,
                full_without_ms,
                val,
                tol,
            )
    };

    if let Some(agg) = candidates.iter().find(|c| c.tag == "ShortTermInvestments") {
        if agg.val > Decimal::ZERO {
            if !fits_and_reconciles(agg.val)
                && let Some(alt) = candidates
                    .iter()
                    .filter(|c| {
                        c.tag != "ShortTermInvestments"
                            && c.val > agg.val
                            && fits_and_reconciles(c.val)
                    })
                    .max_by_key(|c| c.val)
            {
                return Some(alt.clone());
            }
            return Some(agg.clone());
        }
        if let Some(alt) = candidates
            .iter()
            .filter(|c| {
                c.tag != "ShortTermInvestments"
                    && c.val > Decimal::ZERO
                    && fits_and_reconciles(c.val)
            })
            .max_by_key(|c| c.val)
        {
            return Some(alt.clone());
        }
        return Some(agg.clone());
    }

    // Disjoint component sum when ShortTermInvestments is absent: combine a primary ST bucket
    // with OtherShortTermInvestments strictly when the sum reconciles AssetsCurrent and neither
    // part alone does.
    if let Some(other) = candidates
        .iter()
        .find(|c| c.tag == "OtherShortTermInvestments" && c.val > Decimal::ZERO)
    {
        for prim in candidates
            .iter()
            .filter(|c| c.tag != "OtherShortTermInvestments" && c.val > Decimal::ZERO)
        {
            let combined_val = prim.val + other.val;
            if fits_and_reconciles(combined_val)
                && !fits_and_reconciles(prim.val)
                && !fits_and_reconciles(other.val)
            {
                return Some(PickedValue {
                    val: combined_val,
                    tag: format!("{} + {}", prim.tag, other.tag),
                    filed: prim.filed.as_str().max(other.filed.as_str()).to_owned(),
                    period_end: ctx.period_end.to_owned(),
                    note: Some("short_term_investment_disjoint_components_reconciled".to_owned()),
                });
            }
        }
    }

    if candidates.first().is_some_and(|c| c.val == Decimal::ZERO)
        && let Some(alt) = candidates
            .iter()
            .find(|c| c.val > Decimal::ZERO && fits_and_reconciles(c.val))
    {
        return Some(alt.clone());
    }

    candidates.into_iter().next()
}

/// Detects when a missing standard ST investment tag reflects omitted current marketable
/// securities/deposits (e.g., extension tags hidden from SEC standard facts alongside an
/// unexplained AssetsCurrent shortfall) rather than a verified cash-only balance sheet.
fn detect_omitted_current_st_investments(
    ctx: &CashPeriodCtx<'_>,
    cash: &PickedValue,
    cash_is_unrestricted: bool,
) -> Option<String> {
    let ac = ctx.ac_opt?;
    let tol = current_assets_tol(ac.val);
    let (core_without_ms, full_without_ms) = sum_known_current_assets_excl_ms(
        ctx.us_gaap,
        ctx.forms,
        ctx.end_days,
        cash.val,
        cash_is_unrestricted,
    );
    let deposits_overlap = if cash.tag == CASH_AND_EQUIV_TAG {
        pick_instant_for_period(
            ctx.us_gaap,
            DEPOSITS_ASSETS_CURRENT_TAGS,
            "USD",
            ctx.forms,
            ctx.end_days,
            15,
        )
        .filter(|dep| dep.val > Decimal::ZERO && dep.val <= cash.val)
        .map_or(Decimal::ZERO, |dep| dep.val)
    } else {
        Decimal::ZERO
    };
    let mut adj_full = (full_without_ms - deposits_overlap).max(core_without_ms);

    if pick_instant_for_period(
        ctx.us_gaap,
        AR_CURRENT_TAGS,
        "USD",
        ctx.forms,
        ctx.end_days,
        15,
    )
    .is_none()
        && let Some(ar_fb) = pick_instant_for_period(
            ctx.us_gaap,
            AR_FALLBACK_TAGS,
            "USD",
            ctx.forms,
            ctx.end_days,
            15,
        )
    {
        adj_full += ar_fb.val;
    }
    if pick_instant_for_period(
        ctx.us_gaap,
        INVENTORY_TAGS,
        "USD",
        ctx.forms,
        ctx.end_days,
        15,
    )
    .is_none()
        && let Some(inv_fb) = pick_instant_for_period(
            ctx.us_gaap,
            INVENTORY_SUBTOTAL_FALLBACK_TAGS,
            "USD",
            ctx.forms,
            ctx.end_days,
            15,
        )
    {
        adj_full += inv_fb.val;
    }

    if ac.val - core_without_ms <= tol || ac.val - adj_full <= tol {
        return None;
    }

    let period_forms = &["10-K", "10-K/A", "10-Q", "10-Q/A"];
    if has_positive_instant_any(
        ctx.us_gaap,
        NONCURRENT_MARKETABLE_SECURITIES_TAGS,
        period_forms,
        ctx.end_days,
    )
    .is_some()
        || has_positive_instant_any(
            ctx.us_gaap,
            &["DebtSecuritiesAvailableForSaleExcludingAccruedInterestNoncurrent"],
            period_forms,
            ctx.end_days,
        )
        .is_some()
    {
        return None;
    }

    let has_afs_disclosure = pick_instant_for_period(
        ctx.us_gaap,
        AFS_DISCLOSURE_CLUE_TAGS,
        "USD",
        ctx.forms,
        ctx.end_days,
        15,
    )
    .is_some();

    let has_pos_inv_flow =
        collect_items(ctx.us_gaap, ST_INVESTMENT_FLOW_CLUE_TAGS, "USD", ctx.forms)
            .into_iter()
            .any(|it| (it.end_days - ctx.end_days).abs() <= 15 && it.val > Decimal::ZERO);

    let has_recent_prior_st = collect_items(ctx.us_gaap, ST_INVESTMENT_TAGS, "USD", period_forms)
        .into_iter()
        .any(|it| {
            it.start.is_none()
                && it.val > Decimal::ZERO
                && it.end_days < ctx.end_days - 15
                && (ctx.end_days - it.end_days) <= 450
        });

    if has_afs_disclosure || (has_recent_prior_st && has_pos_inv_flow) {
        return Some("missing_current_st_investments_unreconciled_current_assets".to_owned());
    }
    None
}

fn resolve_st_investment_with_cash(
    ctx: &CashPeriodCtx<'_>,
    cash: &PickedValue,
    cash_is_unrestricted: bool,
    st_val: &PickedValue,
) -> CashExtraction {
    let exceeds_ac = ctx.ac_opt.is_some_and(|ac| {
        let tol = current_assets_tol(ac.val);
        cash.val > ac.val + tol || cash.val + st_val.val > ac.val + tol
    });
    let mmf_opt = pick_instant_for_period(
        ctx.us_gaap,
        MONEY_MARKET_FUNDS_TAGS,
        "USD",
        ctx.forms,
        ctx.end_days,
        15,
    );
    let (core_without_ms, full_without_ms) = if mmf_opt.is_some() {
        sum_known_current_assets_excl_ms(
            ctx.us_gaap,
            ctx.forms,
            ctx.end_days,
            cash.val,
            cash_is_unrestricted,
        )
    } else {
        (Decimal::ZERO, Decimal::ZERO)
    };

    if let Some(ref mmf) = mmf_opt
        && mmf.val > Decimal::ZERO
        && mmf.val <= cash.val
    {
        let mmf_tol = current_assets_tol(st_val.val.max(mmf.val));
        let reconciles_full = ctx.ac_opt.is_some_and(|ac| {
            current_assets_reconcile_with_addition(
                ac.val,
                core_without_ms,
                full_without_ms,
                st_val.val,
                current_assets_tol(ac.val),
            )
        });
        if (st_val.val - mmf.val).abs() <= mmf_tol && (exceeds_ac || !reconciles_full) {
            return CashExtraction::Present(PickedValue {
                val: cash.val,
                tag: cash.tag.clone(),
                filed: cash.filed.clone(),
                period_end: ctx.period_end.to_owned(),
                note: cash.note.clone(),
            });
        }
        if (exceeds_ac || st_val.tag.starts_with("AvailableForSaleSecurities"))
            && (exceeds_ac || !reconciles_full)
        {
            if let Some(split) = verify_mmf_overlap_st_split(ctx, cash, st_val, mmf) {
                return CashExtraction::Present(split);
            }
            if exceeds_ac {
                return CashExtraction::Ambiguous(PickedValue {
                    val: Decimal::ZERO,
                    tag: "absent".to_owned(),
                    filed: cash.filed.as_str().max(st_val.filed.as_str()).to_owned(),
                    period_end: ctx.period_end.to_owned(),
                    note: Some("cash_and_st_exceeds_current_assets_unverified_split".to_owned()),
                });
            }
        }
    }

    if exceeds_ac {
        return CashExtraction::Ambiguous(PickedValue {
            val: Decimal::ZERO,
            tag: "absent".to_owned(),
            filed: cash.filed.as_str().max(st_val.filed.as_str()).to_owned(),
            period_end: ctx.period_end.to_owned(),
            note: Some("cash_and_st_exceeds_current_assets_unverified_split".to_owned()),
        });
    }

    CashExtraction::Present(PickedValue {
        val: cash.val + st_val.val,
        tag: format!("{} + {}", cash.tag, st_val.tag),
        filed: cash.filed.as_str().max(st_val.filed.as_str()).to_owned(),
        period_end: ctx.period_end.to_owned(),
        note: cash.note.clone(),
    })
}

fn enforce_current_assets_ceiling(
    res: CashExtraction,
    ac_opt: Option<&PickedValue>,
    period_end: &str,
) -> CashExtraction {
    let CashExtraction::Present(ref p) = res else {
        return res;
    };
    if let Some(ac) = ac_opt
        && p.val > ac.val + current_assets_tol(ac.val)
    {
        return CashExtraction::Ambiguous(PickedValue {
            val: Decimal::ZERO,
            tag: "absent".to_owned(),
            filed: p.filed.clone(),
            period_end: period_end.to_owned(),
            note: Some("cash_and_st_exceeds_current_assets".to_owned()),
        });
    }
    res
}

fn extract_component_cash_and_st(
    us_gaap: Option<&FactNamespace<'_>>,
    forms: &[&str],
    end_days: i64,
    period_end: &str,
    ac_opt: Option<&PickedValue>,
) -> (CashExtraction, bool) {
    let ac_ceiling = ac_opt.map(|ac| ac.val + current_assets_tol(ac.val));
    let cce = pick_instant_bounded(
        us_gaap,
        &[CASH_AND_EQUIV_TAG],
        "USD",
        forms,
        end_days,
        15,
        ac_ceiling,
    );
    let cash_only = pick_instant_bounded(
        us_gaap,
        &[CASH_ONLY_TAG],
        "USD",
        forms,
        end_days,
        15,
        ac_ceiling,
    );
    let equiv_only = pick_instant_bounded(
        us_gaap,
        CASH_EQUIVALENTS_ONLY_TAGS,
        "USD",
        forms,
        end_days,
        15,
        ac_ceiling,
    );
    let combined_rc = pick_instant_bounded(
        us_gaap,
        CASH_RESTRICTED_COMBINED_TAGS,
        "USD",
        forms,
        end_days,
        15,
        ac_ceiling,
    );
    let restricted = resolve_restricted_cash_for_combined(us_gaap, forms, end_days);

    let (cash, cash_is_unrestricted) = if let Some(unrestricted) = cce {
        (unrestricted, true)
    } else if let Some(co) = cash_only {
        let combined_rc_and_restricted = combined_rc
            .as_ref()
            .map(|c| (c.val, restricted.as_ref().map(|(v, _)| *v)));
        let resolved = match equiv_only.filter(|e| e.val > Decimal::ZERO) {
            Some(eq) => combine_disjoint_cash_and_equiv(
                us_gaap,
                forms,
                end_days,
                period_end,
                co,
                eq,
                combined_rc_and_restricted,
            ),
            None => co,
        };
        (resolved, true)
    } else if let Some(crc) = combined_rc {
        if let Some((rc_val, rc_tag)) = restricted {
            if crc.val >= rc_val {
                let derived = PickedValue {
                    val: crc.val - rc_val,
                    tag: format!("derived({} - {rc_tag})", crc.tag),
                    filed: crc.filed,
                    period_end: period_end.to_owned(),
                    note: Some("unrestricted_cash_net_of_restricted".to_owned()),
                };
                (derived, true)
            } else {
                return (
                    CashExtraction::Ambiguous(PickedValue {
                        val: Decimal::ZERO,
                        tag: "absent".to_owned(),
                        filed: crc.filed,
                        period_end: period_end.to_owned(),
                        note: Some("restricted_cash_exceeds_combined_cash".to_owned()),
                    }),
                    true,
                );
            }
        } else if let Some(eq) = equiv_only
            && (crc.val - eq.val).abs() <= current_assets_tol(crc.val.max(eq.val))
        {
            (eq, true)
        } else {
            return (
                CashExtraction::Ambiguous(PickedValue {
                    val: Decimal::ZERO,
                    tag: "absent".to_owned(),
                    filed: crc.filed,
                    period_end: period_end.to_owned(),
                    note: Some("combined_restricted_cash_missing_restricted_deduction".to_owned()),
                }),
                false,
            );
        }
    } else if let Some(eq) = equiv_only {
        (eq, true)
    } else {
        return (CashExtraction::Missing, false);
    };

    let ctx = CashPeriodCtx {
        us_gaap,
        forms,
        end_days,
        period_end,
        ac_opt,
    };
    if let Some(st_val) =
        select_best_st_investment_candidate(&ctx, &cash, cash_is_unrestricted, ac_ceiling)
    {
        let ext = resolve_st_investment_with_cash(&ctx, &cash, cash_is_unrestricted, &st_val);
        return (
            enforce_current_assets_ceiling(ext, ac_opt, period_end),
            cash_is_unrestricted,
        );
    }

    let ext = match classify_generic_marketable_securities(
        us_gaap,
        forms,
        end_days,
        cash.val,
        cash_is_unrestricted,
    ) {
        GenericMarketableClass::Current(st_val) => CashExtraction::Present(PickedValue {
            val: cash.val + st_val.val,
            tag: format!("{} + {}", cash.tag, st_val.tag),
            filed: cash.filed.max(st_val.filed),
            period_end: period_end.to_owned(),
            note: st_val.note.or(cash.note),
        }),
        GenericMarketableClass::NoncurrentExcluded => CashExtraction::Present(PickedValue {
            val: cash.val,
            tag: cash.tag,
            filed: cash.filed,
            period_end: period_end.to_owned(),
            note: cash.note,
        }),
        GenericMarketableClass::Missing => {
            if let Some(reason) =
                detect_omitted_current_st_investments(&ctx, &cash, cash_is_unrestricted)
            {
                CashExtraction::Ambiguous(PickedValue {
                    val: Decimal::ZERO,
                    tag: "absent".to_owned(),
                    filed: cash.filed,
                    period_end: period_end.to_owned(),
                    note: Some(reason),
                })
            } else {
                CashExtraction::Present(PickedValue {
                    val: cash.val,
                    tag: cash.tag,
                    filed: cash.filed,
                    period_end: period_end.to_owned(),
                    note: cash.note,
                })
            }
        }
        GenericMarketableClass::Ambiguous(reason) => CashExtraction::Ambiguous(PickedValue {
            val: Decimal::ZERO,
            tag: "absent".to_owned(),
            filed: cash.filed,
            period_end: period_end.to_owned(),
            note: Some(reason),
        }),
    };
    (
        enforce_current_assets_ceiling(ext, ac_opt, period_end),
        cash_is_unrestricted,
    )
}

pub(super) fn extract_cash_and_st(
    us_gaap: Option<&FactNamespace<'_>>,
    forms: &[&str],
    end_days: i64,
    period_end: &str,
) -> CashExtraction {
    let ac_opt = pick_instant_for_period(us_gaap, ASSETS_CURRENT_TAGS, "USD", forms, end_days, 15);
    let ac_ceiling = ac_opt
        .as_ref()
        .map(|ac| ac.val + current_assets_tol(ac.val));
    let (comp, comp_unrestricted) =
        extract_component_cash_and_st(us_gaap, forms, end_days, period_end, ac_opt.as_ref());
    if let Some(combined) = pick_instant_bounded(
        us_gaap,
        CASH_COMBINED_TAGS,
        "USD",
        forms,
        end_days,
        15,
        ac_ceiling,
    ) {
        if combined.val == Decimal::ZERO {
            let res = match comp {
                CashExtraction::Present(p) if p.val > Decimal::ZERO => CashExtraction::Present(p),
                CashExtraction::Ambiguous(p) => CashExtraction::Ambiguous(p),
                _ => CashExtraction::Present(combined),
            };
            return enforce_current_assets_ceiling(res, ac_opt.as_ref(), period_end);
        }
        if ac_opt
            .as_ref()
            .is_some_and(|ac| combined.val > ac.val + current_assets_tol(ac.val))
        {
            let res = match comp {
                CashExtraction::Present(p)
                    if ac_opt
                        .as_ref()
                        .is_none_or(|ac| p.val <= ac.val + current_assets_tol(ac.val)) =>
                {
                    CashExtraction::Present(p)
                }
                _ => CashExtraction::Ambiguous(PickedValue {
                    val: Decimal::ZERO,
                    tag: "absent".to_owned(),
                    filed: combined.filed,
                    period_end: period_end.to_owned(),
                    note: Some("combined_cash_exceeds_current_assets".to_owned()),
                }),
            };
            return enforce_current_assets_ceiling(res, ac_opt.as_ref(), period_end);
        }
        let combined_rc = pick_instant_bounded(
            us_gaap,
            CASH_RESTRICTED_COMBINED_TAGS,
            "USD",
            forms,
            end_days,
            15,
            ac_ceiling,
        );
        let restricted = resolve_restricted_cash_for_combined(us_gaap, forms, end_days);
        let combined_includes_restricted = combined_rc.as_ref().is_some_and(|crc| {
            let tol = (crc.val.abs().max(combined.val.abs()) / Decimal::from(500))
                .max(Decimal::from(1000));
            (crc.val - combined.val).abs() <= tol
                && restricted
                    .as_ref()
                    .is_some_and(|(rc_val, _)| *rc_val > Decimal::ZERO)
        });
        if comp_unrestricted
            && let CashExtraction::Present(ref p) = comp
            && (p.val > combined.val || (combined_includes_restricted && p.val < combined.val))
        {
            return enforce_current_assets_ceiling(
                CashExtraction::Present(p.clone()),
                ac_opt.as_ref(),
                period_end,
            );
        }
        return enforce_current_assets_ceiling(
            CashExtraction::Present(combined),
            ac_opt.as_ref(),
            period_end,
        );
    }

    enforce_current_assets_ceiling(comp, ac_opt.as_ref(), period_end)
}

pub(super) fn has_positive_instant_any(
    us_gaap: Option<&FactNamespace<'_>>,
    tags: &[&str],
    forms: &[&str],
    end_days: i64,
) -> Option<(String, Decimal)> {
    for tag in tags {
        if let Some(p) = pick_instant_for_period(us_gaap, &[tag], "USD", forms, end_days, 15)
            && p.val > Decimal::ZERO
        {
            return Some((p.tag, p.val));
        }
    }
    None
}

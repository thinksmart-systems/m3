use rust_decimal::Decimal;

use crate::{
    edgar,
    model::{
        AnnualMetricRow, CompanyEntry, FieldProvenance, MungerReport, PriceSnapshot,
        RawCompanyFactsSummary, WarningFlag, WarningSeverity,
    },
};

use super::{
    REPORT_SCHEMA_VERSION, are_consecutive_fiscal_rows, compute_valuation, derive_strike_status,
    from_annual, from_ttm, guards_from_provenance, has_absent_provenance, hundred,
    is_share_basis_mismatched, is_supplemental_security_ticker, is_unresolved_facts_ticker,
    last_consecutive_five_years, latest_summary_filing_end, mean_and_stddev,
    prov_has_share_mismatch, share_basis_mismatch_warning, unresolved_share_basis_warning,
};

pub(crate) struct AnnualReportBasis {
    pub row: AnnualMetricRow,
    pub ending_shares: Decimal,
    pub provenance: Vec<FieldProvenance>,
}

pub(crate) struct TtmReportBasis {
    pub row: AnnualMetricRow,
    pub ending_shares: Option<Decimal>,
    pub provenance: Vec<FieldProvenance>,
    pub latest_ytd: crate::model::YtdPeriodFinancials,
}

pub(crate) struct MetricReportInputs {
    pub raw_sha256: Option<String>,
    pub annuals: Vec<AnnualReportBasis>,
    pub ttm: Option<TtmReportBasis>,
}

pub fn build_report(
    company: &CompanyEntry,
    facts: Option<&RawCompanyFactsSummary>,
    price: Option<&PriceSnapshot>,
    computed_at_ms: u64,
) -> MungerReport {
    let inputs = MetricReportInputs {
        raw_sha256: facts.map(|f| f.raw_sha256.clone()),
        annuals: facts
            .map(|f| {
                f.annuals
                    .iter()
                    .map(|a| AnnualReportBasis {
                        row: from_annual(a),
                        ending_shares: a.ending_shares,
                        provenance: a.provenance.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ttm: facts.and_then(|f| {
            f.ttm.as_ref().map(|t| TtmReportBasis {
                row: from_ttm(t),
                ending_shares: Some(t.ending_shares),
                provenance: t.provenance.clone(),
                latest_ytd: t.latest_ytd.clone(),
            })
        }),
    };
    let mut rep = build_report_from_metrics_with_basis(
        company,
        &inputs,
        price,
        computed_at_ms,
        facts.map(|f| f.ticker.as_str()),
    );
    if let Some(f) = facts {
        rep.latest_filing_end = latest_summary_filing_end(f).map(str::to_owned);
    }
    debug_assert_eq!(rep.schema_version, REPORT_SCHEMA_VERSION);
    debug_assert!(rep.ticker.eq_ignore_ascii_case(&company.ticker));
    rep
}

pub(crate) fn build_report_from_metrics(
    company: &CompanyEntry,
    inputs: &MetricReportInputs,
    price: Option<&PriceSnapshot>,
    computed_at_ms: u64,
) -> MungerReport {
    build_report_from_metrics_with_basis(company, inputs, price, computed_at_ms, None)
}

fn build_report_from_metrics_with_basis(
    company: &CompanyEntry,
    inputs: &MetricReportInputs,
    price: Option<&PriceSnapshot>,
    computed_at_ms: u64,
    canonical_facts_ticker: Option<&str>,
) -> MungerReport {
    let annual_rows: Vec<AnnualMetricRow> = inputs.annuals.iter().map(|a| a.row.clone()).collect();
    let ttm_row = inputs.ttm.as_ref().map(|t| t.row.clone());
    let latest_ytd = inputs.ttm.as_ref().map(|t| t.latest_ytd.clone());

    let last_five = last_consecutive_five_years(&annual_rows);
    let stats = |metric: fn(&AnnualMetricRow) -> Option<Decimal>| {
        last_five
            .and_then(|rows| rows.iter().map(metric).collect::<Option<Vec<_>>>())
            .and_then(|values| mean_and_stddev(&values))
            .map_or((None, None), |(mean, spread)| (Some(mean), Some(spread)))
    };
    let (roic_5y_avg_pct, roic_5y_stddev_pct) = stats(|row| row.roic_pct);
    let (gross_margin_5y_avg_pct, gross_margin_5y_stddev_pct) = stats(|row| row.gross_margin_pct);

    let share_span_ok = |start_idx: usize, end_idx: usize, min_days: i64, max_days: i64| -> bool {
        if !are_consecutive_fiscal_rows(&annual_rows[start_idx..=end_idx]) {
            return false;
        }
        let (Ok(d0), Ok(d1)) = (
            edgar::parse_date_days(&annual_rows[start_idx].period_end),
            edgar::parse_date_days(&annual_rows[end_idx].period_end),
        ) else {
            return false;
        };
        if !(min_days..=max_days).contains(&(d1 - d0)) {
            return false;
        }
        let start_bad = inputs.annuals.get(start_idx).is_some_and(|a| {
            prov_has_share_mismatch(&a.provenance)
                || edgar::has_share_magnitude_mismatch(a.row.diluted_shares, a.ending_shares)
        });
        let end_bad = inputs.annuals.get(end_idx).is_some_and(|a| {
            prov_has_share_mismatch(&a.provenance)
                || edgar::has_share_magnitude_mismatch(a.row.diluted_shares, a.ending_shares)
        });
        !(start_bad || end_bad)
    };

    let share_change_3y_pct = if annual_rows.len() >= 4 {
        let start_idx = annual_rows.len() - 4;
        let end_idx = annual_rows.len() - 1;
        let latest = &annual_rows[end_idx];
        let base = &annual_rows[start_idx];
        if base.diluted_shares > Decimal::ZERO && share_span_ok(start_idx, end_idx, 950, 1220) {
            Some(((latest.diluted_shares - base.diluted_shares) / base.diluted_shares) * hundred())
        } else {
            None
        }
    } else {
        None
    };

    let share_change_5y_pct = if annual_rows.len() >= 6 {
        let start_idx = annual_rows.len() - 6;
        let end_idx = annual_rows.len() - 1;
        let latest = &annual_rows[end_idx];
        let base = &annual_rows[start_idx];
        if base.diluted_shares > Decimal::ZERO && share_span_ok(start_idx, end_idx, 1650, 2000) {
            Some(((latest.diluted_shares - base.diluted_shares) / base.diluted_shares) * hundred())
        } else {
            None
        }
    } else {
        None
    };

    let latest_row = ttm_row.as_ref().or_else(|| annual_rows.last());
    let latest_prov: &[FieldProvenance] = inputs
        .ttm
        .as_ref()
        .map(|t| t.provenance.as_slice())
        .or_else(|| inputs.annuals.last().map(|a| a.provenance.as_slice()))
        .unwrap_or(&[]);
    let debt_unavailable = has_absent_provenance(latest_prov, &["ttm_total_debt", "total_debt"]);
    let cash_unavailable = has_absent_provenance(latest_prov, &["ttm_cash_and_st", "cash_and_st"])
        || latest_row.is_none_or(|r| r.cash_and_st.is_none());
    let sbc_unavailable = has_absent_provenance(latest_prov, &["ttm_sbc", "sbc"]);
    let tax_unavailable = has_absent_provenance(latest_prov, &["ttm_tax_expense", "tax_expense"]);

    let net_debt = (!debt_unavailable && !cash_unavailable)
        .then(|| latest_row.and_then(|r| r.net_debt))
        .flatten();
    let net_debt_to_owner_earnings = if debt_unavailable || cash_unavailable || sbc_unavailable {
        None
    } else {
        latest_row.and_then(|r| match (r.net_debt, r.strict_owner_earnings) {
            (Some(nd), Some(oe)) if oe > Decimal::ZERO => Some(nd / oe),
            _ => None,
        })
    };

    let unresolved_facts_ticker = canonical_facts_ticker.is_some_and(is_unresolved_facts_ticker);
    let supplemental_to_facts = canonical_facts_ticker.is_some_and(|ft| {
        !is_unresolved_facts_ticker(ft) && is_supplemental_security_ticker(&company.ticker, ft)
    });
    let share_basis_blocked = unresolved_facts_ticker || supplemental_to_facts;
    let valuation = |label: &str, row: &AnnualMetricRow, prov: &[FieldProvenance], ending| {
        let mut guards = guards_from_provenance(&company.ticker, prov, row.diluted_shares, ending);
        guards.cash_available &= row.cash_and_st.is_some();
        guards.share_basis_valid &= !share_basis_blocked;
        (
            compute_valuation(label, row, price, &company.assumptions, guards),
            guards.share_basis_valid,
        )
    };
    let (fy_valuation, fy_valid) = inputs
        .annuals
        .last()
        .map(|a| valuation("FY", &a.row, &a.provenance, Some(a.ending_shares)))
        .unzip();
    let (ttm_valuation, ttm_valid) = inputs
        .ttm
        .as_ref()
        .map(|t| valuation("TTM", &t.row, &t.provenance, t.ending_shares))
        .unzip();
    let share_basis_valid = ttm_valid.or(fy_valid).unwrap_or_else(|| {
        !share_basis_blocked && !is_share_basis_mismatched(&company.ticker, false)
    });

    let mut warnings = Vec::new();
    if let Some(row) = latest_row {
        if !sbc_unavailable
            && let Some(strict_oe) = row.strict_owner_earnings
            && strict_oe <= Decimal::ZERO
        {
            warnings.push(WarningFlag {
                code: "NEGATIVE_STRICT_OE".to_owned(),
                severity: WarningSeverity::Red,
                title: "严苛股东盈余为负".to_owned(),
                detail: format!(
                    "{} 期间 OCF - CapEx - SBC = {:.2}M，经营现金流未能覆盖资本开支与股权激励",
                    row.label,
                    strict_oe / Decimal::from(1_000_000)
                ),
            });
        }
        if let Some(sbc_pct) = row.sbc_to_ocf_pct
            && sbc_pct > Decimal::from(25)
        {
            warnings.push(WarningFlag {
                code: "HIGH_SBC_BURDEN".to_owned(),
                severity: WarningSeverity::Amber,
                title: "股权激励 (SBC) 侵蚀显著".to_owned(),
                detail: format!("SBC 占经营现金流 {:.1}%（高于 25% 警戒线）", sbc_pct),
            });
        }
    }

    if let Some(ytd) = &latest_ytd {
        let ytd_flow_absent = inputs
            .ttm
            .as_ref()
            .is_some_and(|t| has_absent_provenance(&t.provenance, &["ytd_ocf", "ytd_capex"]));
        if !ytd_flow_absent
            && let (Some(ytd_ocf), Some(ytd_capex)) = (ytd.ocf, ytd.capex)
            && ytd_capex > ytd_ocf
        {
            warnings.push(WarningFlag {
                code: "YTD_CAPEX_EXCEEDS_OCF".to_owned(),
                severity: WarningSeverity::Red,
                title: "最新季报期资本开支超过经营现金流".to_owned(),
                detail: format!(
                    "{} CapEx ({:.2}M) > OCF ({:.2}M)，自由现金流转为净消耗",
                    ytd.period_label,
                    ytd_capex / Decimal::from(1_000_000),
                    ytd_ocf / Decimal::from(1_000_000)
                ),
            });
        } else if !ytd_flow_absent
            && let (Some(q_ocf), Some(q_capex)) = (ytd.latest_quarter_ocf, ytd.latest_quarter_capex)
            && q_capex > q_ocf
        {
            warnings.push(WarningFlag {
                code: "LATEST_Q_CAPEX_EXCEEDS_OCF".to_owned(),
                severity: WarningSeverity::Red,
                title: "最近单季资本开支超过经营现金流".to_owned(),
                detail: format!(
                    "{} 单季 CapEx ({:.2}M) > OCF ({:.2}M)",
                    ytd.latest_quarter_label.as_deref().unwrap_or("单季"),
                    q_capex / Decimal::from(1_000_000),
                    q_ocf / Decimal::from(1_000_000)
                ),
            });
        }

        let ytd_buybacks_absent = inputs
            .ttm
            .as_ref()
            .is_some_and(|t| has_absent_provenance(&t.provenance, &["ytd_buybacks"]));
        let fy_buybacks_absent = inputs
            .annuals
            .last()
            .is_some_and(|a| has_absent_provenance(&a.provenance, &["buybacks"]));
        if !ytd_buybacks_absent
            && !fy_buybacks_absent
            && ytd.buybacks.is_some_and(|b| b.is_zero())
            && annual_rows
                .last()
                .and_then(|fy| fy.buybacks)
                .is_some_and(|b| b > Decimal::ZERO)
        {
            warnings.push(WarningFlag {
                code: "BUYBACKS_HALTED".to_owned(),
                severity: WarningSeverity::Amber,
                title: "最新财年迄今股票回购归零".to_owned(),
                detail: format!(
                    "{} 期未发生普通股回购，需核查资本配置转向",
                    ytd.period_label
                ),
            });
        }
    }

    if let Some(ch3) = share_change_3y_pct
        && ch3 > Decimal::from(2)
    {
        warnings.push(WarningFlag {
            code: "SHARE_DILUTION".to_owned(),
            severity: WarningSeverity::Amber,
            title: "近 3 年总股本净稀释".to_owned(),
            detail: format!("近 3 年稀释股本净增长 {:+.2}%", ch3),
        });
    }

    if let Some(roic_avg) = roic_5y_avg_pct
        && roic_avg < Decimal::from(15)
    {
        warnings.push(WarningFlag {
            code: "LOW_ROIC".to_owned(),
            severity: WarningSeverity::Amber,
            title: "5 年平均 ROIC 低于 15%".to_owned(),
            detail: format!("5 年 ROIC 均值 {:.2}%，未达到 15% 护城河门槛", roic_avg),
        });
    }

    if let Some(nd_oe) = net_debt_to_owner_earnings
        && nd_oe > Decimal::from(3)
    {
        warnings.push(WarningFlag {
            code: "HIGH_NET_DEBT".to_owned(),
            severity: WarningSeverity::Amber,
            title: "净负债高于 3 年严苛股东盈余".to_owned(),
            detail: format!("净负债 / 严苛股东盈余 = {:.2}x", nd_oe),
        });
    } else if !sbc_unavailable
        && net_debt.is_some_and(|nd| nd > Decimal::ZERO)
        && latest_row
            .and_then(|r| r.strict_owner_earnings)
            .is_some_and(|oe| oe <= Decimal::ZERO)
    {
        warnings.push(WarningFlag {
            code: "NET_DEBT_WITH_NEG_OE".to_owned(),
            severity: WarningSeverity::Amber,
            title: "存在净负债且严苛股东盈余为负".to_owned(),
            detail: "负现金流期间同时背负净债务，需警惕再融资风险".to_owned(),
        });
    }

    if let Some(gm_std) = gross_margin_5y_stddev_pct
        && gm_std > Decimal::from(4)
    {
        warnings.push(WarningFlag {
            code: "UNSTABLE_GROSS_MARGIN".to_owned(),
            severity: WarningSeverity::Amber,
            title: "毛利率 5 年波动偏大".to_owned(),
            detail: format!("5 年毛利率标准差 {:.2}% (> 4%)", gm_std),
        });
    }

    if !share_basis_valid {
        warnings.push(if unresolved_facts_ticker {
            unresolved_share_basis_warning(&company.ticker)
        } else {
            share_basis_mismatch_warning(
                &company.ticker,
                supplemental_to_facts || is_share_basis_mismatched(&company.ticker, false),
            )
        });
    }

    if sbc_unavailable || debt_unavailable || cash_unavailable || tax_unavailable {
        let mut missing = Vec::new();
        if tax_unavailable {
            missing.push("所得税");
        }
        if sbc_unavailable {
            missing.push("SBC");
        }
        if debt_unavailable {
            missing.push("总债务");
        }
        if cash_unavailable {
            missing.push("现金及短期投资");
        }
        warnings.push(WarningFlag {
            code: "DATA_UNAVAILABLE".to_owned(),
            severity: WarningSeverity::Info,
            title: "部分 XBRL 科目缺失".to_owned(),
            detail: format!(
                "最新财报未提取到 {} 标签，相关比率按不可用处理",
                missing.join(" / ")
            ),
        });
    }

    let status = derive_strike_status(
        company.bucket,
        !annual_rows.is_empty(),
        price.is_some(),
        &warnings,
        fy_valuation.as_ref(),
        ttm_valuation.as_ref(),
    );

    let provenance_summary = inputs
        .annuals
        .last()
        .map(|a| a.provenance.clone())
        .unwrap_or_default();

    let latest_filing_end = latest_row.map(|r| r.period_end.clone());

    MungerReport {
        schema_version: REPORT_SCHEMA_VERSION,
        computed_at_ms,
        ticker: company.ticker.clone(),
        name: company.name.clone(),
        bucket: company.bucket,
        source: company.source,
        cik: company.cik.clone(),
        currency: company.currency.clone(),
        circle: company.circle.clone(),
        too_hard_reason: company.too_hard_reason.clone(),
        assumptions: company.assumptions.clone(),
        price: price.cloned(),
        raw_sha256: inputs.raw_sha256.clone(),
        latest_filing_end,
        annual_rows,
        ttm_row,
        latest_ytd,
        roic_5y_avg_pct,
        roic_5y_stddev_pct,
        gross_margin_5y_avg_pct,
        gross_margin_5y_stddev_pct,
        share_change_3y_pct,
        share_change_5y_pct,
        net_debt,
        net_debt_to_owner_earnings,
        fy_valuation,
        ttm_valuation,
        warnings,
        status,
        provenance_summary,
    }
}

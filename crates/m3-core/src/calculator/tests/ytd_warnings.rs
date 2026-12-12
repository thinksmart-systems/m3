use super::{
    AnnualReportBasis, Decimal, FieldProvenance, MetricReportInputs, StrikeZoneStatus,
    TtmReportBasis, annual_row, build_report_from_metrics, from_annual, sample_company,
};
use crate::model::YtdPeriodFinancials;

const YTD_CAPEX: &str = "YTD_CAPEX_EXCEEDS_OCF";
const QUARTER_CAPEX: &str = "LATEST_Q_CAPEX_EXCEEDS_OCF";

fn metric_inputs() -> MetricReportInputs {
    let annual = annual_row(2025, 100, 350, 50, 20);
    let ttm = annual_row(2026, 100, 340, 280, 30);
    MetricReportInputs {
        raw_sha256: None,
        annuals: vec![AnnualReportBasis {
            row: from_annual(&annual),
            ending_shares: annual.ending_shares,
            provenance: Vec::new(),
        }],
        ttm: Some(TtmReportBasis {
            row: from_annual(&ttm),
            ending_shares: Some(ttm.ending_shares),
            provenance: Vec::new(),
            latest_ytd: YtdPeriodFinancials {
                period_label: "2026 Q3 YTD".into(),
                start: "2026-01-01".into(),
                end: "2026-09-30".into(),
                filed: None,
                revenue: None,
                ocf: Some(Decimal::from(127)),
                capex: Some(Decimal::from(132)),
                sbc: None,
                buybacks: Some(Decimal::ZERO),
                latest_quarter_label: Some("Q3".into()),
                latest_quarter_ocf: Some(Decimal::from(42)),
                latest_quarter_capex: Some(Decimal::from(51)),
                latest_quarter_sbc: None,
                latest_quarter_buybacks: None,
            },
        }),
    }
}

fn absent(field: &str) -> FieldProvenance {
    FieldProvenance {
        field: field.into(),
        source_tag: "absent".into(),
        period_end: "2026-09-30".into(),
        filed: None,
        note: None,
    }
}

#[test]
fn capex_warns_only_above_ocf_and_prioritizes_the_ytd_period() {
    for (ytd, quarter, missing, expected) in [
        (132, 51, None, Some(YTD_CAPEX)),
        (127, 51, None, Some(QUARTER_CAPEX)),
        (126, 42, None, None),
        (126, 41, None, None),
        (132, 51, Some("ytd_capex"), None),
        (126, 51, Some("ytd_ocf"), None),
    ] {
        let mut inputs = metric_inputs();
        let ttm = inputs.ttm.as_mut().unwrap();
        ttm.latest_ytd.capex = Some(Decimal::from(ytd));
        ttm.latest_ytd.latest_quarter_capex = Some(Decimal::from(quarter));
        ttm.provenance.extend(missing.map(absent));
        let report = build_report_from_metrics(&sample_company(), &inputs, None, 3);
        let codes: Vec<_> = report
            .warnings
            .iter()
            .map(|w| w.code.as_str())
            .filter(|code| matches!(*code, YTD_CAPEX | QUARTER_CAPEX))
            .collect();
        assert_eq!(
            codes,
            expected.as_slice(),
            "YTD {ytd}, Q3 {quarter}, {missing:?}"
        );
        assert_eq!(
            report.status == StrikeZoneStatus::WarningBlocked,
            expected.is_some()
        );
    }
}

#[test]
fn buybacks_halted_requires_reported_positive_annual_and_zero_ytd_buybacks() {
    for (annual, ytd, abs_fy, abs_ytd, expected) in [
        (10, Some(0), false, false, true),
        (0, Some(0), false, false, false),
        (10, Some(1), false, false, false),
        (10, None, false, false, false),
        (10, Some(0), true, false, false),
        (10, Some(0), false, true, false),
    ] {
        let mut inputs = metric_inputs();
        let fy = &mut inputs.annuals[0];
        fy.row.buybacks = Some(Decimal::from(annual));
        let ttm = inputs.ttm.as_mut().unwrap();
        ttm.latest_ytd.buybacks = ytd.map(Decimal::from);
        // A cached metric can be numeric even when its source fact is unavailable.
        fy.provenance.extend(abs_fy.then(|| absent("buybacks")));
        ttm.provenance
            .extend(abs_ytd.then(|| absent("ytd_buybacks")));
        let report = build_report_from_metrics(&sample_company(), &inputs, None, 3);
        assert_eq!(
            report.warnings.iter().any(|w| w.code == "BUYBACKS_HALTED"),
            expected,
            "FY {annual}, YTD {ytd:?}, absent FY {abs_fy}, absent YTD {abs_ytd}"
        );
    }
}

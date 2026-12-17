mod quotes_and_freshness;
mod regressions;
mod roundtrip;
mod sec_generations;

use super::*;
use crate::model::{
    Bucket, CompanyEntry, DataSource, ValuationAssumptions, WarningFlag, WarningSeverity,
    WatchlistFile,
};
use crate::store;
use rust_decimal::Decimal;
use std::fs;
use std::str::FromStr;

fn temp_paths(tag: &str) -> WorkspacePaths {
    let dir = std::env::temp_dir().join(format!(
        "m3-lake-test-{tag}-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench")).unwrap();
    WorkspacePaths::from_root(dir)
}

pub(super) struct TestRowSpec<'a> {
    pub(super) ticker: &'a str,
    pub(super) cik: &'a str,
    pub(super) sic: Option<u32>,
    pub(super) is_financial: bool,
    pub(super) roic: Option<Decimal>,
    pub(super) gm: Option<Decimal>,
    pub(super) fcf_yield: Option<Decimal>,
    pub(super) sbc_ocf: Option<Decimal>,
    pub(super) share_3y: Option<Decimal>,
    pub(super) dist: Option<Decimal>,
    pub(super) quality: Decimal,
}

pub(super) fn make_universe_row(spec: TestRowSpec<'_>) -> UniverseRow {
    UniverseRow {
        ticker: spec.ticker.to_owned(),
        cik: spec.cik.to_owned(),
        name: format!("{} Corp.", spec.ticker),
        exchange: "Nasdaq".to_owned(),
        sic: spec.sic,
        sic_description: spec.sic.map(|s| format!("Industry {s}")),
        is_financial: spec.is_financial,
        latest_filing_end: Some("2025-12-31".to_owned()),
        years_of_data: 6,
        quality_score: spec.quality,
        in_price_pool: true,
        in_watchlist: false,
        bucket_opt: None,
        latest_price: Some(Decimal::from(100)),
        strike_price: Some(Decimal::from(110)),
        distance_to_strike_pct: spec.dist,
        strict_fcf_yield_pct: spec.fcf_yield,
        roic_5y_avg_pct: spec.roic,
        roic_5y_stddev_pct: Some(Decimal::new(15, 1)),
        gross_margin_5y_avg_pct: spec.gm,
        gross_margin_5y_stddev_pct: Some(Decimal::new(8, 1)),
        share_change_3y_pct: spec.share_3y,
        sbc_to_ocf_pct: spec.sbc_ocf,
        net_debt_to_oe: Some(Decimal::new(-5, 1)),
        strict_owner_earnings: Some(Decimal::from(1_000_000_000)),
        warnings_count: 1,
        warnings_json: serde_json::to_string(&vec![WarningFlag {
            code: "TEST_WARN".to_owned(),
            severity: WarningSeverity::Info,
            title: "Info".to_owned(),
            detail: "Test".to_owned(),
        }])
        .unwrap(),
        raw_sha256: Some("deadbeef".to_owned()),
    }
}

const BROAD_SCREEN_LIMIT: usize = 5_000;

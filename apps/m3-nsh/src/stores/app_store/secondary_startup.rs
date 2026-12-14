//! Load the second, background stage of workspace hydration without touching UI signals.

use crate::stores::types::{CircleBriefing, SignalTriageRecord, apply_ui_row_guards};
use m3_core::alan_connection::{self, AlanConnectionStatus};
use m3_core::budget::{self, ThemesFile};
use m3_core::i18n::UiLang;
use m3_core::industry::{self, IndustryProfile};
use m3_core::lake::{LakeDb, UniverseDrawerDetails, UniverseFilter, UniverseRow, UniverseSummary};
use m3_core::store::WorkspacePaths;
use std::collections::HashSet;
use std::path::PathBuf;

pub(super) struct SecondaryStartupSnapshot {
    pub(super) repo_root: PathBuf,
    pub(super) themes_res: Result<ThemesFile, String>,
    pub(super) industries: Vec<IndustryProfile>,
    pub(super) selected_industry_slug: Option<String>,
    pub(super) industry_primer_md: Option<String>,
    pub(super) industry_peer_rows: Vec<UniverseRow>,
    pub(super) lake_present: bool,
    pub(super) universe_summary: Option<UniverseSummary>,
    pub(super) universe_strike_zone_ciks: HashSet<String>,
    pub(super) universe_rows: Vec<UniverseRow>,
    pub(super) universe_selected_details: Option<UniverseDrawerDetails>,
    pub(super) universe_error: Option<String>,
    pub(super) briefings: Vec<CircleBriefing>,
    pub(super) signal_triages: Vec<SignalTriageRecord>,
    pub(super) alan_conn_status: Option<AlanConnectionStatus>,
}

pub(super) fn load_secondary_startup_snapshot(
    paths: &WorkspacePaths,
    lang: UiLang,
    universe_filter: &UniverseFilter,
    require_5y_history: bool,
    db_opt: Option<LakeDb>,
) -> SecondaryStartupSnapshot {
    let themes_res = budget::load_themes(paths).map_err(|err| {
        format!(
            "{}: {err:#}",
            lang.t(
                "读取 workbench/themes.json 失败",
                "Failed to read workbench/themes.json"
            )
        )
    });
    let industries = industry::list_industries(paths).unwrap_or_default();
    let selected_industry = industries.first().cloned();
    let selected_industry_slug = selected_industry.as_ref().map(|p| p.slug.clone());
    let industry_primer_md = selected_industry_slug
        .as_deref()
        .and_then(|slug| industry::load_industry_primer_md(paths, slug));

    let lake_present = db_opt.is_some() || paths.lake_db_path().exists();
    let mut universe_summary = None;
    let mut universe_strike_zone_ciks = HashSet::new();
    let mut universe_rows = Vec::new();
    let mut universe_selected_details = None;
    let mut universe_error = None;
    let mut industry_peer_rows = Vec::new();
    let briefings;
    let signal_triages;

    if let Some(db) = db_opt {
        match db.load_universe_snapshot(universe_filter, None, 5) {
            Ok(snapshot) => {
                universe_summary = Some(snapshot.summary);
                universe_strike_zone_ciks = snapshot.strike_zone_ciks;
                universe_rows = apply_ui_row_guards(snapshot.rows, require_5y_history);
                universe_selected_details = snapshot.selected_details;
            }
            Err(err) => {
                universe_error = Some(match lang {
                    UiLang::Zh => format!("读取全市场湖仓失败: {err:#}"),
                    UiLang::En => format!("Failed to load Universe lakehouse: {err:#}"),
                });
            }
        }
        if let Some(ind) = selected_industry.as_ref() {
            industry_peer_rows = db
                .load_universe_rows_by_tickers(&ind.bound_tickers)
                .unwrap_or_default();
        }
        briefings = db.list_circle_briefings(None, 24).unwrap_or_default();
        signal_triages = db.list_signal_triages(None, None, 200).unwrap_or_default();
    } else {
        briefings = m3_core::durable_research::list_circle_briefings(paths, None, None, 24)
            .unwrap_or_default();
        signal_triages =
            m3_core::durable_research::list_signal_triages(paths, None, None, None, 200)
                .unwrap_or_default();
    }

    let alan_conn_status = alan_connection::list_alan_connection_status().ok();

    SecondaryStartupSnapshot {
        repo_root: paths.repo_root.clone(),
        themes_res,
        industries,
        selected_industry_slug,
        industry_primer_md,
        industry_peer_rows,
        lake_present,
        universe_summary,
        universe_strike_zone_ciks,
        universe_rows,
        universe_selected_details,
        universe_error,
        briefings,
        signal_triages,
        alan_conn_status,
    }
}

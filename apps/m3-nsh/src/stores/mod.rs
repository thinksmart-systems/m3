//! Reactive Signal Store layer for `m3-nsh`.

pub mod app_store;
pub mod async_bridge;
pub mod backup_store;
pub mod disagreement_store;
pub mod discovery_store;
pub mod m2_store;
pub mod monitor_store;
pub mod sync_review_bridge;
pub mod types;

pub use app_store::{AppStore, use_app_store};
pub use backup_store::BackupStore;
pub use discovery_store::DiscoveryStore;
pub use m2_store::M2Store;
pub use types::*;

pub(crate) fn add_confirmed_falsification_metric(
    paths: &m3_core::WorkspacePaths,
    ticker: &str,
    metric: &str,
) -> anyhow::Result<m3_core::model::Dossier> {
    let tk = m3_core::Ticker::parse(ticker)?;
    let existing = m3_core::store::load_or_init_dossier(paths, tk.as_str())?;
    let conf = m3_core::HumanJudgmentConfirmation::add_falsification_metric(
        existing.human_judgment(),
        metric,
        m3_core::store::civil_today_iso(),
    )?;
    m3_core::save_human_judgment(paths, &tk, &conf)
}

pub(crate) fn remove_confirmed_falsification_metric(
    paths: &m3_core::WorkspacePaths,
    ticker: &str,
    index: usize,
) -> anyhow::Result<m3_core::model::Dossier> {
    let tk = m3_core::Ticker::parse(ticker)?;
    let existing = m3_core::store::load_or_init_dossier(paths, tk.as_str())?;
    let conf = m3_core::HumanJudgmentConfirmation::remove_falsification_metric(
        existing.human_judgment(),
        index,
        m3_core::store::civil_today_iso(),
    )?;
    m3_core::save_human_judgment(paths, &tk, &conf)
}

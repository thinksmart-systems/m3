#![deny(unsafe_code)]
#![deny(clippy::float_arithmetic)]

//! Core domain library for Project M3 (Munger Workbench).
//!
//! Contains deterministic `rust_decimal` financial calculations, SEC EDGAR and market data ingestion,
//! DuckDB/Parquet lakehouse storage (`lake`, `lake_l1`, `lake_l2`), Alan orchestration,
//! and platform-agnostic configuration/update state via [`M3Paths`].

pub mod alan_client;
pub mod alan_companion;
pub mod alan_connection;
pub mod alan_disagreement;
pub mod alan_eval;
pub mod alan_interrogator;
pub mod alan_session;
pub mod app_config;
pub mod app_control;
pub(crate) mod atomic_io;
pub mod backup;
pub mod budget;
pub mod calculator;
pub mod capital_compare;
pub mod discovery;
pub mod discovery_excerpts;
pub mod domain_types;
pub mod durable_research;
pub mod edgar;
pub mod events;
pub mod evidence_snapshot;
pub mod feynman;
pub mod i18n;
pub mod industry;
pub mod industry_research;
pub mod journal_valuation;
#[cfg(kani)]
mod kani_proofs;
pub mod lake;
pub mod lake_l1;
pub mod lake_l2;
pub mod latent;
pub mod m3_fs;
pub mod market;
pub mod method_study;
pub mod method_study_cases;
pub mod model;
pub mod operating_monitor;
pub mod operating_monitor_auto;
pub mod operating_monitor_classify;
pub mod paper_ledger;
pub mod proactive;
pub mod research;
pub mod starter;
pub mod storage;
pub mod store;
pub mod sync_review_hook;
pub mod today_review;
pub mod understanding;
pub mod understanding_evidence;
pub mod universe;
pub mod update;
pub mod usage_ledger;
pub mod valuation_plan;

pub use app_config::{AppConfig, M3Paths};
pub use domain_types::{
    Cik, Currency, DomainTypeError, DossierDraftUpdate, HumanJudgmentConfirmation, Money, Ticker,
    save_ai_draft, save_human_judgment,
};
pub use i18n::UiLang;
pub use store::WorkspacePaths;

use crate::{
    lake::{LakeDb, UniverseRow, escape_sql_literal},
    latent::decode_embedding_json,
    model::serde_decimal_opt,
    store::WorkspacePaths,
};
use anyhow::{Context, Result};
use duckdb::Connection;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

const WM_L1_BOOTSTRAP: &str = "l1_sec_submissions_bootstrap";
const WM_L1_CATCHUP: &str = "l1_sec_submissions_catchup";
const WM_L1_NEWS: &str = "l1_candidate_news";
const WM_L1_EVENTS_CATCHUP: &str = "l1_events_catchup";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LakeFilingRow {
    pub accession_no: String,
    pub cik: String,
    pub ticker: String,
    pub form: String,
    pub filing_date: String,
    pub report_date: Option<String>,
    pub primary_document: Option<String>,
    pub primary_doc_description: Option<String>,
    pub items_json: String,
    pub filing_url: String,
    pub ingested_at_ms: u64,
}

impl LakeFilingRow {
    #[allow(dead_code)]
    pub fn parsed_items(&self) -> Vec<String> {
        if self.items_json.trim().is_empty() {
            return Vec::new();
        }
        serde_json::from_str(&self.items_json).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LakeEventRow {
    pub event_id: String,
    pub source: String,
    pub cik: Option<String>,
    pub ticker: Option<String>,
    pub event_type: String,
    pub occurred_at_ms: u64,
    pub filing_date: Option<String>,
    pub title: String,
    pub summary: String,
    pub url: String,
    pub metadata_json: String,
    pub processed_mask: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DocChunkRow {
    pub chunk_id: String,
    pub cik: String,
    pub ticker: String,
    pub doc_type: String,
    pub source_id: String,
    pub period_end: Option<String>,
    pub filing_date: Option<String>,
    pub section: String,
    pub title: String,
    pub content: String,
    pub content_sha256: String,
    pub source_url: String,
    pub embedding_model: String,
    pub embedding_dim: usize,
    pub embedding_json: String,
}

impl DocChunkRow {
    #[allow(dead_code)]
    pub fn parsed_embedding(&self) -> Option<Vec<f32>> {
        decode_embedding_json(&self.embedding_json)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    Discovery,
    Ripple,
    Strike,
    RedFlag,
}

impl SignalKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Discovery => "discovery",
            Self::Ripple => "ripple",
            Self::Strike => "strike",
            Self::RedFlag => "red_flag",
        }
    }
}

impl fmt::Display for SignalKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SignalKind {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "discovery" => Ok(Self::Discovery),
            "ripple" => Ok(Self::Ripple),
            "strike" => Ok(Self::Strike),
            "red_flag" | "redflag" => Ok(Self::RedFlag),
            other => anyhow::bail!(
                "unknown signal kind '{other}'; expected discovery|ripple|strike|red_flag"
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalStatus {
    #[default]
    Unread,
    Researching,
    Watch,
    TooHard,
    Archived,
}

impl SignalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Unread => "unread",
            Self::Researching => "researching",
            Self::Watch => "watch",
            Self::TooHard => "too_hard",
            Self::Archived => "archived",
        }
    }
}

impl fmt::Display for SignalStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SignalStatus {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "unread" => Ok(Self::Unread),
            "researching" => Ok(Self::Researching),
            "watch" => Ok(Self::Watch),
            "too_hard" | "toohard" => Ok(Self::TooHard),
            "archived" => Ok(Self::Archived),
            other => anyhow::bail!(
                "unknown signal status '{other}'; expected unread|researching|watch|too_hard|archived"
            ),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SignalEvidence {
    pub chunk_id: Option<String>,
    pub ticker: String,
    pub doc_type: String,
    pub section: String,
    pub filing_date: Option<String>,
    pub title: String,
    pub quote: String,
    pub source_url: String,
    pub similarity: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SignalInboxRow {
    pub signal_id: String,
    pub kind: SignalKind,
    pub score: f64,
    pub primary_ticker: String,
    pub tickers: Vec<String>,
    pub title: String,
    pub summary: String,
    pub evidence: Vec<SignalEvidence>,
    pub status: SignalStatus,
    pub event_id: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimilarSearchFilter {
    #[serde(default, with = "serde_decimal_opt")]
    pub min_roic_5y: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub max_sbc_to_ocf: Option<Decimal>,
    pub exclude_financials: bool,
    pub positive_strict_oe_only: bool,
    pub in_price_pool_only: bool,
    pub min_score: f32,
    pub limit: usize,
}

impl Default for SimilarSearchFilter {
    fn default() -> Self {
        Self {
            min_roic_5y: None,
            max_sbc_to_ocf: None,
            exclude_financials: true,
            positive_strict_oe_only: false,
            in_price_pool_only: false,
            min_score: 0.0,
            limit: 20,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimilarCompanyHit {
    pub company: UniverseRow,
    pub score: f32,
    pub semantic_score: f32,
    pub lexical_score: f32,
    pub matched_chunk_count: usize,
    pub evidence: Vec<SignalEvidence>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct L1Summary {
    pub total_filings: usize,
    pub total_events: usize,
    pub unprocessed_events: usize,
    pub doc_chunks_count: usize,
    pub indexed_companies_count: usize,
    pub total_signals: usize,
    pub unread_signals: usize,
    pub discovery_unread: usize,
    pub ripple_unread: usize,
    pub strike_or_red_flag_unread: usize,
    pub last_catchup_ms: Option<u64>,
    pub last_sec_bootstrap_ms: Option<u64>,
    pub last_news_sync_ms: Option<u64>,
}

pub(super) struct WriteTx<'a> {
    conn: &'a Connection,
    committed: bool,
}

impl<'a> WriteTx<'a> {
    pub(super) fn begin(conn: &'a Connection) -> Result<Self> {
        conn.execute_batch("BEGIN TRANSACTION;")?;
        Ok(Self {
            conn,
            committed: false,
        })
    }

    pub(super) fn commit(mut self) -> Result<()> {
        self.conn.execute_batch("COMMIT;")?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for WriteTx<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.conn.execute_batch("ROLLBACK;");
        }
    }
}

impl LakeDb {
    /// Creates additive Milestone B L1 tables and refreshes the `v_filings` view.
    pub fn ensure_l1_schema(&self, paths: &WorkspacePaths) -> Result<()> {
        self.conn
            .execute_batch(
                "
                CREATE TABLE IF NOT EXISTS filings (
                    accession_no VARCHAR PRIMARY KEY,
                    cik VARCHAR NOT NULL,
                    ticker VARCHAR NOT NULL,
                    form VARCHAR NOT NULL,
                    filing_date VARCHAR NOT NULL,
                    report_date VARCHAR,
                    primary_document VARCHAR,
                    primary_doc_description VARCHAR,
                    items_json VARCHAR NOT NULL,
                    filing_url VARCHAR NOT NULL,
                    ingested_at_ms UBIGINT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS events (
                    event_id VARCHAR PRIMARY KEY,
                    source VARCHAR NOT NULL,
                    cik VARCHAR,
                    ticker VARCHAR,
                    event_type VARCHAR NOT NULL,
                    occurred_at_ms UBIGINT NOT NULL,
                    filing_date VARCHAR,
                    title VARCHAR NOT NULL,
                    summary VARCHAR NOT NULL,
                    url VARCHAR NOT NULL,
                    metadata_json VARCHAR NOT NULL,
                    processed_mask UBIGINT NOT NULL DEFAULT 0
                );

                CREATE TABLE IF NOT EXISTS doc_chunks (
                    chunk_id VARCHAR PRIMARY KEY,
                    cik VARCHAR NOT NULL,
                    ticker VARCHAR NOT NULL,
                    doc_type VARCHAR NOT NULL,
                    source_id VARCHAR NOT NULL,
                    period_end VARCHAR,
                    filing_date VARCHAR,
                    section VARCHAR NOT NULL,
                    title VARCHAR NOT NULL,
                    content VARCHAR NOT NULL,
                    content_sha256 VARCHAR NOT NULL,
                    source_url VARCHAR NOT NULL,
                    embedding_model VARCHAR NOT NULL,
                    embedding_dim INTEGER NOT NULL,
                    embedding_json VARCHAR NOT NULL
                );

                CREATE TABLE IF NOT EXISTS signal_inbox (
                    signal_id VARCHAR PRIMARY KEY,
                    kind VARCHAR NOT NULL,
                    score DOUBLE NOT NULL,
                    primary_ticker VARCHAR NOT NULL,
                    tickers_json VARCHAR NOT NULL,
                    title VARCHAR NOT NULL,
                    summary VARCHAR NOT NULL,
                    evidence_json VARCHAR NOT NULL,
                    status VARCHAR NOT NULL,
                    event_id VARCHAR,
                    created_at_ms UBIGINT NOT NULL,
                    updated_at_ms UBIGINT NOT NULL
                );
                ",
            )
            .context("failed to initialize L1 DuckDB tables")?;

        self.refresh_filings_view(paths)?;
        Ok(())
    }

    fn refresh_filings_view(&self, paths: &WorkspacePaths) -> Result<()> {
        let parquet_path = paths.lake_parquet_dir().join("filings.parquet");
        let sql = if parquet_path.exists() {
            let escaped = escape_sql_literal(&parquet_path.to_string_lossy());
            format!("CREATE OR REPLACE VIEW v_filings AS SELECT * FROM read_parquet('{escaped}');")
        } else {
            "CREATE OR REPLACE VIEW v_filings AS SELECT * FROM filings;".to_owned()
        };
        self.conn
            .execute_batch(&sql)
            .context("failed to refresh v_filings view")?;
        Ok(())
    }

    pub(crate) fn table_exists(&self, table_name: &str) -> Result<bool> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = ?",
            [table_name],
            |r| r.get(0),
        )?;
        Ok(count > 0)
    }
}

fn truncate_clean_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let total = trimmed.chars().count();
    if total <= max_chars {
        return trimmed.to_owned();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    if let Some(pos) = prefix.rfind(['.', '。', ';', '\n', ' '])
        && pos > prefix.len() / 2
    {
        return format!("{}…", prefix[..pos].trim_end());
    }
    format!("{prefix}…")
}

mod similarity;
mod store;
#[cfg(test)]
mod tests;

pub(crate) use store::read_signal_inbox_row;

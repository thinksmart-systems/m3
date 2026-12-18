use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::str::FromStr;

use anyhow::{Context, Result};
use duckdb::{Connection, OptionalExt, ToSql, params, params_from_iter};

use crate::{
    edgar,
    lake::{LakeDb, ReadSnapshotTx, UNIVERSE_SELECT_COLS, UniverseRow, read_universe_row},
    store::WorkspacePaths,
};

use super::{
    DocChunkRow, L1Summary, LakeEventRow, LakeFilingRow, SignalEvidence, SignalInboxRow,
    SignalKind, SignalStatus, WM_L1_BOOTSTRAP, WM_L1_CATCHUP, WM_L1_EVENTS_CATCHUP, WM_L1_NEWS,
    WriteTx, truncate_clean_chars,
};

impl LakeDb {
    pub fn upsert_filings(&self, rows: &[LakeFilingRow]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let tx = WriteTx::begin(&self.conn)?;
        {
            let mut stmt = self.conn.prepare(
                "INSERT OR REPLACE INTO filings (
                    accession_no, cik, ticker, form, filing_date, report_date,
                    primary_document, primary_doc_description, items_json,
                    filing_url, ingested_at_ms
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?;
            for row in rows {
                stmt.execute(params![
                    row.accession_no,
                    row.cik,
                    row.ticker,
                    row.form,
                    row.filing_date,
                    row.report_date,
                    row.primary_document,
                    row.primary_doc_description,
                    row.items_json,
                    row.filing_url,
                    row.ingested_at_ms,
                ])?;
            }
        }
        tx.commit()?;
        Ok(rows.len())
    }

    #[allow(dead_code)]
    pub fn has_filing(&self, accession_no: &str) -> Result<bool> {
        if !self.table_exists("filings")? {
            return Ok(false);
        }
        let found: Option<i32> = self
            .conn
            .query_row(
                "SELECT 1 FROM filings WHERE accession_no = ? LIMIT 1",
                [accession_no],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn list_filings_for_cik(&self, cik: &str, limit: usize) -> Result<Vec<LakeFilingRow>> {
        if limit == 0 || !self.table_exists("filings")? {
            return Ok(Vec::new());
        }
        let sql_limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(
            "SELECT accession_no, cik, ticker, form, filing_date, report_date,
                    primary_document, primary_doc_description, items_json,
                    filing_url, ingested_at_ms
             FROM filings
             WHERE cik = ?
             ORDER BY filing_date DESC, accession_no DESC
             LIMIT ?",
        )?;
        let rows = stmt.query_map(params![cik, sql_limit], |r| {
            Ok(LakeFilingRow {
                accession_no: r.get(0)?,
                cik: r.get(1)?,
                ticker: r.get(2)?,
                form: r.get(3)?,
                filing_date: r.get(4)?,
                report_date: r.get(5)?,
                primary_document: r.get(6)?,
                primary_doc_description: r.get(7)?,
                items_json: r.get(8)?,
                filing_url: r.get(9)?,
                ingested_at_ms: r.get(10)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .context("failed to list filings for cik")
    }

    pub fn export_filings_parquet(&self, paths: &WorkspacePaths) -> Result<PathBuf> {
        let dest_path = paths.lake_parquet_dir().join("filings.parquet");
        let select_sql = "
            SELECT accession_no, cik, ticker, form, filing_date, report_date,
                   primary_document, primary_doc_description, items_json,
                   filing_url, ingested_at_ms
            FROM filings
            ORDER BY filing_date DESC, accession_no
        ";
        self.export_parquet_atomic(select_sql, &dest_path)?;
        self.refresh_filings_view(paths)?;
        Ok(dest_path)
    }

    pub fn upsert_events(&self, rows: &[LakeEventRow]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let tx = WriteTx::begin(&self.conn)?;
        let existing_masks = load_existing_event_masks(&self.conn, rows)?;
        {
            let mut stmt = self.conn.prepare(
                "INSERT OR REPLACE INTO events (
                    event_id, source, cik, ticker, event_type, occurred_at_ms,
                    filing_date, title, summary, url, metadata_json, processed_mask
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?;
            for row in rows {
                let prev_mask = existing_masks.get(&row.event_id).copied().unwrap_or(0);
                let merged_mask = prev_mask | row.processed_mask;
                stmt.execute(params![
                    row.event_id,
                    row.source,
                    row.cik,
                    row.ticker,
                    row.event_type,
                    row.occurred_at_ms,
                    row.filing_date,
                    row.title,
                    row.summary,
                    row.url,
                    row.metadata_json,
                    merged_mask,
                ])?;
            }
        }
        tx.commit()?;
        Ok(rows.len())
    }

    pub fn list_events(
        &self,
        ticker: Option<&str>,
        event_type: Option<&str>,
        unprocessed_only: bool,
        limit: usize,
    ) -> Result<Vec<LakeEventRow>> {
        if limit == 0 || !self.table_exists("events")? {
            return Ok(Vec::new());
        }
        let mut clauses: Vec<&str> = Vec::new();
        let mut owned_params: Vec<Box<dyn ToSql>> = Vec::new();

        if let Some(t) = ticker.map(str::trim).filter(|s| !s.is_empty()) {
            clauses.push("UPPER(COALESCE(ticker, '')) = UPPER(?)");
            owned_params.push(Box::new(t.to_owned()));
        }
        if let Some(et) = event_type.map(str::trim).filter(|s| !s.is_empty()) {
            clauses.push("LOWER(event_type) = LOWER(?)");
            owned_params.push(Box::new(et.to_owned()));
        }
        if unprocessed_only {
            clauses.push("processed_mask = 0");
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        owned_params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));

        let sql = format!(
            "SELECT event_id, source, cik, ticker, event_type, occurred_at_ms,
                    filing_date, title, summary, url, metadata_json, processed_mask
             FROM events
             {where_sql}
             ORDER BY occurred_at_ms DESC, event_id ASC
             LIMIT ?"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let refs = owned_params.iter().map(|b| b.as_ref());
        let rows = stmt.query_map(params_from_iter(refs), |r| {
            Ok(LakeEventRow {
                event_id: r.get(0)?,
                source: r.get(1)?,
                cik: r.get(2)?,
                ticker: r.get(3)?,
                event_type: r.get(4)?,
                occurred_at_ms: r.get(5)?,
                filing_date: r.get(6)?,
                title: r.get(7)?,
                summary: r.get(8)?,
                url: r.get(9)?,
                metadata_json: r.get(10)?,
                processed_mask: r.get(11)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .context("failed to list L1 events")
    }

    pub fn mark_event_processed(&self, event_id: &str, mask: u64) -> Result<bool> {
        if !self.table_exists("events")? {
            return Ok(false);
        }
        let changed = self.conn.execute(
            "UPDATE events SET processed_mask = (processed_mask | ?) WHERE event_id = ?",
            params![mask, event_id],
        )?;
        Ok(changed > 0)
    }

    pub fn existing_event_ids(&self, event_ids: &[String]) -> Result<HashSet<String>> {
        if event_ids.is_empty() || !self.table_exists("events")? {
            return Ok(HashSet::new());
        }
        let mut found = HashSet::new();
        for batch in event_ids.chunks(250) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let sql = format!("SELECT event_id FROM events WHERE event_id IN ({placeholders})");
            let mut stmt = self.conn.prepare(&sql)?;
            let refs = batch.iter().map(|s| s as &dyn ToSql);
            let rows = stmt.query_map(params_from_iter(refs), |r| r.get::<_, String>(0))?;
            for r in rows {
                found.insert(r?);
            }
        }
        Ok(found)
    }

    pub fn upsert_doc_chunks(&self, chunks: &[DocChunkRow]) -> Result<usize> {
        if chunks.is_empty() {
            return Ok(0);
        }
        let tx = WriteTx::begin(&self.conn)?;
        {
            let mut stmt = self.conn.prepare(
                "INSERT OR REPLACE INTO doc_chunks (
                    chunk_id, cik, ticker, doc_type, source_id, period_end,
                    filing_date, section, title, content, content_sha256,
                    source_url, embedding_model, embedding_dim, embedding_json
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?;
            for chunk in chunks {
                let dim_i32 = i32::try_from(chunk.embedding_dim).unwrap_or(i32::MAX);
                stmt.execute(params![
                    chunk.chunk_id,
                    chunk.cik,
                    chunk.ticker,
                    chunk.doc_type,
                    chunk.source_id,
                    chunk.period_end,
                    chunk.filing_date,
                    chunk.section,
                    chunk.title,
                    chunk.content,
                    chunk.content_sha256,
                    chunk.source_url,
                    chunk.embedding_model,
                    dim_i32,
                    chunk.embedding_json,
                ])?;
            }
        }
        tx.commit()?;
        Ok(chunks.len())
    }

    pub fn existing_chunk_hashes(&self, cik: &str) -> Result<HashMap<String, String>> {
        if !self.table_exists("doc_chunks")? {
            return Ok(HashMap::new());
        }
        let mut out = HashMap::new();
        let trimmed = cik.trim();
        if trimmed.is_empty() {
            let mut stmt = self
                .conn
                .prepare("SELECT chunk_id, content_sha256 FROM doc_chunks")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for r in rows {
                let (id, sha) = r?;
                out.insert(id, sha);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare("SELECT chunk_id, content_sha256 FROM doc_chunks WHERE cik = ?")?;
            let rows = stmt.query_map([trimmed], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for r in rows {
                let (id, sha) = r?;
                out.insert(id, sha);
            }
        }
        Ok(out)
    }

    #[allow(dead_code)]
    pub fn doc_chunk_count(&self) -> Result<usize> {
        if !self.table_exists("doc_chunks")? {
            return Ok(0);
        }
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM doc_chunks", [], |r| r.get(0))?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    }

    #[allow(dead_code)]
    pub fn indexed_chunk_companies_count(&self) -> Result<usize> {
        if !self.table_exists("doc_chunks")? {
            return Ok(0);
        }
        let count: i64 =
            self.conn
                .query_row("SELECT COUNT(DISTINCT cik) FROM doc_chunks", [], |r| {
                    r.get(0)
                })?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    }

    /// Upserts inbox signals while preserving user triage status on non-`unread` existing signals.
    pub fn upsert_signals(&self, signals: &[SignalInboxRow]) -> Result<usize> {
        if signals.is_empty() {
            return Ok(0);
        }
        let tx = WriteTx::begin(&self.conn)?;
        let existing_states = load_existing_signal_states(&self.conn, signals)?;
        {
            let mut stmt = self.conn.prepare(
                "INSERT OR REPLACE INTO signal_inbox (
                    signal_id, kind, score, primary_ticker, tickers_json,
                    title, summary, evidence_json, status, event_id,
                    created_at_ms, updated_at_ms
                 ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?;
            for sig in signals {
                let (effective_status, effective_created_ms) =
                    if let Some((prev_status, prev_created_ms)) =
                        existing_states.get(&sig.signal_id)
                    {
                        let kept_status = if *prev_status != SignalStatus::Unread {
                            *prev_status
                        } else {
                            sig.status
                        };
                        (kept_status, *prev_created_ms)
                    } else {
                        (sig.status, sig.created_at_ms)
                    };
                let tickers_json = serde_json::to_string(&sig.tickers)?;
                let evidence_json = serde_json::to_string(&sig.evidence)?;
                stmt.execute(params![
                    sig.signal_id,
                    sig.kind.as_str(),
                    sig.score,
                    sig.primary_ticker,
                    tickers_json,
                    sig.title,
                    sig.summary,
                    evidence_json,
                    effective_status.as_str(),
                    sig.event_id,
                    effective_created_ms,
                    sig.updated_at_ms,
                ])?;
            }
        }
        tx.commit()?;
        Ok(signals.len())
    }

    pub fn list_inbox_signals(
        &self,
        status: Option<SignalStatus>,
        kind: Option<SignalKind>,
        limit: usize,
    ) -> Result<Vec<SignalInboxRow>> {
        if limit == 0 || !self.table_exists("signal_inbox")? {
            return Ok(Vec::new());
        }
        let mut clauses: Vec<&str> = Vec::new();
        let mut owned_params: Vec<Box<dyn ToSql>> = Vec::new();
        if let Some(st) = status {
            clauses.push("LOWER(status) = ?");
            owned_params.push(Box::new(st.as_str().to_owned()));
        }
        if let Some(k) = kind {
            clauses.push("LOWER(kind) = ?");
            owned_params.push(Box::new(k.as_str().to_owned()));
        }
        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        owned_params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));

        let sql = format!(
            "SELECT signal_id, kind, score, primary_ticker, tickers_json,
                    title, summary, evidence_json, status, event_id,
                    created_at_ms, updated_at_ms
             FROM signal_inbox
             {where_sql}
             ORDER BY score DESC, updated_at_ms DESC, signal_id ASC
             LIMIT ?"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let refs = owned_params.iter().map(|b| b.as_ref());
        let rows = stmt.query_map(params_from_iter(refs), read_signal_inbox_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .context("failed to list signal_inbox")
    }

    pub fn triage_signal(
        &self,
        signal_id: &str,
        status: SignalStatus,
        updated_at_ms: u64,
    ) -> Result<bool> {
        crate::durable_research::triage_inbox_signal(
            &self.paths,
            &self.conn,
            signal_id,
            status,
            updated_at_ms,
        )
    }

    /// Removes stale `unread` Strike/Discovery rows no longer emitted by the current rules and
    /// caps `unread` Ripple rows to `max_unread_ripples`, while preserving all user-triaged rows.
    pub fn prune_stale_unread_signals(
        &self,
        active_strike_ids: &HashSet<String>,
        active_discovery_ids: &HashSet<String>,
        max_unread_ripples: usize,
    ) -> Result<usize> {
        if !self.table_exists("signal_inbox")? {
            return Ok(0);
        }
        let tx = WriteTx::begin(&self.conn)?;
        let mut to_delete: Vec<String> = Vec::new();

        {
            let mut stmt = self.conn.prepare(
                "SELECT signal_id, LOWER(kind)
                 FROM signal_inbox
                 WHERE LOWER(status) = 'unread'
                   AND (
                       (LOWER(kind) = 'strike' AND signal_id LIKE 'strike:%')
                       OR (LOWER(kind) = 'discovery' AND signal_id LIKE 'discovery:%')
                   )",
            )?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (sid, kind) = row?;
                let keep = match kind.as_str() {
                    "strike" => active_strike_ids.contains(&sid),
                    "discovery" => active_discovery_ids.contains(&sid),
                    _ => true,
                };
                if !keep {
                    to_delete.push(sid);
                }
            }
        }

        {
            let mut stmt = self.conn.prepare(
                "SELECT signal_id
                 FROM signal_inbox
                 WHERE LOWER(status) = 'unread' AND LOWER(kind) = 'ripple'
                 ORDER BY score DESC, updated_at_ms DESC, signal_id ASC",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for (idx, row) in rows.enumerate() {
                let sid = row?;
                if idx >= max_unread_ripples {
                    to_delete.push(sid);
                }
            }
        }

        let mut deleted = 0usize;
        if !to_delete.is_empty() {
            let mut del_stmt = self.conn.prepare(
                "DELETE FROM signal_inbox WHERE signal_id = ? AND LOWER(status) = 'unread'",
            )?;
            for sid in &to_delete {
                deleted += del_stmt.execute([sid.as_str()])?;
            }
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// Loads readable business overview / risk / MD&A excerpts (`item_1`, `item_1a`, `item_7`,
    /// or fallback `company_profile`) for one company by CIK.
    pub fn load_company_business_chunks(
        &self,
        cik: &str,
        limit: usize,
    ) -> Result<Vec<SignalEvidence>> {
        if limit == 0 || !self.table_exists("doc_chunks")? {
            return Ok(Vec::new());
        }
        let norm_cik = edgar::normalize_cik(cik)?;
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let sql_limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(
            "SELECT chunk_id, ticker, doc_type, section, filing_date, title, content, source_url
             FROM doc_chunks
             WHERE cik = ? AND section IN ('item_1', 'item_1a', 'item_7', 'company_profile')
             ORDER BY
                CASE section
                    WHEN 'item_1' THEN 0
                    WHEN 'item_1a' THEN 1
                    WHEN 'item_7' THEN 2
                    ELSE 3
                END ASC,
                chunk_id ASC
             LIMIT ?",
        )?;
        let rows = stmt.query_map(params![norm_cik.as_str(), sql_limit], |r| {
            let raw_content = r.get::<_, String>(6)?;
            Ok(SignalEvidence {
                chunk_id: Some(r.get::<_, String>(0)?),
                ticker: r.get::<_, String>(1)?,
                doc_type: r.get::<_, String>(2)?,
                section: r.get::<_, String>(3)?,
                filing_date: r.get::<_, Option<String>>(4)?,
                title: r.get::<_, String>(5)?,
                quote: truncate_clean_chars(&raw_content, 900),
                source_url: r.get::<_, String>(7)?,
                similarity: 1.0,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .context("failed to load company business chunks")
    }

    pub fn l1_summary(&self) -> Result<L1Summary> {
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let mut summary = L1Summary::default();

        if self.table_exists("filings")? {
            let n: i64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM filings", [], |r| r.get(0))?;
            summary.total_filings = usize::try_from(n.max(0)).unwrap_or(0);
        }
        if self.table_exists("events")? {
            let (tot, unproc): (i64, i64) = self.conn.query_row(
                "SELECT COUNT(*), SUM(CASE WHEN processed_mask = 0 THEN 1 ELSE 0 END) FROM events",
                [],
                |r| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0))),
            )?;
            summary.total_events = usize::try_from(tot.max(0)).unwrap_or(0);
            summary.unprocessed_events = usize::try_from(unproc.max(0)).unwrap_or(0);
        }
        if self.table_exists("doc_chunks")? {
            let (chunks, cos): (i64, i64) = self.conn.query_row(
                "SELECT COUNT(*), COUNT(DISTINCT cik) FROM doc_chunks",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            summary.doc_chunks_count = usize::try_from(chunks.max(0)).unwrap_or(0);
            summary.indexed_companies_count = usize::try_from(cos.max(0)).unwrap_or(0);
        }
        if self.table_exists("signal_inbox")? {
            let (tot, unread, disc, ripple, strike_rf): (i64, i64, i64, i64, i64) =
                self.conn.query_row(
                    "SELECT
                        COUNT(*),
                        SUM(CASE WHEN LOWER(status) = 'unread' THEN 1 ELSE 0 END),
                        SUM(CASE WHEN LOWER(status) = 'unread' AND LOWER(kind) = 'discovery' THEN 1 ELSE 0 END),
                        SUM(CASE WHEN LOWER(status) = 'unread' AND LOWER(kind) = 'ripple' THEN 1 ELSE 0 END),
                        SUM(CASE WHEN LOWER(status) = 'unread' AND LOWER(kind) IN ('strike', 'red_flag') THEN 1 ELSE 0 END)
                     FROM signal_inbox",
                    [],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                            r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                            r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                            r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                        ))
                    },
                )?;
            summary.total_signals = usize::try_from(tot.max(0)).unwrap_or(0);
            summary.unread_signals = usize::try_from(unread.max(0)).unwrap_or(0);
            summary.discovery_unread = usize::try_from(disc.max(0)).unwrap_or(0);
            summary.ripple_unread = usize::try_from(ripple.max(0)).unwrap_or(0);
            summary.strike_or_red_flag_unread = usize::try_from(strike_rf.max(0)).unwrap_or(0);
        }

        summary.last_sec_bootstrap_ms = self
            .read_watermark(WM_L1_BOOTSTRAP)?
            .map(|w| w.synced_at_ms);
        summary.last_news_sync_ms = self.read_watermark(WM_L1_NEWS)?.map(|w| w.synced_at_ms);
        let catchup_ms = self.read_watermark(WM_L1_CATCHUP)?.map(|w| w.synced_at_ms);
        let events_ms = self
            .read_watermark(WM_L1_EVENTS_CATCHUP)?
            .map(|w| w.synced_at_ms);
        summary.last_catchup_ms = [
            summary.last_sec_bootstrap_ms,
            catchup_ms,
            summary.last_news_sync_ms,
            events_ms,
        ]
        .into_iter()
        .flatten()
        .max();

        Ok(summary)
    }

    pub fn list_candidate_pool_companies(&self, limit: usize) -> Result<Vec<UniverseRow>> {
        if limit == 0 || !self.table_exists("universe_snapshot")? {
            return Ok(Vec::new());
        }
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let sql_limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let sql = format!(
            "SELECT {UNIVERSE_SELECT_COLS}
             FROM universe_snapshot
             WHERE in_price_pool = TRUE OR in_watchlist = TRUE
             ORDER BY in_watchlist DESC, quality_score DESC, ticker ASC
             LIMIT ?"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([sql_limit], read_universe_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .context("failed to list candidate pool companies")
    }
}

fn load_existing_event_masks(
    conn: &Connection,
    rows: &[LakeEventRow],
) -> Result<HashMap<String, u64>> {
    let mut out = HashMap::new();
    for batch in rows.chunks(250) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT event_id, processed_mask FROM events WHERE event_id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let refs = batch.iter().map(|r| &r.event_id as &dyn ToSql);
        let existing = stmt.query_map(params_from_iter(refs), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?))
        })?;
        for item in existing {
            let (id, mask) = item?;
            out.insert(id, mask);
        }
    }
    Ok(out)
}

fn load_existing_signal_states(
    conn: &Connection,
    signals: &[SignalInboxRow],
) -> Result<HashMap<String, (SignalStatus, u64)>> {
    let mut out = HashMap::new();
    for batch in signals.chunks(250) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT signal_id, status, created_at_ms FROM signal_inbox WHERE signal_id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let refs = batch.iter().map(|s| &s.signal_id as &dyn ToSql);
        let existing = stmt.query_map(params_from_iter(refs), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u64>(2)?,
            ))
        })?;
        for item in existing {
            let (id, raw_status, created_at_ms) = item?;
            let status = SignalStatus::from_str(&raw_status).unwrap_or(SignalStatus::Unread);
            out.insert(id, (status, created_at_ms));
        }
    }
    Ok(out)
}

pub(crate) fn read_signal_inbox_row(row: &duckdb::Row<'_>) -> duckdb::Result<SignalInboxRow> {
    let signal_id: String = row.get(0)?;
    let kind_raw: String = row.get(1)?;
    let score: f64 = row.get(2)?;
    let primary_ticker: String = row.get(3)?;
    let tickers_json: String = row.get(4)?;
    let title: String = row.get(5)?;
    let summary: String = row.get(6)?;
    let evidence_json: String = row.get(7)?;
    let status_raw: String = row.get(8)?;
    let event_id: Option<String> = row.get(9)?;
    let created_at_ms: u64 = row.get(10)?;
    let updated_at_ms: u64 = row.get(11)?;

    let kind = SignalKind::from_str(&kind_raw).unwrap_or(SignalKind::Discovery);
    let status = SignalStatus::from_str(&status_raw).unwrap_or(SignalStatus::Unread);
    let tickers: Vec<String> = serde_json::from_str(&tickers_json).unwrap_or_default();
    let evidence: Vec<SignalEvidence> = serde_json::from_str(&evidence_json).unwrap_or_default();

    Ok(SignalInboxRow {
        signal_id,
        kind,
        score,
        primary_ticker,
        tickers,
        title,
        summary,
        evidence,
        status,
        event_id,
        created_at_ms,
        updated_at_ms,
    })
}

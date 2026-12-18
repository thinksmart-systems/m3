use std::collections::HashMap;

use anyhow::{Context, Result};
use duckdb::{OptionalExt, ToSql, params_from_iter};
use rust_decimal::Decimal;

use crate::{
    lake::{
        LakeDb, ReadSnapshotTx, UNIVERSE_SELECT_COLS, UniverseRow, read_universe_row, round_for_sql,
    },
    latent::{
        self, Embedder, PreparedBm25Query, cosine_similarity_embedding_json, decode_embedding_json,
        extract_verbatim_snippet_with_terms, hybrid_score, l2_normalize, local_embed,
        tokenize_query_term_set,
    },
};

use super::{SignalEvidence, SimilarCompanyHit, SimilarSearchFilter};

impl LakeDb {
    /// Hybrid SQL financial hard filter + semantic/lexical chunk similarity search.
    pub fn search_similar(
        &self,
        query_or_ticker: &str,
        as_ticker: bool,
        filter: &SimilarSearchFilter,
    ) -> Result<Vec<SimilarCompanyHit>> {
        let trimmed = query_or_ticker.trim();
        if trimmed.is_empty()
            || filter.limit == 0
            || !self.table_exists("universe_snapshot")?
            || !self.table_exists("doc_chunks")?
        {
            return Ok(Vec::new());
        }

        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let resolved_target = if as_ticker {
            let row = self
                .load_universe_row_by_ticker(trimmed)?
                .with_context(|| format!("ticker '{trimmed}' not found in universe_snapshot"))?;
            Some(row)
        } else if !trimmed.contains(char::is_whitespace) && trimmed.len() <= 10 {
            self.load_universe_row_by_ticker(trimmed)?
        } else {
            None
        };

        let (exclude_cik, query_text, query_vec) = if let Some(target) = resolved_target {
            let (q_text, q_vec) = self.build_ticker_query_profile(&target)?;
            (Some(target.cik), q_text, q_vec)
        } else {
            let dominant_model = self.dominant_chunk_embedding_model()?;
            let q_vec = embed_query_matching_model(trimmed, dominant_model.as_deref())?;
            (None, trimmed.to_owned(), q_vec)
        };

        self.score_candidate_companies_hybrid(
            exclude_cik.as_deref(),
            &query_text,
            &query_vec,
            Some(filter),
            filter.min_score,
            filter.limit,
        )
    }

    /// Finds candidate companies whose indexed chunks resonate with a source event or text.
    pub fn find_ripple_targets(
        &self,
        source_ticker: &str,
        source_text: &str,
        source_embedding: &[f32],
        min_score: f32,
        limit: usize,
    ) -> Result<Vec<SimilarCompanyHit>> {
        if limit == 0
            || source_text.trim().is_empty()
            || !self.table_exists("universe_snapshot")?
            || !self.table_exists("doc_chunks")?
        {
            return Ok(Vec::new());
        }
        let _tx = ReadSnapshotTx::begin(&self.conn)?;
        let exclude_cik = if !source_ticker.trim().is_empty() {
            self.load_universe_row_by_ticker(source_ticker.trim())?
                .map(|r| r.cik)
        } else {
            None
        };
        let fallback_vec;
        let query_vec = if source_embedding.is_empty() {
            fallback_vec = local_embed(source_text);
            fallback_vec.as_slice()
        } else {
            source_embedding
        };

        let mut hits = self.score_candidate_companies_hybrid(
            exclude_cik.as_deref(),
            source_text,
            query_vec,
            None,
            min_score,
            limit.saturating_add(4),
        )?;
        let upper_src = source_ticker.trim().to_ascii_uppercase();
        if !upper_src.is_empty() {
            hits.retain(|h| h.company.ticker.to_ascii_uppercase() != upper_src);
        }
        hits.truncate(limit);
        Ok(hits)
    }

    fn load_universe_row_by_ticker(&self, ticker: &str) -> Result<Option<UniverseRow>> {
        let sql = format!(
            "SELECT {UNIVERSE_SELECT_COLS}
             FROM universe_snapshot
             WHERE UPPER(ticker) = UPPER(?)
             ORDER BY in_watchlist DESC, quality_score DESC
             LIMIT 1"
        );
        self.conn
            .query_row(&sql, [ticker.trim()], read_universe_row)
            .optional()
            .context("failed to look up ticker in universe_snapshot")
    }

    fn dominant_chunk_embedding_model(&self) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT embedding_model
                 FROM doc_chunks
                 GROUP BY embedding_model
                 ORDER BY COUNT(*) DESC
                 LIMIT 1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .context("failed to inspect doc_chunks embedding_model")
    }

    #[allow(clippy::float_arithmetic)]
    fn build_ticker_query_profile(&self, target: &UniverseRow) -> Result<(String, Vec<f32>)> {
        let mut stmt = self.conn.prepare(
            "SELECT section, content, embedding_model, embedding_json
             FROM doc_chunks
             WHERE cik = ?
             ORDER BY
                CASE section
                    WHEN 'item_1' THEN 0
                    WHEN 'company_profile' THEN 1
                    WHEN 'item_7' THEN 2
                    WHEN 'item_1a' THEN 3
                    WHEN 'item_8k' THEN 4
                    ELSE 5
                END ASC,
                chunk_id ASC
             LIMIT 16",
        )?;
        let rows = stmt.query_map([target.cik.as_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;

        let mut text_parts: Vec<String> = Vec::new();
        let mut text_len = 0usize;
        let mut centroid: Vec<f32> = Vec::new();
        let mut target_model: Option<String> = None;
        for row in rows {
            let (section, content, model, emb_json) = row?;
            if target_model.is_none() {
                target_model = Some(model.clone());
            }
            if target_model.as_deref() == Some(model.as_str())
                && let Some(vec) = decode_embedding_json(&emb_json)
            {
                let weight = section_priority_weight(&section);
                if centroid.is_empty() {
                    centroid = vec![0.0f32; vec.len()];
                }
                if centroid.len() == vec.len() {
                    for (acc, val) in centroid.iter_mut().zip(vec.iter()) {
                        *acc += weight * val;
                    }
                }
            }
            if text_len < 4_200 && !content.trim().is_empty() {
                text_len += content.len();
                text_parts.push(content);
            }
        }
        if !centroid.is_empty() && !text_parts.is_empty() {
            l2_normalize(&mut centroid);
            return Ok((text_parts.join("\n\n"), centroid));
        }

        let synth = format!(
            "{} {} {} {}",
            target.ticker,
            target.name,
            target.sic_description.as_deref().unwrap_or(""),
            target.exchange
        );
        let dominant_model = self.dominant_chunk_embedding_model()?;
        let vec = embed_query_matching_model(&synth, dominant_model.as_deref())?;
        Ok((synth, vec))
    }

    #[allow(clippy::float_arithmetic)]
    fn score_candidate_companies_hybrid(
        &self,
        exclude_cik: Option<&str>,
        query_text: &str,
        query_vec: &[f32],
        filter: Option<&SimilarSearchFilter>,
        min_score: f32,
        limit: usize,
    ) -> Result<Vec<SimilarCompanyHit>> {
        let mut clauses: Vec<String> = vec![
            "EXISTS (SELECT 1 FROM doc_chunks dc WHERE dc.cik = universe_snapshot.cik)".to_owned(),
        ];
        let mut owned_params: Vec<Box<dyn ToSql>> = Vec::new();
        let eps = Decimal::new(1, 9);

        if let Some(ex_cik) = exclude_cik {
            clauses.push("universe_snapshot.cik != ?".to_owned());
            owned_params.push(Box::new(ex_cik.to_owned()));
        }

        if let Some(f) = filter {
            if f.exclude_financials {
                clauses.push("universe_snapshot.is_financial = FALSE".to_owned());
            }
            if f.positive_strict_oe_only {
                clauses.push(
                    "universe_snapshot.strict_owner_earnings IS NOT NULL AND universe_snapshot.strict_owner_earnings >= -0.000001"
                        .to_owned(),
                );
            }
            if f.in_price_pool_only {
                clauses.push("universe_snapshot.in_price_pool = TRUE".to_owned());
            }
            if let Some(min_roic) = f.min_roic_5y {
                clauses.push(
                    "universe_snapshot.roic_5y_avg_pct IS NOT NULL AND universe_snapshot.roic_5y_avg_pct >= ?"
                        .to_owned(),
                );
                owned_params.push(Box::new(round_for_sql(min_roic - eps, 10)));
            }
            if let Some(max_sbc) = f.max_sbc_to_ocf {
                clauses.push(
                    "universe_snapshot.sbc_to_ocf_pct IS NOT NULL AND universe_snapshot.sbc_to_ocf_pct <= ?"
                        .to_owned(),
                );
                owned_params.push(Box::new(round_for_sql(max_sbc + eps, 10)));
            }
        }

        let where_sql = clauses.join(" AND ");
        let companies_sql =
            format!("SELECT {UNIVERSE_SELECT_COLS} FROM universe_snapshot WHERE {where_sql}");
        let mut companies_by_cik: HashMap<String, UniverseRow> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(&companies_sql)?;
            let refs = owned_params.iter().map(|b| b.as_ref());
            let rows = stmt.query_map(params_from_iter(refs), read_universe_row)?;
            for row in rows {
                let u = row?;
                if filter.is_none_or(|f| row_matches_similar_filter(&u, f)) {
                    companies_by_cik.insert(u.cik.clone(), u);
                }
            }
        }

        if companies_by_cik.is_empty() {
            return Ok(Vec::new());
        }

        let prepared_bm25 = PreparedBm25Query::new(query_text);
        let chunks_sql = format!(
            "SELECT dc.chunk_id, dc.cik, dc.ticker, dc.doc_type, dc.filing_date,
                    dc.section, dc.title, dc.content, dc.source_url,
                    dc.embedding_dim, dc.embedding_json
             FROM doc_chunks dc
             INNER JOIN universe_snapshot ON universe_snapshot.cik = dc.cik
             WHERE {where_sql}"
        );

        struct RawScoredChunk {
            hybrid: f32,
            semantic: f32,
            lexical: f32,
            chunk_id: String,
            ticker: String,
            doc_type: String,
            section: String,
            filing_date: Option<String>,
            title: String,
            content: String,
            source_url: String,
        }

        #[derive(Default)]
        struct CikAccumulator {
            matched_chunk_count: usize,
            top_chunks: Vec<RawScoredChunk>,
        }

        let mut per_cik: HashMap<String, CikAccumulator> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(&chunks_sql)?;
            let refs = owned_params.iter().map(|b| b.as_ref());
            let rows = stmt.query_map(params_from_iter(refs), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, i32>(9)?,
                    r.get::<_, String>(10)?,
                ))
            })?;

            for row in rows {
                let (
                    chunk_id,
                    cik,
                    ticker,
                    doc_type,
                    filing_date,
                    section,
                    title,
                    content,
                    source_url,
                    dim_i32,
                    emb_json,
                ) = row?;
                if !companies_by_cik.contains_key(&cik) {
                    continue;
                }
                let semantic = if usize::try_from(dim_i32).ok() == Some(query_vec.len())
                    && !query_vec.is_empty()
                {
                    cosine_similarity_embedding_json(query_vec, &emb_json)
                        .map(|v| v.max(0.0))
                        .unwrap_or(0.0)
                } else {
                    0.0
                };
                let lexical = prepared_bm25.score(&content, 180.0);
                let score = hybrid_score(semantic, lexical);
                let acc = per_cik.entry(cik).or_default();
                if score > 0.05 {
                    acc.matched_chunk_count += 1;
                }
                if acc.top_chunks.len() < 3
                    || acc
                        .top_chunks
                        .last()
                        .is_some_and(|worst| score > worst.hybrid)
                {
                    acc.top_chunks.push(RawScoredChunk {
                        hybrid: score,
                        semantic,
                        lexical,
                        chunk_id,
                        ticker,
                        doc_type,
                        section,
                        filing_date,
                        title,
                        content,
                        source_url,
                    });
                    acc.top_chunks.sort_by(|a, b| {
                        b.hybrid
                            .partial_cmp(&a.hybrid)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                    if acc.top_chunks.len() > 3 {
                        acc.top_chunks.truncate(3);
                    }
                }
            }
        }

        struct CandidateHit {
            company: UniverseRow,
            score: f32,
            semantic_score: f32,
            lexical_score: f32,
            matched_chunk_count: usize,
            top_chunks: Vec<RawScoredChunk>,
        }

        let mut candidates: Vec<CandidateHit> = Vec::with_capacity(per_cik.len());
        for (cik, acc) in per_cik {
            let Some(company) = companies_by_cik.remove(&cik) else {
                continue;
            };
            if acc.top_chunks.is_empty() {
                continue;
            }
            let max_score = acc.top_chunks[0].hybrid;
            let top3_avg = acc.top_chunks.iter().map(|c| c.hybrid).sum::<f32>()
                / (acc.top_chunks.len() as f32);
            let agg_score = (0.70 * max_score + 0.30 * top3_avg).clamp(0.0, 1.0);
            if agg_score < min_score {
                continue;
            }
            candidates.push(CandidateHit {
                company,
                score: agg_score,
                semantic_score: acc.top_chunks[0].semantic,
                lexical_score: acc.top_chunks[0].lexical,
                matched_chunk_count: acc.matched_chunk_count,
                top_chunks: acc.top_chunks,
            });
        }

        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.company.quality_score.cmp(&a.company.quality_score))
                .then_with(|| a.company.ticker.cmp(&b.company.ticker))
        });
        candidates.truncate(limit);

        let q_terms = tokenize_query_term_set(query_text);
        let hits: Vec<SimilarCompanyHit> = candidates
            .into_iter()
            .map(|c| {
                let evidence = c
                    .top_chunks
                    .into_iter()
                    .map(|ch| SignalEvidence {
                        chunk_id: Some(ch.chunk_id),
                        ticker: ch.ticker,
                        doc_type: ch.doc_type,
                        section: ch.section,
                        filing_date: ch.filing_date,
                        title: ch.title,
                        quote: extract_verbatim_snippet_with_terms(&ch.content, &q_terms, 280),
                        source_url: ch.source_url,
                        similarity: ch.hybrid,
                    })
                    .collect();
                SimilarCompanyHit {
                    company: c.company,
                    score: c.score,
                    semantic_score: c.semantic_score,
                    lexical_score: c.lexical_score,
                    matched_chunk_count: c.matched_chunk_count,
                    evidence,
                }
            })
            .collect();
        Ok(hits)
    }
}

fn section_priority_weight(section: &str) -> f32 {
    match section {
        "item_1" | "company_profile" => 1.5,
        "item_7" => 1.25,
        "item_1a" => 1.0,
        "item_8k" => 0.9,
        _ => 0.75,
    }
}

fn embed_query_matching_model(query: &str, dominant_model: Option<&str>) -> Result<Vec<f32>> {
    let env_embedder = Embedder::from_env();
    if let Some(model) = dominant_model
        && model == env_embedder.model_name()
    {
        return Ok(env_embedder.embed(query)?.vector);
    }
    if dominant_model.is_none() && env_embedder.is_remote() {
        return Ok(env_embedder.embed(query)?.vector);
    }
    Ok(latent::local_embed(query))
}

fn row_matches_similar_filter(row: &UniverseRow, filter: &SimilarSearchFilter) -> bool {
    if filter.exclude_financials && row.is_financial {
        return false;
    }
    if filter.in_price_pool_only && !row.in_price_pool {
        return false;
    }
    if filter.positive_strict_oe_only
        && !row
            .strict_owner_earnings
            .is_some_and(|oe| oe > Decimal::ZERO)
    {
        return false;
    }
    if let Some(min_roic) = filter.min_roic_5y
        && !row.roic_5y_avg_pct.is_some_and(|v| v >= min_roic)
    {
        return false;
    }
    if let Some(max_sbc) = filter.max_sbc_to_ocf
        && !row.sbc_to_ocf_pct.is_some_and(|v| v <= max_sbc)
    {
        return false;
    }
    true
}

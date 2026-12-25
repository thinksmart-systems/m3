use super::{
    CatchupEnv, CompanyProfileFetchReport, MAX_SUBMISSION_ENTRY_BYTES, enforce_sec_rate_limit,
    format_opt_decimal, push_error_sample, read_bounded_reader, record_sec_rate_limit_backoff,
    sec::{build_sec_filing_url, parse_submissions_json_bytes_with_lookback},
    sec_events_http_client,
};
use crate::{
    edgar,
    lake::{LakeDb, UniverseRow},
    lake_l1::{DocChunkRow, LakeFilingRow},
    latent::{self, DEFAULT_CHUNK_CHARS, DEFAULT_CHUNK_OVERLAP, Embedder},
    store::{self, WorkspacePaths},
};
use anyhow::{Context, Result};
use reqwest::{StatusCode, blocking::Client};
use std::{
    collections::HashSet,
    fs::{self, File},
    path::PathBuf,
    time::Instant,
};

const MAX_PRIMARY_DOC_BYTES: usize = 16 * 1024 * 1024;
const MAX_CHUNKS_PER_FILING: usize = 40;
const LOOKBACK_DAYS_10KQ_ON_DEMAND: i64 = 365 * 5;

fn build_company_profile_text(row: &UniverseRow) -> String {
    let sic_str = match (row.sic, row.sic_description.as_deref()) {
        (Some(code), Some(desc)) => format!("SIC {code} ({desc})"),
        (Some(code), None) => format!("SIC {code}"),
        (None, Some(desc)) => desc.to_owned(),
        (None, None) => "SIC Unclassified".to_owned(),
    };
    let sector_kind = if row.is_financial {
        "Financial Sector"
    } else {
        "Non-Financial Operating Business"
    };
    format!(
        "{ticker} — {name} | Exchange: {exchange} | {sic_str} | {sector_kind}\n\
         5Y ROIC Avg: {roic} | 5Y Gross Margin Avg: {gm} | SBC/OCF: {sbc} | 3Y Share Change: {shares}\n\
         Strict Owner Earnings: {oe} | Net Debt / OE: {nd_oe} | Data Years: {years} | Latest Filing: {latest}",
        ticker = row.ticker,
        name = row.name,
        exchange = row.exchange,
        roic = format_opt_decimal(row.roic_5y_avg_pct, "%"),
        gm = format_opt_decimal(row.gross_margin_5y_avg_pct, "%"),
        sbc = format_opt_decimal(row.sbc_to_ocf_pct, "%"),
        shares = format_opt_decimal(row.share_change_3y_pct, "%"),
        oe = format_opt_decimal(row.strict_owner_earnings, ""),
        nd_oe = format_opt_decimal(row.net_debt_to_oe, "x"),
        years = row.years_of_data,
        latest = row.latest_filing_end.as_deref().unwrap_or("unknown"),
    )
}

pub(super) fn index_company_profiles(
    db: &LakeDb,
    candidates: &[UniverseRow],
    embedder: &Embedder,
    errors: &mut Vec<String>,
) -> Result<usize> {
    let existing_hashes = db.existing_chunk_hashes("")?;
    let mut pending: Vec<(UniverseRow, String, String, String)> = Vec::new();

    for row in candidates {
        let Ok(norm_cik) = edgar::normalize_cik(&row.cik) else {
            continue;
        };
        let chunk_id = format!("profile:{norm_cik}");
        let content = build_company_profile_text(row);
        let content_sha = latent::sha256_hex(content.as_bytes());
        if existing_hashes.get(&chunk_id) == Some(&content_sha) {
            continue;
        }
        pending.push((row.clone(), norm_cik, chunk_id, content_sha));
    }

    if pending.is_empty() {
        return Ok(0);
    }

    let mut total_indexed = 0usize;
    for batch in pending.chunks(32) {
        let texts: Vec<String> = batch
            .iter()
            .map(|(r, _, _, _)| build_company_profile_text(r))
            .collect();
        let text_refs: Vec<&str> = texts.iter().map(String::as_str).collect();
        let embeddings = match embedder.embed_batch(&text_refs) {
            Ok(e) => e,
            Err(err) => {
                push_error_sample(errors, format!("embed company profiles: {err:#}"));
                continue;
            }
        };

        let mut chunk_rows = Vec::with_capacity(batch.len());
        for (((row, norm_cik, chunk_id, content_sha), content), emb) in
            batch.iter().zip(texts).zip(embeddings)
        {
            chunk_rows.push(DocChunkRow {
                chunk_id: chunk_id.clone(),
                cik: norm_cik.clone(),
                ticker: row.ticker.clone(),
                doc_type: "company_profile".to_owned(),
                source_id: format!("profile:{norm_cik}"),
                period_end: row.latest_filing_end.clone(),
                filing_date: row.latest_filing_end.clone(),
                section: "company_profile".to_owned(),
                title: format!("{} ({}) Company Profile", row.ticker, row.name),
                content,
                content_sha256: content_sha.clone(),
                source_url: format!(
                    "https://www.sec.gov/edgar/browse/?CIK={}",
                    norm_cik.trim_start_matches('0')
                ),
                embedding_model: emb.model,
                embedding_dim: emb.dim,
                embedding_json: latent::encode_embedding_json(&emb.vector),
            });
        }
        total_indexed += db.upsert_doc_chunks(&chunk_rows)?;
    }

    Ok(total_indexed)
}

fn filing_doc_cache_path(paths: &WorkspacePaths, cik: &str, accession_no: &str) -> PathBuf {
    let safe_acc: String = accession_no
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    paths
        .lake_dir()
        .join("raw/filings")
        .join(cik)
        .join(format!("{safe_acc}.txt"))
}

fn normalize_doc_type(form: &str) -> &'static str {
    if form.starts_with("10-K") {
        "10k"
    } else if form.starts_with("8-K") {
        "8k"
    } else {
        "sec_doc"
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn index_candidate_filings_text(
    paths: &WorkspacePaths,
    db: &LakeDb,
    client: &Client,
    candidates: &[UniverseRow],
    max_docs: usize,
    embedder: &Embedder,
    env: &CatchupEnv,
    last_sec_req: &mut Option<Instant>,
    errors: &mut Vec<String>,
) -> Result<(usize, usize, usize)> {
    let existing_hashes = db.existing_chunk_hashes("")?;
    let mut indexed_sources: HashSet<String> = HashSet::new();
    for key in existing_hashes.keys() {
        if let Some(rest) = key.strip_prefix("sec:")
            && let Some((acc, _)) = rest.split_once(':')
        {
            indexed_sources.insert(acc.to_owned());
        }
    }

    let mut work_queue: Vec<LakeFilingRow> = Vec::new();
    let mut queued_accs: HashSet<String> = HashSet::new();
    let mut overflow_queue: Vec<LakeFilingRow> = Vec::new();
    for row in candidates {
        if work_queue.len() >= max_docs {
            break;
        }
        let Ok(norm_cik) = edgar::normalize_cik(&row.cik) else {
            continue;
        };
        let filings = db.list_filings_for_cik(&norm_cik, 20)?;
        let eligible: Vec<LakeFilingRow> = filings
            .into_iter()
            .filter(|f| {
                matches!(f.form.as_str(), "10-K" | "10-K/A" | "8-K" | "8-K/A")
                    && f.primary_document
                        .as_deref()
                        .is_some_and(|d| !d.trim().is_empty())
                    && !indexed_sources.contains(&f.accession_no)
            })
            .collect();
        if let Some(ten_k) = eligible
            .iter()
            .find(|f| f.form.starts_with("10-K"))
            .cloned()
            && queued_accs.insert(ten_k.accession_no.clone())
        {
            work_queue.push(ten_k);
        }
        if work_queue.len() < max_docs
            && let Some(eight_k) = eligible.iter().find(|f| f.form.starts_with("8-K")).cloned()
            && queued_accs.insert(eight_k.accession_no.clone())
        {
            work_queue.push(eight_k);
        }
        for f in eligible {
            if !queued_accs.contains(&f.accession_no) {
                overflow_queue.push(f);
            }
        }
    }
    for f in overflow_queue {
        if work_queue.len() >= max_docs {
            break;
        }
        if queued_accs.insert(f.accession_no.clone()) {
            work_queue.push(f);
        }
    }

    let mut attempted = 0usize;
    let mut docs_indexed = 0usize;
    let mut chunks_indexed = 0usize;

    for filing in work_queue {
        attempted += 1;
        let cache_path = filing_doc_cache_path(paths, &filing.cik, &filing.accession_no);
        let raw_text = if cache_path.is_file() {
            match fs::File::open(&cache_path)
                .map_err(anyhow::Error::from)
                .and_then(|f| read_bounded_reader(f, MAX_PRIMARY_DOC_BYTES))
            {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(err) => {
                    push_error_sample(
                        errors,
                        format!("read cached filing {}: {err}", cache_path.display()),
                    );
                    continue;
                }
            }
        } else {
            let fetch_url = if filing.filing_url.starts_with("http") {
                filing.filing_url.clone()
            } else {
                build_sec_filing_url(
                    &env.sec_archives_data_base_url,
                    &filing.cik,
                    &filing.accession_no,
                    filing.primary_document.as_deref(),
                )
            };
            enforce_sec_rate_limit(last_sec_req, env.sec_rate_limit_ms);
            let resp = match client.get(&fetch_url).send() {
                Ok(r) => r,
                Err(err) => {
                    push_error_sample(
                        errors,
                        format!("fetch doc {} {}: {err}", filing.ticker, filing.accession_no),
                    );
                    continue;
                }
            };
            let status = resp.status();
            if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN {
                if status == StatusCode::TOO_MANY_REQUESTS {
                    record_sec_rate_limit_backoff(&resp);
                }
                push_error_sample(
                    errors,
                    format!(
                        "SEC doc HTTP {status} for {} {}; halting doc fetches",
                        filing.ticker, filing.accession_no
                    ),
                );
                break;
            }
            if !status.is_success() {
                push_error_sample(
                    errors,
                    format!(
                        "SEC doc HTTP {status} for {} {}",
                        filing.ticker, filing.accession_no
                    ),
                );
                continue;
            }
            let bytes = match read_bounded_reader(resp, MAX_PRIMARY_DOC_BYTES) {
                Ok(b) => b,
                Err(err) => {
                    push_error_sample(
                        errors,
                        format!(
                            "read SEC doc body {} {}: {err:#}",
                            filing.ticker, filing.accession_no
                        ),
                    );
                    continue;
                }
            };
            let _ = store::write_atomic(&cache_path, &bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        };

        let extracted = latent::extract_sec_sections(&filing.form, &raw_text);
        if extracted.sections.is_empty() {
            continue;
        }

        let doc_type = normalize_doc_type(&filing.form);
        let mut all_chunks = Vec::new();
        for sec in &extracted.sections {
            let mut sec_chunks = latent::chunk_text(
                &sec.section,
                &sec.title,
                &sec.text,
                DEFAULT_CHUNK_CHARS,
                DEFAULT_CHUNK_OVERLAP,
            );
            all_chunks.append(&mut sec_chunks);
            if all_chunks.len() >= MAX_CHUNKS_PER_FILING {
                all_chunks.truncate(MAX_CHUNKS_PER_FILING);
                break;
            }
        }

        let mut to_embed = Vec::new();
        for ch in all_chunks {
            let chunk_id = format!(
                "sec:{}:{}:{}",
                filing.accession_no, ch.section, ch.chunk_index
            );
            if existing_hashes.get(&chunk_id) == Some(&ch.content_sha256) {
                continue;
            }
            to_embed.push((chunk_id, ch));
        }

        if to_embed.is_empty() {
            continue;
        }

        let text_refs: Vec<&str> = to_embed.iter().map(|(_, c)| c.content.as_str()).collect();
        let embeddings = match embedder.embed_batch(&text_refs) {
            Ok(e) => e,
            Err(err) => {
                push_error_sample(
                    errors,
                    format!(
                        "embed filing {} {}: {err:#}",
                        filing.ticker, filing.accession_no
                    ),
                );
                continue;
            }
        };

        let mut rows = Vec::with_capacity(to_embed.len());
        for ((chunk_id, ch), emb) in to_embed.into_iter().zip(embeddings) {
            rows.push(DocChunkRow {
                chunk_id,
                cik: filing.cik.clone(),
                ticker: filing.ticker.clone(),
                doc_type: doc_type.to_owned(),
                source_id: filing.accession_no.clone(),
                period_end: filing.report_date.clone(),
                filing_date: Some(filing.filing_date.clone()),
                section: ch.section,
                title: format!("{} {} · {}", filing.ticker, filing.form, ch.title),
                content: ch.content,
                content_sha256: ch.content_sha256,
                source_url: filing.filing_url.clone(),
                embedding_model: emb.model,
                embedding_dim: emb.dim,
                embedding_json: latent::encode_embedding_json(&emb.vector),
            });
        }

        let inserted = db.upsert_doc_chunks(&rows)?;
        if inserted > 0 {
            docs_indexed += 1;
            chunks_indexed += inserted;
        }
    }

    Ok((attempted, docs_indexed, chunks_indexed))
}

/// Fetches and locally indexes the latest 10-K `item_1` / `item_1a` / `item_7` text for one company
/// (Zero-LLM tokens) so the Inbox decision card displays a readable business overview immediately.
pub fn fetch_company_10k_profile(
    paths: &WorkspacePaths,
    ticker: &str,
    cik: &str,
) -> Result<CompanyProfileFetchReport> {
    let norm_cik = edgar::normalize_cik(cik)?;
    let upper_ticker = ticker.trim().to_ascii_uppercase();
    let db = LakeDb::open(paths)?;
    let client = sec_events_http_client()?;
    let env = CatchupEnv::live(store::now_ms());

    let mut ten_k = db
        .list_filings_for_cik(&norm_cik, 20)?
        .into_iter()
        .find(|f| {
            matches!(f.form.as_str(), "10-K" | "10-K/A")
                && f.primary_document
                    .as_deref()
                    .is_some_and(|d| !d.trim().is_empty())
        });

    if ten_k.is_none() {
        let sub_url = format!("{}/CIK{norm_cik}.json", env.sec_submissions_base_url);
        edgar::rate_limit::shared_sec_limiter().acquire();
        let resp = client
            .get(&sub_url)
            .send()
            .with_context(|| format!("fetch SEC submissions for {upper_ticker}"))?;
        let status = resp.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            record_sec_rate_limit_backoff(&resp);
        }
        anyhow::ensure!(
            status.is_success(),
            "SEC submissions HTTP {status} for {upper_ticker} ({norm_cik})"
        );
        let bytes = read_bounded_reader(resp, MAX_SUBMISSION_ENTRY_BYTES as usize)?;
        let (filings, events) = parse_submissions_json_bytes_with_lookback(
            &bytes,
            &norm_cik,
            &upper_ticker,
            &env,
            LOOKBACK_DAYS_10KQ_ON_DEMAND,
        )?;
        if !filings.is_empty() {
            db.upsert_filings(&filings)?;
        }
        if !events.is_empty() {
            db.upsert_events(&events)?;
        }
        ten_k = filings.into_iter().find(|f| {
            matches!(f.form.as_str(), "10-K" | "10-K/A")
                && f.primary_document
                    .as_deref()
                    .is_some_and(|d| !d.trim().is_empty())
        });
    }

    let filing = ten_k.with_context(|| {
        format!("no recent 10-K filing metadata available on SEC EDGAR for {upper_ticker}")
    })?;

    let cache_path = filing_doc_cache_path(paths, &filing.cik, &filing.accession_no);
    let from_cache = cache_path.exists();
    let raw_text = if from_cache {
        let f = File::open(&cache_path)
            .with_context(|| format!("open cached 10-K {}", cache_path.display()))?;
        let bytes = read_bounded_reader(f, MAX_PRIMARY_DOC_BYTES)?;
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        let fetch_url = if filing.filing_url.starts_with("http") {
            filing.filing_url.clone()
        } else {
            build_sec_filing_url(
                &env.sec_archives_data_base_url,
                &filing.cik,
                &filing.accession_no,
                filing.primary_document.as_deref(),
            )
        };
        edgar::rate_limit::shared_sec_limiter().acquire();
        let resp = client
            .get(&fetch_url)
            .send()
            .with_context(|| format!("fetch 10-K document for {upper_ticker}"))?;
        let status = resp.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            record_sec_rate_limit_backoff(&resp);
        }
        anyhow::ensure!(
            status.is_success(),
            "SEC 10-K document HTTP {status} for {upper_ticker}"
        );
        let bytes = read_bounded_reader(resp, MAX_PRIMARY_DOC_BYTES)?;
        let _ = store::write_atomic(&cache_path, &bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    };

    let extracted = latent::extract_sec_sections(&filing.form, &raw_text);
    anyhow::ensure!(
        !extracted.sections.is_empty(),
        "unable to extract Item 1 / business sections from 10-K for {upper_ticker}"
    );

    let preferred: Vec<_> = extracted
        .sections
        .iter()
        .filter(|s| matches!(s.section.as_str(), "item_1" | "item_1a" | "item_7"))
        .collect();
    let chosen_sections: Vec<_> = if preferred.is_empty() {
        extracted.sections.iter().collect()
    } else {
        preferred
    };

    let mut all_chunks = Vec::new();
    for sec in chosen_sections {
        let mut sec_chunks = latent::chunk_text(
            &sec.section,
            &sec.title,
            &sec.text,
            DEFAULT_CHUNK_CHARS,
            DEFAULT_CHUNK_OVERLAP,
        );
        all_chunks.append(&mut sec_chunks);
        if all_chunks.len() >= MAX_CHUNKS_PER_FILING {
            all_chunks.truncate(MAX_CHUNKS_PER_FILING);
            break;
        }
    }

    let existing_hashes = db.existing_chunk_hashes(&norm_cik)?;
    let mut to_embed = Vec::new();
    for ch in all_chunks {
        let chunk_id = format!(
            "sec:{}:{}:{}",
            filing.accession_no, ch.section, ch.chunk_index
        );
        if existing_hashes.get(&chunk_id) == Some(&ch.content_sha256) {
            continue;
        }
        to_embed.push((chunk_id, ch));
    }

    let chunks_indexed = if to_embed.is_empty() {
        0
    } else {
        let embedder = Embedder::from_env();
        let text_refs: Vec<&str> = to_embed.iter().map(|(_, c)| c.content.as_str()).collect();
        let embeddings = embedder.embed_batch(&text_refs)?;
        let mut rows = Vec::with_capacity(to_embed.len());
        for ((chunk_id, ch), emb) in to_embed.into_iter().zip(embeddings) {
            rows.push(DocChunkRow {
                chunk_id,
                cik: norm_cik.clone(),
                ticker: upper_ticker.clone(),
                doc_type: normalize_doc_type(&filing.form).to_owned(),
                source_id: filing.accession_no.clone(),
                period_end: filing.report_date.clone(),
                filing_date: Some(filing.filing_date.clone()),
                section: ch.section,
                title: format!("{upper_ticker} {} · {}", filing.form, ch.title),
                content: ch.content,
                content_sha256: ch.content_sha256,
                source_url: filing.filing_url.clone(),
                embedding_model: emb.model,
                embedding_dim: emb.dim,
                embedding_json: latent::encode_embedding_json(&emb.vector),
            });
        }
        db.upsert_doc_chunks(&rows)?
    };

    Ok(CompanyProfileFetchReport {
        ticker: upper_ticker,
        cik: norm_cik,
        filing_date: Some(filing.filing_date),
        chunks_indexed,
        from_cache,
    })
}

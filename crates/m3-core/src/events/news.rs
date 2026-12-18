use super::{
    CatchupEnv, WM_L1_NEWS, enforce_rate_limit, push_error_sample, read_bounded_reader,
    select_watchlist_first_rotation,
};
use crate::{
    edgar,
    lake::{LakeDb, SyncWatermark, UniverseRow},
    lake_l1::{DocChunkRow, LakeEventRow},
    latent::{self, Embedder},
    market,
};
use anyhow::Result;
use chrono::DateTime;
use reqwest::StatusCode;
use std::{collections::HashSet, time::Instant};

const MAX_RSS_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RssNewsItem {
    pub title: String,
    pub link: String,
    pub guid: Option<String>,
    pub pub_date: Option<String>,
    pub description: String,
}

pub(super) fn ingest_candidate_news(
    db: &LakeDb,
    candidates: &[UniverseRow],
    max_tickers: usize,
    embedder: &Embedder,
    env: &CatchupEnv,
    errors: &mut Vec<String>,
) -> Result<(usize, usize, usize)> {
    let wm = db.read_watermark(WM_L1_NEWS)?;
    let prev_cursor = wm
        .as_ref()
        .and_then(|w| w.cursor.as_deref())
        .and_then(|c| c.trim().parse::<usize>().ok())
        .unwrap_or(0);

    let (selected, next_cursor) =
        select_watchlist_first_rotation(candidates, prev_cursor, max_tickers);
    if selected.is_empty() {
        return Ok((0, 0, 0));
    }

    struct PendingNewsChunk {
        chunk_id: String,
        cik: String,
        ticker: String,
        event_id: String,
        filing_date: String,
        title: String,
        content: String,
        content_sha256: String,
        source_url: String,
    }

    let client = market::market_http_client()?;
    let mut last_req: Option<Instant> = None;
    let mut checked = 0usize;
    let mut new_events: Vec<LakeEventRow> = Vec::new();
    let mut pending_chunks: Vec<PendingNewsChunk> = Vec::new();
    let mut rate_limited = false;
    let today_iso = market::civil_iso_from_unix_secs((env.now_ms / 1000) as i64);

    for row in selected {
        let ticker_upper = row.ticker.trim().to_ascii_uppercase();
        let Ok(norm_cik) = edgar::normalize_cik(&row.cik) else {
            continue;
        };
        let encoded_sym = url_encode_query_value(&ticker_upper);
        let url = if env.yahoo_rss_base_url.contains('?') {
            format!("{}&s={encoded_sym}", env.yahoo_rss_base_url)
        } else {
            format!(
                "{}?s={encoded_sym}&region=US&lang=en-US",
                env.yahoo_rss_base_url.trim_end_matches('/')
            )
        };

        enforce_rate_limit(&mut last_req, env.news_rate_limit_ms);
        let resp = match client.get(&url).send() {
            Ok(r) => r,
            Err(err) => {
                push_error_sample(errors, format!("news RSS {ticker_upper}: {err}"));
                continue;
            }
        };
        let status = resp.status();
        if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN {
            push_error_sample(
                errors,
                format!("news RSS HTTP {status} for {ticker_upper}; degrading gracefully"),
            );
            rate_limited = true;
            break;
        }
        if !status.is_success() {
            push_error_sample(errors, format!("news RSS HTTP {status} for {ticker_upper}"));
            continue;
        }
        let body = match read_bounded_reader(resp, MAX_RSS_BYTES) {
            Ok(b) => b,
            Err(err) => {
                push_error_sample(errors, format!("read news RSS {ticker_upper}: {err:#}"));
                continue;
            }
        };
        checked += 1;

        let xml_str = String::from_utf8_lossy(&body);
        let items = parse_rss_items(&xml_str);
        if items.is_empty() {
            continue;
        }

        let mut candidate_ids: Vec<String> = Vec::with_capacity(items.len());
        let mut prepared = Vec::with_capacity(items.len());
        for item in items {
            let dedup_key = item
                .guid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| Some(item.link.trim()).filter(|s| !s.is_empty()))
                .unwrap_or(item.title.trim());
            let hash = latent::sha256_hex(format!("{ticker_upper}|{dedup_key}").as_bytes());
            let event_id = format!("news:{ticker_upper}:{}", &hash[..24]);
            candidate_ids.push(event_id.clone());
            prepared.push((event_id, hash, item));
        }

        let existing = db.existing_event_ids(&candidate_ids)?;
        let existing_hashes = db.existing_chunk_hashes(&norm_cik)?;

        let mut seen_in_batch = HashSet::new();
        for (event_id, hash, item) in prepared {
            if existing.contains(&event_id) || !seen_in_batch.insert(event_id.clone()) {
                continue;
            }
            let (parsed_ms, parsed_date) = item
                .pub_date
                .as_deref()
                .map(parse_rss_pub_date)
                .unwrap_or((None, None));
            let occurred_at_ms = parsed_ms.unwrap_or(env.now_ms);
            let filing_date = parsed_date.unwrap_or_else(|| today_iso.clone());
            let summary = if item.description.is_empty() {
                item.title.clone()
            } else {
                item.description.clone()
            };
            let chunk_content = if item.description.is_empty() {
                item.title.clone()
            } else {
                format!("{}\n\n{}", item.title, item.description)
            };
            let content_sha = latent::sha256_hex(chunk_content.as_bytes());
            let chunk_id = format!("news:{norm_cik}:{}", &hash[..24]);

            new_events.push(LakeEventRow {
                event_id: event_id.clone(),
                source: "yahoo_rss".to_owned(),
                cik: Some(norm_cik.clone()),
                ticker: Some(ticker_upper.clone()),
                event_type: "news".to_owned(),
                occurred_at_ms,
                filing_date: Some(filing_date.clone()),
                title: item.title.clone(),
                summary,
                url: item.link.clone(),
                metadata_json: serde_json::json!({
                    "guid": item.guid,
                    "pub_date": item.pub_date,
                })
                .to_string(),
                processed_mask: 0,
            });

            if existing_hashes.get(&chunk_id) != Some(&content_sha) {
                pending_chunks.push(PendingNewsChunk {
                    chunk_id,
                    cik: norm_cik.clone(),
                    ticker: ticker_upper.clone(),
                    event_id,
                    filing_date,
                    title: item.title,
                    content: chunk_content,
                    content_sha256: content_sha,
                    source_url: if item.link.is_empty() {
                        url.clone()
                    } else {
                        item.link
                    },
                });
            }
        }
    }

    let news_ingested = new_events.len();
    if !new_events.is_empty() {
        db.upsert_events(&new_events)?;
    }

    let mut chunks_added = 0usize;
    if !pending_chunks.is_empty() {
        for batch in pending_chunks.chunks(32) {
            let text_refs: Vec<&str> = batch.iter().map(|c| c.content.as_str()).collect();
            let embeddings = match embedder.embed_batch(&text_refs) {
                Ok(e) => e,
                Err(err) => {
                    push_error_sample(errors, format!("embed news chunks: {err:#}"));
                    continue;
                }
            };
            let mut rows = Vec::with_capacity(batch.len());
            for (item, emb) in batch.iter().zip(embeddings) {
                rows.push(DocChunkRow {
                    chunk_id: item.chunk_id.clone(),
                    cik: item.cik.clone(),
                    ticker: item.ticker.clone(),
                    doc_type: "news".to_owned(),
                    source_id: item.event_id.clone(),
                    period_end: None,
                    filing_date: Some(item.filing_date.clone()),
                    section: "news".to_owned(),
                    title: item.title.clone(),
                    content: item.content.clone(),
                    content_sha256: item.content_sha256.clone(),
                    source_url: item.source_url.clone(),
                    embedding_model: emb.model,
                    embedding_dim: emb.dim,
                    embedding_json: latent::encode_embedding_json(&emb.vector),
                });
            }
            chunks_added += db.upsert_doc_chunks(&rows)?;
        }
    }

    if checked > 0 || !rate_limited {
        db.write_watermark(&SyncWatermark {
            source_key: WM_L1_NEWS.to_owned(),
            cursor: Some(next_cursor.to_string()),
            etag: None,
            last_modified: None,
            synced_at_ms: env.now_ms,
        })?;
    }

    Ok((checked, news_ingested, chunks_added))
}

fn url_encode_query_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

pub(crate) fn parse_rss_items(xml: &str) -> Vec<RssNewsItem> {
    let mut items = Vec::new();
    let lower = xml.to_ascii_lowercase();
    let mut search_from = 0usize;

    while let Some(rel_start) = find_open_tag_in_lower(&lower[search_from..], "item") {
        let tag_start = search_from + rel_start;
        let Some(tag_end_rel) = lower[tag_start..].find('>') else {
            break;
        };
        let body_start = tag_start + tag_end_rel + 1;
        let Some(close_rel) = lower[body_start..].find("</item>") else {
            break;
        };
        let body_end = body_start + close_rel;
        let block = &xml[body_start..body_end];
        let block_lower = &lower[body_start..body_end];

        let title = extract_xml_tag_text(block, block_lower, "title")
            .map(clean_rss_title)
            .unwrap_or_default();
        let link = extract_xml_tag_text(block, block_lower, "link")
            .map(|s| decode_xml_entities(strip_cdata(s.trim())).trim().to_owned())
            .unwrap_or_default();
        let guid = extract_xml_tag_text(block, block_lower, "guid")
            .map(|s| decode_xml_entities(strip_cdata(s.trim())).trim().to_owned())
            .filter(|s| !s.is_empty());
        let pub_date = extract_xml_tag_text(block, block_lower, "pubdate")
            .map(|s| decode_xml_entities(strip_cdata(s.trim())).trim().to_owned())
            .filter(|s| !s.is_empty());
        let description = extract_xml_tag_text(block, block_lower, "description")
            .map(clean_rss_text)
            .unwrap_or_default();

        if !title.is_empty() || !link.is_empty() {
            items.push(RssNewsItem {
                title,
                link,
                guid,
                pub_date,
                description,
            });
        }

        search_from = body_end + "</item>".len();
    }

    items
}

fn find_open_tag_in_lower(haystack_lower: &str, tag_lower: &str) -> Option<usize> {
    let needle = format!("<{tag_lower}");
    let mut offset = 0usize;
    while let Some(pos) = haystack_lower[offset..].find(&needle) {
        let abs = offset + pos;
        let next_idx = abs + needle.len();
        let next_byte = haystack_lower.as_bytes().get(next_idx).copied();
        if matches!(
            next_byte,
            Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n')
        ) {
            return Some(abs);
        }
        offset = abs + 1;
    }
    None
}

fn extract_xml_tag_text<'a>(block: &'a str, block_lower: &str, tag_lower: &str) -> Option<&'a str> {
    let start = find_open_tag_in_lower(block_lower, tag_lower)?;
    let open_gt = block_lower[start..].find('>')?;
    let content_start = start + open_gt + 1;
    let close_needle = format!("</{tag_lower}>");
    let close_rel = block_lower[content_start..].find(&close_needle)?;
    Some(&block[content_start..content_start + close_rel])
}

fn strip_cdata(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("<![CDATA[")
        && let Some(inner) = rest.strip_suffix("]]>")
    {
        return inner;
    }
    trimmed
}

fn clean_rss_title(raw: &str) -> String {
    let inner = strip_cdata(raw);
    decode_xml_entities(inner)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn clean_rss_text(raw: &str) -> String {
    let inner = strip_cdata(raw);
    let decoded = decode_xml_entities(inner);
    let plain = if decoded.contains('<') && decoded.contains('>') {
        latent::strip_html_to_text(&decoded)
    } else {
        decoded
    };
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        if let Some(semi) = after[..after.len().min(12)].find(';') {
            let entity = &after[1..semi];
            let replacement = match entity {
                "amp" => Some("&".to_owned()),
                "lt" => Some("<".to_owned()),
                "gt" => Some(">".to_owned()),
                "quot" => Some("\"".to_owned()),
                "apos" | "#39" => Some("'".to_owned()),
                "nbsp" | "#160" => Some(" ".to_owned()),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                }
                _ if entity.starts_with('#') => entity[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(rep) = replacement {
                out.push_str(&rep);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn parse_rss_pub_date(raw: &str) -> (Option<u64>, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(trimmed) {
        let ms = u64::try_from(dt.timestamp_millis()).ok();
        let date = market::civil_iso_from_unix_secs(dt.timestamp());
        return (ms, Some(date));
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        let ms = u64::try_from(dt.timestamp_millis()).ok();
        let date = market::civil_iso_from_unix_secs(dt.timestamp());
        return (ms, Some(date));
    }
    (None, None)
}

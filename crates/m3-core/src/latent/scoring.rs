use std::collections::{HashMap, HashSet};

use super::chunking::char_boundary_after;
use super::{LEXICAL_WEIGHT, LOCAL_EMBEDDING_DIM, SEMANTIC_WEIGHT};

/// Deterministic zero-cost 256-dim L2-normalized embedding (`local-hashed-tfidf-v1`)
/// using finance unigrams, bigrams, char 4-grams, stopword filtering, sublinear TF,
/// and signed FNV-1a feature hashing.
pub fn local_embed(text: &str) -> Vec<f32> {
    let mut vec = vec![0.0f32; LOCAL_EMBEDDING_DIM];
    let tokens = tokenize_terms(text);
    if tokens.is_empty() {
        return vec;
    }

    let mut feature_counts: HashMap<String, f32> = HashMap::new();
    for tok in &tokens {
        *feature_counts.entry(format!("u:{tok}")).or_insert(0.0) += 1.0;
        if tok.chars().count() >= 4 {
            let chars: Vec<char> = tok.chars().collect();
            for win in chars.windows(4) {
                let g: String = win.iter().collect();
                *feature_counts.entry(format!("c:{g}")).or_insert(0.0) += 1.0;
            }
        }
    }
    for pair in tokens.windows(2) {
        let bg = format!("b:{}_{}", pair[0], pair[1]);
        *feature_counts.entry(bg).or_insert(0.0) += 1.0;
    }

    for (feat, count) in feature_counts {
        let base_weight = if feat.starts_with("b:") {
            1.15f32
        } else if feat.starts_with("c:") {
            0.45f32
        } else {
            1.0f32
        };
        let sublinear_tf = 1.0 + count.ln();
        let h = fnv1a_64(feat.as_bytes());
        let bucket = (h as usize) % LOCAL_EMBEDDING_DIM;
        let sign = if ((h >> 8) & 1) == 0 { 1.0f32 } else { -1.0f32 };
        vec[bucket] += sign * base_weight * sublinear_tf;
    }

    l2_normalize(&mut vec);
    vec
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut h = FNV_OFFSET;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    // Mix upper bits for cleaner bucket/sign independence.
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h
}

pub fn l2_normalize(vec: &mut [f32]) {
    let norm_sq: f32 = vec.iter().map(|v| v * v).sum();
    if norm_sq > 1e-12 {
        let inv = 1.0 / norm_sq.sqrt();
        for v in vec.iter_mut() {
            *v *= inv;
        }
    }
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut norm_a = 0.0f32;
    let mut norm_b = 0.0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    let denom = (norm_a * norm_b).sqrt();
    if denom <= 1e-12 {
        0.0
    } else {
        (dot / denom).clamp(-1.0, 1.0)
    }
}

/// Pre-tokenized query representation for fast repeated BM25 scoring across thousands of chunks.
#[derive(Debug, Clone)]
pub struct PreparedBm25Query {
    weighted_terms: Vec<(String, f32)>,
    term_index: HashMap<String, usize>,
    total_weight: f32,
}

impl PreparedBm25Query {
    pub fn new(query: &str) -> Self {
        let query_tokens = tokenize_terms(query);
        if query_tokens.is_empty() {
            return Self {
                weighted_terms: Vec::new(),
                term_index: HashMap::new(),
                total_weight: 0.0,
            };
        }
        let mut q_tf: HashMap<String, f32> = HashMap::new();
        for qt in query_tokens {
            *q_tf.entry(qt).or_insert(0.0) += 1.0;
        }
        let mut weighted_terms: Vec<(String, f32)> = q_tf
            .into_iter()
            .map(|(t, c)| {
                let len_boost = if t.len() >= 6 { 1.15 } else { 1.0 };
                (t, (1.0 + c.ln()) * len_boost)
            })
            .collect();
        weighted_terms.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        weighted_terms.truncate(32);
        let term_index: HashMap<String, usize> = weighted_terms
            .iter()
            .enumerate()
            .map(|(idx, (term, _))| (term.clone(), idx))
            .collect();
        let total_weight = weighted_terms.iter().map(|(_, w)| *w).sum();
        Self {
            weighted_terms,
            term_index,
            total_weight,
        }
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.weighted_terms.is_empty()
    }

    pub fn score(&self, doc_text: &str, avg_doc_len: f32) -> f32 {
        if self.weighted_terms.is_empty() || self.total_weight <= 1e-12 {
            return 0.0;
        }
        let mut tf = [0u32; 32];
        let mut dl = 0u32;
        let mut buf = [0u8; 40];
        let mut len = 0usize;
        let mut overflow = false;

        let flush_token = |buf: &[u8],
                           len: usize,
                           overflow: bool,
                           term_index: &HashMap<String, usize>,
                           dl: &mut u32,
                           tf: &mut [u32; 32]| {
            if overflow || !(2..=40).contains(&len) {
                return;
            }
            let slice = &buf[..len];
            if len < 4 && slice.iter().all(|c| c.is_ascii_digit()) {
                return;
            }
            if let Ok(tok) = std::str::from_utf8(slice)
                && !is_stopword(tok)
            {
                *dl += 1;
                if let Some(&idx) = term_index.get(tok) {
                    tf[idx] += 1;
                }
            }
        };

        for b in doc_text.bytes() {
            if b.is_ascii_alphanumeric() {
                if !overflow {
                    if len < buf.len() {
                        buf[len] = b.to_ascii_lowercase();
                        len += 1;
                    } else {
                        overflow = true;
                    }
                }
            } else if len > 0 || overflow {
                flush_token(&buf, len, overflow, &self.term_index, &mut dl, &mut tf);
                len = 0;
                overflow = false;
            }
        }
        if len > 0 || overflow {
            flush_token(&buf, len, overflow, &self.term_index, &mut dl, &mut tf);
        }

        if dl == 0 {
            return 0.0;
        }
        let avg_dl = avg_doc_len.max(20.0);
        let k1 = 1.5f32;
        let b = 0.75f32;
        let dl_norm = (1.0 - b + b * (dl as f32 / avg_dl)).max(0.25);

        let mut matched_score = 0.0f32;
        for (idx, (_, q_weight)) in self.weighted_terms.iter().enumerate() {
            let count = tf[idx];
            if count > 0 {
                let tf_f = count as f32;
                let bm25_sat = tf_f / (tf_f + k1 * dl_norm);
                matched_score += q_weight * bm25_sat;
            }
        }
        (matched_score / self.total_weight).clamp(0.0, 1.0)
    }
}

/// Computes normalized BM25-style lexical overlap score in `[0.0, 1.0]`.
#[allow(dead_code)]
pub fn bm25_overlap_score(query: &str, doc_text: &str, avg_doc_len: f32) -> f32 {
    PreparedBm25Query::new(query).score(doc_text, avg_doc_len)
}

pub fn hybrid_score(semantic: f32, lexical: f32) -> f32 {
    (SEMANTIC_WEIGHT * semantic.clamp(0.0, 1.0) + LEXICAL_WEIGHT * lexical.clamp(0.0, 1.0))
        .clamp(0.0, 1.0)
}

pub fn tokenize_terms(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            cur.push(ch.to_ascii_lowercase());
        } else if !cur.is_empty() {
            push_filtered_token(&cur, &mut tokens);
            cur.clear();
        }
    }
    if !cur.is_empty() {
        push_filtered_token(&cur, &mut tokens);
    }
    tokens
}

fn push_filtered_token(tok: &str, out: &mut Vec<String>) {
    if tok.len() < 2 || tok.len() > 40 {
        return;
    }
    if tok.chars().all(|c| c.is_ascii_digit()) && tok.len() < 4 {
        return;
    }
    if is_stopword(tok) {
        return;
    }
    out.push(tok.to_owned());
}

fn is_stopword(tok: &str) -> bool {
    matches!(
        tok,
        "a" | "an"
            | "and"
            | "are"
            | "as"
            | "at"
            | "be"
            | "been"
            | "being"
            | "between"
            | "both"
            | "but"
            | "by"
            | "can"
            | "company"
            | "companies"
            | "could"
            | "did"
            | "do"
            | "does"
            | "during"
            | "each"
            | "ended"
            | "fiscal"
            | "for"
            | "form"
            | "from"
            | "had"
            | "has"
            | "have"
            | "having"
            | "he"
            | "her"
            | "here"
            | "his"
            | "how"
            | "if"
            | "in"
            | "including"
            | "into"
            | "is"
            | "it"
            | "item"
            | "its"
            | "may"
            | "might"
            | "more"
            | "most"
            | "must"
            | "no"
            | "not"
            | "of"
            | "on"
            | "or"
            | "other"
            | "our"
            | "out"
            | "over"
            | "page"
            | "per"
            | "period"
            | "periods"
            | "report"
            | "sec"
            | "section"
            | "see"
            | "she"
            | "should"
            | "so"
            | "some"
            | "such"
            | "table"
            | "than"
            | "that"
            | "the"
            | "their"
            | "them"
            | "then"
            | "there"
            | "these"
            | "they"
            | "this"
            | "those"
            | "through"
            | "to"
            | "under"
            | "up"
            | "us"
            | "was"
            | "we"
            | "were"
            | "what"
            | "when"
            | "where"
            | "which"
            | "while"
            | "who"
            | "will"
            | "with"
            | "within"
            | "would"
            | "year"
            | "years"
            | "you"
            | "your"
    )
}

pub fn encode_embedding_json(vec: &[f32]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(vec.len() * 9 + 2);
    out.push('[');
    for (idx, &v) in vec.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let clean = if v.is_finite() { v } else { 0.0 };
        let _ = write!(&mut out, "{clean:.6}");
    }
    out.push(']');
    out
}

pub fn decode_embedding_json(raw: &str) -> Option<Vec<f32>> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::with_capacity(LOCAL_EMBEDDING_DIM);
    for part in inner.split(',') {
        let val = part.trim().parse::<f32>().ok()?;
        if !val.is_finite() {
            return None;
        }
        out.push(val);
    }
    Some(out)
}

/// Computes cosine similarity directly from a JSON array string without allocating a `Vec<f32>`.
pub fn cosine_similarity_embedding_json(query_vec: &[f32], raw: &str) -> Option<f32> {
    if query_vec.is_empty() {
        return Some(0.0);
    }
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return None;
    }
    let mut idx = 0usize;
    let mut dot = 0.0f32;
    let mut norm_a = 0.0f32;
    let mut norm_b = 0.0f32;
    for part in inner.split(',') {
        if idx >= query_vec.len() {
            return None;
        }
        let val = part.trim().parse::<f32>().ok()?;
        if !val.is_finite() {
            return None;
        }
        let q = query_vec[idx];
        dot += q * val;
        norm_a += q * q;
        norm_b += val * val;
        idx += 1;
    }
    if idx != query_vec.len() {
        return None;
    }
    let denom = (norm_a * norm_b).sqrt();
    if denom <= 1e-12 {
        Some(0.0)
    } else {
        Some((dot / denom).clamp(-1.0, 1.0))
    }
}

/// Pre-tokenizes a query string into a lowercase term set for repeated snippet extraction.
pub fn tokenize_query_term_set(query: &str) -> HashSet<String> {
    tokenize_terms(query).into_iter().collect()
}

/// Extracts a verbatim quote from `content` centered on the sentence/line with
/// highest overlap against pre-tokenized `q_terms`.
pub fn extract_verbatim_snippet_with_terms(
    content: &str,
    q_terms: &HashSet<String>,
    max_chars: usize,
) -> String {
    let clean = content.trim();
    if clean.is_empty() || max_chars == 0 {
        return String::new();
    }
    if q_terms.is_empty() || clean.chars().count() <= max_chars {
        return truncate_verbatim_chars(clean, max_chars);
    }

    let mut best_window = "";
    let mut best_hits = 0usize;
    for segment in clean.split('\n').flat_map(|l| l.split(". ")) {
        let seg = segment.trim();
        if seg.is_empty() {
            continue;
        }
        let hits = tokenize_terms(seg)
            .into_iter()
            .filter(|t| q_terms.contains(t))
            .collect::<HashSet<_>>()
            .len();
        if hits > best_hits {
            best_hits = hits;
            best_window = seg;
        }
    }

    if best_hits > 0 && !best_window.is_empty() {
        truncate_verbatim_chars(best_window, max_chars)
    } else {
        truncate_verbatim_chars(clean, max_chars)
    }
}

/// Extracts a verbatim quote from `content` centered on the sentence/line with
/// highest overlap against `query`.
pub fn extract_verbatim_snippet(content: &str, query: &str, max_chars: usize) -> String {
    let q_terms = tokenize_query_term_set(query);
    extract_verbatim_snippet_with_terms(content, &q_terms, max_chars)
}

fn truncate_verbatim_chars(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let hard = char_boundary_after(trimmed, max_chars.saturating_sub(3).max(1));
    let window = &trimmed[..hard];
    let cut = window
        .rfind(' ')
        .filter(|&pos| pos >= hard / 2)
        .unwrap_or(hard);
    format!("{}...", trimmed[..cut].trim_end())
}

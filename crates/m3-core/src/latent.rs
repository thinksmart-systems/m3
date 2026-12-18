#![allow(clippy::float_arithmetic)] // Non-financial vector embedding and BM25 similarity math.
use anyhow::{Context, Result, ensure};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;
pub const LOCAL_EMBEDDING_MODEL: &str = "local-hashed-tfidf-v1";
pub const LOCAL_EMBEDDING_DIM: usize = 256;
pub const DEFAULT_CHUNK_CHARS: usize = 1_400;
pub const DEFAULT_CHUNK_OVERLAP: usize = 200;
const MAX_SECTION_CHARS: usize = 120_000;
const MAX_FALLBACK_BODY_CHARS: usize = 60_000;
const SEMANTIC_WEIGHT: f32 = 0.65;
const LEXICAL_WEIGHT: f32 = 0.35;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedSection {
    pub section: String,
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedFiling {
    pub plain_text: String,
    pub sections: Vec<ExtractedSection>,
    pub item_codes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextChunk {
    pub chunk_index: usize,
    pub section: String,
    pub title: String,
    pub content: String,
    pub content_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EmbeddingResult {
    pub model: String,
    pub dim: usize,
    pub vector: Vec<f32>,
}

#[derive(Debug, Clone)]
pub enum EmbedderBackend {
    LocalHashedTfIdf,
    OpenAiCompatible {
        base_url: String,
        api_key: String,
        model: String,
    },
}

#[derive(Debug, Clone)]
pub struct Embedder {
    backend: EmbedderBackend,
    client: Option<Client>,
}

impl Embedder {
    pub fn local() -> Self {
        Self {
            backend: EmbedderBackend::LocalHashedTfIdf,
            client: None,
        }
    }

    pub fn from_env() -> Self {
        let api_key = std::env::var("M3_EMBEDDING_API_KEY")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let base_url = std::env::var("M3_EMBEDDING_BASE_URL")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let model = std::env::var("M3_EMBEDDING_MODEL")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        if let (Some(api_key), Some(base_url), Some(model)) = (api_key, base_url, model)
            && let Ok(client) = Client::builder().timeout(Duration::from_secs(20)).build()
        {
            return Self {
                backend: EmbedderBackend::OpenAiCompatible {
                    base_url,
                    api_key,
                    model,
                },
                client: Some(client),
            };
        }
        Self::local()
    }

    #[allow(dead_code)]
    pub fn with_remote(base_url: String, api_key: String, model: String) -> Result<Self> {
        ensure!(!base_url.trim().is_empty(), "embedding base_url is empty");
        ensure!(!api_key.trim().is_empty(), "embedding api_key is empty");
        ensure!(!model.trim().is_empty(), "embedding model is empty");
        let client = Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .context("failed to build embedding HTTP client")?;
        Ok(Self {
            backend: EmbedderBackend::OpenAiCompatible {
                base_url: base_url.trim().to_owned(),
                api_key: api_key.trim().to_owned(),
                model: model.trim().to_owned(),
            },
            client: Some(client),
        })
    }

    pub fn model_name(&self) -> &str {
        match &self.backend {
            EmbedderBackend::LocalHashedTfIdf => LOCAL_EMBEDDING_MODEL,
            EmbedderBackend::OpenAiCompatible { model, .. } => model.as_str(),
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self.backend, EmbedderBackend::OpenAiCompatible { .. })
    }

    pub fn embed(&self, text: &str) -> Result<EmbeddingResult> {
        let mut results = self.embed_batch(&[text])?;
        results
            .pop()
            .context("embedding backend returned empty result")
    }

    pub fn embed_batch(&self, texts: &[&str]) -> Result<Vec<EmbeddingResult>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        match &self.backend {
            EmbedderBackend::LocalHashedTfIdf => Ok(texts
                .iter()
                .map(|t| {
                    let vec = local_embed(t);
                    EmbeddingResult {
                        model: LOCAL_EMBEDDING_MODEL.to_owned(),
                        dim: vec.len(),
                        vector: vec,
                    }
                })
                .collect()),
            EmbedderBackend::OpenAiCompatible {
                base_url,
                api_key,
                model,
            } => {
                let client = self
                    .client
                    .as_ref()
                    .context("remote embedding HTTP client unavailable")?;
                remote_embed_batch(client, base_url, api_key, model, texts)
            }
        }
    }
}

#[derive(Serialize)]
struct RemoteEmbeddingReq<'a> {
    model: &'a str,
    input: &'a [&'a str],
}

#[derive(Deserialize)]
struct RemoteEmbeddingResp {
    data: Vec<RemoteEmbeddingItem>,
}

#[derive(Deserialize)]
struct RemoteEmbeddingItem {
    #[serde(default)]
    index: usize,
    embedding: Vec<f32>,
}

fn remote_embed_batch(
    client: &Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    texts: &[&str],
) -> Result<Vec<EmbeddingResult>> {
    let endpoint = format!("{}/embeddings", base_url.trim_end_matches('/'));
    let resp = client
        .post(&endpoint)
        .bearer_auth(api_key)
        .json(&RemoteEmbeddingReq {
            model,
            input: texts,
        })
        .send()
        .with_context(|| format!("failed calling embedding endpoint {endpoint}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().unwrap_or_default();
        let snippet: String = body.chars().take(240).collect();
        anyhow::bail!("embedding endpoint {endpoint} returned HTTP {status}: {snippet}");
    }
    let mut parsed: RemoteEmbeddingResp = resp
        .json()
        .with_context(|| format!("invalid JSON from embedding endpoint {endpoint}"))?;
    ensure!(
        parsed.data.len() == texts.len(),
        "embedding endpoint returned {} vectors for {} inputs",
        parsed.data.len(),
        texts.len()
    );
    parsed.data.sort_by_key(|item| item.index);
    let mut out = Vec::with_capacity(parsed.data.len());
    for item in parsed.data {
        ensure!(
            !item.embedding.is_empty(),
            "embedding endpoint returned empty vector"
        );
        let mut vec = item.embedding;
        l2_normalize(&mut vec);
        let dim = vec.len();
        out.push(EmbeddingResult {
            model: model.to_owned(),
            dim,
            vector: vec,
        });
    }
    Ok(out)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

mod chunking;
mod extract;
mod scoring;
#[cfg(test)]
mod tests;

pub use chunking::chunk_text;
pub use extract::{extract_8k_item_codes, extract_sec_sections, strip_html_to_text};
pub use scoring::{
    PreparedBm25Query, bm25_overlap_score, cosine_similarity, cosine_similarity_embedding_json,
    decode_embedding_json, encode_embedding_json, extract_verbatim_snippet,
    extract_verbatim_snippet_with_terms, hybrid_score, l2_normalize, local_embed,
    tokenize_query_term_set, tokenize_terms,
};

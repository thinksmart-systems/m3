//! Pure `aP` [`FileServer`] adapter exporting Project M3's `/mnt/m3` namespace.
//!
//! This module depends ONLY on `alan-ap` among Alan crates (zero `alan-os-host`,
//! `alan-agent-engine`, `alan-kernel`, `alan-llm`, `alan-auth`, `alan-shell`, or
//! `alan-service-manager` dependencies). It enforces M3's two non-negotiable
//! invariants structurally at the `FileServer` boundary:
//!
//! 1. **Zero-LLM Financial Arithmetic**: `watchlist.json`, `journal.json`,
//!    `computed/<TICKER>.json`, `industries/*`, `memos/*`, `briefings/latest.json`,
//!    and `events/recent.json` are physically read-only (`ErrorCode::NoAccess` on
//!    any write/create/remove), and `/mnt/m3/lake/query` executes only structured,
//!    strictly read-only DuckDB queries with `rust_decimal` parameter parsing.
//! 2. **Human Sovereignty**: `dossiers/<TICKER>/human_judgment.json` (and full
//!    `dossiers/<TICKER>.json`) are physically read-only. Controlled writes are
//!    accepted ONLY under `dossiers/<TICKER>/draft/*`, schema-validated with
//!    `deny_unknown_fields`, persisted atomically via temp-file + rename, and
//!    guaranteed to preserve `human_judgment` verbatim.

mod lake_query;
#[cfg(test)]
mod tests;

pub use lake_query::LakeQueryRequest;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use alan_ap::{ErrorCode, Fid, FileKind, FileServer, Offset, OpenMode, Qid, Stat, VersionTable};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use crate::industry;
use crate::market::safe_symbol_filename;
use crate::model::{Dossier, HumanJudgment, Latticework};
use crate::store::{self, WorkspacePaths};

/// Maximum bytes returned by a single bounded read from `/mnt/m3` (64 KiB).
pub const M3_FS_MAX_READ_BYTES: usize = 64 * 1024;

/// Maximum number of recent L1/L1.5 events projected into `/mnt/m3/events/recent.json`.
pub const RECENT_EVENTS_MOUNT_CAP: usize = 40;

const MAX_DRAFT_WRITE_BYTES: usize = 128 * 1024;

const FORBIDDEN_DRAFT_KEYS: &[&str] = &[
    "human_judgment",
    "my_stance",
    "weight_rationale",
    "falsification_metrics",
    "feynman_checked_at",
    "pending_human_review",
    "human_notes",
    "feynman_checked",
];

const MNT_M3_ALLOWED_ROOTS: &[&str] = &[
    "watchlist.json",
    "journal.json",
    "computed",
    "dossiers",
    "industries",
    "memos",
    "briefings",
    "events",
    "lake",
    "understanding",
    "valuation_plans",
    "evidence_snapshots",
    "monitor",
    "today",
];

/// One directory entry returned by [`M3WorkbenchFs::list_mnt_entries`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct M3FsListEntry {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub bytes: u64,
}

/// Bounded read result returned by [`M3WorkbenchFs::read_mnt_file_bounded`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct M3FsReadOutput {
    pub path: String,
    pub offset: u64,
    pub bytes_read: usize,
    pub total_bytes: u64,
    pub truncated: bool,
    pub content: String,
}

/// Read/write view of the AI-editable draft portion of a [`Dossier`].
/// Conforms strictly to [`DossierDraftPatch`] so clients can perform
/// read-modify-write on `dossiers/<TICKER>/draft/patch.json` without
/// stripping metadata fields; deliberately excludes `human_judgment`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DossierDraftView {
    pub three_sentence_business: String,
    pub latticework: Latticework,
    pub premortem: Vec<String>,
    pub open_questions: Vec<String>,
    pub draft_source: String,
}

/// Schema-validated latticework patch accepted on `/mnt/m3/dossiers/<TICKER>/draft/*`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LatticeworkPatch {
    pub microeconomics: Option<String>,
    pub ecology: Option<String>,
    pub psychology_incentives: Option<String>,
    pub capital_allocation: Option<String>,
}

/// Schema-validated draft patch accepted on `/mnt/m3/dossiers/<TICKER>/draft/patch.json`.
/// Uses `deny_unknown_fields` so any attempt to pass `human_judgment` or other
/// non-draft fields is structurally rejected.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DossierDraftPatch {
    pub three_sentence_business: Option<String>,
    pub latticework: Option<LatticeworkPatch>,
    pub premortem: Option<Vec<String>>,
    pub open_questions: Option<Vec<String>>,
    pub draft_source: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DraftFieldTarget {
    PatchJson,
    ThreeSentenceBusiness,
    LatticeworkJson,
    PremortemJson,
    OpenQuestionsJson,
    DraftSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WriteTarget {
    ReadOnly,
    DossierDraft {
        ticker: String,
        field: DraftFieldTarget,
    },
    LakeQuery,
}

#[derive(Clone)]
struct TreeEntry {
    bytes: Vec<u8>,
    target: WriteTarget,
}

#[derive(Clone)]
struct TreeSnapshot {
    files: BTreeMap<String, TreeEntry>,
    dirs: BTreeMap<String, BTreeSet<String>>,
    path_ids: HashMap<String, u64>,
    versions: VersionTable,
}

impl TreeSnapshot {
    fn from_paths(paths: &WorkspacePaths) -> Self {
        let mut files: BTreeMap<String, TreeEntry> = BTreeMap::new();
        let mut insert_ro = |rel: String, bytes: Vec<u8>| {
            files.insert(
                rel,
                TreeEntry {
                    bytes,
                    target: WriteTarget::ReadOnly,
                },
            );
        };

        if let Ok(bytes) = std::fs::read(paths.watchlist_path()) {
            insert_ro("watchlist.json".to_string(), bytes);
        }
        if let Ok(bytes) = std::fs::read(paths.journal_path()) {
            insert_ro("journal.json".to_string(), bytes);
        }

        // Project deterministic computed reports without overwriting existing computed caches.
        if let Ok(reports) = store::load_or_compute_reports(paths) {
            for rep in reports {
                let name = format!("computed/{}.json", safe_symbol_filename(&rep.ticker));
                if let Ok(bytes) = serde_json::to_vec_pretty(&rep) {
                    insert_ro(name, bytes);
                }
            }
        }
        let computed_dir = paths.data_dir.join("computed");
        if let Ok(entries) = std::fs::read_dir(&computed_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("json")
                    && let Some(fname) = p.file_name().and_then(|n| n.to_str())
                    && let Ok(bytes) = std::fs::read(&p)
                {
                    files
                        .entry(format!("computed/{fname}"))
                        .or_insert_with(|| TreeEntry {
                            bytes,
                            target: WriteTarget::ReadOnly,
                        });
                }
            }
        }

        // Collect known tickers from watchlist + existing dossier files for per-ticker
        // `dossiers/<TICKER>/human_judgment.json` (RO) and `dossiers/<TICKER>/draft/*` (RW).
        let mut known_tickers: BTreeMap<String, String> = BTreeMap::new();
        if let Ok(wl) = store::load_watchlist(paths) {
            for company in wl.companies {
                let safe = safe_symbol_filename(&company.ticker);
                known_tickers.insert(safe, company.ticker);
            }
        }

        let dossiers_dir = paths.dossiers_dir();
        if let Ok(entries) = std::fs::read_dir(&dossiers_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("json")
                    && let Some(fname) = p.file_name().and_then(|n| n.to_str())
                    && let Ok(bytes) = std::fs::read(&p)
                {
                    if let Ok(parsed) = serde_json::from_slice::<Dossier>(&bytes) {
                        let safe = safe_symbol_filename(&parsed.ticker);
                        known_tickers.entry(safe).or_insert(parsed.ticker);
                    }
                    files.insert(
                        format!("dossiers/{fname}"),
                        TreeEntry {
                            bytes,
                            target: WriteTarget::ReadOnly,
                        },
                    );
                }
            }
        }

        for (safe_ticker, canonical_ticker) in known_tickers {
            let existing = store::load_dossier(paths, &canonical_ticker).ok().flatten();
            let judgment = existing
                .as_ref()
                .map(|d| d.human_judgment().clone())
                .unwrap_or_else(HumanJudgment::pending);
            if let Ok(bytes) = serde_json::to_vec_pretty(&judgment) {
                files.insert(
                    format!("dossiers/{safe_ticker}/human_judgment.json"),
                    TreeEntry {
                        bytes,
                        target: WriteTarget::ReadOnly,
                    },
                );
            }

            let draft_view = match existing {
                Some(d) => DossierDraftView {
                    three_sentence_business: d.three_sentence_business,
                    latticework: d.latticework,
                    premortem: d.premortem,
                    open_questions: d.open_questions,
                    draft_source: d.draft_source,
                },
                None => DossierDraftView {
                    three_sentence_business: String::new(),
                    latticework: Latticework {
                        microeconomics: String::new(),
                        ecology: String::new(),
                        psychology_incentives: String::new(),
                        capital_allocation: String::new(),
                    },
                    premortem: Vec::new(),
                    open_questions: Vec::new(),
                    draft_source: String::new(),
                },
            };

            if let Ok(bytes) = serde_json::to_vec_pretty(&draft_view) {
                files.insert(
                    format!("dossiers/{safe_ticker}/draft/patch.json"),
                    TreeEntry {
                        bytes,
                        target: WriteTarget::DossierDraft {
                            ticker: canonical_ticker.clone(),
                            field: DraftFieldTarget::PatchJson,
                        },
                    },
                );
            }
            files.insert(
                format!("dossiers/{safe_ticker}/draft/three_sentence_business.txt"),
                TreeEntry {
                    bytes: draft_view.three_sentence_business.as_bytes().to_vec(),
                    target: WriteTarget::DossierDraft {
                        ticker: canonical_ticker.clone(),
                        field: DraftFieldTarget::ThreeSentenceBusiness,
                    },
                },
            );
            if let Ok(bytes) = serde_json::to_vec_pretty(&draft_view.latticework) {
                files.insert(
                    format!("dossiers/{safe_ticker}/draft/latticework.json"),
                    TreeEntry {
                        bytes,
                        target: WriteTarget::DossierDraft {
                            ticker: canonical_ticker.clone(),
                            field: DraftFieldTarget::LatticeworkJson,
                        },
                    },
                );
            }
            if let Ok(bytes) = serde_json::to_vec_pretty(&draft_view.premortem) {
                files.insert(
                    format!("dossiers/{safe_ticker}/draft/premortem.json"),
                    TreeEntry {
                        bytes,
                        target: WriteTarget::DossierDraft {
                            ticker: canonical_ticker.clone(),
                            field: DraftFieldTarget::PremortemJson,
                        },
                    },
                );
            }
            if let Ok(bytes) = serde_json::to_vec_pretty(&draft_view.open_questions) {
                files.insert(
                    format!("dossiers/{safe_ticker}/draft/open_questions.json"),
                    TreeEntry {
                        bytes,
                        target: WriteTarget::DossierDraft {
                            ticker: canonical_ticker.clone(),
                            field: DraftFieldTarget::OpenQuestionsJson,
                        },
                    },
                );
            }
            files.insert(
                format!("dossiers/{safe_ticker}/draft/draft_source.txt"),
                TreeEntry {
                    bytes: draft_view.draft_source.as_bytes().to_vec(),
                    target: WriteTarget::DossierDraft {
                        ticker: canonical_ticker,
                        field: DraftFieldTarget::DraftSource,
                    },
                },
            );
        }

        // Read-only industries/*.json + generated industries/index.json.
        let industries_dir = paths.industries_dir();
        if let Ok(entries) = std::fs::read_dir(&industries_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("json")
                    && let Some(fname) = p.file_name().and_then(|n| n.to_str())
                    && fname != "index.json"
                    && let Ok(bytes) = std::fs::read(&p)
                {
                    files.insert(
                        format!("industries/{fname}"),
                        TreeEntry {
                            bytes,
                            target: WriteTarget::ReadOnly,
                        },
                    );
                }
            }
        }
        let industry_profiles = industry::list_industries(paths).unwrap_or_default();
        let industry_index_rows: Vec<Value> = industry_profiles
            .iter()
            .map(|p| {
                let safe = safe_symbol_filename(&p.slug);
                if !files.contains_key(&format!("industries/{safe}.json"))
                    && let Ok(bytes) = serde_json::to_vec_pretty(p)
                {
                    files.insert(
                        format!("industries/{safe}.json"),
                        TreeEntry {
                            bytes,
                            target: WriteTarget::ReadOnly,
                        },
                    );
                }
                json!({
                    "slug": p.slug,
                    "title": p.title,
                    "status": p.status,
                    "sic_codes": p.sic_codes,
                    "keywords": p.keywords,
                    "bound_tickers": p.bound_tickers,
                    "multiple_low": p.multiple_low.map(|d| d.normalize().to_string()),
                    "multiple_high": p.multiple_high.map(|d| d.normalize().to_string()),
                    "updated_at_ms": p.updated_at_ms,
                    "has_primer": paths.industry_primer_path(&p.slug).is_file(),
                })
            })
            .collect();
        if let Ok(bytes) = serde_json::to_vec_pretty(&json!({
            "count": industry_index_rows.len(),
            "industries": industry_index_rows,
        })) {
            files.insert(
                "industries/index.json".to_string(),
                TreeEntry {
                    bytes,
                    target: WriteTarget::ReadOnly,
                },
            );
        }

        // Read-only memos/<TICKER>.md and memos/<TICKER>-feynman.md.
        let memos_dir = paths.workbench_dir.join("memos");
        if let Ok(entries) = std::fs::read_dir(&memos_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("md")
                    && let Some(fname) = p.file_name().and_then(|n| n.to_str())
                    && let Ok(bytes) = std::fs::read(&p)
                {
                    files.insert(
                        format!("memos/{fname}"),
                        TreeEntry {
                            bytes,
                            target: WriteTarget::ReadOnly,
                        },
                    );
                }
            }
        }

        // Read-only briefings/latest.json and events/recent.json with durable fallback.
        let (briefing_payload, events_payload) =
            crate::durable_research::load_alan_mount_briefing_and_events(
                paths,
                RECENT_EVENTS_MOUNT_CAP,
            );
        if let Ok(bytes) = serde_json::to_vec_pretty(&briefing_payload) {
            files.insert(
                "briefings/latest.json".to_string(),
                TreeEntry {
                    bytes,
                    target: WriteTarget::ReadOnly,
                },
            );
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&events_payload) {
            files.insert(
                "events/recent.json".to_string(),
                TreeEntry {
                    bytes,
                    target: WriteTarget::ReadOnly,
                },
            );
        }

        // Deterministic read-only DuckDB query surface at `/mnt/m3/lake/query`.
        files.insert(
            "lake/query".to_string(),
            TreeEntry {
                bytes: lake_query::lake_query_capabilities_bytes(),
                target: WriteTarget::LakeQuery,
            },
        );

        // Read-only P0-P8 durable artifacts: understanding, valuation_plans, evidence_snapshots, monitor, today.
        let mut load_ro_json_dir = |disk_dir: &std::path::Path, vfs_prefix: &str| {
            if let Ok(entries) = std::fs::read_dir(disk_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("json")
                        && let Some(fname) = p.file_name().and_then(|n| n.to_str())
                        && let Ok(bytes) = std::fs::read(&p)
                    {
                        files.insert(
                            format!("{vfs_prefix}/{fname}"),
                            TreeEntry {
                                bytes,
                                target: WriteTarget::ReadOnly,
                            },
                        );
                    }
                }
            }
        };
        load_ro_json_dir(
            &crate::understanding::understanding_dir(paths),
            "understanding",
        );
        load_ro_json_dir(
            &crate::valuation_plan::valuation_plans_dir(paths),
            "valuation_plans",
        );
        load_ro_json_dir(
            &crate::evidence_snapshot::evidence_snapshots_dir(paths),
            "evidence_snapshots",
        );
        let monitor_dir = paths.workbench_dir.join("operating_conditions");
        load_ro_json_dir(&monitor_dir, "monitor/conditions");
        load_ro_json_dir(&monitor_dir.join("reports"), "monitor/reports");
        if let Ok(bytes) = std::fs::read(crate::today_review::today_reviews_path(paths)) {
            files.insert(
                "today/reviews.json".to_string(),
                TreeEntry {
                    bytes,
                    target: WriteTarget::ReadOnly,
                },
            );
        }
        if let Ok(bytes) = std::fs::read(crate::today_review::today_coverage_path(paths)) {
            files.insert(
                "today/coverage.json".to_string(),
                TreeEntry {
                    bytes,
                    target: WriteTarget::ReadOnly,
                },
            );
        }

        const TOP_DIRS: [&str; 12] = [
            "computed",
            "dossiers",
            "industries",
            "memos",
            "briefings",
            "events",
            "lake",
            "understanding",
            "valuation_plans",
            "evidence_snapshots",
            "monitor",
            "today",
        ];
        let mut dirs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        {
            let root = dirs.entry(String::new()).or_default();
            for dir in TOP_DIRS {
                root.insert(dir.to_string());
            }
        }
        let mut path_ids = HashMap::new();
        path_ids.insert(String::new(), 0);
        let mut next_id = 1u64;
        for dir in TOP_DIRS {
            dirs.entry(dir.to_string()).or_default();
            path_ids.insert(dir.to_string(), next_id);
            next_id += 1;
        }

        for rel in files.keys() {
            let parts: Vec<&str> = rel.split('/').collect();
            let mut cur_dir = String::new();
            for dir_part in &parts[..parts.len() - 1] {
                dirs.entry(cur_dir.clone())
                    .or_default()
                    .insert((*dir_part).to_string());
                cur_dir = if cur_dir.is_empty() {
                    (*dir_part).to_string()
                } else {
                    format!("{cur_dir}/{dir_part}")
                };
                dirs.entry(cur_dir.clone()).or_default();
                path_ids.entry(cur_dir.clone()).or_insert_with(|| {
                    let id = next_id;
                    next_id += 1;
                    id
                });
            }
            let file_name = parts[parts.len() - 1];
            dirs.entry(cur_dir)
                .or_default()
                .insert(file_name.to_string());
            path_ids.entry(rel.clone()).or_insert_with(|| {
                let id = next_id;
                next_id += 1;
                id
            });
        }

        Self {
            files,
            dirs,
            path_ids,
            versions: VersionTable::new(),
        }
    }

    fn qid_for(&self, rel: &str, kind: FileKind) -> Qid {
        let path_id = *self.path_ids.get(rel).unwrap_or(&0);
        Qid {
            kind,
            version: self.versions.get(path_id),
            path: path_id,
        }
    }
}

enum FidNode {
    Dir {
        rel_path: String,
        listing: Vec<u8>,
        qid: Qid,
    },
    File {
        rel_path: String,
        bytes: Vec<u8>,
        qid: Qid,
        target: WriteTarget,
    },
}

struct FidState {
    node: FidNode,
    mode: Option<OpenMode>,
}

/// Write policy enforced structurally inside [`M3WorkbenchFs`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum M3FsWritePolicy {
    /// Allows schema-validated writes to `dossiers/<TICKER>/draft/*` and
    /// read-only DuckDB query requests on `lake/query`.
    #[default]
    DraftsAndLakeQuery,
    /// Allows ONLY the read-only DuckDB query protocol on `lake/query`
    /// (`open(ReadWrite) -> write(JSON) -> read(result)`), denying all
    /// dossier draft and fact mutations (`ErrorCode::NoAccess`).
    LakeQueryOnly,
}

/// Standalone `aP` [`FileServer`] projected at `/mnt/m3`.
pub struct M3WorkbenchFs {
    paths: WorkspacePaths,
    write_policy: M3FsWritePolicy,
    tree: RwLock<TreeSnapshot>,
    fids: AsyncMutex<HashMap<Fid, FidState>>,
    next_internal_fid: AtomicU64,
}

pub(crate) fn normalize_mnt_m3_parts(raw: &str) -> Result<Vec<String>> {
    let trimmed = raw.trim();
    anyhow::ensure!(
        !trimmed.contains('\\')
            && !trimmed.contains("..")
            && !trimmed.contains('~')
            && !trimmed.contains('\0'),
        "红线拦截：/mnt/m3 路径不允许包含 `..`、反斜杠或宿主逃逸字符"
    );

    let stripped =
        if trimmed.is_empty() || trimmed == "/" || trimmed == "/mnt/m3" || trimmed == "/mnt/m3/" {
            ""
        } else if let Some(rest) = trimmed.strip_prefix("/mnt/m3/") {
            rest
        } else if trimmed.starts_with('/') {
            anyhow::bail!("红线拦截：只允许访问 `/mnt/m3` 挂载树下的路径，拒绝 `{trimmed}`");
        } else {
            trimmed
        };

    let clean = stripped.trim_end_matches('/');
    if clean.is_empty() {
        return Ok(Vec::new());
    }

    let mut parts = Vec::new();
    for seg in clean.split('/') {
        anyhow::ensure!(
            !seg.is_empty() && seg != "." && seg != "..",
            "红线拦截：/mnt/m3 路径包含非法片段 `{trimmed}`"
        );
        parts.push(seg.to_owned());
    }

    let first = parts[0].to_ascii_lowercase();
    anyhow::ensure!(
        MNT_M3_ALLOWED_ROOTS.contains(&first.as_str()),
        "红线拦截：只允许访问 `/mnt/m3` 已知只读目录与文件，拒绝 `{trimmed}`"
    );

    Ok(parts)
}

fn format_mnt_m3_path(parts: &[String]) -> String {
    if parts.is_empty() {
        "/mnt/m3".to_owned()
    } else {
        format!("/mnt/m3/{}", parts.join("/"))
    }
}

fn decode_utf8_bounded(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(err) => {
            let valid_up_to = err.valid_up_to();
            if bytes.len() - valid_up_to <= 3 && err.error_len().is_none() {
                String::from_utf8_lossy(&bytes[..valid_up_to]).into_owned()
            } else {
                String::from_utf8_lossy(bytes).into_owned()
            }
        }
    }
}

fn json_contains_forbidden_draft_key(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if FORBIDDEN_DRAFT_KEYS.contains(&lower.as_str()) {
                    return true;
                }
                if json_contains_forbidden_draft_key(v) {
                    return true;
                }
            }
            false
        }
        Value::Array(items) => items.iter().any(json_contains_forbidden_draft_key),
        _ => false,
    }
}

impl M3WorkbenchFs {
    /// Creates a new standalone `/mnt/m3` `FileServer` over `paths` with full
    /// draft + lake-query write policy.
    pub fn new(paths: WorkspacePaths) -> Self {
        Self::new_with_policy(paths, M3FsWritePolicy::DraftsAndLakeQuery)
    }

    /// Creates a new standalone `/mnt/m3` `FileServer` over `paths` enforcing an
    /// explicit [`M3FsWritePolicy`].
    pub fn new_with_policy(paths: WorkspacePaths, write_policy: M3FsWritePolicy) -> Self {
        let tree = TreeSnapshot::from_paths(&paths);
        Self {
            paths,
            write_policy,
            tree: RwLock::new(tree),
            fids: AsyncMutex::new(HashMap::new()),
            next_internal_fid: AtomicU64::new(1_000_000_000),
        }
    }

    /// Returns the structural [`M3FsWritePolicy`] enforced by this server.
    pub fn write_policy(&self) -> M3FsWritePolicy {
        self.write_policy
    }

    fn target_is_writable(&self, target: &WriteTarget) -> bool {
        match target {
            WriteTarget::ReadOnly => false,
            WriteTarget::LakeQuery => true,
            WriteTarget::DossierDraft { .. } => {
                matches!(self.write_policy, M3FsWritePolicy::DraftsAndLakeQuery)
            }
        }
    }

    /// Rebuilds the in-memory tree snapshot from disk and bumps Qid versions.
    pub fn refresh(&self) {
        let mut updated = TreeSnapshot::from_paths(&self.paths);
        if let Ok(mut guard) = self.tree.write() {
            for (path, new_id) in &updated.path_ids {
                let prev_ver = guard
                    .path_ids
                    .get(path)
                    .map(|old_id| guard.versions.get(*old_id))
                    .unwrap_or(0);
                for _ in 0..=prev_ver {
                    updated.versions.bump(*new_id);
                }
            }
            *guard = updated;
        }
    }

    fn alloc_internal_fid(&self) -> Fid {
        Fid(self.next_internal_fid.fetch_add(1, AtomicOrdering::Relaxed))
    }

    /// Applies a schema-validated [`DossierDraftPatch`] atomically while
    /// preserving `Dossier.human_judgment` verbatim.
    pub fn apply_dossier_draft_patch(
        &self,
        ticker: &str,
        patch: DossierDraftPatch,
    ) -> Result<Dossier, ErrorCode> {
        let normalized = ticker.trim().to_ascii_uppercase();
        if normalized.is_empty() {
            return Err(ErrorCode::BadRequest);
        }

        let wl = store::load_watchlist(&self.paths).map_err(|_| ErrorCode::Io)?;
        let company = wl
            .companies
            .iter()
            .find(|c| c.ticker.eq_ignore_ascii_case(&normalized))
            .ok_or(ErrorCode::NotFound)?;

        let existing =
            store::load_dossier(&self.paths, &company.ticker).map_err(|_| ErrorCode::Io)?;
        let typed_ticker = crate::domain_types::Ticker::parse(&company.ticker)
            .map_err(|_| ErrorCode::BadRequest)?;
        let mut latticework =
            existing
                .as_ref()
                .map(|d| d.latticework.clone())
                .unwrap_or(Latticework {
                    microeconomics: String::new(),
                    ecology: String::new(),
                    psychology_incentives: String::new(),
                    capital_allocation: String::new(),
                });
        if let Some(lat) = patch.latticework {
            if let Some(v) = lat.microeconomics {
                latticework.microeconomics = v;
            }
            if let Some(v) = lat.ecology {
                latticework.ecology = v;
            }
            if let Some(v) = lat.psychology_incentives {
                latticework.psychology_incentives = v;
            }
            if let Some(v) = lat.capital_allocation {
                latticework.capital_allocation = v;
            }
        }
        let existing_source = existing
            .as_ref()
            .map(|d| d.draft_source.clone())
            .filter(|s| !s.trim().is_empty());
        let draft = crate::domain_types::DossierDraftUpdate {
            ticker: typed_ticker,
            name: existing
                .as_ref()
                .map(|d| d.name.clone())
                .filter(|n| !n.trim().is_empty())
                .or_else(|| Some(company.name.clone())),
            draft_source: patch
                .draft_source
                .or(existing_source)
                .unwrap_or_else(|| "alan_ap_fs".to_string()),
            three_sentence_business: patch.three_sentence_business.unwrap_or_else(|| {
                existing
                    .as_ref()
                    .map(|d| d.three_sentence_business.clone())
                    .unwrap_or_default()
            }),
            latticework,
            premortem: patch.premortem.unwrap_or_else(|| {
                existing
                    .as_ref()
                    .map(|d| d.premortem.clone())
                    .unwrap_or_default()
            }),
            open_questions: patch.open_questions.unwrap_or_else(|| {
                existing
                    .as_ref()
                    .map(|d| d.open_questions.clone())
                    .unwrap_or_default()
            }),
            updated_at: None,
        };
        let dossier =
            crate::domain_types::save_ai_draft(&self.paths, &draft).map_err(|_| ErrorCode::Io)?;
        self.refresh();
        Ok(dossier)
    }

    fn execute_draft_write(
        &self,
        ticker: &str,
        field: DraftFieldTarget,
        data: &[u8],
    ) -> Result<Vec<u8>, ErrorCode> {
        if data.len() > MAX_DRAFT_WRITE_BYTES {
            return Err(ErrorCode::BadRequest);
        }

        let patch = match field {
            DraftFieldTarget::PatchJson => {
                let raw_val: Value =
                    serde_json::from_slice(data).map_err(|_| ErrorCode::BadRequest)?;
                if !raw_val.is_object() {
                    return Err(ErrorCode::BadRequest);
                }
                if json_contains_forbidden_draft_key(&raw_val) {
                    return Err(ErrorCode::NoAccess);
                }
                serde_json::from_value::<DossierDraftPatch>(raw_val)
                    .map_err(|_| ErrorCode::BadRequest)?
            }
            DraftFieldTarget::ThreeSentenceBusiness => {
                let text = std::str::from_utf8(data).map_err(|_| ErrorCode::BadRequest)?;
                DossierDraftPatch {
                    three_sentence_business: Some(text.to_owned()),
                    ..Default::default()
                }
            }
            DraftFieldTarget::LatticeworkJson => {
                let raw_val: Value =
                    serde_json::from_slice(data).map_err(|_| ErrorCode::BadRequest)?;
                if !raw_val.is_object() {
                    return Err(ErrorCode::BadRequest);
                }
                if json_contains_forbidden_draft_key(&raw_val) {
                    return Err(ErrorCode::NoAccess);
                }
                let lat = serde_json::from_value::<LatticeworkPatch>(raw_val)
                    .map_err(|_| ErrorCode::BadRequest)?;
                DossierDraftPatch {
                    latticework: Some(lat),
                    ..Default::default()
                }
            }
            DraftFieldTarget::PremortemJson => {
                let items: Vec<String> =
                    serde_json::from_slice(data).map_err(|_| ErrorCode::BadRequest)?;
                DossierDraftPatch {
                    premortem: Some(items),
                    ..Default::default()
                }
            }
            DraftFieldTarget::OpenQuestionsJson => {
                let items: Vec<String> =
                    serde_json::from_slice(data).map_err(|_| ErrorCode::BadRequest)?;
                DossierDraftPatch {
                    open_questions: Some(items),
                    ..Default::default()
                }
            }
            DraftFieldTarget::DraftSource => {
                let text = std::str::from_utf8(data).map_err(|_| ErrorCode::BadRequest)?;
                DossierDraftPatch {
                    draft_source: Some(text.trim().to_owned()),
                    ..Default::default()
                }
            }
        };

        let updated = self.apply_dossier_draft_patch(ticker, patch)?;

        let new_bytes = match field {
            DraftFieldTarget::PatchJson => {
                let view = DossierDraftView {
                    three_sentence_business: updated.three_sentence_business,
                    latticework: updated.latticework,
                    premortem: updated.premortem,
                    open_questions: updated.open_questions,
                    draft_source: updated.draft_source,
                };
                serde_json::to_vec_pretty(&view).map_err(|_| ErrorCode::Io)?
            }
            DraftFieldTarget::ThreeSentenceBusiness => updated.three_sentence_business.into_bytes(),
            DraftFieldTarget::LatticeworkJson => {
                serde_json::to_vec_pretty(&updated.latticework).map_err(|_| ErrorCode::Io)?
            }
            DraftFieldTarget::PremortemJson => {
                serde_json::to_vec_pretty(&updated.premortem).map_err(|_| ErrorCode::Io)?
            }
            DraftFieldTarget::OpenQuestionsJson => {
                serde_json::to_vec_pretty(&updated.open_questions).map_err(|_| ErrorCode::Io)?
            }
            DraftFieldTarget::DraftSource => updated.draft_source.into_bytes(),
        };

        Ok(new_bytes)
    }

    /// Lists entries under `/mnt/m3` (or a subdirectory) using `FileServer` operations.
    pub async fn list_mnt_entries(&self, raw_path: &str) -> Result<(String, Vec<M3FsListEntry>)> {
        let parts = normalize_mnt_m3_parts(raw_path)?;
        let display_path = format_mnt_m3_path(&parts);
        let fid = self.alloc_internal_fid();
        self.walk(Fid::ROOT, fid, &parts)
            .await
            .map_err(|code| anyhow::anyhow!("无法访问 `{display_path}`: {code}"))?;

        let read_res = async {
            let st = self
                .stat(fid)
                .await
                .map_err(|code| anyhow::anyhow!("无法读取 `{display_path}` 元数据: {code}"))?;
            anyhow::ensure!(
                st.qid.kind == FileKind::Dir,
                "`{display_path}` 是文件而非目录，请改用 `m3_fs_read`"
            );
            self.open(fid, OpenMode::Read)
                .await
                .map_err(|code| anyhow::anyhow!("无法打开目录 `{display_path}`: {code}"))?;
            let raw = self
                .read(fid, 0, 256 * 1024)
                .await
                .map_err(|code| anyhow::anyhow!("无法读取目录 `{display_path}`: {code}"))?;
            let listing = String::from_utf8_lossy(&raw);
            let mut entries = Vec::new();
            for name in listing.lines().map(str::trim).filter(|s| !s.is_empty()) {
                let mut child_parts = parts.clone();
                child_parts.push(name.to_owned());
                let child_path = format_mnt_m3_path(&child_parts);
                let child_fid = self.alloc_internal_fid();
                let child_stat = match self.walk(Fid::ROOT, child_fid, &child_parts).await {
                    Ok(_) => {
                        let res = self.stat(child_fid).await;
                        let _ = self.clunk(child_fid).await;
                        res.ok()
                    }
                    Err(_) => None,
                };
                let (kind, bytes) = match child_stat {
                    Some(cs) if cs.qid.kind == FileKind::Dir => ("dir".to_owned(), 0),
                    Some(cs) => ("file".to_owned(), cs.length),
                    None => ("file".to_owned(), 0),
                };
                entries.push(M3FsListEntry {
                    name: name.to_owned(),
                    path: child_path,
                    kind,
                    bytes,
                });
            }
            Ok::<_, anyhow::Error>(entries)
        }
        .await;

        let _ = self.clunk(fid).await;
        read_res.map(|entries| (display_path, entries))
    }

    /// Reads up to `max_bytes` (capped at [`M3_FS_MAX_READ_BYTES`]) from a file under `/mnt/m3`
    /// using `FileServer::walk`/`stat`/`open`/`read`/`clunk`.
    pub async fn read_mnt_file_bounded(
        &self,
        raw_path: &str,
        offset: u64,
        max_bytes: usize,
    ) -> Result<M3FsReadOutput> {
        let parts = normalize_mnt_m3_parts(raw_path)?;
        anyhow::ensure!(
            !parts.is_empty(),
            "`/mnt/m3` 是目录而非文件，请改用 `m3_fs_list`"
        );
        let display_path = format_mnt_m3_path(&parts);
        let cap = max_bytes.clamp(1, M3_FS_MAX_READ_BYTES);
        let fid = self.alloc_internal_fid();
        self.walk(Fid::ROOT, fid, &parts)
            .await
            .map_err(|code| anyhow::anyhow!("无法访问 `{display_path}`: {code}"))?;

        let read_res = async {
            let st = self
                .stat(fid)
                .await
                .map_err(|code| anyhow::anyhow!("无法读取 `{display_path}` 元数据: {code}"))?;
            anyhow::ensure!(
                st.qid.kind != FileKind::Dir,
                "`{display_path}` 是目录而非文件，请改用 `m3_fs_list`"
            );
            self.open(fid, OpenMode::Read)
                .await
                .map_err(|code| anyhow::anyhow!("无法只读打开 `{display_path}`: {code}"))?;
            let bytes = self
                .read(fid, offset, cap as u32)
                .await
                .map_err(|code| anyhow::anyhow!("无法读取 `{display_path}`: {code}"))?;
            let total_bytes = st.length;
            let bytes_read = bytes.len();
            let truncated = offset.saturating_add(bytes_read as u64) < total_bytes;
            let content = decode_utf8_bounded(&bytes);
            Ok::<_, anyhow::Error>(M3FsReadOutput {
                path: display_path.clone(),
                offset,
                bytes_read,
                total_bytes,
                truncated,
                content,
            })
        }
        .await;

        let _ = self.clunk(fid).await;
        read_res
    }
}

#[async_trait::async_trait]
impl FileServer for M3WorkbenchFs {
    async fn walk(&self, fid: Fid, newfid: Fid, names: &[String]) -> Result<Qid, ErrorCode> {
        let mut fids = self.fids.lock().await;
        if newfid == Fid::ROOT || fids.contains_key(&newfid) {
            return Err(ErrorCode::BadRequest);
        }

        let start_path = if fid == Fid::ROOT {
            String::new()
        } else {
            match &fids.get(&fid).ok_or(ErrorCode::NotFound)?.node {
                FidNode::Dir { rel_path, .. } => rel_path.clone(),
                FidNode::File { .. } => {
                    if !names.is_empty() {
                        return Err(ErrorCode::NotDirectory);
                    }
                    let existing = &fids.get(&fid).ok_or(ErrorCode::NotFound)?.node;
                    let FidNode::File {
                        rel_path,
                        bytes,
                        qid,
                        target,
                    } = existing
                    else {
                        return Err(ErrorCode::Io);
                    };
                    let rel_copy = rel_path.clone();
                    let bytes_copy = bytes.clone();
                    let qid_copy = *qid;
                    let target_copy = target.clone();
                    fids.insert(
                        newfid,
                        FidState {
                            node: FidNode::File {
                                rel_path: rel_copy,
                                bytes: bytes_copy,
                                qid: qid_copy,
                                target: target_copy,
                            },
                            mode: None,
                        },
                    );
                    return Ok(qid_copy);
                }
            }
        };

        let tree = self.tree.read().map_err(|_| ErrorCode::Io)?;
        let mut current = start_path;
        for name in names {
            if name.is_empty() || name == "." || name == ".." || name.contains('/') {
                return Err(ErrorCode::BadRequest);
            }
            let children = tree.dirs.get(&current).ok_or(ErrorCode::NotDirectory)?;
            if !children.contains(name) {
                return Err(ErrorCode::NotFound);
            }
            current = if current.is_empty() {
                name.clone()
            } else {
                format!("{current}/{name}")
            };
        }

        let node = if let Some(entries) = tree.dirs.get(&current) {
            let listing = entries
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
                .into_bytes();
            let qid = tree.qid_for(&current, FileKind::Dir);
            FidNode::Dir {
                rel_path: current,
                listing,
                qid,
            }
        } else if let Some(entry) = tree.files.get(&current) {
            let qid = tree.qid_for(&current, FileKind::File);
            FidNode::File {
                rel_path: current,
                bytes: entry.bytes.clone(),
                qid,
                target: entry.target.clone(),
            }
        } else {
            return Err(ErrorCode::NotFound);
        };

        let qid = match &node {
            FidNode::Dir { qid, .. } | FidNode::File { qid, .. } => *qid,
        };
        fids.insert(newfid, FidState { node, mode: None });
        Ok(qid)
    }

    async fn open(&self, fid: Fid, mode: OpenMode) -> Result<Qid, ErrorCode> {
        if fid == Fid::ROOT {
            if !matches!(mode, OpenMode::Read) {
                return Err(ErrorCode::NoAccess);
            }
            return Ok(Qid {
                kind: FileKind::Dir,
                version: 0,
                path: 0,
            });
        }
        let mut fids = self.fids.lock().await;
        let state = fids.get_mut(&fid).ok_or(ErrorCode::NotFound)?;
        if state.mode.is_some() {
            return Err(ErrorCode::BadRequest);
        }

        let is_writable = match &state.node {
            FidNode::Dir { .. } => false,
            FidNode::File { target, .. } => self.target_is_writable(target),
        };
        if !matches!(mode, OpenMode::Read) && !is_writable {
            return Err(ErrorCode::NoAccess);
        }

        state.mode = Some(mode);
        let qid = match &state.node {
            FidNode::Dir { qid, .. } | FidNode::File { qid, .. } => *qid,
        };
        Ok(qid)
    }

    async fn read(&self, fid: Fid, offset: Offset, count: u32) -> Result<Vec<u8>, ErrorCode> {
        let fids = self.fids.lock().await;
        let state = fids.get(&fid).ok_or(ErrorCode::NotFound)?;
        if !matches!(state.mode, Some(OpenMode::Read | OpenMode::ReadWrite)) {
            return Err(ErrorCode::NoAccess);
        }
        let data = match &state.node {
            FidNode::Dir { listing, .. } => listing,
            FidNode::File { bytes, .. } => bytes,
        };
        let start = (offset as usize).min(data.len());
        let end = data.len().min(start + count as usize);
        Ok(data[start..end].to_vec())
    }

    async fn write(&self, fid: Fid, offset: Offset, data: &[u8]) -> Result<u32, ErrorCode> {
        if fid == Fid::ROOT {
            return Err(ErrorCode::NoAccess);
        }
        let mut fids = self.fids.lock().await;
        let state = fids.get_mut(&fid).ok_or(ErrorCode::NotFound)?;
        let target = match &state.node {
            FidNode::Dir { .. } => return Err(ErrorCode::NoAccess),
            FidNode::File { target, .. } => target.clone(),
        };

        if !self.target_is_writable(&target) {
            return Err(ErrorCode::NoAccess);
        }
        if !matches!(state.mode, Some(OpenMode::Write | OpenMode::ReadWrite)) {
            return Err(ErrorCode::NoAccess);
        }
        if offset != 0 {
            return Err(ErrorCode::BadRequest);
        }

        let updated_bytes = match target {
            WriteTarget::ReadOnly => return Err(ErrorCode::NoAccess),
            WriteTarget::DossierDraft { ticker, field } => {
                self.execute_draft_write(&ticker, field, data)?
            }
            WriteTarget::LakeQuery => lake_query::execute_lake_query(&self.paths, data)?,
        };

        if let FidNode::File { bytes, qid, .. } = &mut state.node {
            *bytes = updated_bytes;
            qid.version = qid.version.saturating_add(1);
        }

        u32::try_from(data.len()).map_err(|_| ErrorCode::BadRequest)
    }

    async fn stat(&self, fid: Fid) -> Result<Stat, ErrorCode> {
        if fid == Fid::ROOT {
            return Ok(Stat {
                name: String::new(),
                qid: Qid {
                    kind: FileKind::Dir,
                    version: 0,
                    path: 0,
                },
                length: 0,
                executable: false,
                writable: false,
            });
        }
        let fids = self.fids.lock().await;
        let state = fids.get(&fid).ok_or(ErrorCode::NotFound)?;
        let (name, qid, length, writable) = match &state.node {
            FidNode::Dir { rel_path, qid, .. } => (rel_path.clone(), *qid, 0, false),
            FidNode::File {
                rel_path,
                bytes,
                qid,
                target,
            } => (
                rel_path.clone(),
                *qid,
                bytes.len() as u64,
                !matches!(target, WriteTarget::ReadOnly),
            ),
        };
        Ok(Stat {
            name,
            qid,
            length,
            executable: false,
            writable,
        })
    }

    async fn create(
        &self,
        _fid: Fid,
        _newfid: Fid,
        _name: &str,
        _kind: FileKind,
    ) -> Result<Qid, ErrorCode> {
        Err(ErrorCode::NoAccess)
    }

    async fn remove(&self, _fid: Fid) -> Result<(), ErrorCode> {
        Err(ErrorCode::NoAccess)
    }

    async fn clunk(&self, fid: Fid) -> Result<(), ErrorCode> {
        if fid == Fid::ROOT {
            return Ok(());
        }
        let mut fids = self.fids.lock().await;
        fids.remove(&fid).ok_or(ErrorCode::NotFound)?;
        Ok(())
    }
}

//! In-memory `/mnt/m3` tree snapshot builder, O(1) Qid version tracking, and lightweight
//! on-disk mtime/size fingerprinting for live auto-refresh.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use alan_ap::{FileKind, Qid};
use serde_json::{Value, json};

use super::{DossierDraftView, DraftFieldTarget, RECENT_EVENTS_MOUNT_CAP, WriteTarget, lake_query};
use crate::industry;
use crate::market::safe_symbol_filename;
use crate::model::{Dossier, HumanJudgment, Latticework};
use crate::store::{self, WorkspacePaths};

/// Lightweight filesystem fingerprint across every directory and file projected into `/mnt/m3`.
///
/// Comparing two fingerprints requires only shallow `fs::metadata` / `read_dir` stat calls
/// (no JSON parsing or DuckDB reads) and lets standalone Alan detect live edits made by `M3.app`
/// or `m3` CLI on the very next `walk()`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct WorkspaceFingerprint {
    entries: BTreeMap<PathBuf, (bool, u64, Option<SystemTime>)>,
}

impl WorkspaceFingerprint {
    pub(super) fn capture(paths: &WorkspacePaths) -> Self {
        let mut entries = BTreeMap::new();

        let record_path = |entries: &mut BTreeMap<PathBuf, (bool, u64, Option<SystemTime>)>,
                           path: &Path| {
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                entries.insert(
                    path.to_path_buf(),
                    (meta.is_dir(), meta.len(), meta.modified().ok()),
                );
            }
        };

        let record_dir_shallow =
            |entries: &mut BTreeMap<PathBuf, (bool, u64, Option<SystemTime>)>, dir: &Path| {
                record_path(entries, dir);
                if let Ok(read_dir) = std::fs::read_dir(dir) {
                    for entry in read_dir.flatten() {
                        let p = entry.path();
                        if p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with('.'))
                        {
                            continue;
                        }
                        record_path(entries, &p);
                    }
                }
            };

        // Top-level files projected directly into `/mnt/m3`.
        for file in [
            paths.watchlist_path(),
            paths.journal_path(),
            paths.workbench_dir.join("paper_ledger.json"),
            crate::budget::themes_path(paths),
            crate::budget::budget_path(paths),
            crate::today_review::today_reviews_path(paths),
            crate::today_review::today_coverage_path(paths),
            paths.lake_db_path(),
            paths.lake_dir().join("m3.duckdb.wal"),
        ] {
            record_path(&mut entries, &file);
        }

        // Shallow directories projected into `/mnt/m3`.
        let monitor_dir = paths.workbench_dir.join("operating_conditions");
        for dir in [
            paths.workbench_dir.clone(),
            paths.dossiers_dir(),
            paths.industries_dir(),
            paths.workbench_dir.join("memos"),
            paths.data_dir.join("computed"),
            crate::understanding::understanding_dir(paths),
            crate::valuation_plan::valuation_plans_dir(paths),
            crate::evidence_snapshot::evidence_snapshots_dir(paths),
            monitor_dir.clone(),
            monitor_dir.join("reports"),
            paths.workbench_dir.join("method_studies"),
            paths.workbench_dir.join("companion"),
            paths.workbench_dir.join("research_store"),
        ] {
            record_dir_shallow(&mut entries, &dir);
        }

        Self { entries }
    }
}

#[derive(Clone)]
pub(super) struct TreeEntry {
    pub(super) bytes: Vec<u8>,
    pub(super) target: WriteTarget,
}

#[derive(Clone)]
pub(super) struct TreeSnapshot {
    pub(super) files: BTreeMap<String, TreeEntry>,
    pub(super) dirs: BTreeMap<String, BTreeSet<String>>,
    pub(super) path_ids: HashMap<String, u64>,
    pub(super) versions: HashMap<u64, u32>,
    pub(super) fingerprint: WorkspaceFingerprint,
}

impl TreeSnapshot {
    pub(super) fn from_paths(paths: &WorkspacePaths) -> Self {
        let fingerprint = WorkspaceFingerprint::capture(paths);
        Self::from_paths_with_fingerprint(paths, fingerprint)
    }

    pub(super) fn from_paths_with_fingerprint(
        paths: &WorkspacePaths,
        fingerprint: WorkspaceFingerprint,
    ) -> Self {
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
        if let Ok(bytes) = std::fs::read(paths.workbench_dir.join("paper_ledger.json")) {
            insert_ro("paper_ledger.json".to_string(), bytes);
        }
        if let Ok(bytes) = std::fs::read(crate::budget::themes_path(paths)) {
            insert_ro("themes.json".to_string(), bytes);
        }
        if let Ok(bytes) = std::fs::read(crate::budget::budget_path(paths)) {
            insert_ro("budget.json".to_string(), bytes);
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
                    && !fname.starts_with('.')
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
                    && !fname.starts_with('.')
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
                    && !fname.starts_with('.')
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

        // Read-only memos/<TICKER>.md and memos/<TICKER>-feynman.md (preserving `## Human Notes`).
        let memos_dir = paths.workbench_dir.join("memos");
        if let Ok(entries) = std::fs::read_dir(&memos_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("md")
                    && let Some(fname) = p.file_name().and_then(|n| n.to_str())
                    && !fname.starts_with('.')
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

        // Read-only P0-P8 durable artifacts: understanding, valuation_plans, evidence_snapshots,
        // monitor, today, method_studies, and companion.
        let mut load_ro_json_dir = |disk_dir: &Path, vfs_prefix: &str| {
            if let Ok(entries) = std::fs::read_dir(disk_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("json")
                        && let Some(fname) = p.file_name().and_then(|n| n.to_str())
                        && !fname.starts_with('.')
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
        load_ro_json_dir(
            &paths.workbench_dir.join("method_studies"),
            "method_studies",
        );
        load_ro_json_dir(&paths.workbench_dir.join("companion"), "companion");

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

        const TOP_DIRS: [&str; 14] = [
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
            "method_studies",
            "companion",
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
            versions: HashMap::new(),
            fingerprint,
        }
    }

    /// Computes next Qid versions in O(1) per path when replacing `prev` with `self`.
    pub(super) fn advance_versions_from(&mut self, prev: &TreeSnapshot) {
        self.versions.reserve(self.path_ids.len());
        for (path, new_id) in &self.path_ids {
            let prev_ver = prev
                .path_ids
                .get(path)
                .and_then(|old_id| prev.versions.get(old_id).copied())
                .unwrap_or(0);
            self.versions.insert(*new_id, prev_ver.wrapping_add(1));
        }
    }

    pub(super) fn qid_for(&self, rel: &str, kind: FileKind) -> Qid {
        let path_id = *self.path_ids.get(rel).unwrap_or(&0);
        Qid {
            kind,
            version: self.versions.get(&path_id).copied().unwrap_or(0),
            path: path_id,
        }
    }
}

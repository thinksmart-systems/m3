//! Reactive Desktop Discovery Primary-Source Excerpt & Durable Deferral store (`apps/m3-nsh`).
//!
//! Kept completely separate from `m2_store.rs` so B1 has zero overlap with A5/A6/A7:
//! - Opens primary-source SEC filing excerpts (`ExcerptLookup::Available` or explicit `Missing`)
//!   off-thread via `m3_core::discovery_excerpts::load_primary_source_excerpt`.
//! - Persists open research questions and durable deferrals (`status = Deferred`, never
//!   `Rejected`/`TooHard`) to protected `workbench/discovery_notes.json` in `Workspace` mode.
//! - Keeps `Demo` mode strictly isolated in memory (`demo_notes`), never touching real workspace
//!   files or `watchlist.json`.

use crate::stores::async_bridge::run_blocking_result;
use m3_core::discovery_excerpts::{
    self, DeferralRecord, DiscoveryMode, DiscoveryNotesStore, DiscoveryOpenQuestion, ExcerptLookup,
};
use m3_core::store::WorkspacePaths;
use nsh_core::prelude::*;

/// Copyable reactive handle owning Discovery excerpt drawer, open-question draft, and durable
/// deferral state inside [`crate::stores::AppStore`].
#[derive(Clone, Copy)]
pub struct DiscoveryStore {
    // ── Primary-Source Excerpt Panel ─────────────────────────────────────────
    pub selected_ticker: Signal<Option<String>>,
    pub selected_demo_mode: Signal<bool>,
    pub excerpt_loading: Signal<bool>,
    pub excerpt_result: Signal<Option<ExcerptLookup>>,
    pub excerpt_error: Signal<Option<String>>,
    excerpt_gen: Signal<u64>,

    // ── Open Research Question Form ──────────────────────────────────────────
    pub question_draft: Signal<String>,
    pub question_saving: Signal<bool>,

    // ── Durable Deferral ("稍后研究 / Defer") Form ───────────────────────────
    pub defer_target_ticker: Signal<Option<String>>,
    pub defer_target_demo_mode: Signal<bool>,
    pub defer_reason_draft: Signal<String>,
    pub defer_saving: Signal<bool>,

    // ── Persisted Workspace Notes vs Isolated In-Memory Demo Notes ───────────
    pub workspace_notes: Signal<DiscoveryNotesStore>,
    pub workspace_notes_loaded: Signal<bool>,
    pub demo_notes: Signal<DiscoveryNotesStore>,
    pub action_error: Signal<Option<String>>,
    pub action_notice: Signal<Option<String>>,
    notes_gen: Signal<u64>,
    workspace_epoch: Signal<u64>,
}

impl Default for DiscoveryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl DiscoveryStore {
    pub fn new() -> Self {
        Self {
            selected_ticker: signal(None),
            selected_demo_mode: signal(false),
            excerpt_loading: signal(false),
            excerpt_result: signal_with(None, SignalEquals::Never),
            excerpt_error: signal(None),
            excerpt_gen: signal(0),

            question_draft: signal(String::new()),
            question_saving: signal(false),

            defer_target_ticker: signal(None),
            defer_target_demo_mode: signal(false),
            defer_reason_draft: signal(String::new()),
            defer_saving: signal(false),

            workspace_notes: signal_with(DiscoveryNotesStore::default(), SignalEquals::Never),
            workspace_notes_loaded: signal(false),
            demo_notes: signal_with(DiscoveryNotesStore::default(), SignalEquals::Never),
            action_error: signal(None),
            action_notice: signal(None),
            notes_gen: signal(0),
            workspace_epoch: signal(0),
        }
    }

    /// Resets workspace-scoped excerpt/notes state on workspace switch.
    pub fn reset_for_workspace(self) {
        self.workspace_epoch
            .set(self.workspace_epoch.get_untracked().wrapping_add(1));
        self.selected_ticker.set(None);
        self.selected_demo_mode.set(false);
        self.excerpt_loading.set(false);
        self.excerpt_result.set(None);
        self.excerpt_error.set(None);
        self.question_draft.set(String::new());
        self.question_saving.set(false);
        self.defer_target_ticker.set(None);
        self.defer_target_demo_mode.set(false);
        self.defer_reason_draft.set(String::new());
        self.defer_saving.set(false);
        self.workspace_notes.set(DiscoveryNotesStore::default());
        self.workspace_notes_loaded.set(false);
        self.action_error.set(None);
        self.action_notice.set(None);
    }

    /// Loads durable `workbench/discovery_notes.json` off-thread for the active workspace.
    pub fn load_workspace_notes(self, paths: WorkspacePaths) {
        let epoch = self.workspace_epoch.get_untracked();
        let next_gen = self.notes_gen.get_untracked().wrapping_add(1);
        self.notes_gen.set(next_gen);

        run_blocking_result(
            move || {
                discovery_excerpts::load_discovery_notes(&paths, DiscoveryMode::Workspace)
                    .map_err(|e| format!("{e:#}"))
            },
            move |res| {
                if self.workspace_epoch.get_untracked() != epoch
                    || self.notes_gen.get_untracked() != next_gen
                {
                    return;
                }
                match res {
                    Ok(store) => {
                        self.workspace_notes.set(store);
                        self.workspace_notes_loaded.set(true);
                        self.action_error.set(None);
                    }
                    Err(err) => {
                        self.action_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Opens the primary-source excerpt panel for a discovery candidate and loads the excerpt off-thread.
    pub fn open_excerpt(
        self,
        paths: WorkspacePaths,
        ticker: String,
        cik: Option<String>,
        latest_filing_end: Option<String>,
        demo_mode: bool,
    ) {
        let epoch = self.workspace_epoch.get_untracked();
        let next_gen = self.excerpt_gen.get_untracked().wrapping_add(1);
        let prev_ticker = self.selected_ticker.get_untracked();
        let prev_demo = self.selected_demo_mode.get_untracked();
        if prev_ticker.as_deref() != Some(ticker.as_str()) || prev_demo != demo_mode {
            self.question_draft.set(String::new());
        }
        self.excerpt_gen.set(next_gen);
        self.selected_ticker.set(Some(ticker.clone()));
        self.selected_demo_mode.set(demo_mode);
        self.excerpt_loading.set(true);
        self.excerpt_result.set(None);
        self.excerpt_error.set(None);
        self.action_error.set(None);
        self.action_notice.set(None);

        let mode = if demo_mode {
            DiscoveryMode::Demo
        } else {
            DiscoveryMode::Workspace
        };

        run_blocking_result(
            move || {
                discovery_excerpts::load_primary_source_excerpt(
                    &paths,
                    &ticker,
                    cik.as_deref(),
                    latest_filing_end.as_deref(),
                    mode,
                )
                .map_err(|e| format!("{e:#}"))
            },
            move |res| {
                if self.workspace_epoch.get_untracked() != epoch
                    || self.excerpt_gen.get_untracked() != next_gen
                {
                    return;
                }
                self.excerpt_loading.set(false);
                match res {
                    Ok(lookup) => {
                        self.excerpt_result.set(Some(lookup));
                        self.excerpt_error.set(None);
                    }
                    Err(err) => {
                        self.excerpt_result.set(None);
                        self.excerpt_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Closes the primary-source excerpt panel without mutating saved notes.
    pub fn close_excerpt(self) {
        self.selected_ticker.set(None);
        self.excerpt_loading.set(false);
        self.excerpt_result.set(None);
        self.excerpt_error.set(None);
        self.question_draft.set(String::new());
    }

    /// Opens the inline deferral reason editor for `ticker` scoped to `demo_mode`.
    pub fn begin_defer(self, ticker: String, existing_reason: Option<String>, demo_mode: bool) {
        self.defer_target_ticker.set(Some(ticker));
        self.defer_target_demo_mode.set(demo_mode);
        self.defer_reason_draft
            .set(existing_reason.unwrap_or_default());
        self.action_error.set(None);
        self.action_notice.set(None);
    }

    /// Cancels the inline deferral reason editor.
    pub fn cancel_defer(self) {
        self.defer_target_ticker.set(None);
        self.defer_target_demo_mode.set(false);
        self.defer_reason_draft.set(String::new());
    }

    /// Saves a concrete open research question for `ticker`.
    /// Persists to `workbench/discovery_notes.json` in `Workspace` mode; stays strictly in memory
    /// in `Demo` mode without touching disk.
    pub fn save_open_question(
        self,
        paths: WorkspacePaths,
        ticker: String,
        question: String,
        source_section: Option<String>,
        filing_period: Option<String>,
        demo_mode: bool,
    ) {
        let trimmed = question.trim().to_owned();
        if trimmed.is_empty() {
            self.action_error
                .set(Some("Open question cannot be empty".to_owned()));
            return;
        }
        let epoch = self.workspace_epoch.get_untracked();
        let expected_ticker = ticker.clone();
        let expected_draft = question;
        let mutation_gen = if demo_mode {
            None
        } else {
            let g = self.notes_gen.get_untracked().wrapping_add(1);
            self.notes_gen.set(g);
            Some(g)
        };
        self.question_saving.set(true);
        self.action_error.set(None);
        self.action_notice.set(None);
        let mode = if demo_mode {
            DiscoveryMode::Demo
        } else {
            DiscoveryMode::Workspace
        };

        run_blocking_result(
            move || {
                let saved = discovery_excerpts::save_discovery_open_question(
                    &paths,
                    &ticker,
                    &trimmed,
                    source_section,
                    filing_period,
                    mode,
                )
                .map_err(|e| format!("{e:#}"))?;
                let persisted = if mode == DiscoveryMode::Workspace {
                    Some(
                        discovery_excerpts::load_discovery_notes(&paths, mode)
                            .map_err(|e| format!("{e:#}"))?,
                    )
                } else {
                    None
                };
                Ok::<(DiscoveryOpenQuestion, Option<DiscoveryNotesStore>), String>((
                    saved, persisted,
                ))
            },
            move |res| {
                if self.workspace_epoch.get_untracked() != epoch {
                    return;
                }
                self.question_saving.set(false);
                match res {
                    Ok((saved, persisted)) => {
                        if self.selected_ticker.get_untracked().as_deref()
                            == Some(expected_ticker.as_str())
                            && self.selected_demo_mode.get_untracked() == demo_mode
                            && self.question_draft.get_untracked() == expected_draft
                        {
                            self.question_draft.set(String::new());
                        }
                        if demo_mode {
                            let mut updated = self.demo_notes.get_untracked();
                            let list = updated
                                .open_questions
                                .entry(saved.ticker.clone())
                                .or_default();
                            if !list.iter().any(|q| q.question == saved.question) {
                                list.push(saved.clone());
                            }
                            self.demo_notes.set(updated);
                        } else if mutation_gen == Some(self.notes_gen.get_untracked())
                            && let Some(fresh) = persisted
                        {
                            self.workspace_notes.set(fresh);
                            self.workspace_notes_loaded.set(true);
                        }
                        self.action_notice
                            .set(Some(format!("Saved open question for {}", saved.ticker)));
                    }
                    Err(err) => {
                        self.action_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Durably defers a discovery candidate with an optional reason (`status = Deferred`).
    /// Persists to `workbench/discovery_notes.json` in `Workspace` mode; stays in memory in `Demo`.
    pub fn submit_deferral(
        self,
        paths: WorkspacePaths,
        ticker: String,
        reason: String,
        demo_mode: bool,
    ) {
        let epoch = self.workspace_epoch.get_untracked();
        let expected_ticker = ticker.clone();
        let expected_reason = reason.clone();
        let mutation_gen = if demo_mode {
            None
        } else {
            let g = self.notes_gen.get_untracked().wrapping_add(1);
            self.notes_gen.set(g);
            Some(g)
        };
        self.defer_saving.set(true);
        self.action_error.set(None);
        self.action_notice.set(None);
        let mode = if demo_mode {
            DiscoveryMode::Demo
        } else {
            DiscoveryMode::Workspace
        };

        run_blocking_result(
            move || {
                let rec =
                    discovery_excerpts::defer_discovery_candidate(&paths, &ticker, &reason, mode)
                        .map_err(|e| format!("{e:#}"))?;
                let persisted = if mode == DiscoveryMode::Workspace {
                    Some(
                        discovery_excerpts::load_discovery_notes(&paths, mode)
                            .map_err(|e| format!("{e:#}"))?,
                    )
                } else {
                    None
                };
                Ok::<(DeferralRecord, Option<DiscoveryNotesStore>), String>((rec, persisted))
            },
            move |res| {
                if self.workspace_epoch.get_untracked() != epoch {
                    return;
                }
                self.defer_saving.set(false);
                match res {
                    Ok((rec, persisted)) => {
                        if self.defer_target_ticker.get_untracked().as_deref()
                            == Some(expected_ticker.as_str())
                            && self.defer_reason_draft.get_untracked() == expected_reason
                        {
                            self.defer_target_ticker.set(None);
                            self.defer_reason_draft.set(String::new());
                        }
                        if demo_mode {
                            let mut updated = self.demo_notes.get_untracked();
                            updated.deferrals.insert(rec.ticker.clone(), rec.clone());
                            self.demo_notes.set(updated);
                        } else if mutation_gen == Some(self.notes_gen.get_untracked())
                            && let Some(fresh) = persisted
                        {
                            self.workspace_notes.set(fresh);
                            self.workspace_notes_loaded.set(true);
                        }
                        self.action_notice
                            .set(Some(format!("Deferred {} (not rejected)", rec.ticker)));
                    }
                    Err(err) => {
                        self.action_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Clears a deferral so the candidate returns to normal discovery view.
    pub fn clear_deferral(self, paths: WorkspacePaths, ticker: String, demo_mode: bool) {
        let epoch = self.workspace_epoch.get_untracked();
        let mutation_gen = if demo_mode {
            None
        } else {
            let g = self.notes_gen.get_untracked().wrapping_add(1);
            self.notes_gen.set(g);
            Some(g)
        };
        let mode = if demo_mode {
            DiscoveryMode::Demo
        } else {
            DiscoveryMode::Workspace
        };
        let ticker_for_cb = ticker.clone();

        run_blocking_result(
            move || {
                let _ = discovery_excerpts::clear_discovery_deferral(&paths, &ticker, mode)
                    .map_err(|e| format!("{e:#}"))?;
                let persisted = if mode == DiscoveryMode::Workspace {
                    Some(
                        discovery_excerpts::load_discovery_notes(&paths, mode)
                            .map_err(|e| format!("{e:#}"))?,
                    )
                } else {
                    None
                };
                Ok::<Option<DiscoveryNotesStore>, String>(persisted)
            },
            move |res| {
                if self.workspace_epoch.get_untracked() != epoch {
                    return;
                }
                match res {
                    Ok(persisted) => {
                        if demo_mode {
                            let mut updated = self.demo_notes.get_untracked();
                            updated.deferrals.remove(&ticker_for_cb);
                            self.demo_notes.set(updated);
                        } else if mutation_gen == Some(self.notes_gen.get_untracked())
                            && let Some(fresh) = persisted
                        {
                            self.workspace_notes.set(fresh);
                            self.workspace_notes_loaded.set(true);
                        }
                    }
                    Err(err) => {
                        self.action_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Returns the active deferral record for `ticker` in the current mode (`Workspace` vs `Demo`).
    pub fn deferral_for(self, ticker: &str, demo_mode: bool) -> Option<DeferralRecord> {
        let sig = if demo_mode {
            self.demo_notes
        } else {
            self.workspace_notes
        };
        sig.with(|s| s.deferrals.get(ticker).cloned())
    }

    /// Returns saved open research questions for `ticker` in the current mode (`Workspace` vs `Demo`).
    pub fn open_questions_for(self, ticker: &str, demo_mode: bool) -> Vec<DiscoveryOpenQuestion> {
        let sig = if demo_mode {
            self.demo_notes
        } else {
            self.workspace_notes
        };
        sig.with(|s| s.open_questions.get(ticker).cloned().unwrap_or_default())
    }
}

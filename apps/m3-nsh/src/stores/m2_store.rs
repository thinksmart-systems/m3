//! Reactive M2 (P1 Discovery + P2 Owner Understanding + P3 Valuation Plans) store slice.
//!
//! All disk/DuckDB reads run strictly off-thread via [`run_blocking_result`] and are guarded
//! by monotonic generation counters + canonical ticker matching so rapid company switching
//! never suffers cross-company state bleed.

use crate::stores::async_bridge::{can_open_duckdb_read_only, run_blocking_result};
use m3_core::discovery::{self, DiscoveryFeed, DiscoveryOptions};
use m3_core::store::WorkspacePaths;
use m3_core::today_review::{
    self, ReviewResolution, TodayEvidenceComparison, TodayReviewItem, TodayReviewQueue,
};
use m3_core::understanding::{self, CompanyUnderstandingRecord};
use m3_core::valuation_plan::{self, CompanyValuationHistory};
use nsh_core::prelude::*;

/// Copyable reactive handle owning M2 P1–P3 state inside [`crate::stores::AppStore`].
#[derive(Clone, Copy)]
pub struct M2Store {
    // ── P1: First-Run Discovery (strictly read-only) ─────────────────────────
    pub discovery_feed: Signal<Option<DiscoveryFeed>>,
    pub discovery_loading: Signal<bool>,
    pub discovery_error: Signal<Option<String>>,
    pub discovery_demo_mode: Signal<bool>,
    pub discovery_query: Signal<String>,
    pub discovery_excluded: Signal<Vec<String>>,
    discovery_gen: Signal<u64>,

    // ── P2: Versioned Owner Understanding (ticker-bound) ─────────────────────
    pub understanding_ticker: Signal<Option<String>>,
    pub understanding_record: Signal<Option<CompanyUnderstandingRecord>>,
    pub understanding_loading: Signal<bool>,
    pub understanding_error: Signal<Option<String>>,
    understanding_gen: Signal<u64>,

    // ── P3: Deterministic Valuation Scenarios & Waiting Plan (ticker-bound) ──
    pub valuation_ticker: Signal<Option<String>>,
    pub valuation_history: Signal<Option<CompanyValuationHistory>>,
    pub valuation_loading: Signal<bool>,
    pub valuation_error: Signal<Option<String>>,
    valuation_gen: Signal<u64>,

    // ── P4: "Today" Daily Review Queue (workspace-scoped) ────────────────────
    pub today_review: Signal<Option<TodayReviewQueue>>,
    pub today_review_loading: Signal<bool>,
    pub today_review_error: Signal<Option<String>>,
    today_review_gen: Signal<u64>,
    workspace_epoch: Signal<u64>,

    // ── P4 A4: Side-by-Side Evidence Comparison Drawer ───────────────────────
    pub today_compare_item_key: Signal<Option<String>>,
    pub today_compare_focused_key: Signal<Option<String>>,
    pub today_compare_data: Signal<Option<TodayEvidenceComparison>>,
    pub today_compare_loading: Signal<bool>,
    pub today_compare_error: Signal<Option<String>>,
    today_compare_gen: Signal<u64>,
}

impl Default for M2Store {
    fn default() -> Self {
        Self::new()
    }
}

impl M2Store {
    pub fn new() -> Self {
        Self {
            discovery_feed: signal_with(None, SignalEquals::Never),
            discovery_loading: signal(false),
            discovery_error: signal(None),
            discovery_demo_mode: signal(false),
            discovery_query: signal(String::new()),
            discovery_excluded: signal_with(Vec::new(), SignalEquals::Never),
            discovery_gen: signal(0),

            understanding_ticker: signal(None),
            understanding_record: signal_with(None, SignalEquals::Never),
            understanding_loading: signal(false),
            understanding_error: signal(None),
            understanding_gen: signal(0),

            valuation_ticker: signal(None),
            valuation_history: signal_with(None, SignalEquals::Never),
            valuation_loading: signal(false),
            valuation_error: signal(None),
            valuation_gen: signal(0),

            today_review: signal_with(None, SignalEquals::Never),
            today_review_loading: signal(false),
            today_review_error: signal(None),
            today_review_gen: signal(0),
            workspace_epoch: signal(0),

            today_compare_item_key: signal(None),
            today_compare_focused_key: signal(None),
            today_compare_data: signal_with(None, SignalEquals::Never),
            today_compare_loading: signal(false),
            today_compare_error: signal(None),
            today_compare_gen: signal(0),
        }
    }

    /// Runs initial read-only P1 discovery, P4 Today review queue, and, if a company is already
    /// selected at startup, loads its P2 understanding and P3 valuation plan off-thread.
    pub fn hydrate_startup(self, paths: WorkspacePaths, initial_ticker: String) {
        self.refresh_discovery(paths.clone(), false, None);
        self.refresh_today_review(paths.clone());
        if !initial_ticker.trim().is_empty() {
            self.load_company_m2_state(paths, &initial_ticker);
        }
    }

    /// Resets workspace-scoped P1 discovery, P4 Today review, and P2/P3 company state when
    /// switching workspaces, invalidating any in-flight reads from the previous workspace.
    pub fn reset_for_workspace(self, paths: WorkspacePaths, initial_ticker: String) {
        self.discovery_gen
            .set(self.discovery_gen.get_untracked().wrapping_add(1));
        self.discovery_feed.set(None);
        self.discovery_error.set(None);
        self.discovery_loading.set(false);
        self.discovery_excluded.set(Vec::new());

        self.today_review_gen
            .set(self.today_review_gen.get_untracked().wrapping_add(1));
        self.workspace_epoch
            .set(self.workspace_epoch.get_untracked().wrapping_add(1));
        self.today_review.set(None);
        self.today_review_error.set(None);
        self.today_review_loading.set(false);

        self.today_compare_gen
            .set(self.today_compare_gen.get_untracked().wrapping_add(1));
        self.today_compare_item_key.set(None);
        self.today_compare_focused_key.set(None);
        self.today_compare_data.set(None);
        self.today_compare_loading.set(false);
        self.today_compare_error.set(None);

        self.clear_company_m2_state();
        self.hydrate_startup(paths, initial_ticker);
    }

    /// Coordinates P1 discovery reads with exclusive DuckDB writers (`universe_syncing` /
    /// `inbox_catching_up`): defers DuckDB opens while a writer holds the database so neither
    /// the reader nor the writer fails with a lock conflict.
    pub fn refresh_discovery_guarded(
        self,
        paths: WorkspacePaths,
        universe_syncing: bool,
        inbox_catching_up: bool,
        offline_reason: Option<String>,
    ) {
        if !self.discovery_demo_mode.get_untracked()
            && !can_open_duckdb_read_only(universe_syncing, inbox_catching_up)
        {
            self.discovery_loading.set(false);
            return;
        }
        self.refresh_discovery(paths.clone(), universe_syncing, offline_reason);
        self.refresh_today_review_guarded(paths, universe_syncing, inbox_catching_up);
    }

    /// Loads the read-only P1 discovery feed off-thread without creating or mutating any
    /// personal workspace files (`watchlist.json`, `dossiers/`, `journal.json`, `m3.duckdb`).
    pub fn refresh_discovery(
        self,
        paths: WorkspacePaths,
        is_scanning: bool,
        offline_reason: Option<String>,
    ) {
        let next_gen = self.discovery_gen.get_untracked().wrapping_add(1);
        self.discovery_gen.set(next_gen);
        self.discovery_loading.set(true);
        self.discovery_error.set(None);

        let demo = self.discovery_demo_mode.get_untracked();
        let query = self.discovery_query.get_untracked();
        let excluded = self.discovery_excluded.get_untracked();
        let opts = DiscoveryOptions {
            limit: 5,
            query: (!query.trim().is_empty()).then_some(query),
            is_scanning,
            offline_reason,
            demo,
            exclude_tickers: excluded,
        };

        run_blocking_result(
            move || {
                discovery::build_discovery_feed(&paths, None, &opts)
                    .map_err(|err| format!("{err:#}"))
            },
            move |res| {
                if self.discovery_gen.get_untracked() != next_gen {
                    return;
                }
                self.discovery_loading.set(false);
                match res {
                    Ok(feed) => {
                        self.discovery_feed.set(Some(feed));
                        self.discovery_error.set(None);
                    }
                    Err(err) => {
                        self.discovery_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Toggles isolated read-only demo discovery mode and refreshes immediately.
    pub fn set_discovery_demo(self, paths: WorkspacePaths, demo: bool) {
        self.discovery_demo_mode.set(demo);
        self.refresh_discovery(paths, false, None);
    }

    /// Hides a discovery candidate in-memory (strictly read-only; never mutates `watchlist.json`).
    pub fn exclude_discovery_ticker(self, paths: WorkspacePaths, ticker: &str) {
        self.exclude_discovery_ticker_guarded(paths, ticker, false, false);
    }

    /// Guarded variant of [`Self::exclude_discovery_ticker`] that coordinates with active DuckDB writers.
    pub fn exclude_discovery_ticker_guarded(
        self,
        paths: WorkspacePaths,
        ticker: &str,
        universe_syncing: bool,
        inbox_catching_up: bool,
    ) {
        let upper = ticker.trim().to_ascii_uppercase();
        if upper.is_empty() {
            return;
        }
        self.discovery_excluded.update(|list| {
            if !list.iter().any(|t| t.eq_ignore_ascii_case(&upper)) {
                list.push(upper);
            }
        });
        self.refresh_discovery_guarded(paths, universe_syncing, inbox_catching_up, None);
    }

    /// Loads P2 owner understanding and P3 valuation history for `ticker` off-thread.
    ///
    /// Immediately clears any previously loaded company's records so switching between two
    /// companies can never display stale data from the previous company.
    pub fn load_company_m2_state(self, paths: WorkspacePaths, ticker: &str) {
        let upper = ticker.trim().to_ascii_uppercase();
        if upper.is_empty() {
            self.clear_company_m2_state();
            return;
        }

        // P2 Understanding load (generation-guarded + ticker-bound)
        let u_gen = self.understanding_gen.get_untracked().wrapping_add(1);
        self.understanding_gen.set(u_gen);
        self.understanding_ticker.set(Some(upper.clone()));
        self.understanding_record.set(None);
        self.understanding_loading.set(true);
        self.understanding_error.set(None);

        let u_paths = paths.clone();
        let u_ticker = upper.clone();
        let u_ticker_check = upper.clone();
        run_blocking_result(
            move || {
                understanding::load_understanding(&u_paths, &u_ticker)
                    .map_err(|err| format!("{err:#}"))
            },
            move |res| {
                if self.understanding_gen.get_untracked() != u_gen
                    || self.understanding_ticker.get_untracked().as_deref()
                        != Some(u_ticker_check.as_str())
                {
                    return;
                }
                self.understanding_loading.set(false);
                match res {
                    Ok(rec) => {
                        self.understanding_record.set(rec);
                        self.understanding_error.set(None);
                    }
                    Err(err) => {
                        self.understanding_error.set(Some(err));
                    }
                }
            },
        );

        // P3 Valuation Plan load (generation-guarded + ticker-bound)
        let v_gen = self.valuation_gen.get_untracked().wrapping_add(1);
        self.valuation_gen.set(v_gen);
        self.valuation_ticker.set(Some(upper.clone()));
        self.valuation_history.set(None);
        self.valuation_loading.set(true);
        self.valuation_error.set(None);

        let v_ticker = upper.clone();
        let v_ticker_check = upper;
        run_blocking_result(
            move || {
                valuation_plan::load_valuation_history(&paths, &v_ticker)
                    .map_err(|err| format!("{err:#}"))
            },
            move |res| {
                if self.valuation_gen.get_untracked() != v_gen
                    || self.valuation_ticker.get_untracked().as_deref()
                        != Some(v_ticker_check.as_str())
                {
                    return;
                }
                self.valuation_loading.set(false);
                match res {
                    Ok(hist) => {
                        self.valuation_history.set(hist);
                        self.valuation_error.set(None);
                    }
                    Err(err) => {
                        self.valuation_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Clears company-scoped P2/P3 state and invalidates in-flight loads.
    pub fn clear_company_m2_state(self) {
        self.understanding_gen
            .set(self.understanding_gen.get_untracked().wrapping_add(1));
        self.understanding_ticker.set(None);
        self.understanding_record.set(None);
        self.understanding_loading.set(false);
        self.understanding_error.set(None);

        self.valuation_gen
            .set(self.valuation_gen.get_untracked().wrapping_add(1));
        self.valuation_ticker.set(None);
        self.valuation_history.set(None);
        self.valuation_loading.set(false);
        self.valuation_error.set(None);
    }

    /// Coordinates P4 Today review reads with exclusive DuckDB writers (`universe_syncing` /
    /// `inbox_catching_up`) so read-only DuckDB opens never collide with an active writer.
    pub fn refresh_today_review_guarded(
        self,
        paths: WorkspacePaths,
        universe_syncing: bool,
        inbox_catching_up: bool,
    ) {
        if !can_open_duckdb_read_only(universe_syncing, inbox_catching_up) {
            self.today_review_loading.set(false);
            return;
        }
        self.refresh_today_review(paths);
    }

    /// Loads the P4 Today daily review queue off-thread with generation guarding.
    pub fn refresh_today_review(self, paths: WorkspacePaths) {
        let next_gen = self.today_review_gen.get_untracked().wrapping_add(1);
        self.today_review_gen.set(next_gen);
        self.today_review_loading.set(true);
        self.today_review_error.set(None);

        run_blocking_result(
            move || {
                today_review::build_today_review_from_workspace(&paths, 0)
                    .map_err(|err| format!("{err:#}"))
            },
            move |res| {
                if self.today_review_gen.get_untracked() != next_gen {
                    return;
                }
                self.today_review_loading.set(false);
                match res {
                    Ok(queue) => {
                        self.today_review.set(Some(queue));
                        self.today_review_error.set(None);
                    }
                    Err(err) => {
                        self.today_review_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Persists an owner resolution (`Maintain`, `Revise`, `Reject`, `WaitNextFiling`) for a P4
    /// Today review item off-thread and refreshes the queue on success.
    ///
    /// Guarded by `workspace_epoch` (not `today_review_gen`) so overlapping resolutions or
    /// refreshes within the same workspace never drop a write completion or error. Reads live
    /// `universe_syncing` / `inbox_catching_up` signals inside the completion callback.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_today_item(
        self,
        paths: WorkspacePaths,
        item_key: String,
        ticker: String,
        resolution: ReviewResolution,
        note: String,
        universe_syncing: Signal<bool>,
        inbox_catching_up: Signal<bool>,
    ) {
        let expected_epoch = self.workspace_epoch.get_untracked();
        let refresh_paths = paths.clone();
        run_blocking_result(
            move || {
                today_review::resolve_today_review_item(
                    &paths, &item_key, &ticker, resolution, &note,
                )
                .map_err(|err| format!("{err:#}"))
            },
            move |res| {
                if self.workspace_epoch.get_untracked() != expected_epoch {
                    return;
                }
                match res {
                    Ok(_) => {
                        self.today_review_error.set(None);
                        self.refresh_today_review_guarded(
                            refresh_paths,
                            universe_syncing.get_untracked(),
                            inbox_catching_up.get_untracked(),
                        );
                    }
                    Err(err) => {
                        self.today_review_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Opens the A4 side-by-side evidence comparison drawer for `item`, loading its exact bound
    /// historical judgment, historical valuation plan, and evidence snapshot metadata off-thread.
    ///
    /// Preserves focus on `item.item_key` and never resolves or dismisses the review item.
    pub fn open_today_comparison(self, paths: WorkspacePaths, item: TodayReviewItem) {
        let next_gen = self.today_compare_gen.get_untracked().wrapping_add(1);
        let expected_epoch = self.workspace_epoch.get_untracked();
        let expected_key = item.item_key.clone();
        self.today_compare_gen.set(next_gen);
        self.today_compare_focused_key
            .set(Some(expected_key.clone()));
        self.today_compare_item_key.set(Some(expected_key.clone()));
        self.today_compare_data.set(None);
        self.today_compare_loading.set(true);
        self.today_compare_error.set(None);

        run_blocking_result(
            move || {
                today_review::load_today_evidence_comparison(&paths, &item)
                    .map_err(|err| format!("{err:#}"))
            },
            move |res| {
                if self.today_compare_gen.get_untracked() != next_gen
                    || self.workspace_epoch.get_untracked() != expected_epoch
                    || self.today_compare_item_key.get_untracked().as_deref()
                        != Some(expected_key.as_str())
                {
                    return;
                }
                self.today_compare_loading.set(false);
                match res {
                    Ok(comparison) => {
                        self.today_compare_data.set(Some(comparison));
                        self.today_compare_error.set(None);
                    }
                    Err(err) => {
                        self.today_compare_error.set(Some(err));
                    }
                }
            },
        );
    }

    /// Closes the A4 evidence comparison drawer while keeping focus on the same review item
    /// (`today_compare_focused_key`) and NEVER auto-resolving or dismissing it.
    pub fn close_today_comparison(self) {
        self.today_compare_gen
            .set(self.today_compare_gen.get_untracked().wrapping_add(1));
        self.today_compare_item_key.set(None);
        self.today_compare_data.set(None);
        self.today_compare_loading.set(false);
        self.today_compare_error.set(None);
    }

    /// Dispatches a resolution action from inside the A4 evidence comparison drawer only after
    /// verifying that the drawer is still open for the exact same `item_key`, `ticker`,
    /// `judgment_version`, and `plan_version` present in the live `today_review` queue.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_from_today_comparison(
        self,
        paths: WorkspacePaths,
        comparison: TodayEvidenceComparison,
        resolution: ReviewResolution,
        note: String,
        universe_syncing: Signal<bool>,
        inbox_catching_up: Signal<bool>,
    ) -> Result<(), String> {
        let open_key = self.today_compare_item_key.get_untracked();
        if open_key.as_deref() != Some(comparison.item_key.as_str()) {
            let msg = format!(
                "stale comparison window: active drawer `{}` does not match `{}`",
                open_key.as_deref().unwrap_or("<closed>"),
                comparison.item_key
            );
            self.today_compare_error.set(Some(msg.clone()));
            return Err(msg);
        }

        let Some(queue) = self.today_review.get_untracked() else {
            let msg = "cannot resolve from comparison: Today review queue is not loaded".to_owned();
            self.today_compare_error.set(Some(msg.clone()));
            return Err(msg);
        };
        let Some(active_item) = queue
            .pending_items
            .iter()
            .find(|item| item.item_key == comparison.item_key)
        else {
            let msg = format!(
                "stale comparison window: review item `{}` is no longer pending",
                comparison.item_key
            );
            self.today_compare_error.set(Some(msg.clone()));
            return Err(msg);
        };

        if let Err(err) = today_review::verify_comparison_action_guard(&comparison, active_item) {
            let msg = format!("{err:#}");
            self.today_compare_error.set(Some(msg.clone()));
            return Err(msg);
        }

        self.close_today_comparison();
        self.resolve_today_item(
            paths,
            comparison.item_key,
            comparison.ticker,
            resolution,
            note,
            universe_syncing,
            inbox_catching_up,
        );
        Ok(())
    }
}

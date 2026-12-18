//! Lightweight 120FPS frame-budget telemetry recorder for `m3-nsh`.
//!
//! Tracks rolling frame durations in microseconds against the 8.33ms (`8_333` us) 120Hz frame
//! budget, computes P50/P95/P99 percentiles without per-frame heap allocations, and emits
//! structured `tracing` events periodically (or warnings when P99 exceeds budget).

use std::time::{Duration, Instant};

/// Target 120FPS frame budget in microseconds (1_000_000 / 120 = 8_333 us ≈ 8.33ms).
pub const FRAME_BUDGET_120FPS_US: u64 = 8_333;

/// Default rolling sample window (1 second at 120FPS).
pub const DEFAULT_WINDOW_CAPACITY: usize = 120;

/// Summary snapshot of rolling frame durations in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameBudgetSummary {
    pub sample_count: usize,
    pub budget_us: u64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub p99_us: u64,
    pub max_us: u64,
    pub over_budget_count: usize,
}

impl FrameBudgetSummary {
    /// Returns `true` when P99 frame time stays within the configured frame budget.
    pub fn within_budget(&self) -> bool {
        self.p99_us <= self.budget_us
    }
}

/// Fixed-capacity ring buffer recording frame durations against a microsecond budget.
pub struct FrameBudgetTelemetry {
    budget_us: u64,
    capacity: usize,
    samples_us: Vec<u64>,
    cursor: usize,
    total_recorded: u64,
    report_every: u64,
    last_tick: Option<Instant>,
}

impl FrameBudgetTelemetry {
    /// Creates a new telemetry recorder with the 120FPS (`8_333` us) budget and default window.
    pub fn new_120fps() -> Self {
        Self::with_budget_and_capacity(
            FRAME_BUDGET_120FPS_US,
            DEFAULT_WINDOW_CAPACITY,
            DEFAULT_WINDOW_CAPACITY as u64,
        )
    }

    /// Creates a recorder with explicit budget (microseconds), ring capacity, and emit cadence.
    pub fn with_budget_and_capacity(budget_us: u64, capacity: usize, report_every: u64) -> Self {
        let cap = capacity.max(1);
        Self {
            budget_us,
            capacity: cap,
            samples_us: Vec::with_capacity(cap),
            cursor: 0,
            total_recorded: 0,
            report_every: report_every.max(1),
            last_tick: None,
        }
    }

    /// Records an observed frame duration and returns a summary whenever the report cadence fires.
    pub fn record_duration(&mut self, duration: Duration) -> Option<FrameBudgetSummary> {
        let us = duration.as_micros().min(u128::from(u64::MAX)) as u64;
        self.record_micros(us)
    }

    /// Records an observed frame duration in microseconds.
    pub fn record_micros(&mut self, duration_us: u64) -> Option<FrameBudgetSummary> {
        if self.samples_us.len() < self.capacity {
            self.samples_us.push(duration_us);
        } else {
            self.samples_us[self.cursor] = duration_us;
            self.cursor = (self.cursor + 1) % self.capacity;
        }
        self.total_recorded = self.total_recorded.saturating_add(1);
        if self.total_recorded.is_multiple_of(self.report_every) {
            let summary = self.summary()?;
            emit_tracing_summary(summary);
            return Some(summary);
        }
        None
    }

    /// Marks the arrival of a new frame at `now`, recording the delta since the previous tick.
    pub fn mark_frame_at(&mut self, now: Instant) -> Option<FrameBudgetSummary> {
        let prev = self.last_tick.replace(now);
        let delta = prev.map(|p| now.saturating_duration_since(p))?;
        self.record_duration(delta)
    }

    /// Computes P50/P95/P99/max percentiles over the current rolling window.
    pub fn summary(&self) -> Option<FrameBudgetSummary> {
        if self.samples_us.is_empty() {
            return None;
        }
        let mut sorted = self.samples_us.clone();
        sorted.sort_unstable();
        let n = sorted.len();
        let over_budget_count = sorted.iter().filter(|&&v| v > self.budget_us).count();
        Some(FrameBudgetSummary {
            sample_count: n,
            budget_us: self.budget_us,
            p50_us: nearest_rank_percentile(&sorted, 50),
            p95_us: nearest_rank_percentile(&sorted, 95),
            p99_us: nearest_rank_percentile(&sorted, 99),
            max_us: sorted[n - 1],
            over_budget_count,
        })
    }
}

fn nearest_rank_percentile(sorted: &[u64], percentile: usize) -> u64 {
    debug_assert!(!sorted.is_empty());
    let n = sorted.len();
    let rank = (percentile * n).div_ceil(100);
    let idx = rank.saturating_sub(1).min(n - 1);
    sorted[idx]
}

/// Emits a structured `tracing` event for a computed [`FrameBudgetSummary`].
pub fn emit_tracing_summary(summary: FrameBudgetSummary) {
    if summary.within_budget() {
        tracing::debug!(
            target: "m3_nsh::frame_telemetry",
            sample_count = summary.sample_count,
            budget_us = summary.budget_us,
            p50_us = summary.p50_us,
            p95_us = summary.p95_us,
            p99_us = summary.p99_us,
            max_us = summary.max_us,
            over_budget_count = summary.over_budget_count,
            "120fps frame budget summary"
        );
    } else {
        tracing::warn!(
            target: "m3_nsh::frame_telemetry",
            sample_count = summary.sample_count,
            budget_us = summary.budget_us,
            p50_us = summary.p50_us,
            p95_us = summary.p95_us,
            p99_us = summary.p99_us,
            max_us = summary.max_us,
            over_budget_count = summary.over_budget_count,
            "120fps frame budget exceeded (P99 > 8.33ms)"
        );
    }
}

/// Spawns a low-overhead background NSH frame-tick probe that samples frame intervals when
/// `M3_FRAME_TELEMETRY=1` is enabled (or always samples a startup burst of 120 frames).
pub fn spawn_frame_budget_probe() {
    let continuous = std::env::var("M3_FRAME_TELEMETRY")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    nsh_core::prelude::spawn(async move {
        let mut recorder = FrameBudgetTelemetry::new_120fps();
        let max_frames = if continuous {
            usize::MAX
        } else {
            DEFAULT_WINDOW_CAPACITY + 1
        };
        for _ in 0..max_frames {
            let frame_at = nsh_core::prelude::next_frame().await;
            let _ = recorder.mark_frame_at(frame_at);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_exact_p50_p95_p99_and_budget_status() {
        let mut rec =
            FrameBudgetTelemetry::with_budget_and_capacity(FRAME_BUDGET_120FPS_US, 100, 100);
        assert!(rec.summary().is_none());

        let mut last = None;
        for i in 1..=100u64 {
            // 1..=100 -> 100us..=10_000us (84..=100 exceed 8_333us -> 17 over budget)
            last = rec.record_micros(i * 100);
        }
        let summary = last.expect("cadence fires on 100th sample");
        assert_eq!(summary.sample_count, 100);
        assert_eq!(summary.budget_us, FRAME_BUDGET_120FPS_US);
        assert_eq!(summary.p50_us, 5_000);
        assert_eq!(summary.p95_us, 9_500);
        assert_eq!(summary.p99_us, 9_900);
        assert_eq!(summary.max_us, 10_000);
        assert_eq!(summary.over_budget_count, 17);
        assert!(!summary.within_budget());
    }

    #[test]
    fn ring_buffer_evicts_old_spikes_and_recovers_within_budget() {
        let mut rec = FrameBudgetTelemetry::with_budget_and_capacity(FRAME_BUDGET_120FPS_US, 4, 4);
        for _ in 0..4 {
            let _ = rec.record_micros(12_000);
        }
        assert!(!rec.summary().expect("has summary").within_budget());

        // Overwrite entire ring with smooth 4ms frames.
        for _ in 0..4 {
            let _ = rec.record_micros(4_000);
        }
        let summary = rec.summary().expect("has summary");
        assert_eq!(summary.sample_count, 4);
        assert_eq!(summary.p50_us, 4_000);
        assert_eq!(summary.p99_us, 4_000);
        assert_eq!(summary.over_budget_count, 0);
        assert!(summary.within_budget());
    }

    #[test]
    fn mark_frame_at_tracks_inter_frame_deltas() {
        let mut rec = FrameBudgetTelemetry::with_budget_and_capacity(FRAME_BUDGET_120FPS_US, 8, 2);
        let t0 = Instant::now();
        assert!(rec.mark_frame_at(t0).is_none());
        assert!(
            rec.mark_frame_at(t0 + Duration::from_micros(5_000))
                .is_none()
        );
        let summary = rec
            .mark_frame_at(t0 + Duration::from_micros(12_000))
            .expect("second delta triggers cadence");
        assert_eq!(summary.sample_count, 2);
        assert_eq!(summary.p50_us, 5_000);
        assert_eq!(summary.p99_us, 7_000);
        assert!(summary.within_budget());
    }

    #[test]
    fn headless_120fps_frame_budget_measurement() {
        use crate::agent_bridge::{ids, install_live_agent_bridge};
        use crate::stores::AppStore;
        use m3_core::store::WorkspacePaths;
        use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
        use nsh_core::prelude::{px, size};
        use nsh_core::{ApproxTextEngine, Core, Op};
        use nsh_ui_sdk::LiveSnapshotOptions;
        use nsh_ui_sdk::nsh_ui_agent::AgentStep;

        let dir = std::env::temp_dir().join(format!(
            "m3_frame_telemetry_120fps_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(m3_core::app_config::ensure_initialized_workspace(&dir).is_ok());

        let paths = WorkspacePaths::from_root(dir.clone());
        let mut core = Core::new(ApproxTextEngine, size(px(1280.0), px(800.0)));
        let summary_slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let summary_out = std::sync::Arc::clone(&summary_slot);

        let apply_res = core.apply(Op::Rust(RustOp {
            call: 1,
            run: RustCall::Op(Box::new(move |_| {
                let (owner, bridge) = create_root(move || {
                    let store = AppStore::new(paths);
                    let (_registry, bridge) = install_live_agent_bridge(store);
                    bridge
                });

                let tabs = ["today", "company", "journal", "universe", "industry"];
                let mut telemetry = FrameBudgetTelemetry::new_120fps();
                let mut last_summary = None;

                for i in 0..DEFAULT_WINDOW_CAPACITY {
                    let tab = tabs[i % tabs.len()];
                    let t0 = Instant::now();
                    let _ =
                        bridge.act(&[AgentStep::new(ids::WORKSPACE_TABS, "select").with_arg(tab)]);
                    let _ =
                        bridge.snapshot(LiveSnapshotOptions::default().with_section("Workspace"));
                    let elapsed = t0.elapsed();
                    if let Some(s) = telemetry.record_duration(elapsed) {
                        last_summary = Some(s);
                    }
                }

                owner.dispose();
                if let Ok(mut guard) = summary_out.lock() {
                    *guard = last_summary;
                }
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }));
        assert!(
            apply_res.is_ok(),
            "headless frame probe failed: {apply_res:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
        let summary = summary_slot
            .lock()
            .ok()
            .and_then(|g| *g)
            .expect("120 frames should produce a FrameBudgetSummary");
        assert_eq!(summary.sample_count, DEFAULT_WINDOW_CAPACITY);
        eprintln!(
            "[120fps-telemetry] samples={} budget={:.2}ms p50={:.3}ms ({}us) p95={:.3}ms ({}us) p99={:.3}ms ({}us) max={:.3}ms ({}us) over_budget={} within_budget={}",
            summary.sample_count,
            summary.budget_us as f64 / 1_000.0,
            summary.p50_us as f64 / 1_000.0,
            summary.p50_us,
            summary.p95_us as f64 / 1_000.0,
            summary.p95_us,
            summary.p99_us as f64 / 1_000.0,
            summary.p99_us,
            summary.max_us as f64 / 1_000.0,
            summary.max_us,
            summary.over_budget_count,
            summary.within_budget(),
        );
    }
}

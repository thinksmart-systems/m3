//! Company-scoped editor. A review is a single-use snapshot, never a reusable checkbox.
use super::{AppStore, async_bridge::run_blocking_or_err};
use anyhow::{Context, Result, ensure};
use m3_core::{
    WorkspacePaths, model::parse_decimal_token, operating_monitor::*, store, understanding,
};
use nsh_core::prelude::*;
use std::path::PathBuf;

#[derive(Clone, PartialEq)]
struct Binding {
    root: PathBuf,
    ticker: String,
    version: u64,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Trigger {
    Below,
    Above,
    Drops,
}

#[derive(Clone, Copy)]
pub(crate) struct MonitorStore {
    current: Memo<Option<Binding>>,
    bound: Signal<Option<Binding>>,
    pub wording: Signal<String>,
    pub mode: Signal<ConditionCheckMode>,
    pub metric: Signal<OperatingMetricKind>,
    pub trigger: Signal<Trigger>,
    pub value: Signal<String>,
    pub reviewed: Signal<Option<OperatingCondition>>,
    pub saved: Signal<Vec<OperatingCondition>>,
    pub error: Signal<Option<String>>,
    pub busy: Signal<bool>,
    generation: Signal<u64>,
}

impl MonitorStore {
    pub fn new(app: AppStore) -> Self {
        let editor = Self {
            current: computed(move || {
                let ticker = app.selected_ticker.get().trim().to_ascii_uppercase();
                let root = app.paths.with(|p| p.repo_root.clone());
                if !app.company_open.get() {
                    return None;
                }
                app.m2.understanding_record.with(|record| {
                    let record = record.as_ref()?;
                    if record.ticker != ticker || !understanding::is_owner_eligible(record) {
                        return None;
                    }
                    // An unconfirmed draft can advance current_version without replacing history.
                    Some(Binding {
                        root,
                        ticker,
                        version: record.history.last()?.version,
                    })
                })
            }),
            bound: signal(None),
            wording: signal(String::new()),
            mode: signal(ConditionCheckMode::RecordOnly),
            metric: signal(OperatingMetricKind::OwnerEarningsPerShare),
            trigger: signal(Trigger::Below),
            value: signal(String::new()),
            reviewed: signal(None),
            saved: signal(Vec::new()),
            error: signal(None),
            busy: signal(false),
            generation: signal(0),
        };
        effect(move || {
            let current = editor.current.get();
            if editor
                .bound
                .get_untracked()
                .is_some_and(|b| Some(b) != current)
            {
                editor.close();
            }
        });
        effect(move || {
            let paths = app.paths.get();
            let ticker = app.selected_ticker.get();
            editor.close();
            editor.saved.set(Vec::new());
            editor.run(move || list_operating_conditions(&paths, &ticker));
        });
        editor
    }

    pub fn eligible(self) -> bool {
        self.current.get().is_some()
    }

    pub fn editing(self) -> bool {
        self.bound.get().is_some()
    }

    pub fn open(self) {
        self.close();
        self.bound.set(self.current.get());
    }

    pub fn close(self) {
        self.withdraw();
        self.bound.set(None);
        self.wording.set(String::new());
        self.mode.set(ConditionCheckMode::RecordOnly);
        self.metric.set(OperatingMetricKind::OwnerEarningsPerShare);
        self.trigger.set(Trigger::Below);
        self.value.set(String::new());
    }

    pub fn withdraw(self) {
        self.reviewed.set(None);
        self.error.set(None);
    }

    fn draft(self, id: String) -> Result<OperatingCondition> {
        let bound = self.bound.get_untracked().context("Editor closed")?;
        if self.current.get().as_ref() != Some(&bound) {
            self.close();
            anyhow::bail!("Company or judgment changed. Reopen the editor.");
        }
        let mode = self.mode.get_untracked();
        let comparison = if mode == ConditionCheckMode::AutoCheckable {
            let value = self.value.get_untracked();
            let (op, threshold) = match self.trigger.get_untracked() {
                Trigger::Drops => (
                    ComparisonOp::DropsConsecutivePeriods {
                        periods: value.trim().parse().context("Expected 1–255 periods")?,
                    },
                    None,
                ),
                trigger => {
                    let op = if trigger == Trigger::Below {
                        ComparisonOp::LessThan
                    } else {
                        ComparisonOp::GreaterThan
                    };
                    (
                        op,
                        Some(parse_decimal_token(&value).map_err(anyhow::Error::msg)?),
                    )
                }
            };
            Some((self.metric.get_untracked(), op, threshold))
        } else {
            None
        };
        OperatingCondition::from_wording(
            id,
            &bound.ticker,
            bound.version,
            self.wording.get_untracked(),
            mode,
            comparison,
        )
    }

    pub fn review(self) {
        self.withdraw();
        match self.draft(format!("doubt-{}", store::now_ms())) {
            Ok(c) => self.reviewed.set(Some(c)),
            Err(e) => self.error.set(Some(e.to_string())),
        }
    }

    fn take_review(self) -> Result<(WorkspacePaths, OperatingCondition)> {
        let reviewed = self
            .reviewed
            .get_untracked()
            .context("Review the condition before saving")?;
        self.withdraw();
        ensure!(
            self.draft(reviewed.condition_id.clone())? == reviewed,
            "Condition changed. Review again."
        );
        let binding = self.bound.get_untracked().context("Editor closed")?;
        Ok((WorkspacePaths::from_root(binding.root), reviewed))
    }

    pub fn save(self) {
        match self.take_review() {
            Err(e) => self.error.set(Some(e.to_string())),
            Ok((paths, condition)) => {
                let mut list = self.saved.get_untracked();
                self.run(move || {
                    list.push(define_operating_condition(&paths, condition)?);
                    Ok(list)
                });
            }
        }
    }

    fn run(self, work: impl FnOnce() -> Result<Vec<OperatingCondition>> + Send + 'static) {
        let generation = self.generation.get_untracked().wrapping_add(1);
        self.generation.set(generation);
        self.busy.set(true);
        self.error.set(None);
        run_blocking_or_err(work, move |outcome| {
            if self.generation.try_get() != Some(generation) {
                return;
            }
            self.busy.set(false);
            match outcome.and_then(|v| v.map_err(|e| format!("{e:#}"))) {
                Ok(list) => {
                    self.close();
                    self.saved.set(list);
                }
                Err(e) => self.error.set(Some(e)),
            }
        });
    }
}

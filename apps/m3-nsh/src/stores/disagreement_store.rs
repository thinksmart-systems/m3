//! One owner per mounted workspace/company. Detached workers cannot publish into a later mount.
use super::async_bridge::run_blocking_or_err;
use m3_core::{
    WorkspacePaths,
    alan_disagreement::{
        self as dossier, Comparison, DisagreementDisposition, DisagreementRecord, QuarterFollowUp,
    },
};
use nsh_core::prelude::*;

pub struct PanelData {
    pub history: Vec<DisagreementRecord>,
    pub choices: Result<Vec<(String, Comparison)>, String>,
}

impl PanelData {
    fn load(paths: &WorkspacePaths, ticker: &str) -> anyhow::Result<Self> {
        let history = dossier::load_disagreements(paths, ticker)?;
        // A broken or missing companion file must not hide an archived comparison.
        let choices = dossier::available_comparisons(paths, ticker)
            .and_then(|items| {
                let mut choices = Vec::new();
                for item in items {
                    let id = item.id()?;
                    if !history.iter().any(|r| r.id == id) {
                        choices.push((id, item));
                    }
                }
                Ok(choices)
            })
            .map_err(|e| format!("{e:#}"));
        Ok(Self { history, choices })
    }
}

#[derive(Clone, Copy)]
pub struct DisagreementStore {
    target: Stored<(WorkspacePaths, String)>,
    pub data: Signal<Option<PanelData>>,
    pub busy: Signal<bool>,
    pub error: Signal<Option<String>>,
}

impl DisagreementStore {
    pub fn mount(paths: WorkspacePaths, ticker: String) -> Self {
        let store = Self {
            target: stored((paths, ticker)),
            data: signal_with(None, SignalEquals::Never),
            busy: signal(false),
            error: signal(None),
        };
        store.refresh();
        store
    }

    pub fn refresh(self) {
        self.run(|_, _| Ok(()));
    }

    pub fn record(self, id: String, disposition: DisagreementDisposition) {
        self.run(move |paths, ticker| {
            dossier::record_disagreement(paths, ticker, &id, disposition)
        });
    }

    pub fn append(self, id: String, update: QuarterFollowUp) {
        self.run(move |paths, ticker| {
            dossier::append_quarter_follow_up(paths, ticker, &id, update)
        });
    }

    fn run(self, edit: impl FnOnce(&WorkspacePaths, &str) -> anyhow::Result<()> + Send + 'static) {
        if self.busy.get_untracked() {
            return;
        }
        let (paths, ticker) = self.target.get();
        self.busy.set(true);
        self.error.set(None);
        run_blocking_or_err(
            move || {
                edit(&paths, &ticker)?;
                PanelData::load(&paths, &ticker)
            },
            move |result| {
                if self.busy.try_set(false) {
                    match result.and_then(|r| r.map_err(|e| format!("{e:#}"))) {
                        Ok(data) => self.data.set(Some(data)),
                        Err(message) => self.error.set(Some(message)),
                    }
                }
            },
        );
    }
}

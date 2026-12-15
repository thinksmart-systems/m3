#![deny(clippy::float_arithmetic)]
//! Keep labels opaque until the selected disclosure and its event dates are in scope.
use super::*;
use serde_json::value::RawValue;

pub(super) fn visible_rows(
    selected: Vec<&PointInTimeObservation<&RawValue>>,
    window: &DateWindow,
    open: bool,
) -> Result<Vec<PointInTimeObservation>> {
    #[derive(Deserialize)]
    struct OutcomeDate {
        observed_at_date: String,
    }

    let visible = |day: &str| -> Result<bool> {
        date(day)?;
        Ok(open || !window.contains(day))
    };
    let mut result = Vec::new();
    for row in selected {
        let outcome = match row.subsequent_operating_outcome {
            Some(raw) => {
                let day = serde_json::from_str::<OutcomeDate>(raw.get())?.observed_at_date;
                if !visible(&day)? {
                    None
                } else if window.contains(&day) {
                    // Decimal parse errors can include the entire input token.
                    Some(serde_json::from_str(raw.get()).map_err(|_| {
                        anyhow::anyhow!(
                            "invalid holdout outcome for {}/{}; check ROIC precision and fields",
                            row.ticker,
                            row.fiscal_period
                        )
                    })?)
                } else {
                    Some(serde_json::from_str(raw.get())?)
                }
            }
            None => None,
        };
        let delisted = match &row.delisted_at_date {
            Some(day) if visible(day)? => Some(day.clone()),
            _ => None,
        };
        result.push(PointInTimeObservation {
            ticker: row.ticker.clone(),
            fiscal_period: row.fiscal_period.clone(),
            disclosed_at_date: row.disclosed_at_date.clone(),
            evidence_snapshot_id: row.evidence_snapshot_id.clone(),
            revision: row.revision,
            eligible_for_personal_portfolio: row.eligible_for_personal_portfolio,
            avg_5y_roic: row.avg_5y_roic,
            incremental_roic: row.incremental_roic,
            owner_earnings_per_share: row.owner_earnings_per_share,
            net_debt_to_ebit: row.net_debt_to_ebit,
            delisted_at_date: delisted,
            subsequent_operating_outcome: outcome,
        });
    }
    Ok(result)
}

pub(super) const LEDGER_ID: &str = "_holdout_ledger";

pub(super) fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

fn scope(reg: &MethodStudyRegistration) -> Result<String> {
    let normalize = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    digest(&(
        normalize(&reg.question),
        normalize(&reg.hypothesis_to_falsify),
        &reg.holdout_window,
    ))
}

#[derive(Clone, Serialize, Deserialize)]
struct Access {
    scope_sha256: String,
    observations_sha256: String,
    first_access_ms: u64,
}

impl Access {
    fn key(&self) -> Result<String> {
        digest(&(&self.scope_sha256, &self.observations_sha256))
    }
}

/// All reads and replacements are serialized by the existing method-studies lock.
pub(super) struct Ledger {
    path: PathBuf,
    entries: BTreeMap<String, Access>,
}

impl Ledger {
    pub(super) fn load(paths: &WorkspacePaths) -> Result<Self> {
        let path = directory(paths)?.join(format!("{LEDGER_ID}.json"));
        if guarded(&path, false)? {
            let entries: BTreeMap<String, Access> = store::read_json(&path)?;
            for (key, access) in &entries {
                ensure!(access.key()? == *key, "invalid holdout ledger fingerprint");
            }
            return Ok(Self { entries, path });
        }
        // Preserve pre-ledger exposures, including the old implicit inspections.
        let mut ledger = Self {
            path,
            entries: BTreeMap::new(),
        };
        for id in list_studies(paths)? {
            let study: MethodStudy = store::read_json(&study_path(paths, &id)?)?;
            for run in study
                .runs
                .iter()
                .filter(|run| run.inspected_holdout_this_run)
            {
                ledger.insert(&study.registration, run)?;
            }
        }
        store::write_json_atomic(&ledger.path, &ledger.entries)?;
        Ok(ledger)
    }

    // Registration has no dataset yet. Never grant another first look at the
    // same question, hypothesis and window by changing the sample or parameters.
    pub(super) fn first_access(&self, reg: &MethodStudyRegistration) -> Result<Option<u64>> {
        let key = scope(reg)?;
        Ok(self
            .entries
            .values()
            .filter(|v| v.scope_sha256 == key)
            .map(|v| v.first_access_ms)
            .min())
    }

    // Persist a provisional fingerprint while outcomes are opaque. A successful
    // decode replaces it with the canonical event fingerprint via record().
    pub(super) fn reserve(
        &self,
        reg: &MethodStudyRegistration,
        selected: &[&PointInTimeObservation<&RawValue>],
        first_access_ms: u64,
    ) -> Result<()> {
        let access = Access {
            scope_sha256: scope(reg)?,
            observations_sha256: digest(&selected)?,
            first_access_ms,
        };
        let mut reserved = self.entries.clone();
        reserved.insert(access.key()?, access);
        store::write_json_atomic(&self.path, &reserved)
    }

    fn insert(&mut self, reg: &MethodStudyRegistration, run: &MethodStudyRun) -> Result<()> {
        let scope_sha256 = scope(reg)?;
        let window = &reg.holdout_window;
        // select() orders by ticker and fiscal period. Ignore unrelated early
        // metrics and labels. Decimal serialization normalizes equivalent scales.
        let mut events = Vec::new();
        for row in &run.observations {
            let outcome = row
                .subsequent_operating_outcome
                .as_ref()
                .filter(|o| window.contains(&o.observed_at_date));
            let delisting = row
                .delisted_at_date
                .as_deref()
                .filter(|d| window.contains(d));
            let filing = window.contains(&row.disclosed_at_date).then_some(row);
            if outcome.is_some() || delisting.is_some() || filing.is_some() {
                events.push((&row.ticker, &row.fiscal_period, filing, outcome, delisting));
            }
        }
        let access = Access {
            scope_sha256,
            observations_sha256: digest(&events)?,
            first_access_ms: run.recorded_at_ms,
        };
        self.entries
            .entry(access.key()?)
            .and_modify(|entry| {
                entry.first_access_ms = entry.first_access_ms.min(run.recorded_at_ms)
            })
            .or_insert(access);
        Ok(())
    }

    pub(super) fn record(
        &mut self,
        reg: &MethodStudyRegistration,
        run: &MethodStudyRun,
    ) -> Result<()> {
        self.insert(reg, run)?;
        store::write_json_atomic(&self.path, &self.entries)
    }
}

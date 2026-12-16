#![deny(clippy::float_arithmetic)]
//! Keep labels opaque until the selected disclosure and its event dates are in scope.
use super::*;
use serde_json::value::RawValue;
use std::collections::BTreeSet;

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
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    digest(&(
        normalize(&reg.question),
        normalize(&reg.hypothesis_to_falsify),
        &reg.holdout_window,
    ))
}

fn legacy_scope(reg: &MethodStudyRegistration) -> Result<String> {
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
    #[serde(default)]
    window_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_scope_sha256: Option<String>,
    observations_sha256: String,
    // Equivalent events can appear in several input files, with different cutoffs.
    #[serde(default)]
    datasets: BTreeSet<String>,
    first_access_ms: u64,
}

impl Access {
    fn key(&self) -> Result<String> {
        if self.window_sha256.is_empty() {
            return digest(&(&self.scope_sha256, &self.observations_sha256));
        }
        digest(&(
            &self.scope_sha256,
            &self.window_sha256,
            &self.observations_sha256,
            &self.legacy_scope_sha256,
        ))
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
        let mut ledger = Self {
            path,
            entries: BTreeMap::new(),
        };
        if guarded(&ledger.path, false)? {
            ledger.entries = store::read_json(&ledger.path)?;
            for (key, access) in &ledger.entries {
                ensure!(access.key()? == *key, "invalid holdout ledger fingerprint");
            }
            if ledger.entries.values().all(|v| !v.window_sha256.is_empty()) {
                return Ok(ledger);
            }
        }
        // Rebuild canonical observations and input hashes from pre-upgrade runs.
        // Retain ledger-only exposures too (failed decoding or verification).
        let old = std::mem::take(&mut ledger.entries);
        let mut scopes = BTreeMap::new();
        for id in list_studies(paths)? {
            let study: MethodStudy = store::read_json(&study_path(paths, &id)?)?;
            let reg = &study.registration;
            let legacy = legacy_scope(reg)?;
            scopes.insert(legacy.clone(), (scope(reg)?, digest(&reg.holdout_window)?));
            for run in study
                .runs
                .iter()
                .filter(|run| run.inspected_holdout_this_run)
            {
                let mut access = Access::from_run(reg, run)?;
                access.legacy_scope_sha256 = Some(legacy.clone());
                ledger.insert(access)?;
            }
        }
        for mut access in old.into_values() {
            if access.window_sha256.is_empty() {
                let (canonical, window) = scopes
                    .get(&access.scope_sha256)
                    .context("missing registration for legacy holdout access")?;
                access.legacy_scope_sha256 = Some(access.scope_sha256);
                access.scope_sha256 = canonical.clone();
                access.window_sha256 = window.clone();
            }
            ledger.insert(access)?;
        }
        store::write_json_atomic(&ledger.path, &ledger.entries)?;
        Ok(ledger)
    }

    // Before normalization two differently punctuated studies could each have
    // a local first look. Keep their historical timestamps auditable.
    pub(super) fn legacy_first(&self, reg: &MethodStudyRegistration) -> Result<Option<u64>> {
        let key = legacy_scope(reg)?;
        Ok(self
            .entries
            .values()
            .filter(|v| v.legacy_scope_sha256.as_ref() == Some(&key))
            .map(|v| v.first_access_ms)
            .min())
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

    // Record the complete input before decoding. On success, record() groups
    // these hashes by the canonical events so that reformatting cannot reset access.
    pub(super) fn reserve(
        &self,
        reg: &MethodStudyRegistration,
        input_sha256: &str,
        first_access_ms: u64,
    ) -> Result<()> {
        let access = Access::new(reg, input_sha256.into(), first_access_ms)?;
        let mut reserved = self.entries.clone();
        reserved.entry(access.key()?).or_insert(access);
        store::write_json_atomic(&self.path, &reserved)
    }

    fn insert(&mut self, mut access: Access) -> Result<()> {
        self.entries
            .entry(access.key()?)
            .and_modify(|entry| {
                entry.datasets.append(&mut access.datasets);
                entry.first_access_ms = entry.first_access_ms.min(access.first_access_ms)
            })
            .or_insert(access);
        Ok(())
    }

    pub(super) fn record(
        &mut self,
        reg: &MethodStudyRegistration,
        run: &MethodStudyRun,
    ) -> Result<bool> {
        let access = Access::from_run(reg, run)?;
        // Compare against the pre-reservation ledger. Either the same file or
        // the same final-window facts counts, regardless of the study scope.
        let prior = self.entries.values().any(|v| {
            v.window_sha256 == access.window_sha256
                && (v.observations_sha256 == access.observations_sha256
                    || v.observations_sha256 == run.input_sha256
                    || v.datasets.contains(&run.input_sha256))
        });
        self.insert(access)?;
        store::write_json_atomic(&self.path, &self.entries)?;
        Ok(prior)
    }
}

impl Access {
    fn new(
        reg: &MethodStudyRegistration,
        observations_sha256: String,
        first_access_ms: u64,
    ) -> Result<Self> {
        Ok(Self {
            scope_sha256: scope(reg)?,
            window_sha256: digest(&reg.holdout_window)?,
            legacy_scope_sha256: None,
            datasets: BTreeSet::new(),
            observations_sha256,
            first_access_ms,
        })
    }

    fn from_run(reg: &MethodStudyRegistration, run: &MethodStudyRun) -> Result<Self> {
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
        let observations = if events.is_empty() {
            // Distinct samples without any final-window events should not collide.
            digest(&run.observations)?
        } else {
            digest(&events)?
        };
        let mut access = Self::new(reg, observations, run.recorded_at_ms)?;
        access.datasets.insert(run.input_sha256.clone());
        Ok(access)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{MARCH, fixture};
    use super::*;
    use RunDiscipline::*;

    #[test]
    fn events_survive_rewording_and_legacy_ledger_upgrade_but_are_window_specific() -> Result<()> {
        let p = fixture("legacy-events", true)?;
        let rows = br#"[{"ticker":"X","fiscal_period":"FY23","revision":1,
            "disclosed_at_date":"2024-02-01","delisted_at_date":"2025-04-01",
            "subsequent_operating_outcome":{"observed_at_date":"2025-03-01","roic":"12.00"}}]"#;
        let first = run_study(&p, "test", rows, MARCH, true, None)?;
        assert_eq!(first.discipline, IndependentHoldout);
        let reg = load_study(&p, "test")?.registration;
        let old_scope = digest(&("fewer errors?", "incremental wins", &reg.holdout_window))?;
        let events = Access::from_run(&reg, &first)?.observations_sha256;
        let old = serde_json::json!({
            (digest(&(&old_scope, &events))?): {
                "scope_sha256": old_scope, "observations_sha256": events,
                "first_access_ms": first.recorded_at_ms
            }
        });
        store::write_json_atomic(&directory(&p)?.join("_holdout_ledger.json"), &old)?;
        let mut normalized = load_study(&p, "test")?.registration;
        normalized.study_id = "normalized".into();
        normalized.question = "FEWERerrors".into();
        assert!(register_study(&p, normalized, true, true)?.holdout_inspected);

        let mut earlier = load_study(&p, "test")?.registration;
        earlier.study_id = "early".into();
        earlier.question = "Different cutoff".into();
        register_study(&p, earlier, true, true)?;
        let replay = run_study(&p, "early", rows, "2024-01-01", true, None)?;
        assert!(replay.observations.is_empty());
        assert_eq!(replay.discipline, Exploratory);

        let mut changed: Vec<PointInTimeObservation> = serde_json::from_slice(rows)?;
        changed[0].avg_5y_roic = Some(Decimal::ONE);
        let input = serde_json::to_vec(&changed)?;
        for (id, start, expected) in [
            ("rewritten", "2025-01-01", Exploratory),
            ("otherwindow", "2025-02-01", IndependentHoldout),
        ] {
            let mut other = load_study(&p, "test")?.registration;
            other.study_id = id.into();
            other.question = "Entirely different question".into();
            other.hypothesis_to_falsify = "Another hypothesis".into();
            other.holdout_window.start_date = start.into();
            assert!(!register_study(&p, other, true, true)?.holdout_inspected);
            assert_eq!(
                run_study(&p, id, &input, MARCH, true, None)?.discipline,
                expected
            );
            assert!(load_study(&p, id)?.holdout_inspected);
        }
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}

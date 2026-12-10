use crate::model::DecisionJournal;
use anyhow::{Context, Result};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

/// Atomically writes `bytes` to `path` via a sibling temporary file, `sync_all()`, and `rename()`.
///
/// Ensures parent directories exist before creating the temporary file and cleans up the
/// temporary file on any write, sync, or rename error.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create parent directory for {}", path.display()))?;
    }
    let tmp = crate::store::atomic_temp_path(path);
    let write_res = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("atomic write failed for {}", path.display()));
    }
    Ok(())
}

/// Verifies that `next` preserves every existing entry of `existing` in order without deletion or
/// mutation (append-only decision journal invariant).
pub(crate) fn verify_journal_append_only(
    existing: &DecisionJournal,
    next: &DecisionJournal,
) -> Result<()> {
    anyhow::ensure!(
        next.entries.len() >= existing.entries.len(),
        "DecisionJournal append-only violation: cannot shrink entries from {} to {}",
        existing.entries.len(),
        next.entries.len()
    );
    for (idx, (prev, curr)) in existing.entries.iter().zip(next.entries.iter()).enumerate() {
        anyhow::ensure!(
            prev == curr,
            "DecisionJournal append-only violation: existing entry #{idx} (id={}) was mutated",
            prev.id
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{JournalAction, JournalEntry};
    use rust_decimal::Decimal;

    fn sample_entry(id: &str, ticker: &str) -> JournalEntry {
        JournalEntry {
            id: id.to_owned(),
            recorded_at: "2026-01-15T12:00:00Z".to_owned(),
            ticker: ticker.to_owned(),
            action: JournalAction::Wait,
            price: Some(Decimal::from(100)),
            shares: None,
            strict_fcf_yield_pct: Some(Decimal::new(45, 1)),
            benchmark_price: None,
            rationale: "Waiting for wider margin of safety".to_owned(),
            falsification_trigger: "Renewal rate < 88%".to_owned(),
        }
    }

    fn sample_journal(entries: Vec<JournalEntry>) -> DecisionJournal {
        DecisionJournal {
            schema_version: 1,
            account_note: "PAPER RESEARCH".to_owned(),
            currency: "USD".to_owned(),
            starting_cash: Decimal::from(100_000),
            cash_balance: Decimal::from(100_000),
            benchmark_symbol: "^GSPC".to_owned(),
            benchmark_start_price: None,
            positions: Vec::new(),
            entries,
        }
    }

    #[test]
    fn write_atomic_creates_parents_replaces_content_and_cleans_temp() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "m3-atomic-io-{}-{}",
            std::process::id(),
            crate::store::now_ms()
        ));
        let target = dir.join("nested/file.json");
        write_atomic(&target, b"{\"v\":1}")?;
        assert_eq!(fs::read(&target)?, b"{\"v\":1}");

        write_atomic(&target, b"{\"v\":2}")?;
        assert_eq!(fs::read(&target)?, b"{\"v\":2}");

        let leftovers: Vec<_> = fs::read_dir(dir.join("nested"))?
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn journal_append_only_allows_append_and_rejects_delete_or_mutation() -> Result<()> {
        let e1 = sample_entry("e1", "COST");
        let e2 = sample_entry("e2", "AAPL");
        let existing = sample_journal(vec![e1.clone()]);

        // Same or appended entries succeed.
        verify_journal_append_only(&existing, &sample_journal(vec![e1.clone()]))?;
        verify_journal_append_only(&existing, &sample_journal(vec![e1.clone(), e2.clone()]))?;

        // Deleting an existing entry fails.
        assert!(verify_journal_append_only(&existing, &sample_journal(vec![])).is_err());

        // Mutating an existing entry fails.
        let mut mutated = e1;
        mutated.rationale = "Rewritten history".to_owned();
        assert!(verify_journal_append_only(&existing, &sample_journal(vec![mutated, e2])).is_err());

        Ok(())
    }
}

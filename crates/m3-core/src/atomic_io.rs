use crate::model::DecisionJournal;
use anyhow::{Context, Result};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
};

fn write_atomic_inner(path: &Path, bytes: &[u8], private_mode: bool) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create parent directory for {}", path.display()))?;
    }
    let tmp = crate::store::atomic_temp_path(path);
    debug_assert_ne!(
        tmp, path,
        "atomic temp sibling path must never alias target path"
    );
    // Never follow or clean up a pre-existing sibling (including a symlink).
    let mut file = if private_mode {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
                .with_context(|| format!("create private temp file {}", tmp.display()))?
        }
        #[cfg(not(unix))]
        {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
                .with_context(|| format!("create private temp file {}", tmp.display()))?
        }
    } else {
        File::create_new(&tmp).with_context(|| format!("create {}", tmp.display()))?
    };

    let write_res = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        if private_mode {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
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
    debug_assert!(
        path.exists() && !tmp.exists(),
        "atomic write postcondition: target must exist and temp sibling must be renamed away"
    );
    Ok(())
}

/// Atomically writes `bytes` to `path` via a sibling temporary file, `sync_all()`, and `rename()`.
///
/// Ensures parent directories exist before creating the temporary file and cleans up the
/// temporary file on any write, sync, or rename error.
#[tracing::instrument(level = "debug", skip(bytes), fields(path = %path.display(), len = bytes.len()))]
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_inner(path, bytes, false)
}

/// Atomically writes sensitive `bytes` to `path` with owner-only `0o600` permissions on Unix
/// (set at creation time via `create_new(true)` + `mode(0o600)`), `sync_all()`, and `rename()`.
///
/// Fails closed on any permission, write, sync, or rename error and cleans up the sibling temp file.
#[tracing::instrument(level = "debug", skip(bytes), fields(path = %path.display(), len = bytes.len()))]
pub fn write_atomic_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_inner(path, bytes, true)
}

/// Verifies that `next` preserves every existing entry of `existing` in order without deletion or
/// mutation (append-only decision journal invariant).
#[tracing::instrument(
    level = "debug",
    skip_all,
    fields(existing_len = existing.entries.len(), next_len = next.entries.len())
)]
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
    debug_assert!(
        next.entries.starts_with(&existing.entries),
        "append-only postcondition: next journal must retain existing prefix verbatim"
    );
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
            evidence_snapshot_id: None,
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

    #[test]
    fn write_atomic_fault_injection_cleans_temp_on_rename_error_and_ignores_orphans() -> Result<()>
    {
        let dir = std::env::temp_dir().join(format!(
            "m3-atomic-fault-{}-{}",
            std::process::id(),
            crate::store::now_ms()
        ));
        fs::create_dir_all(&dir)?;

        // Fault 1: force rename() failure by placing a directory at the target path.
        let blocked_target = dir.join("blocked.json");
        fs::create_dir_all(&blocked_target)?;
        assert!(write_atomic(&blocked_target, b"{\"v\":99}").is_err());
        let stray_tmps: Vec<_> = fs::read_dir(&dir)?
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(
            stray_tmps.is_empty(),
            "failed atomic rename must clean up sibling temp file"
        );

        // Fault 2: pre-existing orphan temp files from an earlier crash never corrupt committed state.
        let target = dir.join("state.json");
        write_atomic(&target, b"{\"v\":1}")?;
        fs::write(dir.join(".state.json.tmp.orphan"), b"{torn")?;
        assert_eq!(fs::read(&target)?, b"{\"v\":1}");
        write_atomic(&target, b"{\"v\":2}")?;
        assert_eq!(fs::read(&target)?, b"{\"v\":2}");

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn write_atomic_private_enforces_owner_only_permissions_and_replaces_atomically() -> Result<()>
    {
        let dir = std::env::temp_dir().join(format!(
            "m3-atomic-private-{}-{}",
            std::process::id(),
            crate::store::now_ms()
        ));
        let target = dir.join("credentials/secrets.toml");
        write_atomic_private(&target, b"api_key = \"sk-secret-1\"\n")?;
        assert_eq!(fs::read(&target)?, b"api_key = \"sk-secret-1\"\n");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target)?.permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                "private atomic file must have 0o600 permissions, got {mode:#o}"
            );
        }

        write_atomic_private(&target, b"api_key = \"sk-secret-2\"\n")?;
        assert_eq!(fs::read(&target)?, b"api_key = \"sk-secret-2\"\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target)?.permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}

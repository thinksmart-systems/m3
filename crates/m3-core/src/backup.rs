//! Workspace backup, SHA-256 manifest verification, and safe restore (`m3-core::backup`).
//!
//! Protects personal M3 research assets (`workbench/` and `data/munger/lake/raw/sec/preserved/`)
//! by snapshotting them into versioned, manifest-verified bundles using atomic writes, refusing
//! symlinks and path traversal, and guaranteeing that a corrupt or tampered backup never damages
//! an existing workspace during restore.

use crate::store::{WorkspacePaths, atomic_temp_path, now_ms, write_atomic, write_json_atomic};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Current schema version for backup `manifest.json`.
pub const BACKUP_MANIFEST_SCHEMA_VERSION: u32 = 1;
/// Manifest filename at the root of a backup bundle.
pub const BACKUP_MANIFEST_FILE: &str = "manifest.json";
/// Subdirectory inside a backup bundle that stores snapshotted workspace files.
pub const BACKUP_PAYLOAD_DIR: &str = "files";

const PROTECTED_PREFIXES: &[&str] = &["workbench", "data/munger/lake/raw/sec/preserved"];

/// Integrity entry for a single snapshotted workspace file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFileEntry {
    /// POSIX-normalized relative path inside the workspace (e.g. `workbench/watchlist.json`).
    pub relative_path: String,
    /// File length in bytes.
    pub byte_len: u64,
    /// Lowercase hex SHA-256 digest of the file bytes.
    pub sha256: String,
}

/// Versioned backup bundle manifest stored in `<backup_dir>/manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub schema_version: u32,
    pub created_at_ms: u64,
    pub m3_version: String,
    pub total_bytes: u64,
    pub files: Vec<BackupFileEntry>,
}

/// Summary returned after creating a workspace backup bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupCreateReport {
    pub backup_dir: PathBuf,
    pub manifest_path: PathBuf,
    pub file_count: usize,
    pub total_bytes: u64,
    pub skipped_symlinks: usize,
    pub manifest: BackupManifest,
}

/// Summary returned after verifying a workspace backup bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupVerifyReport {
    pub backup_dir: PathBuf,
    pub schema_version: u32,
    pub m3_version: String,
    pub created_at_ms: u64,
    pub verified_files: usize,
    pub total_bytes: u64,
}

/// Strategy for restoring a verified backup bundle onto a target workspace root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreMode {
    /// Restore into a fresh, non-existing or empty copy directory (default & safest).
    IntoCopy,
    /// Replace protected subtrees in an existing workspace only after full pre-verification,
    /// sibling staging, and saving a pre-restore safety snapshot.
    ReplaceExisting,
}

/// Summary returned after restoring a workspace backup bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupRestoreReport {
    pub backup_dir: PathBuf,
    pub target_root: PathBuf,
    pub mode: RestoreMode,
    pub restored_files: usize,
    pub restored_bytes: u64,
    pub safety_snapshot_dir: Option<PathBuf>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn validate_relative_path(raw: &str) -> Result<PathBuf> {
    ensure!(!raw.is_empty(), "backup manifest contains an empty path");
    ensure!(
        !raw.contains('\0') && !raw.contains('\\'),
        "backup manifest path `{raw}` contains forbidden characters"
    );
    let mut clean = PathBuf::new();
    let mut parts = Vec::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(part) => {
                let seg = part
                    .to_str()
                    .with_context(|| format!("backup manifest path `{raw}` is not valid UTF-8"))?;
                clean.push(part);
                parts.push(seg);
            }
            Component::ParentDir => {
                bail!("backup manifest path `{raw}` contains forbidden path traversal (`..`)");
            }
            Component::RootDir | Component::Prefix(_) => {
                bail!("backup manifest path `{raw}` must be relative, not absolute");
            }
            Component::CurDir => {
                bail!("backup manifest path `{raw}` must not contain `.` segments");
            }
        }
    }
    let canonical = parts.join("/");
    ensure!(
        canonical == raw,
        "backup manifest path `{raw}` must be in canonical POSIX form (`{canonical}`)"
    );
    ensure!(
        PROTECTED_PREFIXES
            .iter()
            .any(|prefix| raw.starts_with(&format!("{prefix}/"))),
        "backup manifest path `{raw}` is outside protected workspace subtrees"
    );
    Ok(clean)
}

fn check_no_symlink_components(base: &Path, rel: &Path) -> Result<fs::Metadata> {
    let mut cursor = base.to_path_buf();
    for component in rel.components() {
        cursor.push(component);
        let meta = fs::symlink_metadata(&cursor)
            .with_context(|| format!("missing or unreadable path {}", cursor.display()))?;
        ensure!(
            !meta.file_type().is_symlink(),
            "refusing to follow symlink at {}",
            cursor.display()
        );
    }
    fs::symlink_metadata(&cursor)
        .with_context(|| format!("missing or unreadable path {}", cursor.display()))
}

fn resolve_path_via_existing_ancestor(path: &Path) -> Result<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("resolve current working directory")?
            .join(path)
    };
    let mut tail = Vec::new();
    let mut cursor = abs.as_path();
    while fs::symlink_metadata(cursor).is_err() {
        let Some(name) = cursor.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            break;
        };
        cursor = parent;
    }
    let mut resolved = fs::canonicalize(cursor).unwrap_or_else(|_| cursor.to_path_buf());
    for part in tail.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

fn ensure_not_inside_protected_root(dest_dir: &Path, protected_root: &Path) -> Result<()> {
    let Ok(canon_protected) = fs::canonicalize(protected_root) else {
        return Ok(());
    };
    let resolved_dest = resolve_path_via_existing_ancestor(dest_dir)?;
    ensure!(
        !resolved_dest.starts_with(&canon_protected),
        "backup destination {} must not be inside protected directory {}",
        dest_dir.display(),
        protected_root.display()
    );
    Ok(())
}

fn ensure_no_symlink_on_target_prefix(target_root: &Path, rel_prefix: &str) -> Result<()> {
    let mut cursor = target_root.to_path_buf();
    for part in rel_prefix.split('/') {
        cursor.push(part);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                ensure!(
                    !meta.file_type().is_symlink(),
                    "refusing to restore across symlink at {}",
                    cursor.display()
                );
                ensure!(
                    meta.is_dir(),
                    "expected directory at restore target path {}",
                    cursor.display()
                );
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("inspect restore target path {}", cursor.display()));
            }
        }
    }
    Ok(())
}

fn ensure_dir_is_absent_or_empty(dir: &Path, label: &str) -> Result<bool> {
    match fs::symlink_metadata(dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err).with_context(|| format!("inspect {label} {}", dir.display())),
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink(),
                "{label} {} must not be a symlink",
                dir.display()
            );
            ensure!(
                meta.is_dir(),
                "{label} {} exists and is not a directory",
                dir.display()
            );
            let has_entries = fs::read_dir(dir)
                .with_context(|| format!("read {label} {}", dir.display()))?
                .next()
                .is_some();
            ensure!(
                !has_entries,
                "{label} {} already exists and is not empty",
                dir.display()
            );
            Ok(true)
        }
    }
}

fn collect_protected_files(
    dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<(String, PathBuf)>,
    skipped_symlinks: &mut usize,
) -> Result<()> {
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err).with_context(|| format!("inspect {}", dir.display())),
    };
    if meta.file_type().is_symlink() {
        *skipped_symlinks = skipped_symlinks.saturating_add(1);
        return Ok(());
    }
    if !meta.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(dir)
        .with_context(|| format!("read directory {}", dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("iterate directory {}", dir.display()))?;
    entries.sort_by_key(fs::DirEntry::file_name);

    for entry in entries {
        let path = entry.path();
        let child_meta =
            fs::symlink_metadata(&path).with_context(|| format!("inspect {}", path.display()))?;
        if child_meta.file_type().is_symlink() {
            *skipped_symlinks = skipped_symlinks.saturating_add(1);
            continue;
        }
        let name = entry.file_name();
        let name_str = name
            .to_str()
            .with_context(|| format!("non-UTF-8 filename in workspace: {}", path.display()))?;
        let rel = format!("{rel_prefix}/{name_str}");
        if child_meta.is_dir() {
            collect_protected_files(&path, &rel, out, skipped_symlinks)?;
        } else if child_meta.is_file() {
            out.push((rel, path));
        }
    }
    Ok(())
}

/// Snapshot all protected personal workspace assets (`workbench/` and
/// `data/munger/lake/raw/sec/preserved/`) into a versioned backup bundle with a SHA-256 manifest.
pub fn create_workspace_backup(
    paths: &WorkspacePaths,
    dest_dir: &Path,
) -> Result<BackupCreateReport> {
    let existed_empty = ensure_dir_is_absent_or_empty(dest_dir, "backup destination")?;
    ensure_not_inside_protected_root(dest_dir, &paths.workbench_dir)?;
    ensure_not_inside_protected_root(dest_dir, &paths.lake_preserved_raw_sec_dir())?;

    crate::durable_research::export_before_duckdb_cleanup(paths).context(
        "failed to export durable research/usage records from m3.duckdb before backup; refusing to create an incomplete backup",
    )?;

    let mut discovered = Vec::new();
    let mut skipped_symlinks = 0usize;
    collect_protected_files(
        &paths.workbench_dir,
        "workbench",
        &mut discovered,
        &mut skipped_symlinks,
    )?;
    collect_protected_files(
        &paths.lake_preserved_raw_sec_dir(),
        "data/munger/lake/raw/sec/preserved",
        &mut discovered,
        &mut skipped_symlinks,
    )?;
    discovered.sort_by(|a, b| a.0.cmp(&b.0));

    if let Some(parent) = dest_dir.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create parent directory for {}", dest_dir.display()))?;
    }

    let staging_dir = atomic_temp_path(dest_dir);
    let build_res = (|| -> Result<BackupManifest> {
        let payload_root = staging_dir.join(BACKUP_PAYLOAD_DIR);
        fs::create_dir_all(&payload_root)
            .with_context(|| format!("create backup staging dir {}", payload_root.display()))?;

        let mut entries = Vec::with_capacity(discovered.len());
        let mut total_bytes = 0u64;
        for (rel, src_path) in &discovered {
            let clean_rel = validate_relative_path(rel)?;
            let bytes =
                fs::read(src_path).with_context(|| format!("read {}", src_path.display()))?;
            let byte_len = bytes.len() as u64;
            let sha256 = sha256_hex(&bytes);
            write_atomic(&payload_root.join(&clean_rel), &bytes)?;
            total_bytes = total_bytes
                .checked_add(byte_len)
                .context("backup total_bytes overflow")?;
            entries.push(BackupFileEntry {
                relative_path: rel.clone(),
                byte_len,
                sha256,
            });
        }

        let manifest = BackupManifest {
            schema_version: BACKUP_MANIFEST_SCHEMA_VERSION,
            created_at_ms: now_ms(),
            m3_version: env!("CARGO_PKG_VERSION").to_owned(),
            total_bytes,
            files: entries,
        };
        write_json_atomic(&staging_dir.join(BACKUP_MANIFEST_FILE), &manifest)?;
        Ok(manifest)
    })();

    let manifest = match build_res {
        Ok(m) => m,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err);
        }
    };

    if existed_empty && let Err(err) = fs::remove_dir(dest_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err).with_context(|| {
            format!(
                "remove empty destination dir {} before atomic publish",
                dest_dir.display()
            )
        });
    }
    if let Err(err) = fs::rename(&staging_dir, dest_dir) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err)
            .with_context(|| format!("publish backup bundle to {}", dest_dir.display()));
    }

    Ok(BackupCreateReport {
        backup_dir: dest_dir.to_path_buf(),
        manifest_path: dest_dir.join(BACKUP_MANIFEST_FILE),
        file_count: manifest.files.len(),
        total_bytes: manifest.total_bytes,
        skipped_symlinks,
        manifest,
    })
}

fn walk_payload_for_unexpected(
    dir: &Path,
    rel_prefix: &str,
    expected: &HashSet<String>,
) -> Result<()> {
    let entries =
        fs::read_dir(dir).with_context(|| format!("read backup payload dir {}", dir.display()))?;
    for entry in entries {
        let entry = entry.with_context(|| format!("iterate {}", dir.display()))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .with_context(|| format!("inspect backup payload entry {}", path.display()))?;
        ensure!(
            !meta.file_type().is_symlink(),
            "backup bundle contains forbidden symlink: {}",
            path.display()
        );
        let name = entry.file_name();
        let name_str = name
            .to_str()
            .with_context(|| format!("non-UTF-8 entry in backup bundle: {}", path.display()))?;
        let rel = if rel_prefix.is_empty() {
            name_str.to_owned()
        } else {
            format!("{rel_prefix}/{name_str}")
        };
        if meta.is_dir() {
            walk_payload_for_unexpected(&path, &rel, expected)?;
        } else if meta.is_file() {
            ensure!(
                expected.contains(&rel),
                "backup bundle contains unexpected file not listed in manifest: `{rel}`"
            );
        } else {
            bail!(
                "backup bundle contains unsupported non-file entry: {}",
                path.display()
            );
        }
    }
    Ok(())
}

fn verify_backup_and_load_manifest(
    backup_dir: &Path,
) -> Result<(BackupVerifyReport, BackupManifest)> {
    let dir_meta = fs::symlink_metadata(backup_dir)
        .with_context(|| format!("backup directory not found: {}", backup_dir.display()))?;
    ensure!(
        !dir_meta.file_type().is_symlink(),
        "backup directory {} must not be a symlink",
        backup_dir.display()
    );
    ensure!(
        dir_meta.is_dir(),
        "backup path {} is not a directory",
        backup_dir.display()
    );

    for entry in fs::read_dir(backup_dir)
        .with_context(|| format!("read backup directory {}", backup_dir.display()))?
    {
        let entry = entry.with_context(|| format!("iterate {}", backup_dir.display()))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        ensure!(
            name_str == BACKUP_MANIFEST_FILE || name_str == BACKUP_PAYLOAD_DIR,
            "backup directory contains unexpected top-level entry: `{name_str}`"
        );
    }

    let manifest_path = backup_dir.join(BACKUP_MANIFEST_FILE);
    let manifest_meta = fs::symlink_metadata(&manifest_path)
        .with_context(|| format!("missing backup manifest {}", manifest_path.display()))?;
    ensure!(
        !manifest_meta.file_type().is_symlink() && manifest_meta.is_file(),
        "backup manifest {} must be a regular file",
        manifest_path.display()
    );
    let manifest_bytes = fs::read(&manifest_path)
        .with_context(|| format!("read backup manifest {}", manifest_path.display()))?;
    let manifest: BackupManifest = serde_json::from_slice(&manifest_bytes)
        .with_context(|| format!("corrupt backup manifest {}", manifest_path.display()))?;

    ensure!(
        manifest.schema_version == BACKUP_MANIFEST_SCHEMA_VERSION,
        "unsupported backup manifest schema_version {} (expected {})",
        manifest.schema_version,
        BACKUP_MANIFEST_SCHEMA_VERSION
    );

    let payload_root = backup_dir.join(BACKUP_PAYLOAD_DIR);
    let payload_meta = fs::symlink_metadata(&payload_root).with_context(|| {
        format!(
            "missing backup payload directory {}",
            payload_root.display()
        )
    })?;
    ensure!(
        !payload_meta.file_type().is_symlink() && payload_meta.is_dir(),
        "backup payload {} must be a directory",
        payload_root.display()
    );

    let mut expected_paths = HashSet::with_capacity(manifest.files.len());
    let mut sum_bytes = 0u64;
    for entry in &manifest.files {
        let clean_rel = validate_relative_path(&entry.relative_path)?;
        ensure!(
            expected_paths.insert(entry.relative_path.clone()),
            "backup manifest contains duplicate path `{}`",
            entry.relative_path
        );
        let file_meta = check_no_symlink_components(&payload_root, &clean_rel)
            .with_context(|| format!("missing or invalid backup file `{}`", entry.relative_path))?;
        ensure!(
            file_meta.is_file(),
            "backup payload entry `{}` is not a regular file",
            entry.relative_path
        );
        let bytes = fs::read(payload_root.join(&clean_rel))
            .with_context(|| format!("read backup file `{}`", entry.relative_path))?;
        let actual_len = bytes.len() as u64;
        ensure!(
            actual_len == entry.byte_len,
            "byte length mismatch for `{}`: manifest={}, actual={}",
            entry.relative_path,
            entry.byte_len,
            actual_len
        );
        let actual_sha = sha256_hex(&bytes);
        ensure!(
            actual_sha == entry.sha256,
            "SHA-256 mismatch for `{}`: manifest={}, actual={}",
            entry.relative_path,
            entry.sha256,
            actual_sha
        );
        sum_bytes = sum_bytes
            .checked_add(actual_len)
            .context("verified total_bytes overflow")?;
    }

    ensure!(
        sum_bytes == manifest.total_bytes,
        "manifest total_bytes mismatch: manifest={}, summed={}",
        manifest.total_bytes,
        sum_bytes
    );

    walk_payload_for_unexpected(&payload_root, "", &expected_paths)?;

    let report = BackupVerifyReport {
        backup_dir: backup_dir.to_path_buf(),
        schema_version: manifest.schema_version,
        m3_version: manifest.m3_version.clone(),
        created_at_ms: manifest.created_at_ms,
        verified_files: manifest.files.len(),
        total_bytes: manifest.total_bytes,
    };
    Ok((report, manifest))
}

/// Verify backup manifest schema, every file's existence, byte size, and SHA-256 digest,
/// and reject symlinks, path traversal, or unexpected files.
pub fn verify_workspace_backup(backup_dir: &Path) -> Result<BackupVerifyReport> {
    let (report, _) = verify_backup_and_load_manifest(backup_dir)?;
    Ok(report)
}

fn stage_backup_files(
    backup_dir: &Path,
    manifest: &BackupManifest,
    staging_root: &Path,
) -> Result<()> {
    fs::create_dir_all(staging_root)
        .with_context(|| format!("create restore staging dir {}", staging_root.display()))?;
    let payload_root = backup_dir.join(BACKUP_PAYLOAD_DIR);
    for entry in &manifest.files {
        let clean_rel = validate_relative_path(&entry.relative_path)?;
        let file_meta =
            check_no_symlink_components(&payload_root, &clean_rel).with_context(|| {
                format!(
                    "backup file `{}` changed during staging",
                    entry.relative_path
                )
            })?;
        ensure!(
            file_meta.is_file(),
            "backup payload entry `{}` is no longer a regular file during staging",
            entry.relative_path
        );
        let bytes = fs::read(payload_root.join(&clean_rel))
            .with_context(|| format!("read verified backup file `{}`", entry.relative_path))?;
        let actual_len = bytes.len() as u64;
        ensure!(
            actual_len == entry.byte_len,
            "byte length mismatch during restore staging for `{}`: manifest={}, actual={}",
            entry.relative_path,
            entry.byte_len,
            actual_len
        );
        let actual_sha = sha256_hex(&bytes);
        ensure!(
            actual_sha == entry.sha256,
            "SHA-256 mismatch during restore staging for `{}`: manifest={}, actual={}",
            entry.relative_path,
            entry.sha256,
            actual_sha
        );
        write_atomic(&staging_root.join(&clean_rel), &bytes)?;
    }
    Ok(())
}

fn swap_protected_subtrees(staging_root: &Path, target_root: &Path) -> Result<()> {
    for rel_prefix in PROTECTED_PREFIXES {
        ensure_no_symlink_on_target_prefix(target_root, rel_prefix)?;
    }
    let target_name = target_root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace");
    let rollback_root =
        atomic_temp_path(&target_root.with_file_name(format!("{target_name}.restore-rollback")));
    fs::create_dir_all(&rollback_root)
        .with_context(|| format!("create rollback staging dir {}", rollback_root.display()))?;

    struct SwappedSubtree {
        target_path: PathBuf,
        rollback_path: Option<PathBuf>,
        placed_new: bool,
    }

    let mut swapped: Vec<SwappedSubtree> = Vec::new();
    let swap_res = (|| -> Result<()> {
        for (idx, rel_prefix) in PROTECTED_PREFIXES.iter().enumerate() {
            let target_sub = target_root.join(rel_prefix);
            let staged_sub = staging_root.join(rel_prefix);
            let rollback_slot = rollback_root.join(format!("slot-{idx}"));

            let moved_old = if fs::symlink_metadata(&target_sub).is_ok() {
                fs::rename(&target_sub, &rollback_slot).with_context(|| {
                    format!(
                        "move existing {} to rollback slot before restore",
                        target_sub.display()
                    )
                })?;
                Some(rollback_slot)
            } else {
                None
            };

            let placed_new = if staged_sub.exists() {
                if let Some(parent) = target_sub.parent() {
                    fs::create_dir_all(parent).with_context(|| {
                        format!("create parent directory for {}", target_sub.display())
                    })?;
                }
                if let Err(err) = fs::rename(&staged_sub, &target_sub) {
                    if let Some(ref rb) = moved_old {
                        let _ = fs::rename(rb, &target_sub);
                    }
                    return Err(err).with_context(|| {
                        format!("publish restored subtree to {}", target_sub.display())
                    });
                }
                true
            } else {
                false
            };

            swapped.push(SwappedSubtree {
                target_path: target_sub,
                rollback_path: moved_old,
                placed_new,
            });
        }
        Ok(())
    })();

    if let Err(err) = swap_res {
        for item in swapped.into_iter().rev() {
            if item.placed_new {
                let _ = fs::remove_dir_all(&item.target_path);
            }
            if let Some(rb) = item.rollback_path {
                let _ = fs::rename(&rb, &item.target_path);
            }
        }
        let _ = fs::remove_dir_all(&rollback_root);
        return Err(err);
    }

    let _ = fs::remove_dir_all(&rollback_root);
    Ok(())
}

/// Restore a verified workspace backup into `target_root`.
///
/// Always performs full manifest & SHA-256 verification before touching `target_root`.
/// In [`RestoreMode::IntoCopy`] (default), requires `target_root` to be non-existent or empty.
/// In [`RestoreMode::ReplaceExisting`], saves a verified pre-restore safety snapshot alongside
/// `target_root`, stages the restored files in a sibling directory, and atomically swaps protected
/// subtrees with rollback on error.
pub fn restore_workspace_backup(
    backup_dir: &Path,
    target_root: &Path,
    mode: RestoreMode,
) -> Result<BackupRestoreReport> {
    let (verified, manifest) = verify_backup_and_load_manifest(backup_dir)?;

    match mode {
        RestoreMode::IntoCopy => {
            let existed_empty = ensure_dir_is_absent_or_empty(target_root, "restore target copy")?;
            if let Some(parent) = target_root.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent).with_context(|| {
                    format!("create parent directory for {}", target_root.display())
                })?;
            }
            let staging_root = atomic_temp_path(target_root);
            if let Err(err) = stage_backup_files(backup_dir, &manifest, &staging_root) {
                let _ = fs::remove_dir_all(&staging_root);
                return Err(err);
            }
            if existed_empty && let Err(err) = fs::remove_dir(target_root) {
                let _ = fs::remove_dir_all(&staging_root);
                return Err(err).with_context(|| {
                    format!(
                        "remove empty restore target {} before atomic publish",
                        target_root.display()
                    )
                });
            }
            if let Err(err) = fs::rename(&staging_root, target_root) {
                let _ = fs::remove_dir_all(&staging_root);
                return Err(err).with_context(|| {
                    format!("publish restored workspace to {}", target_root.display())
                });
            }
            Ok(BackupRestoreReport {
                backup_dir: backup_dir.to_path_buf(),
                target_root: target_root.to_path_buf(),
                mode,
                restored_files: verified.verified_files,
                restored_bytes: verified.total_bytes,
                safety_snapshot_dir: None,
            })
        }
        RestoreMode::ReplaceExisting => {
            if let Ok(meta) = fs::symlink_metadata(target_root) {
                ensure!(
                    !meta.file_type().is_symlink() && meta.is_dir(),
                    "restore target {} must be a real directory",
                    target_root.display()
                );
            } else {
                fs::create_dir_all(target_root)
                    .with_context(|| format!("create restore target {}", target_root.display()))?;
            }
            let canon_target = fs::canonicalize(target_root).with_context(|| {
                format!("canonicalize restore target {}", target_root.display())
            })?;
            for rel_prefix in PROTECTED_PREFIXES {
                ensure_no_symlink_on_target_prefix(&canon_target, rel_prefix)?;
            }

            let target_paths = WorkspacePaths::from_root(canon_target.clone());
            let has_existing_protected = fs::symlink_metadata(&target_paths.workbench_dir).is_ok()
                || fs::symlink_metadata(target_paths.lake_preserved_raw_sec_dir()).is_ok();
            let safety_snapshot_dir = if has_existing_protected {
                let target_name = canon_target
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("workspace");
                let snap_dir = atomic_temp_path(
                    &canon_target.with_file_name(format!("{target_name}.pre-restore-{}", now_ms())),
                );
                let snap_report = create_workspace_backup(&target_paths, &snap_dir)
                    .context("create pre-restore safety snapshot")?;
                if snap_report.skipped_symlinks > 0 {
                    let _ = fs::remove_dir_all(&snap_dir);
                    bail!(
                        "refusing in-place restore: target workspace contains {} symlink(s) inside protected directories that cannot be captured in the pre-restore safety snapshot",
                        snap_report.skipped_symlinks
                    );
                }
                Some(snap_dir)
            } else {
                None
            };

            let staging_root = atomic_temp_path(&canon_target);
            if let Err(err) = stage_backup_files(backup_dir, &manifest, &staging_root) {
                let _ = fs::remove_dir_all(&staging_root);
                return Err(err);
            }
            let swap_res = swap_protected_subtrees(&staging_root, &canon_target);
            let _ = fs::remove_dir_all(&staging_root);
            swap_res?;

            Ok(BackupRestoreReport {
                backup_dir: backup_dir.to_path_buf(),
                target_root: canon_target,
                mode,
                restored_files: verified.verified_files,
                restored_bytes: verified.total_bytes,
                safety_snapshot_dir,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_test_dir(label: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "m3-backup-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ))
    }

    fn seed_sample_workspace(root: &Path) -> Result<WorkspacePaths> {
        let paths = WorkspacePaths::from_root(root.to_path_buf());
        fs::create_dir_all(paths.dossiers_dir())?;
        fs::create_dir_all(paths.workbench_dir.join("memos"))?;
        fs::create_dir_all(paths.lake_preserved_raw_sec_dir())?;
        fs::create_dir_all(paths.data_dir.join("computed"))?;

        fs::write(
            paths.watchlist_path(),
            br#"{"schema_version":1,"companies":[{"ticker":"COST","bucket":"core"}]}"#,
        )?;
        fs::write(
            paths.dossier_path("COST"),
            br#"{"ticker":"COST","human_judgment":{"my_stance":"Own at right price"}}"#,
        )?;
        fs::write(
            paths.workbench_dir.join("memos/COST.md"),
            b"# COST Memo\n\n## Human Notes\nMembership renewal > 90%.\n",
        )?;
        fs::write(
            paths.journal_path(),
            br#"{"schema_version":1,"entries":[{"id":"e1","ticker":"COST","action":"wait"}]}"#,
        )?;
        fs::write(
            paths
                .lake_preserved_raw_sec_dir()
                .join("CIK0000909832-2026.json"),
            br#"{"cik":"0000909832","facts":{"us-gaap":{}}}"#,
        )?;
        // Rebuildable cache file that must NOT be included in protected backup.
        fs::write(
            paths.data_dir.join("computed/COST.json"),
            br#"{"cached":true}"#,
        )?;
        Ok(paths)
    }

    #[test]
    fn backup_verify_and_restore_into_copy_matches_sha256_byte_for_byte() -> Result<()> {
        let base = temp_test_dir("happy");
        let src_root = base.join("src-ws");
        let backup_dir = base.join("backup-v1");
        let copy_root = base.join("restored-copy");

        let src_paths = seed_sample_workspace(&src_root)?;
        let created = create_workspace_backup(&src_paths, &backup_dir)?;
        assert_eq!(created.file_count, 5);
        assert_eq!(
            created.manifest.schema_version,
            BACKUP_MANIFEST_SCHEMA_VERSION
        );
        assert_eq!(created.skipped_symlinks, 0);

        let verified = verify_workspace_backup(&backup_dir)?;
        assert_eq!(verified.verified_files, 5);
        assert_eq!(verified.total_bytes, created.total_bytes);

        let restored = restore_workspace_backup(&backup_dir, &copy_root, RestoreMode::IntoCopy)?;
        assert_eq!(restored.restored_files, 5);
        assert_eq!(restored.restored_bytes, created.total_bytes);
        assert!(restored.safety_snapshot_dir.is_none());

        for entry in &created.manifest.files {
            let src_bytes = fs::read(src_root.join(&entry.relative_path))?;
            let dst_bytes = fs::read(copy_root.join(&entry.relative_path))?;
            assert_eq!(src_bytes, dst_bytes, "mismatch on {}", entry.relative_path);
            assert_eq!(sha256_hex(&dst_bytes), entry.sha256);
        }
        // Rebuildable cache was excluded from backup.
        assert!(!copy_root.join("data/munger/computed/COST.json").exists());

        let _ = fs::remove_dir_all(&base);
        Ok(())
    }

    #[test]
    fn tampered_file_or_corrupt_manifest_fails_verify_and_leaves_target_untouched() -> Result<()> {
        let base = temp_test_dir("tamper");
        let src_root = base.join("src-ws");
        let backup_dir = base.join("backup-v1");
        let existing_target = base.join("existing-ws");

        let src_paths = seed_sample_workspace(&src_root)?;
        create_workspace_backup(&src_paths, &backup_dir)?;

        // Seed an existing target workspace with sentinel content.
        let target_paths = WorkspacePaths::from_root(existing_target.clone());
        fs::create_dir_all(&target_paths.workbench_dir)?;
        let sentinel = br#"{"sentinel":"must-remain-untouched"}"#;
        fs::write(target_paths.watchlist_path(), sentinel)?;

        // Case 1: Tamper a single byte in a backed-up file.
        let backed_watchlist = backup_dir.join("files/workbench/watchlist.json");
        let mut bytes = fs::read(&backed_watchlist)?;
        bytes[0] ^= 0xFF;
        fs::write(&backed_watchlist, &bytes)?;

        let verify_err = verify_workspace_backup(&backup_dir).err();
        assert!(verify_err.is_some());
        assert!(
            verify_err
                .map(|e| e.to_string())
                .unwrap_or_default()
                .contains("SHA-256 mismatch")
        );
        let restore_err =
            restore_workspace_backup(&backup_dir, &existing_target, RestoreMode::ReplaceExisting);
        assert!(restore_err.is_err());
        assert_eq!(fs::read(target_paths.watchlist_path())?, sentinel);

        // Case 2: Corrupt manifest.json directly.
        fs::write(backup_dir.join(BACKUP_MANIFEST_FILE), b"{not valid json")?;
        assert!(verify_workspace_backup(&backup_dir).is_err());
        assert!(
            restore_workspace_backup(&backup_dir, &existing_target, RestoreMode::ReplaceExisting)
                .is_err()
        );
        assert_eq!(fs::read(target_paths.watchlist_path())?, sentinel);

        let _ = fs::remove_dir_all(&base);
        Ok(())
    }

    #[test]
    fn replace_existing_creates_verified_safety_snapshot_and_updates_target() -> Result<()> {
        let base = temp_test_dir("replace");
        let src_root = base.join("src-ws");
        let backup_dir = base.join("backup-v1");
        let target_root = base.join("live-ws");

        let src_paths = seed_sample_workspace(&src_root)?;
        create_workspace_backup(&src_paths, &backup_dir)?;

        let target_paths = WorkspacePaths::from_root(target_root.clone());
        fs::create_dir_all(&target_paths.workbench_dir)?;
        let old_watchlist = br#"{"schema_version":1,"companies":[{"ticker":"OLD"}]}"#;
        fs::write(target_paths.watchlist_path(), old_watchlist)?;

        let report =
            restore_workspace_backup(&backup_dir, &target_root, RestoreMode::ReplaceExisting)?;
        assert_eq!(report.mode, RestoreMode::ReplaceExisting);
        assert_eq!(report.restored_files, 5);
        assert_eq!(
            fs::read(target_paths.watchlist_path())?,
            fs::read(src_paths.watchlist_path())?
        );

        let snap_dir = report
            .safety_snapshot_dir
            .context("expected pre-restore safety snapshot")?;
        let snap_verified = verify_workspace_backup(&snap_dir)?;
        assert_eq!(snap_verified.verified_files, 1);
        assert_eq!(
            fs::read(snap_dir.join("files/workbench/watchlist.json"))?,
            old_watchlist
        );

        let _ = fs::remove_dir_all(&base);
        Ok(())
    }

    #[test]
    fn manifest_path_traversal_and_unexpected_files_are_rejected() -> Result<()> {
        let base = temp_test_dir("traversal");
        let backup_dir = base.join("evil-backup");
        fs::create_dir_all(backup_dir.join(BACKUP_PAYLOAD_DIR))?;

        let evil_payload = b"evil";
        let manifest = BackupManifest {
            schema_version: BACKUP_MANIFEST_SCHEMA_VERSION,
            created_at_ms: now_ms(),
            m3_version: "0.6.1".to_owned(),
            total_bytes: evil_payload.len() as u64,
            files: vec![BackupFileEntry {
                relative_path: "../evil.json".to_owned(),
                byte_len: evil_payload.len() as u64,
                sha256: sha256_hex(evil_payload),
            }],
        };
        write_json_atomic(&backup_dir.join(BACKUP_MANIFEST_FILE), &manifest)?;

        let err = verify_workspace_backup(&backup_dir)
            .err()
            .context("path traversal must be rejected")?;
        assert!(err.to_string().contains("path traversal"));
        assert!(
            restore_workspace_backup(&backup_dir, &base.join("target"), RestoreMode::IntoCopy)
                .is_err()
        );
        assert!(!base.join("target").exists());

        // Unexpected extra file inside a valid backup must also be rejected.
        let src_root = base.join("src-ws");
        let valid_backup = base.join("valid-backup");
        let src_paths = seed_sample_workspace(&src_root)?;
        create_workspace_backup(&src_paths, &valid_backup)?;
        fs::write(valid_backup.join("files/workbench/rogue.json"), b"{}")?;
        let extra_err = verify_workspace_backup(&valid_backup)
            .err()
            .context("unexpected file must be rejected")?;
        assert!(extra_err.to_string().contains("unexpected file"));

        let _ = fs::remove_dir_all(&base);
        Ok(())
    }

    #[test]
    fn nested_recursive_dest_non_canonical_manifest_and_target_symlinks_are_rejected() -> Result<()>
    {
        let base = temp_test_dir("edge-cases");
        let src_root = base.join("src-ws");
        let src_paths = seed_sample_workspace(&src_root)?;

        // 1. Nested non-existent destination inside protected workbench/ must be rejected.
        let nested_dest = src_paths.workbench_dir.join("backups/2026/v1");
        let nested_err = create_workspace_backup(&src_paths, &nested_dest)
            .err()
            .context("nested destination inside workbench must be rejected")?;
        assert!(nested_err.to_string().contains("must not be inside"));
        assert!(!src_paths.workbench_dir.join("backups").exists());

        // 2. Non-canonical duplicate manifest paths (`workbench//watchlist.json`) must be rejected.
        let backup_dir = base.join("dup-backup");
        let created = create_workspace_backup(&src_paths, &backup_dir)?;
        let mut bad_manifest = created.manifest.clone();
        let wl = bad_manifest
            .files
            .iter()
            .find(|f| f.relative_path == "workbench/watchlist.json")
            .cloned()
            .context("expected watchlist entry")?;
        bad_manifest.total_bytes += wl.byte_len;
        bad_manifest.files.push(BackupFileEntry {
            relative_path: "workbench//watchlist.json".to_owned(),
            byte_len: wl.byte_len,
            sha256: wl.sha256,
        });
        write_json_atomic(&backup_dir.join(BACKUP_MANIFEST_FILE), &bad_manifest)?;
        let canon_err = verify_workspace_backup(&backup_dir)
            .err()
            .context("non-canonical manifest path must be rejected")?;
        assert!(canon_err.to_string().contains("canonical POSIX form"));

        // 3. Broken symlink at target protected subtree must be rejected by ReplaceExisting.
        #[cfg(unix)]
        {
            let clean_backup = base.join("clean-backup");
            create_workspace_backup(&src_paths, &clean_backup)?;
            let symlink_target = base.join("symlink-ws");
            fs::create_dir_all(&symlink_target)?;
            std::os::unix::fs::symlink(
                base.join("nonexistent-target"),
                symlink_target.join("workbench"),
            )?;
            let sym_err = restore_workspace_backup(
                &clean_backup,
                &symlink_target,
                RestoreMode::ReplaceExisting,
            )
            .err()
            .context("broken symlink at workbench must be rejected")?;
            assert!(sym_err.to_string().contains("symlink"));

            // 4. Target workspace containing a nested symlink inside workbench/ must be rejected
            // by ReplaceExisting because the pre-restore safety snapshot would be incomplete.
            let nested_sym_target = base.join("nested-symlink-ws");
            fs::create_dir_all(nested_sym_target.join("workbench"))?;
            let sentinel = br#"{"sentinel":"nested-symlink-intact"}"#;
            fs::write(nested_sym_target.join("workbench/watchlist.json"), sentinel)?;
            let external_note = base.join("external-note.md");
            fs::write(&external_note, b"# external note")?;
            std::os::unix::fs::symlink(
                &external_note,
                nested_sym_target.join("workbench/linked-note.md"),
            )?;
            let incomplete_err = restore_workspace_backup(
                &clean_backup,
                &nested_sym_target,
                RestoreMode::ReplaceExisting,
            )
            .err()
            .context("incomplete safety snapshot with nested symlink must be rejected")?;
            assert!(incomplete_err.to_string().contains("symlink"));
            assert_eq!(
                fs::read(nested_sym_target.join("workbench/watchlist.json"))?,
                sentinel
            );
            assert!(
                fs::symlink_metadata(nested_sym_target.join("workbench/linked-note.md"))?
                    .file_type()
                    .is_symlink()
            );
        }

        let _ = fs::remove_dir_all(&base);
        Ok(())
    }

    #[test]
    fn legacy_duckdb_and_research_store_survive_backup_verify_and_restore_copy() -> Result<()> {
        use crate::UiLang;
        use crate::durable_research;
        use crate::lake::LakeDb;
        use crate::proactive::{self, BriefingPeriod, CircleBriefing};
        use rust_decimal::Decimal;

        let base = temp_test_dir("durable-research");
        let src_root = base.join("src-ws");
        let backup_dir = base.join("backup-durable");
        let copy_root = base.join("restored-copy");

        let src_paths = seed_sample_workspace(&src_root)?;
        let now = now_ms();
        {
            let db = LakeDb::open(&src_paths)?;
            // Seed legacy pre-P0-02 rows directly into DuckDB tables (not workbench/research_store/).
            db.conn.execute(
                "INSERT INTO research_runs (
                    run_id, ticker, trigger, focus, model, input_tokens, output_tokens,
                    cost_usd, started_at_ms, finished_at_ms, status, error, memo_path,
                    perspectives_json, citations_json
                 ) VALUES ('run-cost-backup-1', 'COST', 'cli', 'Membership moat', 'test-model',
                           4000, 1000, '0.25', ?, ?, 'completed', NULL,
                           'workbench/memos/COST.md', '[]', '[]')",
                duckdb::params![i64::try_from(now)?, i64::try_from(now + 1_000)?],
            )?;

            let briefing = CircleBriefing {
                briefing_id: "daily-2026-12-14".to_owned(),
                period: BriefingPeriod::Daily,
                period_key: "2026-12-14".to_owned(),
                generated_at_ms: now,
                lang: UiLang::En,
                is_quiet: false,
                pending_verification_count: 0,
                headline: "1 Watchdog Item".to_owned(),
                executive_summary: Some("COST renewal rate intact.".to_owned()),
                summary_tokens_used: 320,
                summary_cost_usd: Decimal::new(4, 2),
                strike_radar: Vec::new(),
                filing_deltas: Vec::new(),
                watchdog_hits: Vec::new(),
            };
            proactive::upsert_circle_briefing(&db.conn, &briefing)?;
        }

        let store_dir = durable_research::research_store_dir(&src_paths);
        if store_dir.exists() {
            fs::remove_dir_all(&store_dir)?;
        }
        assert!(!store_dir.exists());

        let created = create_workspace_backup(&src_paths, &backup_dir)?;
        assert!(
            created
                .manifest
                .files
                .iter()
                .any(|f| f.relative_path == "workbench/research_store/research_runs.json")
        );
        verify_workspace_backup(&backup_dir)?;

        restore_workspace_backup(&backup_dir, &copy_root, RestoreMode::IntoCopy)?;
        let copy_paths = WorkspacePaths::from_root(copy_root.clone());
        assert!(!copy_paths.lake_db_path().exists());

        let runs = durable_research::list_research_runs(&copy_paths, None, Some("COST"), 10)?;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run_id, "run-cost-backup-1");
        assert_eq!(runs[0].cost_usd, Decimal::new(25, 2));

        let usage = durable_research::monthly_budget_usage(&copy_paths, None, now)?;
        assert_eq!(usage.total_input_tokens, 4_000);
        assert_eq!(usage.total_output_tokens, 1_000);
        assert_eq!(usage.total_cost_usd, Decimal::new(25, 2));

        let restored_briefing = durable_research::latest_circle_briefing(
            &copy_paths,
            None,
            Some(BriefingPeriod::Daily),
        )?
        .context("expected restored daily briefing")?;
        assert_eq!(restored_briefing.briefing_id, "daily-2026-12-14");
        assert_eq!(
            durable_research::count_briefing_summaries_since(&copy_paths, None, 0)?,
            1
        );

        // Corrupt m3.duckdb must abort backup rather than silently creating an incomplete bundle.
        let corrupt_root = base.join("corrupt-ws");
        let corrupt_paths = seed_sample_workspace(&corrupt_root)?;
        fs::create_dir_all(corrupt_paths.lake_dir())?;
        fs::write(corrupt_paths.lake_db_path(), b"not-a-valid-duckdb-file")?;
        let corrupt_dest = base.join("corrupt-backup");
        let corrupt_err = create_workspace_backup(&corrupt_paths, &corrupt_dest)
            .err()
            .context("corrupt m3.duckdb must fail backup")?;
        assert!(corrupt_err.to_string().contains("incomplete backup"));
        assert!(!corrupt_dest.exists());

        let _ = fs::remove_dir_all(&base);
        Ok(())
    }
}

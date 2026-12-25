use super::parse::{match_cik_json_entry, parse_canonical_tickers_exchange};
use super::sic::read_zip_entry_bounded;
use super::*;

pub(super) fn sec_http_client_with_timeout(timeout_secs: u64) -> Result<Client> {
    Client::builder()
        .user_agent(edgar::sec_user_agent())
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .context("failed to build SEC HTTP client")
}

pub(super) struct ConditionalFetchSpec<'a> {
    pub(super) url: &'a str,
    pub(super) dest_path: &'a Path,
    pub(super) watermark_key: &'a str,
    pub(super) cached_wm: Option<&'a SyncWatermark>,
    pub(super) now_ms: u64,
    pub(super) force_download: bool,
    pub(super) record_integrity_cursor: bool,
}

pub(super) struct StagedTempFile(Option<PathBuf>);

impl StagedTempFile {
    pub(super) fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    pub(super) fn as_path(&self) -> Option<&Path> {
        self.0.as_deref()
    }
}

impl Drop for StagedTempFile {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

pub(super) enum StagedSecFetch {
    NotModified,
    Unavailable,
    Downloaded {
        tmp_file: StagedTempFile,
        watermark: SyncWatermark,
    },
}

impl StagedSecFetch {
    pub(super) fn active_path<'a>(&'a self, dest_path: &'a Path) -> &'a Path {
        match self {
            Self::Downloaded { tmp_file, .. } => tmp_file.as_path().unwrap_or(dest_path),
            Self::NotModified | Self::Unavailable => dest_path,
        }
    }
}

pub(super) fn link_or_copy_file(src: &Path, dst: &Path) -> Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::hard_link(src, dst).is_err() {
        fs::copy(src, dst)
            .with_context(|| format!("copy {} -> {}", src.display(), dst.display()))?;
    }
    Ok(())
}

pub(super) fn same_inode_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) {
            return ma.is_file() && mb.is_file() && ma.dev() == mb.dev() && ma.ino() == mb.ino();
        }
    }
    let _ = (a, b);
    false
}

pub(super) fn atomic_link_or_copy_replace(src: &Path, dest: &Path) -> Result<()> {
    if same_inode_file(src, dest) {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = store::atomic_temp_path(dest);
    let _ = fs::remove_file(&tmp);
    if let Err(err) = link_or_copy_file(src, &tmp).and_then(|_| {
        fs::rename(&tmp, dest).with_context(|| {
            format!(
                "atomic link replace {} -> {}",
                src.display(),
                dest.display()
            )
        })
    }) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

pub(super) fn sec_sync_process_mutex_for(dir: &Path) -> &'static Mutex<()> {
    static MAP: OnceLock<Mutex<HashMap<PathBuf, &'static Mutex<()>>>> = OnceLock::new();
    let map = MAP.get_or_init(|| Mutex::new(HashMap::new()));
    let key = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(key)
        .or_insert_with(|| Box::leak(Box::new(Mutex::new(()))))
}

#[allow(dead_code)]
pub(super) struct SecSyncLockGuard {
    pub(super) _file_lock: File,
    pub(super) _thread_guard: MutexGuard<'static, ()>,
}

pub(super) fn acquire_sec_sync_lock(paths: &WorkspacePaths) -> Result<SecSyncLockGuard> {
    let raw_sec_dir = paths.lake_raw_sec_dir();
    fs::create_dir_all(&raw_sec_dir)
        .with_context(|| format!("create SEC raw dir {} for sync lock", raw_sec_dir.display()))?;
    let proc_mtx = sec_sync_process_mutex_for(&raw_sec_dir);
    let thread_guard = proc_mtx.lock().unwrap_or_else(|e| e.into_inner());
    let lock_path = raw_sec_dir.join(".sync.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open SEC sync lock {}", lock_path.display()))?;
    file.lock()
        .with_context(|| format!("acquire exclusive SEC sync lock {}", lock_path.display()))?;
    Ok(SecSyncLockGuard {
        _file_lock: file,
        _thread_guard: thread_guard,
    })
}

pub(crate) fn is_valid_gen_dir_name(name: &str) -> bool {
    name.starts_with("gen-")
        && name.len() > "gen-".len()
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(super) fn read_manifest_gen_id(paths: &WorkspacePaths) -> Result<Option<String>> {
    let manifest_path = paths.lake_raw_sec_manifest_path();
    match fs::symlink_metadata(&manifest_path) {
        Ok(_) => {
            let manifest =
                store::read_json::<SecInputManifest>(&manifest_path).with_context(|| {
                    format!(
                        "failed to read/parse SEC input manifest {}",
                        manifest_path.display()
                    )
                })?;
            let id_trimmed = manifest.generation_id.trim();
            let trimmed = manifest.generation_dir.trim();
            ensure!(
                is_valid_gen_dir_name(trimmed) && id_trimmed == trimmed,
                "invalid or mismatched SEC input manifest generation (id={id_trimmed:?}, dir={trimmed:?}) in {}",
                manifest_path.display()
            );
            Ok(Some(trimmed.to_owned()))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| {
            format!(
                "failed to inspect SEC input manifest {}",
                manifest_path.display()
            )
        }),
    }
}

pub(super) fn read_live_db_sec_input_gen(paths: &WorkspacePaths) -> Result<Option<String>> {
    let db_path = paths.lake_db_path();
    match fs::symlink_metadata(&db_path) {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| {
                format!("failed to inspect DuckDB lakehouse {}", db_path.display())
            });
        }
    }
    let Some(db) = LakeDb::open_read_only_if_exists(paths)
        .context("failed to open DuckDB lakehouse while reading active SEC input generation")?
    else {
        return Ok(None);
    };
    let Some(raw) = db
        .read_sec_input_generation()
        .context("failed to read DuckDB SEC input generation watermark")?
    else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    ensure!(
        is_valid_gen_dir_name(trimmed),
        "invalid DuckDB SEC input generation watermark {trimmed:?}"
    );
    Ok(Some(trimmed.to_owned()))
}

pub(super) fn try_acquire_exclusive_lock(lock_path: &Path) -> Option<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .or_else(|_| File::open(lock_path))
        .ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(_) => None,
    }
}

pub(super) fn remove_dir_under_exclusive_lock(
    gens_dir: &Path,
    dir: &Path,
    name: &str,
    lock_name: &str,
) {
    let Some(_excl_lock) = try_acquire_exclusive_lock(&dir.join(lock_name)) else {
        return;
    };
    let trash_path = gens_dir.join(format!(".deleting-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&trash_path);
    if fs::rename(dir, &trash_path).is_ok() {
        let _ = fs::remove_dir_all(&trash_path);
    }
}

pub(super) fn sec_gen_has_complete_assets(
    gen_dir: &Path,
    source_label: &str,
    gen_id: &str,
) -> Result<()> {
    ensure!(
        gen_dir.is_dir(),
        "{source_label} '{gen_id}' is missing directory at {}; refusing recovery cleanup",
        gen_dir.display()
    );
    let facts_zip = gen_dir.join(COMPANYFACTS_ZIP_FILE);
    let facts_meta = fs::metadata(&facts_zip).with_context(|| {
        format!(
            "{source_label} '{gen_id}' is missing mandatory {} at {}; refusing recovery cleanup",
            COMPANYFACTS_ZIP_FILE,
            facts_zip.display()
        )
    })?;
    ensure!(
        facts_meta.is_file() && facts_meta.len() > 0 && is_valid_zip_file(&facts_zip),
        "{source_label} '{gen_id}' has empty or invalid {} at {}; refusing recovery cleanup",
        COMPANYFACTS_ZIP_FILE,
        facts_zip.display()
    );
    let tickers_path = gen_dir.join(TICKERS_EXCHANGE_FILE);
    let tickers_meta = fs::metadata(&tickers_path).with_context(|| {
        format!(
            "{source_label} '{gen_id}' is missing mandatory {} at {}; refusing recovery cleanup",
            TICKERS_EXCHANGE_FILE,
            tickers_path.display()
        )
    })?;
    ensure!(
        tickers_meta.is_file() && tickers_meta.len() > 0,
        "{source_label} '{gen_id}' has empty or non-file {} at {}; refusing recovery cleanup",
        TICKERS_EXCHANGE_FILE,
        tickers_path.display()
    );
    validate_tickers_exchange_file(&tickers_path, &HashSet::new()).with_context(|| {
        format!(
            "{source_label} '{gen_id}' has invalid {} at {}; refusing recovery cleanup",
            TICKERS_EXCHANGE_FILE,
            tickers_path.display()
        )
    })?;
    Ok(())
}

pub(super) fn ensure_valid_sec_gen_dir(
    gens_dir: &Path,
    gen_id: &str,
    source_label: &str,
) -> Result<PathBuf> {
    let trimmed = gen_id.trim();
    ensure!(
        is_valid_gen_dir_name(trimmed),
        "invalid {source_label} '{trimmed}'; refusing recovery cleanup"
    );
    let gen_dir = gens_dir.join(trimmed);
    sec_gen_has_complete_assets(&gen_dir, source_label, trimmed)?;
    Ok(gen_dir)
}

pub(super) fn cleanup_sec_input_generations(
    paths: &WorkspacePaths,
    gens_dir: &Path,
    extra_keep: &[&str],
) {
    cleanup_sec_input_generations_inner(paths, gens_dir, extra_keep, true);
}

pub(super) fn cleanup_sec_input_generations_inner(
    paths: &WorkspacePaths,
    gens_dir: &Path,
    extra_keep: &[&str],
    prune_unprotected_gens: bool,
) {
    let mut protected: HashSet<String> = HashSet::new();
    if prune_unprotected_gens {
        let Ok(manifest_gen) = read_manifest_gen_id(paths) else {
            return;
        };
        let Ok(db_gen) = read_live_db_sec_input_gen(paths) else {
            return;
        };
        for raw in extra_keep {
            let trimmed = raw.trim();
            if ensure_valid_sec_gen_dir(gens_dir, trimmed, "extra keep SEC input generation")
                .is_err()
            {
                return;
            }
            protected.insert(trimmed.to_owned());
        }
        if let Some(m_gen) = manifest_gen {
            if ensure_valid_sec_gen_dir(gens_dir, &m_gen, "SEC input manifest generation").is_err()
            {
                return;
            }
            protected.insert(m_gen);
        }
        if let Some(db_gen) = db_gen {
            if ensure_valid_sec_gen_dir(gens_dir, &db_gen, "committed SEC input generation")
                .is_err()
            {
                return;
            }
            protected.insert(db_gen);
        }
    }
    let Ok(entries) = fs::read_dir(gens_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !p.is_dir() {
            continue;
        }
        if name.starts_with(".deleting-") {
            let lock_file = if p.join(".stage.lock").is_file() {
                ".stage.lock"
            } else {
                ".gen.lock"
            };
            if let Some(_excl_lock) = try_acquire_exclusive_lock(&p.join(lock_file)) {
                let _ = fs::remove_dir_all(&p);
            }
            continue;
        }
        if name.starts_with(".staging-") {
            remove_dir_under_exclusive_lock(gens_dir, &p, name, ".stage.lock");
            continue;
        }
        if prune_unprotected_gens && name.starts_with("gen-") && !protected.contains(name) {
            remove_dir_under_exclusive_lock(gens_dir, &p, name, ".gen.lock");
        }
    }
}

pub(super) fn publish_sec_input_manifest_and_links(
    paths: &WorkspacePaths,
    gen_id: &str,
    gen_dir: &Path,
    committed_at_ms: u64,
) -> Result<()> {
    let manifest_path = paths.lake_raw_sec_manifest_path();
    let manifest_needs_write = store::read_json::<SecInputManifest>(&manifest_path)
        .ok()
        .is_none_or(|m| m.generation_id != gen_id || m.generation_dir != gen_id);
    if manifest_needs_write {
        let manifest = SecInputManifest {
            schema_version: 1,
            generation_id: gen_id.to_owned(),
            generation_dir: gen_id.to_owned(),
            committed_at_ms,
        };
        store::write_json_atomic(&manifest_path, &manifest)?;
    }
    let top_dir = paths.lake_raw_sec_dir();
    for file_name in [
        TICKERS_EXCHANGE_FILE,
        SUBMISSIONS_ZIP_FILE,
        SIC_MAP_FILE,
        COMPANYFACTS_ZIP_FILE,
    ] {
        let gen_file = gen_dir.join(file_name);
        if gen_file.is_file() {
            atomic_link_or_copy_replace(&gen_file, &top_dir.join(file_name))?;
        }
    }
    Ok(())
}

pub(super) fn resolved_paths_for_gen_dir(gen_id: &str, gen_dir: &Path) -> ResolvedSecInputPaths {
    ResolvedSecInputPaths {
        generation_id: Some(gen_id.to_owned()),
        tickers_path: gen_dir.join(TICKERS_EXCHANGE_FILE),
        submissions_zip_path: gen_dir.join(SUBMISSIONS_ZIP_FILE),
        sic_map_path: gen_dir.join(SIC_MAP_FILE),
        facts_zip_path: gen_dir.join(COMPANYFACTS_ZIP_FILE),
    }
}

#[cfg(test)]
pub(super) fn reconcile_sec_input_generation_on_disk(
    paths: &WorkspacePaths,
    db_input_gen: Option<&str>,
    now_ms: u64,
) -> Result<ResolvedSecInputPaths> {
    let _sync_lock = acquire_sec_sync_lock(paths)?;
    reconcile_sec_input_generation_on_disk_inner(paths, db_input_gen, now_ms, true)
}

pub(super) fn reconcile_sec_input_generation_on_disk_for_sync_locked(
    paths: &WorkspacePaths,
    db_input_gen: Option<&str>,
    now_ms: u64,
) -> Result<ResolvedSecInputPaths> {
    reconcile_sec_input_generation_on_disk_inner(paths, db_input_gen, now_ms, false)
}

pub(super) fn reconcile_sec_input_generation_on_disk_inner(
    paths: &WorkspacePaths,
    db_input_gen: Option<&str>,
    now_ms: u64,
    strict_publish_and_prune: bool,
) -> Result<ResolvedSecInputPaths> {
    let gens_dir = paths.lake_raw_sec_generations_dir();
    let top_dir = paths.lake_raw_sec_dir();
    let ensure_gen_dir_only = |gen_id: &str, source_label: &str| -> Result<PathBuf> {
        let trimmed = gen_id.trim();
        ensure!(
            is_valid_gen_dir_name(trimmed),
            "invalid {source_label} '{trimmed}'; refusing recovery cleanup"
        );
        let gen_dir = gens_dir.join(trimmed);
        ensure!(
            gen_dir.is_dir(),
            "{source_label} '{trimmed}' is missing directory at {}; refusing recovery cleanup",
            gen_dir.display()
        );
        Ok(gen_dir)
    };
    if let Some(raw_db_gen) = db_input_gen {
        let gen_id = raw_db_gen.trim();
        let gen_dir = if strict_publish_and_prune {
            let dir =
                ensure_valid_sec_gen_dir(&gens_dir, gen_id, "committed SEC input generation")?;
            publish_sec_input_manifest_and_links(paths, gen_id, &dir, now_ms)?;
            dir
        } else {
            let dir = ensure_gen_dir_only(gen_id, "committed SEC input generation")?;
            if sec_gen_has_complete_assets(&dir, "committed SEC input generation", gen_id).is_ok() {
                publish_sec_input_manifest_and_links(paths, gen_id, &dir, now_ms)?;
            }
            dir
        };
        cleanup_sec_input_generations_inner(paths, &gens_dir, &[gen_id], strict_publish_and_prune);
        return Ok(resolved_paths_for_gen_dir(gen_id, &gen_dir));
    }
    if let Some(manifest_gen) = read_manifest_gen_id(paths)? {
        let gen_dir = if strict_publish_and_prune {
            ensure_valid_sec_gen_dir(&gens_dir, &manifest_gen, "SEC input manifest generation")?
        } else {
            ensure_gen_dir_only(&manifest_gen, "SEC input manifest generation")?
        };
        cleanup_sec_input_generations_inner(
            paths,
            &gens_dir,
            &[manifest_gen.as_str()],
            strict_publish_and_prune,
        );
        return Ok(resolved_paths_for_gen_dir(&manifest_gen, &gen_dir));
    }
    if let Some(db_gen) = read_live_db_sec_input_gen(paths)? {
        let gen_dir = if strict_publish_and_prune {
            let dir =
                ensure_valid_sec_gen_dir(&gens_dir, &db_gen, "committed SEC input generation")?;
            publish_sec_input_manifest_and_links(paths, &db_gen, &dir, now_ms)?;
            dir
        } else {
            let dir = ensure_gen_dir_only(&db_gen, "committed SEC input generation")?;
            if sec_gen_has_complete_assets(&dir, "committed SEC input generation", &db_gen).is_ok()
            {
                publish_sec_input_manifest_and_links(paths, &db_gen, &dir, now_ms)?;
            }
            dir
        };
        cleanup_sec_input_generations_inner(
            paths,
            &gens_dir,
            &[db_gen.as_str()],
            strict_publish_and_prune,
        );
        return Ok(resolved_paths_for_gen_dir(&db_gen, &gen_dir));
    }
    cleanup_sec_input_generations_inner(paths, &gens_dir, &[], strict_publish_and_prune);
    Ok(ResolvedSecInputPaths {
        generation_id: None,
        tickers_path: top_dir.join(TICKERS_EXCHANGE_FILE),
        submissions_zip_path: top_dir.join(SUBMISSIONS_ZIP_FILE),
        sic_map_path: top_dir.join(SIC_MAP_FILE),
        facts_zip_path: top_dir.join(COMPANYFACTS_ZIP_FILE),
    })
}

pub(super) struct StagedSecGenerationGuard {
    pub(super) generation_id: String,
    pub(super) generation_dir: PathBuf,
    pub(super) staging_dir: PathBuf,
    pub(super) stage_lock: Option<File>,
    pub(super) staged_tickers: StagedSecFetch,
    pub(super) staged_submissions: StagedSecFetch,
    pub(super) staged_facts: StagedSecFetch,
    pub(super) sic_map: HashMap<String, SicInfo>,
    pub(super) active_paths: ResolvedSecInputPaths,
    pub(super) gen_published: bool,
    pub(super) finalized: bool,
}

impl StagedSecGenerationGuard {
    pub(super) fn new(
        paths: &WorkspacePaths,
        generation_id: String,
        staged_tickers: StagedSecFetch,
        staged_submissions: StagedSecFetch,
        staged_facts: StagedSecFetch,
        sic_map: HashMap<String, SicInfo>,
        active_paths: ResolvedSecInputPaths,
    ) -> Self {
        let gens_dir = paths.lake_raw_sec_generations_dir();
        let staging_dir = gens_dir.join(format!(".staging-{generation_id}"));
        let generation_dir = gens_dir.join(&generation_id);
        Self {
            generation_id,
            generation_dir,
            staging_dir,
            stage_lock: None,
            staged_tickers,
            staged_submissions,
            staged_facts,
            sic_map,
            active_paths,
            gen_published: false,
            finalized: false,
        }
    }

    pub(super) fn promote_before_commit(&mut self) -> Result<()> {
        let _ = fs::remove_dir_all(&self.staging_dir);
        fs::create_dir_all(&self.staging_dir).with_context(|| {
            format!(
                "create SEC generation staging dir {}",
                self.staging_dir.display()
            )
        })?;
        let stage_lock_path = self.staging_dir.join(".stage.lock");
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&stage_lock_path)?;
        lock_file.lock()?;
        self.stage_lock = Some(lock_file);
        let stage_asset =
            |staged: &mut StagedSecFetch, active_src: &Path, dst: &Path| -> Result<()> {
                match staged {
                    StagedSecFetch::Downloaded { tmp_file, .. } => {
                        if let Some(tmp_path) = tmp_file.0.take() {
                            fs::rename(&tmp_path, dst).with_context(|| {
                                format!(
                                    "stage downloaded SEC asset {} -> {}",
                                    tmp_path.display(),
                                    dst.display()
                                )
                            })?;
                        }
                    }
                    StagedSecFetch::NotModified => {
                        if active_src.is_file() {
                            link_or_copy_file(active_src, dst)?;
                        }
                    }
                    StagedSecFetch::Unavailable => {}
                }
                Ok(())
            };
        stage_asset(
            &mut self.staged_tickers,
            &self.active_paths.tickers_path,
            &self.staging_dir.join(TICKERS_EXCHANGE_FILE),
        )?;
        stage_asset(
            &mut self.staged_submissions,
            &self.active_paths.submissions_zip_path,
            &self.staging_dir.join(SUBMISSIONS_ZIP_FILE),
        )?;
        stage_asset(
            &mut self.staged_facts,
            &self.active_paths.facts_zip_path,
            &self.staging_dir.join(COMPANYFACTS_ZIP_FILE),
        )?;
        if !self.sic_map.is_empty() {
            store::write_json_atomic(&self.staging_dir.join(SIC_MAP_FILE), &self.sic_map)?;
        } else if self.active_paths.sic_map_path.is_file() {
            link_or_copy_file(
                &self.active_paths.sic_map_path,
                &self.staging_dir.join(SIC_MAP_FILE),
            )?;
        }
        sec_gen_has_complete_assets(
            &self.staging_dir,
            "staged SEC input generation",
            &self.generation_id,
        )?;
        let _ = fs::remove_dir_all(&self.generation_dir);
        let gen_lock_path = self.staging_dir.join(".gen.lock");
        let _ = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&gen_lock_path);
        self.stage_lock = None;
        let _ = fs::remove_file(&stage_lock_path);
        fs::rename(&self.staging_dir, &self.generation_dir).with_context(|| {
            format!(
                "publish immutable SEC input generation {}",
                self.generation_dir.display()
            )
        })?;
        self.gen_published = true;
        Ok(())
    }

    pub(super) fn finalize(mut self, paths: &WorkspacePaths, committed_at_ms: u64) -> Result<()> {
        self.finalized = true;
        publish_sec_input_manifest_and_links(
            paths,
            &self.generation_id,
            &self.generation_dir,
            committed_at_ms,
        )?;
        cleanup_sec_input_generations(
            paths,
            &paths.lake_raw_sec_generations_dir(),
            &[self.generation_id.as_str()],
        );
        Ok(())
    }
}

impl Drop for StagedSecGenerationGuard {
    fn drop(&mut self) {
        self.stage_lock = None;
        if !self.finalized {
            let _ = fs::remove_dir_all(&self.staging_dir);
            if self.gen_published {
                let _ = fs::remove_dir_all(&self.generation_dir);
            }
        }
    }
}

pub(super) fn format_sha256_hex(digest: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(digest.len() * 2);
    for &b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub(super) fn stream_file_len_and_sha256(path: &Path) -> Result<(u64, String)> {
    let file =
        File::open(path).with_context(|| format!("open {} for streaming hash", path.display()))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .with_context(|| format!("read {} for streaming hash", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, format_sha256_hex(&hasher.finalize())))
}

pub(super) struct HashingWriter<W> {
    pub(super) inner: W,
    pub(super) hasher: Sha256,
    pub(super) len: u64,
}

impl<W: io::Write> HashingWriter<W> {
    pub(super) fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            len: 0,
        }
    }

    pub(super) fn finish(self) -> Result<(W, String)> {
        let mut inner = self.inner;
        inner.flush()?;
        let cursor = format!(
            "len={};sha256={}",
            self.len,
            format_sha256_hex(&self.hasher.finalize())
        );
        Ok((inner, cursor))
    }
}

impl<W: io::Write> io::Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.len = self.len.saturating_add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn format_file_integrity_cursor(path: &Path) -> Result<String> {
    let (len, sha) = stream_file_len_and_sha256(path)?;
    Ok(format!("len={len};sha256={sha}"))
}

pub(super) fn verify_file_integrity_cursor(path: &Path, cursor: &str) -> bool {
    let mut exp_len: Option<u64> = None;
    let mut exp_sha: Option<&str> = None;
    for part in cursor.trim().split(';') {
        if let Some(v) = part.strip_prefix("len=") {
            exp_len = v.parse::<u64>().ok();
        } else if let Some(v) = part.strip_prefix("sha256=") {
            exp_sha = (!v.trim().is_empty()).then_some(v.trim());
        }
    }
    let (Some(len), Some(sha)) = (exp_len, exp_sha) else {
        return false;
    };
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() != len {
        return false;
    }
    let Ok((actual_len, actual_sha)) = stream_file_len_and_sha256(path) else {
        return false;
    };
    actual_len == len && actual_sha.eq_ignore_ascii_case(sha)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn fetch_sec_file_staged<V>(
    client: &Client,
    spec: &ConditionalFetchSpec<'_>,
    validate_tmp: V,
) -> Result<StagedSecFetch>
where
    V: FnOnce(&Path) -> Result<()>,
{
    fetch_sec_file_staged_with_progress(client, spec, validate_tmp, &mut |_, _| {})
}

pub(super) fn fetch_sec_file_staged_with_progress<V>(
    client: &Client,
    spec: &ConditionalFetchSpec<'_>,
    validate_tmp: V,
    on_bytes: &mut dyn FnMut(u64, Option<u64>),
) -> Result<StagedSecFetch>
where
    V: FnOnce(&Path) -> Result<()>,
{
    let ConditionalFetchSpec {
        url,
        dest_path,
        watermark_key,
        cached_wm,
        now_ms,
        force_download,
        record_integrity_cursor,
    } = *spec;
    crate::edgar::rate_limit::shared_sec_limiter().acquire();
    let cursor_ok = if record_integrity_cursor {
        cached_wm
            .and_then(|w| w.cursor.as_deref())
            .is_some_and(|c| c.starts_with("len=") && verify_file_integrity_cursor(dest_path, c))
    } else {
        true
    };
    let dest_ready =
        dest_path.is_file() && fs::metadata(dest_path).is_ok_and(|m| m.len() > 0) && cursor_ok;
    let mut req = client.get(url);
    if !force_download
        && dest_ready
        && let Some(wm) = cached_wm
    {
        if let Some(etag) = wm.etag.as_deref().filter(|s| !s.trim().is_empty()) {
            req = req.header("If-None-Match", etag);
        }
        if let Some(lm) = wm.last_modified.as_deref().filter(|s| !s.trim().is_empty()) {
            req = req.header("If-Modified-Since", lm);
        }
    }

    let mut resp = req
        .send()
        .with_context(|| format!("request SEC bulk resource {url}"))?;

    if resp.status() == StatusCode::TOO_MANY_REQUESTS {
        let delay = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::edgar::rate_limit::parse_retry_after_seconds)
            .unwrap_or(crate::edgar::rate_limit::DEFAULT_RETRY_BASE_BACKOFF)
            .min(crate::edgar::rate_limit::DEFAULT_MAX_RETRY_AFTER);
        crate::edgar::rate_limit::shared_sec_limiter().defer_at_least(delay);
    }

    if !force_download && resp.status() == StatusCode::NOT_MODIFIED && dest_ready {
        return Ok(StagedSecFetch::NotModified);
    }

    ensure!(
        resp.status().is_success(),
        "SEC {url} returned HTTP {}",
        resp.status()
    );

    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let last_modified = resp
        .headers()
        .get("last-modified")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let total_bytes = resp.content_length();

    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = store::atomic_temp_path(dest_path);
    let _ = fs::remove_file(&tmp_path);
    let tmp_file = StagedTempFile::new(tmp_path);
    let staged_path = tmp_file
        .as_path()
        .context("missing staged temp file path")?;
    let file =
        File::create(staged_path).with_context(|| format!("create {}", staged_path.display()))?;
    let mut writer = HashingWriter::new(BufWriter::with_capacity(64 * 1024, file));
    let mut buf = vec![0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_emit_bytes: u64 = 0;
    let mut last_emit_at = std::time::Instant::now();
    loop {
        let n = io::Read::read(&mut resp, &mut buf)
            .with_context(|| format!("stream {url} to {}", staged_path.display()))?;
        if n == 0 {
            break;
        }
        io::Write::write_all(&mut writer, &buf[..n])
            .with_context(|| format!("write {url} chunk to {}", staged_path.display()))?;
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded.saturating_sub(last_emit_bytes) >= 2 * 1024 * 1024
            || last_emit_at.elapsed() >= Duration::from_millis(250)
        {
            on_bytes(downloaded, total_bytes);
            last_emit_bytes = downloaded;
            last_emit_at = std::time::Instant::now();
        }
    }
    if downloaded > last_emit_bytes {
        on_bytes(downloaded, total_bytes.or(Some(downloaded)));
    }
    let (inner_writer, streamed_cursor) = writer.finish()?;
    drop(inner_writer);
    validate_tmp(staged_path).with_context(|| format!("validate downloaded payload from {url}"))?;
    let cursor = record_integrity_cursor.then_some(streamed_cursor);

    Ok(StagedSecFetch::Downloaded {
        tmp_file,
        watermark: SyncWatermark {
            source_key: watermark_key.to_owned(),
            cursor,
            etag,
            last_modified,
            synced_at_ms: now_ms,
        },
    })
}

pub(super) fn is_valid_tickers_exchange_file(
    path: &Path,
    prev_all_ciks: &HashSet<String>,
    expected_cursor: Option<&str>,
) -> bool {
    if !path.is_file() {
        return false;
    }
    let Some(cursor) = expected_cursor.filter(|c| c.starts_with("len=")) else {
        return false;
    };
    if !verify_file_integrity_cursor(path, cursor) {
        return false;
    }
    validate_tickers_exchange_file(path, prev_all_ciks).is_ok()
}

pub(super) fn validate_tickers_exchange_file(
    path: &Path,
    prev_all_ciks: &HashSet<String>,
) -> Result<()> {
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let listed = parse_canonical_tickers_exchange(&bytes, &HashMap::new())?;
    ensure!(
        !listed.is_empty(),
        "company_tickers_exchange payload produced zero Nasdaq/NYSE/CBOE listings"
    );
    if prev_all_ciks.len() >= 10 {
        ensure!(
            listed.len() * 100 > prev_all_ciks.len() * 90,
            "company_tickers_exchange payload shrunk to {}/{} of previous universe (<=90%)",
            listed.len(),
            prev_all_ciks.len()
        );
        let retained = listed
            .iter()
            .filter(|c| prev_all_ciks.contains(&c.cik))
            .count();
        ensure!(
            retained * 100 >= prev_all_ciks.len() * 85,
            "company_tickers_exchange payload retained only {retained}/{} previously listed CIKs (<85%)",
            prev_all_ciks.len()
        );
    }
    Ok(())
}

pub(super) fn validate_zip_file(path: &Path) -> Result<()> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    ZipArchive::new(BufReader::new(file))
        .with_context(|| format!("invalid zip {}", path.display()))?;
    Ok(())
}

pub(super) fn validate_parsed_bundle_coverage(
    snapshot: &[UniverseRow],
    annuals: &[LakeAnnualRow],
    ttms: &[LakeTtmRow],
    pre_state: &PreSyncLakeState,
    expected_parsed_active: &HashSet<String>,
) -> Result<()> {
    if pre_state.parsed_ciks.len() >= 10 {
        ensure!(
            expected_parsed_active.len() * 100 >= pre_state.parsed_ciks.len() * 85,
            "SEC active listed universe retained only {}/{} previously parsed companies (<85%), aborting lake replacement",
            expected_parsed_active.len(),
            pre_state.parsed_ciks.len()
        );
    }
    if expected_parsed_active.len() < 10 {
        return Ok(());
    }
    let mut new_annual_ends: HashMap<&str, Vec<String>> = HashMap::new();
    for a in annuals {
        new_annual_ends
            .entry(a.cik.as_str())
            .or_default()
            .push(a.period_end.clone());
    }
    let ttm_ends: HashMap<&str, &str> = ttms
        .iter()
        .map(|t| (t.cik.as_str(), t.period_end.as_str()))
        .collect();
    let retained_parsed = snapshot
        .iter()
        .filter(|r| {
            if !expected_parsed_active.contains(&r.cik) || r.years_of_data == 0 {
                return false;
            }
            if let Some(prev_ends) = pre_state.prev_annual_period_ends.get(&r.cik) {
                let new_ends = new_annual_ends
                    .get(r.cik.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                !edgar::is_annual_period_coverage_regression(
                    prev_ends,
                    pre_state
                        .prev_ttm_period_ends
                        .get(&r.cik)
                        .map(String::as_str),
                    new_ends,
                    ttm_ends.get(r.cik.as_str()).copied(),
                    r.latest_filing_end.as_deref(),
                )
            } else if let Some(prev) = pre_state.prev_parsed_rows.get(&r.cik) {
                !is_issuer_coverage_regression(
                    prev.years_of_data,
                    pre_state.prev_ttm_ciks.contains(&r.cik),
                    prev.latest_filing_end.as_deref(),
                    r.years_of_data,
                    ttm_ends.contains_key(r.cik.as_str()),
                    r.latest_filing_end.as_deref(),
                )
            } else {
                true
            }
        })
        .count();
    ensure!(
        retained_parsed * 100 >= expected_parsed_active.len() * 90,
        "SEC companyfacts parse retained only {retained_parsed}/{} previously parsed active issuers without period-key regression (<90%), aborting lake replacement",
        expected_parsed_active.len()
    );
    Ok(())
}

pub(super) fn validate_companyfacts_zip_tmp(
    path: &Path,
    listed_ciks: &HashSet<String>,
    expected_parsed_ciks: &HashSet<String>,
) -> Result<()> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .with_context(|| format!("invalid companyfacts.zip {}", path.display()))?;
    ensure!(!archive.is_empty(), "companyfacts.zip archive is empty");
    let max_verify_bytes = MAX_FACTS_ENTRY_BYTES.saturating_mul(8);
    let mut verified = 0usize;
    let mut covered_prev = 0usize;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .with_context(|| format!("read zip entry header #{i} in {}", path.display()))?;
        let name = entry
            .name()
            .map(|s| s.into_owned())
            .with_context(|| format!("decode zip entry name #{i} in {}", path.display()))?;
        let cik = match_cik_json_entry(&name);
        let Some(cik) = cik else {
            continue;
        };
        if !listed_ciks.is_empty() && !listed_ciks.contains(&cik) {
            continue;
        }
        ensure!(
            entry.size() <= max_verify_bytes,
            "zip entry {name} uncompressed size {} exceeds safety bound {max_verify_bytes}",
            entry.size()
        );
        let n = io::copy(&mut entry.take(max_verify_bytes + 1), &mut io::sink())
            .with_context(|| format!("corrupt deflate stream or CRC for {name}"))?;
        ensure!(
            n <= max_verify_bytes,
            "zip entry {name} inflated past safety bound {max_verify_bytes}"
        );
        verified += 1;
        if expected_parsed_ciks.contains(&cik) {
            covered_prev += 1;
        }
    }
    if !listed_ciks.is_empty() {
        ensure!(
            verified > 0,
            "companyfacts.zip contained zero listed CIK entries"
        );
    }
    if !expected_parsed_ciks.is_empty() {
        ensure!(
            covered_prev * 100 >= expected_parsed_ciks.len() * 95,
            "companyfacts.zip only covered {covered_prev}/{} previously parsed active issuers (<95%)",
            expected_parsed_ciks.len()
        );
    }
    Ok(())
}

pub(super) fn preserved_raw_issuer_path(
    paths: &WorkspacePaths,
    cik: &str,
    sha256: &str,
) -> PathBuf {
    paths
        .lake_preserved_raw_sec_dir()
        .join(format!("CIK{cik}-{sha256}.json"))
}

pub(super) fn legacy_preserved_raw_issuer_path(paths: &WorkspacePaths, cik: &str) -> PathBuf {
    paths
        .lake_preserved_raw_sec_dir()
        .join(format!("CIK{cik}.json"))
}

pub(super) fn verify_readable_sec_bytes(
    bytes: &[u8],
    expected_sha: Option<&str>,
    cik: &str,
) -> Result<String> {
    ensure!(
        !bytes.is_empty(),
        "raw SEC provenance source for CIK {cik} is empty"
    );
    let actual_sha = edgar::hex_digest(bytes);
    if let Some(exp) = expected_sha.map(str::trim).filter(|s| !s.is_empty()) {
        ensure!(
            actual_sha == exp,
            "raw SEC provenance SHA mismatch for preserved CIK {cik}: expected {exp}, got {actual_sha}"
        );
    }
    let _: serde_json::Value = serde_json::from_slice(bytes)
        .with_context(|| format!("preserved raw SEC source for CIK {cik} is invalid JSON"))?;
    Ok(actual_sha)
}

pub(super) fn try_promote_preserved_from_local_file(
    paths: &WorkspacePaths,
    src_path: &Path,
    cik: &str,
    expected_sha: Option<&str>,
) -> Result<bool> {
    if !src_path.is_file() {
        return Ok(false);
    }
    let Ok(bytes) = fs::read(src_path) else {
        return Ok(false);
    };
    let Ok(actual_sha) = verify_readable_sec_bytes(&bytes, expected_sha, cik) else {
        return Ok(false);
    };
    let dest = preserved_raw_issuer_path(paths, cik, &actual_sha);
    if src_path != dest {
        store::write_atomic(&dest, &bytes).with_context(|| {
            format!(
                "stage preserved raw SEC bytes for CIK {cik} at {}",
                dest.display()
            )
        })?;
    }
    Ok(true)
}

pub(super) fn preserved_sha_already_staged(
    paths: &WorkspacePaths,
    cik: &str,
    expected_sha: Option<&str>,
) -> Result<bool> {
    let norm_exp = expected_sha
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if let Some(ref sha) = norm_exp {
        let sha_path = preserved_raw_issuer_path(paths, cik, sha);
        if try_promote_preserved_from_local_file(paths, &sha_path, cik, Some(sha))? {
            return Ok(true);
        }
        let legacy = legacy_preserved_raw_issuer_path(paths, cik);
        if try_promote_preserved_from_local_file(paths, &legacy, cik, Some(sha))? {
            return Ok(true);
        }
        let raw_sec = paths.sec_raw_path(cik);
        return try_promote_preserved_from_local_file(paths, &raw_sec, cik, Some(sha));
    }

    let preserved_dir = paths.lake_preserved_raw_sec_dir();
    if let Ok(entries) = fs::read_dir(&preserved_dir) {
        let prefix = format!("CIK{cik}-");
        for entry in entries.flatten() {
            let p = entry.path();
            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                && p.is_file()
                && name.starts_with(&prefix)
                && let Some(stem_sha) = name
                    .strip_prefix(&prefix)
                    .and_then(|s| s.strip_suffix(".json"))
                && try_promote_preserved_from_local_file(paths, &p, cik, Some(stem_sha))?
            {
                return Ok(true);
            }
        }
    }
    let legacy = legacy_preserved_raw_issuer_path(paths, cik);
    if try_promote_preserved_from_local_file(paths, &legacy, cik, None)? {
        return Ok(true);
    }
    let raw_sec = paths.sec_raw_path(cik);
    try_promote_preserved_from_local_file(paths, &raw_sec, cik, None)
}

pub(super) fn stage_preserved_raw_issuer_bytes(
    paths: &WorkspacePaths,
    existing_facts_zip: &Path,
    preserved_ciks_with_sha: &HashMap<String, Vec<Option<String>>>,
) -> Result<()> {
    if preserved_ciks_with_sha.is_empty() {
        return Ok(());
    }
    let mut missing_on_disk: HashMap<String, Vec<Option<String>>> = HashMap::new();
    for (cik, expected_shas) in preserved_ciks_with_sha {
        let candidates: &[Option<String>] = if expected_shas.is_empty() {
            &[None]
        } else {
            expected_shas.as_slice()
        };
        let mut needed = Vec::new();
        for sha_opt in candidates {
            if !preserved_sha_already_staged(paths, cik, sha_opt.as_deref())? {
                needed.push(sha_opt.clone());
            }
        }
        if !needed.is_empty() {
            missing_on_disk.insert(cik.clone(), needed);
        }
    }
    if missing_on_disk.is_empty() {
        return Ok(());
    }
    ensure!(
        existing_facts_zip.exists(),
        "cannot publish SEC replacement while {} preserved issuers lack readable raw provenance (active archive {} missing)",
        missing_on_disk.len(),
        existing_facts_zip.display()
    );

    let file = File::open(existing_facts_zip).with_context(|| {
        format!(
            "open active SEC archive {} to preserve {} fallback issuers",
            existing_facts_zip.display(),
            missing_on_disk.len()
        )
    })?;
    let mut archive = ZipArchive::new(BufReader::new(file)).with_context(|| {
        format!(
            "open ZipArchive {} to preserve raw SEC provenance",
            existing_facts_zip.display()
        )
    })?;
    let preserved_dir = paths.lake_preserved_raw_sec_dir();
    fs::create_dir_all(&preserved_dir)?;
    for idx in 0..archive.len() {
        let name = archive
            .name_for_index(idx)
            .with_context(|| {
                format!(
                    "read zip entry header #{idx} in {}",
                    existing_facts_zip.display()
                )
            })?
            .with_context(|| {
                format!(
                    "decode zip entry name #{idx} in {}",
                    existing_facts_zip.display()
                )
            })?
            .into_owned();
        let Some(cik) = match_cik_json_entry(&name) else {
            continue;
        };
        let Some(expected_shas) = missing_on_disk.get(&cik).cloned() else {
            continue;
        };
        let entry = archive
            .by_index(idx)
            .with_context(|| format!("open preserved zip entry {name}"))?;
        let claimed = entry.size();
        let bytes = read_zip_entry_bounded(entry, claimed, MAX_FACTS_ENTRY_BYTES, &cik)
            .map_err(|msg| anyhow::anyhow!(msg))?;
        let mut actual_sha_to_write: Option<String> = None;
        let mut remaining = Vec::new();
        for exp_opt in expected_shas {
            match verify_readable_sec_bytes(&bytes, exp_opt.as_deref(), &cik) {
                Ok(sha) => actual_sha_to_write = Some(sha),
                Err(_) => remaining.push(exp_opt),
            }
        }
        let Some(actual_sha) = actual_sha_to_write else {
            // None of the expected SHAs matched this archive entry; trigger explicit error.
            let first_exp = missing_on_disk
                .get(&cik)
                .and_then(|v| v.first())
                .and_then(|o| o.as_deref());
            verify_readable_sec_bytes(&bytes, first_exp, &cik)?;
            continue;
        };
        let dest = preserved_raw_issuer_path(paths, &cik, &actual_sha);
        store::write_atomic(&dest, &bytes).with_context(|| {
            format!(
                "persist preserved raw SEC bytes for CIK {cik} at {}",
                dest.display()
            )
        })?;
        if remaining.is_empty() {
            missing_on_disk.remove(&cik);
        } else {
            missing_on_disk.insert(cik, remaining);
        }
        if missing_on_disk.is_empty() {
            break;
        }
    }
    ensure!(
        missing_on_disk.is_empty(),
        "cannot publish SEC replacement: missing readable/SHA-verified raw provenance in {} for preserved CIKs {:?}",
        existing_facts_zip.display(),
        missing_on_disk.keys().collect::<Vec<_>>()
    );
    Ok(())
}

pub(crate) fn prune_preserved_raw_issuer_bytes(
    paths: &WorkspacePaths,
    keep_preserved: &HashMap<String, Vec<Option<String>>>,
) -> Result<()> {
    let preserved_dir = paths.lake_preserved_raw_sec_dir();
    if !preserved_dir.exists() {
        return Ok(());
    }
    let snapshot_pinned = crate::evidence_snapshot::referenced_preserved_sec_filenames(paths)
        .context("load evidence-snapshot pinned preserved SEC originals before pruning")?;
    for entry in fs::read_dir(&preserved_dir)
        .with_context(|| format!("read preserved SEC dir {}", preserved_dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if snapshot_pinned.contains(name) {
            continue;
        }
        let Some(stem) = name
            .strip_prefix("CIK")
            .and_then(|s| s.strip_suffix(".json"))
        else {
            continue;
        };
        let (cik, file_sha_opt) = if let Some((c, sha)) = stem.split_once('-') {
            (c, Some(sha))
        } else {
            (stem, None)
        };
        if cik.len() != 10 || !cik.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        let should_keep = match keep_preserved.get(cik) {
            Some(expected_shas) => {
                expected_shas.is_empty()
                    || expected_shas.iter().any(|sha_opt| match sha_opt {
                        Some(expected_sha) => file_sha_opt == Some(expected_sha.as_str()),
                        None => true,
                    })
            }
            None => false,
        };
        if !should_keep {
            fs::remove_file(&path)
                .with_context(|| format!("remove superseded preserved file {}", path.display()))?;
        }
    }
    Ok(())
}

pub(super) fn is_valid_zip_file(path: &Path) -> bool {
    validate_zip_file(path).is_ok()
}

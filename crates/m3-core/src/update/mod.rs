//! Self-update engine, release channel resolution, and verified public GitHub Release downloads.

pub mod channel;
#[cfg(target_os = "macos")]
pub mod install;
pub mod passive_check;
pub mod semver;
#[cfg(test)]
mod tests;

pub use channel::{ReleaseChannel, effective_channel};
pub use passive_check::PassiveUpdateNotice;

/// Granular lifecycle stage emitted during [`run_update_with_progress`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStage {
    Resolving,
    Downloading,
    Verifying,
    Extracting,
    Installing,
    Completed,
}

/// Real-time update progress payload streamed to CLI/desktop UIs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateProgress {
    pub stage: UpdateStage,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    /// Monotonic overall progress fraction in `0.0..=1.0`.
    pub fraction: f32,
}

impl UpdateProgress {
    /// Builds a normalized [`UpdateProgress`] snapshot with monotonic overall progress.
    #[allow(clippy::float_arithmetic)]
    pub fn for_stage(stage: UpdateStage, downloaded_bytes: u64, total_bytes: Option<u64>) -> Self {
        let fraction = match stage {
            UpdateStage::Resolving => 0.05,
            UpdateStage::Downloading => match total_bytes {
                Some(total) if total > 0 => {
                    let ratio = downloaded_bytes.min(total) as f32 / total as f32;
                    0.05 + 0.75 * ratio
                }
                _ => 0.25,
            },
            UpdateStage::Verifying => 0.84,
            UpdateStage::Extracting => 0.90,
            UpdateStage::Installing => 0.96,
            UpdateStage::Completed => 1.0,
        };
        Self {
            stage,
            downloaded_bytes,
            total_bytes,
            fraction,
        }
    }
}

#[cfg(target_os = "macos")]
use anyhow::Context as _;
use anyhow::{Result, bail, ensure};
#[cfg(target_os = "macos")]
use install::{
    InstallLock, SameFsStagingDir, atomic_swap_app_bundle_with_commit, encode_lower_hex,
    extract_and_verify_bundle, is_valid_sha256_hex, preflight_install_targets,
    resolve_cli_link_path, resolve_target_app_bundle,
};
#[cfg(target_os = "macos")]
use passive_check::{LastCheckCache, passive_check_cache_path, write_cache_atomic};
#[cfg(target_os = "macos")]
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read as _;
#[cfg(target_os = "macos")]
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use semver::current_target_triple;
#[cfg(any(target_os = "macos", test))]
use semver::display_tag;
use semver::{is_newer_version, normalize_version_str, parse_semver};

/// Default GitHub owner/repo hosting public M3 releases.
pub const DEFAULT_GITHUB_REPO: &str = "thinksmart-systems/m3";
/// Default public GitHub web base URL hosting Release download endpoints.
pub const DEFAULT_GITHUB_BASE_URL: &str = "https://github.com";

#[cfg(target_os = "macos")]
const MANIFEST_CONNECT_TIMEOUT_SECS: u64 = 10;
#[cfg(target_os = "macos")]
const MANIFEST_TIMEOUT_SECS: u64 = 15;
#[cfg(target_os = "macos")]
const ARCHIVE_CONNECT_TIMEOUT_SECS: u64 = 30;
#[cfg(target_os = "macos")]
const ARCHIVE_MAX_TOTAL_TIMEOUT_SECS: u64 = 600;
#[cfg(target_os = "macos")]
const MAX_GITHUB_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Return the semantic version compiled into this binary.
pub fn current_binary_version() -> &'static str {
    env!("M3_VERSION")
}

/// Return the short version string printed by `m3 -V`.
///
/// Returns [`current_binary_version`] in all normal invocations. When invoked inside an
/// updater or installer staging directory whose sibling `manifest.json` cryptographically binds
/// this exact binary (`binary_sha256`, `commit`, `bundle_id`, matching base SemVer) to a `beta`
/// prerelease archive, returns that archive's prerelease version so pre-existing beta updaters
/// and older `install.sh` copies pass their exact `-V` verification during upgrade to a
/// channel-neutral `M3.app` bundle.
pub fn cli_short_version() -> String {
    match std::env::current_exe() {
        Ok(exe) => {
            resolve_staged_cli_version_for(&exe, current_binary_version(), current_build_commit())
        }
        Err(_) => current_binary_version().to_string(),
    }
}

#[derive(Debug, Deserialize)]
struct StagedManifestHint {
    schema_version: u64,
    version: String,
    channel: String,
    #[serde(default)]
    commit: String,
    #[serde(default)]
    bundle_id: String,
    #[serde(default)]
    binary_sha256: String,
}

const MAX_STAGED_MANIFEST_BYTES: u64 = 64 * 1024;
const EXPECTED_BUNDLE_ID: &str = "systems.thinksmart.m3";

fn is_updater_or_installer_stage_dir(stage_dir: &Path) -> bool {
    let Some(stage_name) = stage_dir.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if stage_name.starts_with(".m3-install-stage.") {
        return true;
    }
    if stage_name == "extract"
        && stage_dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.starts_with(".m3-update-stage-"))
    {
        return true;
    }
    false
}

pub(crate) fn sha256_file_lower_hex(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Some(hex)
}

pub(crate) fn resolve_staged_cli_version_for(
    exe_path: &Path,
    binary_version: &str,
    binary_commit: &str,
) -> String {
    let fallback = || binary_version.to_string();
    let Ok(bin_sv) = parse_semver(binary_version) else {
        return fallback();
    };
    if !bin_sv.pre.is_empty() {
        return fallback();
    }
    let norm_commit = binary_commit.trim();
    if norm_commit.is_empty() {
        return fallback();
    }

    let Some(macos_dir) = exe_path.parent() else {
        return fallback();
    };
    if macos_dir.file_name().and_then(|s| s.to_str()) != Some("MacOS") {
        return fallback();
    }
    let Some(contents_dir) = macos_dir.parent() else {
        return fallback();
    };
    if contents_dir.file_name().and_then(|s| s.to_str()) != Some("Contents") {
        return fallback();
    }
    let Some(bundle_dir) = contents_dir.parent() else {
        return fallback();
    };
    if bundle_dir.file_name().and_then(|s| s.to_str()) != Some("M3.app") {
        return fallback();
    }
    let Some(stage_dir) = bundle_dir.parent() else {
        return fallback();
    };
    if !is_updater_or_installer_stage_dir(stage_dir) {
        return fallback();
    }

    let manifest_path = stage_dir.join("manifest.json");
    let Ok(meta) = std::fs::symlink_metadata(&manifest_path) else {
        return fallback();
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_STAGED_MANIFEST_BYTES {
        return fallback();
    }
    let Ok(bytes) = std::fs::read(&manifest_path) else {
        return fallback();
    };
    let Ok(hint) = serde_json::from_slice::<StagedManifestHint>(&bytes) else {
        return fallback();
    };
    if hint.schema_version != 1
        || hint.bundle_id != EXPECTED_BUNDLE_ID
        || hint.channel != ReleaseChannel::Beta.as_str()
        || !hint.commit.trim().eq_ignore_ascii_case(norm_commit)
    {
        return fallback();
    }
    let Ok(manifest_ver) = normalize_version_str(&hint.version) else {
        return fallback();
    };
    let Ok(manifest_sv) = parse_semver(&manifest_ver) else {
        return fallback();
    };
    if manifest_sv.pre.is_empty()
        || (manifest_sv.major, manifest_sv.minor, manifest_sv.patch)
            != (bin_sv.major, bin_sv.minor, bin_sv.patch)
    {
        return fallback();
    }
    let expected_sha = hint.binary_sha256.trim().to_ascii_lowercase();
    if expected_sha.len() != 64 || !expected_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return fallback();
    }
    let Some(actual_sha) = sha256_file_lower_hex(exe_path) else {
        return fallback();
    };
    if actual_sha != expected_sha {
        return fallback();
    }
    manifest_ver
}

/// Return the long display version compiled into this binary (`0.2.0-beta... (beta, sha)`).
pub fn current_long_version() -> &'static str {
    env!("M3_LONG_VERSION")
}

/// Return the short commit SHA compiled into this binary (empty if unset).
pub fn current_build_commit() -> &'static str {
    env!("M3_BUILD_COMMIT")
}

/// Return the release channel compiled into this binary.
pub fn current_binary_channel() -> ReleaseChannel {
    match env!("M3_RELEASE_CHANNEL") {
        "beta" => ReleaseChannel::Beta,
        _ => ReleaseChannel::Stable,
    }
}

pub(crate) fn default_channel() -> String {
    "stable".to_string()
}

/// Canonical `latest.json` manifest published on each GitHub Release.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub schema_version: u64,
    #[serde(default)]
    pub product: String,
    #[serde(default = "default_channel")]
    pub channel: String,
    pub version: String,
    pub tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_from: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub release_url: Option<String>,
    #[serde(default)]
    pub notes_url: Option<String>,
    pub targets: BTreeMap<String, TargetArtifact>,
}

/// Pure comparison outcome between the running build and a candidate release manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpdateDecision {
    pub effective_current_version: String,
    pub effective_current_channel: ReleaseChannel,
    pub is_newer: bool,
    pub is_channel_switch: bool,
}

impl UpdateDecision {
    pub(crate) fn update_available(&self) -> bool {
        self.is_newer || self.is_channel_switch
    }
}

/// Evaluate whether a candidate release represents an upgrade, channel switch, or identical build.
///
/// Supports both legacy channel-tagged builds and channel-neutral `M3.app` builds promoted
/// byte-for-byte from `beta` to `stable`.
#[expect(
    clippy::too_many_arguments,
    reason = "pure decision helper accepts explicit build and manifest provenance for unit testing"
)]
pub(crate) fn evaluate_update_decision(
    current_version: &str,
    current_commit: &str,
    binary_channel: ReleaseChannel,
    configured_channel: Option<ReleaseChannel>,
    matching_receipt: Option<(&str, ReleaseChannel)>,
    candidate_version: &str,
    candidate_channel: ReleaseChannel,
    candidate_commit: Option<&str>,
    explicit_version: bool,
) -> Result<UpdateDecision> {
    let current_bin_sv = parse_semver(current_version)?;
    let candidate_sv = parse_semver(candidate_version)?;

    let (effective_version, effective_channel) = match matching_receipt {
        Some((receipt_ver, receipt_ch)) if parse_semver(receipt_ver).is_ok() => {
            (receipt_ver, receipt_ch)
        }
        _ => (current_version, binary_channel),
    };

    let norm_current_commit = current_commit.trim();
    let norm_candidate_commit = candidate_commit.map(str::trim).filter(|s| !s.is_empty());
    let same_commit = !norm_current_commit.is_empty()
        && norm_candidate_commit.is_some_and(|cand| cand.eq_ignore_ascii_case(norm_current_commit));
    let same_base_semver = (
        current_bin_sv.major,
        current_bin_sv.minor,
        current_bin_sv.patch,
    ) == (candidate_sv.major, candidate_sv.minor, candidate_sv.patch);

    // A channel-neutral bundle (`pre.is_empty()`) at the exact same Git commit and base SemVer
    // is byte-for-byte identical across `beta` and promoted `stable`, so no download is required.
    if !explicit_version && same_commit && same_base_semver && current_bin_sv.pre.is_empty() {
        return Ok(UpdateDecision {
            effective_current_version: effective_version.to_string(),
            effective_current_channel: candidate_channel,
            is_newer: false,
            is_channel_switch: false,
        });
    }

    // Channel-neutral bundle running on `beta` without an install receipt (e.g. installed via
    // `install.sh --channel beta`): a newer `beta` release on the same base SemVer has a different
    // commit, even though `X.Y.Z > X.Y.Z-beta...` under SemVer precedence.
    if !explicit_version
        && matching_receipt.is_none()
        && current_bin_sv.pre.is_empty()
        && configured_channel == Some(ReleaseChannel::Beta)
        && candidate_channel == ReleaseChannel::Beta
        && !candidate_sv.pre.is_empty()
        && !norm_current_commit.is_empty()
        && norm_candidate_commit.is_some()
        && !same_commit
        && (candidate_sv.major, candidate_sv.minor, candidate_sv.patch)
            >= (
                current_bin_sv.major,
                current_bin_sv.minor,
                current_bin_sv.patch,
            )
    {
        return Ok(UpdateDecision {
            effective_current_version: effective_version.to_string(),
            effective_current_channel: ReleaseChannel::Beta,
            is_newer: true,
            is_channel_switch: false,
        });
    }

    let is_newer = is_newer_version(effective_version, candidate_version)?;
    let is_channel_switch = !explicit_version && candidate_channel != effective_channel;
    Ok(UpdateDecision {
        effective_current_version: effective_version.to_string(),
        effective_current_channel: effective_channel,
        is_newer,
        is_channel_switch,
    })
}

/// Per-target archive entry inside `latest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetArtifact {
    #[serde(default)]
    pub asset: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub signed: bool,
    #[serde(default)]
    pub notarized: bool,
}

/// Options for checking or applying an update.
#[derive(Debug, Clone, Default)]
pub struct UpdateOptions {
    pub check_only: bool,
    pub channel: Option<ReleaseChannel>,
    pub version: Option<String>,
    pub force: bool,
    pub app_dir: Option<PathBuf>,
    pub bin_dir: Option<PathBuf>,
    pub no_cli_link: bool,
    pub manifest_url: Option<String>,
}

/// Structured update check/apply report returned by CLI and background UI tasks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateReport {
    pub status: String,
    pub channel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_channel: Option<String>,
    pub current_version: String,
    pub target_version: String,
    pub tag: String,
    pub target: String,
    pub update_available: bool,
    pub updated: bool,
    pub checked_only: bool,
    pub app_bundle_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_link_path: Option<String>,
    pub source_label: String,
    pub asset: String,
    pub archive_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_url: Option<String>,
    pub signed: bool,
    pub notarized: bool,
}

#[cfg(target_os = "macos")]
struct ResolvedRelease {
    manifest: ReleaseManifest,
    artifact: TargetArtifact,
    source_label: String,
}

#[cfg(any(target_os = "macos", test))]
fn default_manifest_url(
    base_url: &str,
    repo: &str,
    target_channel: ReleaseChannel,
    explicit_version: Option<&str>,
) -> Result<String> {
    let base = base_url.trim().trim_end_matches('/');
    let repo = repo.trim().trim_matches('/');
    if let Some(ver) = explicit_version {
        let norm = normalize_version_str(ver)?;
        let tag = display_tag(&norm);
        return Ok(format!("{base}/{repo}/releases/download/{tag}/latest.json"));
    }
    Ok(match target_channel {
        ReleaseChannel::Stable => format!("{base}/{repo}/releases/latest/download/latest.json"),
        ReleaseChannel::Beta => format!("{base}/{repo}/releases/download/beta/latest.json"),
    })
}

#[cfg(target_os = "macos")]
fn github_repo() -> String {
    std::env::var("M3_GITHUB_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_REPO.to_string())
}

#[cfg(target_os = "macos")]
fn github_base_url() -> String {
    std::env::var("M3_GITHUB_BASE_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_BASE_URL.to_string())
}

#[cfg(target_os = "macos")]
struct UpdaterClients {
    manifest: Client,
    download: Client,
}

#[cfg(target_os = "macos")]
fn build_clients() -> Result<UpdaterClients> {
    let ua = format!("m3/{}", current_binary_version());
    let manifest = Client::builder()
        .user_agent(ua.clone())
        .connect_timeout(Duration::from_secs(MANIFEST_CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(MANIFEST_TIMEOUT_SECS))
        .build()
        .context("build manifest HTTP client for M3 updater")?;
    let download = Client::builder()
        .user_agent(ua)
        .connect_timeout(Duration::from_secs(ARCHIVE_CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(ARCHIVE_MAX_TOTAL_TIMEOUT_SECS))
        .build()
        .context("build download HTTP client for M3 updater")?;
    Ok(UpdaterClients { manifest, download })
}

#[cfg(any(target_os = "macos", test))]
fn is_loopback_http_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(after_bracket) = authority.strip_prefix('[') {
        after_bracket.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn validate_http_url_with(
    label: &str,
    url: &str,
    allow_loopback_http: bool,
) -> Result<()> {
    if url.starts_with("https://") {
        return Ok(());
    }
    if allow_loopback_http && is_loopback_http_url(url) {
        return Ok(());
    }
    bail!("{label} must use an `https://` URL (got `{url}`)");
}

#[cfg(target_os = "macos")]
fn validate_http_url(label: &str, url: &str) -> Result<()> {
    let allow_loopback = cfg!(test)
        || std::env::var("M3_UPDATER_ALLOW_LOOPBACK_HTTP")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"));
    validate_http_url_with(label, url, allow_loopback)
}

/// Validate parsed `ReleaseManifest` invariants.
pub fn validate_manifest_metadata(
    manifest: &ReleaseManifest,
    requested_version: Option<&str>,
    expected_channel: Option<ReleaseChannel>,
) -> Result<(String, ReleaseChannel)> {
    ensure!(
        manifest.schema_version == 1,
        "unsupported release manifest schema_version {}",
        manifest.schema_version
    );
    if !manifest.product.trim().is_empty() {
        ensure!(
            manifest.product == "m3",
            "unexpected manifest product `{}` (expected `m3`)",
            manifest.product
        );
    }
    let manifest_channel = ReleaseChannel::parse(&manifest.channel)?;
    if let Some(expected) = expected_channel {
        ensure!(
            manifest_channel == expected,
            "release manifest channel `{}` != expected `{}`",
            manifest_channel.as_str(),
            expected.as_str()
        );
    }
    let normalized = normalize_version_str(&manifest.version)?;
    let _ = parse_semver(&normalized)?;
    ensure!(
        !manifest.tag.trim().is_empty(),
        "release manifest `tag` cannot be empty"
    );
    if let Some(req_ver) = requested_version {
        let expected_ver = normalize_version_str(req_ver)?;
        ensure!(
            normalized == expected_ver,
            "release manifest version `{normalized}` != requested `{expected_ver}`"
        );
    }
    Ok((normalized, manifest_channel))
}

#[cfg(target_os = "macos")]
fn resolve_release(
    manifest_client: &Client,
    opts: &UpdateOptions,
    target_channel: ReleaseChannel,
    target_triple: &str,
) -> Result<ResolvedRelease> {
    let env_manifest_url = std::env::var("M3_MANIFEST_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let explicit_manifest_url = opts
        .manifest_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(env_manifest_url);

    let repo = github_repo();
    let manifest_url = match explicit_manifest_url {
        Some(url) => url,
        None => default_manifest_url(
            &github_base_url(),
            &repo,
            target_channel,
            opts.version.as_deref(),
        )?,
    };
    validate_http_url("manifest_url", &manifest_url)?;

    let resp = manifest_client
        .get(&manifest_url)
        .header("Accept", "application/json")
        .send()
        .with_context(|| format!("fetch release manifest `{manifest_url}`"))?;
    let status = resp.status();
    if status.as_u16() == 404 {
        bail!("未找到仓库 `{repo}` 在 `{target_channel}` 通道的发布清单（HTTP 404）。");
    }
    if !status.is_success() {
        bail!("拉取发布清单 `{manifest_url}` 失败（HTTP {status}）");
    }
    let bytes = resp.bytes().context("read release manifest bytes")?;
    ensure!(
        bytes.len() <= MAX_GITHUB_JSON_BYTES,
        "release manifest exceeds {MAX_GITHUB_JSON_BYTES} bytes"
    );

    let manifest: ReleaseManifest =
        serde_json::from_slice(&bytes).context("parse release manifest JSON")?;
    validate_manifest_metadata(
        &manifest,
        opts.version.as_deref(),
        if opts.version.is_some() {
            None
        } else {
            Some(target_channel)
        },
    )?;

    let artifact = manifest
        .targets
        .get(target_triple)
        .with_context(|| format!("release manifest has no target `{target_triple}`"))?
        .clone();
    validate_http_url("target download url", &artifact.url)?;
    ensure!(
        is_valid_sha256_hex(&artifact.sha256),
        "release manifest target `{target_triple}` has invalid sha256 `{}`",
        artifact.sha256
    );

    Ok(ResolvedRelease {
        manifest,
        artifact,
        source_label: manifest_url,
    })
}

#[cfg(target_os = "macos")]
fn open_archive_stream(download_client: &Client, url: &str) -> Result<reqwest::blocking::Response> {
    download_client
        .get(url)
        .send()
        .with_context(|| format!("download release archive from `{url}`"))?
        .error_for_status()
        .with_context(|| format!("release archive download failed for `{url}`"))
}

#[cfg(target_os = "macos")]
fn download_and_verify_archive(
    download_client: &Client,
    artifact: &TargetArtifact,
    archive_path: &Path,
    on_progress: &mut impl FnMut(UpdateProgress),
) -> Result<()> {
    let expected_size = artifact.size;
    let expected_sha256 = artifact.sha256.as_str();
    let mut response = open_archive_stream(download_client, &artifact.url)?;
    let file = File::create(archive_path)
        .with_context(|| format!("create staged archive `{}`", archive_path.display()))?;
    let mut writer = BufWriter::new(file);
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let total_bytes = (expected_size > 0)
        .then_some(expected_size)
        .or_else(|| response.content_length().filter(|&n| n > 0));
    let started = Instant::now();
    let mut last_emit = Instant::now();
    let mut last_emit_bytes: u64 = 0;
    let deadline = Duration::from_secs(ARCHIVE_MAX_TOTAL_TIMEOUT_SECS);
    let mut buf = [0u8; 64 * 1024];

    on_progress(UpdateProgress::for_stage(
        UpdateStage::Downloading,
        0,
        total_bytes,
    ));

    loop {
        ensure!(
            started.elapsed() <= deadline,
            "release archive download exceeded {ARCHIVE_MAX_TOTAL_TIMEOUT_SECS}s timeout"
        );
        let read = response
            .read(&mut buf)
            .context("stream release archive download")?;
        if read == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(read as u64);
        if expected_size > 0 && downloaded > expected_size {
            bail!(
                "downloaded archive exceeds expected size ({expected_size} bytes < {downloaded})"
            );
        }
        writer
            .write_all(&buf[..read])
            .with_context(|| format!("write staged archive `{}`", archive_path.display()))?;
        hasher.update(&buf[..read]);
        if last_emit.elapsed() >= Duration::from_millis(60)
            || downloaded.saturating_sub(last_emit_bytes) >= 256 * 1024
        {
            on_progress(UpdateProgress::for_stage(
                UpdateStage::Downloading,
                downloaded,
                total_bytes,
            ));
            last_emit = Instant::now();
            last_emit_bytes = downloaded;
        }
    }

    on_progress(UpdateProgress::for_stage(
        UpdateStage::Downloading,
        downloaded,
        total_bytes,
    ));

    writer
        .flush()
        .with_context(|| format!("flush staged archive `{}`", archive_path.display()))?;
    drop(writer);

    if expected_size > 0 {
        ensure!(
            downloaded == expected_size,
            "downloaded archive size mismatch (expected {expected_size} bytes, got {downloaded})"
        );
    }

    on_progress(UpdateProgress::for_stage(
        UpdateStage::Verifying,
        downloaded,
        total_bytes,
    ));

    let actual_sha256 = encode_lower_hex(&hasher.finalize());
    let expected_lower = expected_sha256.to_ascii_lowercase();
    ensure!(
        actual_sha256 == expected_lower,
        "SHA-256 checksum mismatch (expected {expected_lower}, got {actual_sha256})"
    );

    Ok(())
}

#[cfg(target_os = "macos")]
fn determine_effective_target_channel(opts: &UpdateOptions) -> ReleaseChannel {
    if let Some(ch) = opts.channel {
        return ch;
    }
    if let Ok(env_ch) = std::env::var("M3_CHANNEL")
        && let Ok(parsed) = ReleaseChannel::parse(&env_ch)
    {
        return parsed;
    }
    channel::effective_channel().0
}

#[cfg(target_os = "macos")]
fn write_last_check_cache_best_effort(manifest: &ReleaseManifest, channel: ReleaseChannel) {
    if let Ok(path) = passive_check_cache_path() {
        let cache = LastCheckCache {
            checked_at_rfc3339: chrono::Utc::now().to_rfc3339(),
            channel: channel.as_str().to_string(),
            latest_version: manifest.version.clone(),
            tag: manifest.tag.clone(),
            commit: manifest.commit.clone(),
            release_url: manifest.release_url.clone(),
        };
        let _ = write_cache_atomic(&path, &cache);
    }
}

/// Execute `m3 update` check or apply against GitHub Releases (or explicit manifest URL).
#[cfg(target_os = "macos")]
pub fn run_update(opts: &UpdateOptions) -> Result<UpdateReport> {
    run_update_with_progress(opts, |_| {})
}

/// Execute `m3 update` while streaming granular [`UpdateProgress`] stages.
#[cfg(target_os = "macos")]
pub fn run_update_with_progress(
    opts: &UpdateOptions,
    mut on_progress: impl FnMut(UpdateProgress),
) -> Result<UpdateReport> {
    let target_triple = current_target_triple()?;
    let current_version = current_binary_version();
    let current_commit = current_build_commit();
    let binary_channel = current_binary_channel();
    let configured_channel = channel::read_configured_channel();
    let matching_receipt = channel::read_matching_receipt(current_commit);
    let target_channel = determine_effective_target_channel(opts);

    let current_exe = std::env::current_exe().ok();
    let env_app_dir = std::env::var("M3_APP_DIR").ok();
    let target_app = resolve_target_app_bundle(
        opts.app_dir.as_deref(),
        env_app_dir.as_deref(),
        current_exe.as_deref(),
    )?;
    let cli_link = if opts.no_cli_link {
        None
    } else {
        Some(resolve_cli_link_path(opts.bin_dir.as_deref())?)
    };

    on_progress(UpdateProgress::for_stage(UpdateStage::Resolving, 0, None));
    let clients = build_clients()?;
    let resolved = resolve_release(&clients.manifest, opts, target_channel, target_triple)?;
    let manifest_channel = ReleaseChannel::parse(&resolved.manifest.channel)?;

    let decision = evaluate_update_decision(
        current_version,
        current_commit,
        binary_channel,
        configured_channel,
        matching_receipt
            .as_ref()
            .map(|(ver, ch)| (ver.as_str(), *ch)),
        &resolved.manifest.version,
        manifest_channel,
        resolved.manifest.commit.as_deref(),
        opts.version.is_some(),
    )?;
    let is_channel_switch = decision.is_channel_switch;
    let update_available = decision.update_available();

    if opts.version.is_none() {
        write_last_check_cache_best_effort(&resolved.manifest, manifest_channel);
    }

    let asset_name = if resolved.artifact.asset.trim().is_empty() {
        format!("m3-{}-{target_triple}.tar.gz", resolved.manifest.version)
    } else {
        resolved.artifact.asset.clone()
    };

    if opts.check_only || (!update_available && !opts.force) {
        let status = if update_available {
            if is_channel_switch {
                "channel_switch"
            } else {
                "update_available"
            }
        } else if is_newer_version(
            &resolved.manifest.version,
            &decision.effective_current_version,
        )
        .unwrap_or(false)
            && opts.version.is_some()
        {
            "downgrade_selected"
        } else {
            "up_to_date"
        };
        return Ok(UpdateReport {
            status: status.to_string(),
            channel: manifest_channel.as_str().to_string(),
            previous_channel: (manifest_channel != decision.effective_current_channel)
                .then(|| decision.effective_current_channel.as_str().to_string()),
            current_version: decision.effective_current_version,
            target_version: resolved.manifest.version,
            tag: resolved.manifest.tag,
            target: target_triple.to_string(),
            update_available,
            updated: false,
            checked_only: opts.check_only,
            app_bundle_path: target_app.display().to_string(),
            cli_link_path: cli_link.map(|p| p.display().to_string()),
            source_label: resolved.source_label,
            asset: asset_name,
            archive_sha256: resolved.artifact.sha256.to_ascii_lowercase(),
            binary_sha256: None,
            release_url: resolved.manifest.release_url,
            signed: resolved.artifact.signed,
            notarized: resolved.artifact.notarized,
        });
    }

    if is_newer_version(
        &resolved.manifest.version,
        &decision.effective_current_version,
    )? && opts.version.is_some()
        && !opts.force
        && !is_channel_switch
    {
        bail!(
            "目标版本 `{}` 低于当前版本 `{}`；如需降级请添加 `--force`。",
            resolved.manifest.version,
            decision.effective_current_version
        );
    }

    preflight_install_targets(&target_app, cli_link.as_deref(), opts.force)?;
    let _lock = InstallLock::acquire()?;
    let app_parent = target_app
        .parent()
        .context("target app path has no parent directory")?;
    let staging = SameFsStagingDir::create_in(app_parent)?;
    let archive_path = staging.path().join(&asset_name);

    let archive_total = (resolved.artifact.size > 0).then_some(resolved.artifact.size);

    download_and_verify_archive(
        &clients.download,
        &resolved.artifact,
        &archive_path,
        &mut on_progress,
    )?;

    on_progress(UpdateProgress::for_stage(
        UpdateStage::Extracting,
        resolved.artifact.size,
        archive_total,
    ));
    let (staged_app, archive_manifest) = extract_and_verify_bundle(
        &archive_path,
        staging.path(),
        &resolved.manifest.version,
        manifest_channel,
        target_triple,
    )?;

    on_progress(UpdateProgress::for_stage(
        UpdateStage::Installing,
        resolved.artifact.size,
        archive_total,
    ));
    let installed_commit = if !archive_manifest.commit.trim().is_empty() {
        Some(archive_manifest.commit.as_str())
    } else {
        resolved.manifest.commit.as_deref()
    };
    let receipt = atomic_swap_app_bundle_with_commit(
        &staged_app,
        &target_app,
        cli_link.as_deref(),
        opts.force,
        &resolved.manifest.version,
        manifest_channel,
        &resolved.manifest.tag,
        installed_commit,
        &resolved.artifact.sha256.to_ascii_lowercase(),
        &archive_manifest.binary_sha256.to_ascii_lowercase(),
    )?;

    on_progress(UpdateProgress::for_stage(
        UpdateStage::Completed,
        resolved.artifact.size,
        archive_total,
    ));

    if opts.version.is_none() {
        write_last_check_cache_best_effort(&resolved.manifest, manifest_channel);
    }

    Ok(UpdateReport {
        status: "updated".to_string(),
        channel: manifest_channel.as_str().to_string(),
        previous_channel: (manifest_channel != decision.effective_current_channel)
            .then(|| decision.effective_current_channel.as_str().to_string()),
        current_version: decision.effective_current_version,
        target_version: resolved.manifest.version,
        tag: resolved.manifest.tag,
        target: target_triple.to_string(),
        update_available,
        updated: true,
        checked_only: false,
        app_bundle_path: receipt.app_bundle_path,
        cli_link_path: receipt.cli_link_path,
        source_label: resolved.source_label,
        asset: asset_name,
        archive_sha256: receipt.archive_sha256,
        binary_sha256: Some(receipt.binary_sha256),
        release_url: resolved.manifest.release_url,
        signed: resolved.artifact.signed,
        notarized: resolved.artifact.notarized,
    })
}

/// Execute `m3 update` check or apply (non-macOS platforms are unsupported).
#[cfg(not(target_os = "macos"))]
pub fn run_update(_opts: &UpdateOptions) -> Result<UpdateReport> {
    bail!("self-update is only supported on macOS")
}

/// Execute `m3 update` with progress reporting (non-macOS platforms are unsupported).
#[cfg(not(target_os = "macos"))]
pub fn run_update_with_progress(
    _opts: &UpdateOptions,
    _on_progress: impl FnMut(UpdateProgress),
) -> Result<UpdateReport> {
    bail!("self-update is only supported on macOS")
}

/// Passive background refresh entry point called on desktop launch when `last-check.json` is stale.
#[cfg(target_os = "macos")]
pub fn refresh_passive_cache_once(
    target_channel: ReleaseChannel,
) -> Result<Option<PassiveUpdateNotice>> {
    let target_triple = current_target_triple()?;
    let clients = build_clients()?;
    let opts = UpdateOptions {
        check_only: true,
        channel: Some(target_channel),
        ..Default::default()
    };
    let resolved = resolve_release(&clients.manifest, &opts, target_channel, target_triple)?;
    let manifest_channel = ReleaseChannel::parse(&resolved.manifest.channel)?;
    write_last_check_cache_best_effort(&resolved.manifest, manifest_channel);

    let current_ver = current_binary_version();
    let current_commit = current_build_commit();
    let binary_channel = current_binary_channel();
    let configured_channel = channel::read_configured_channel();
    let matching_receipt = channel::read_matching_receipt(current_commit);
    let decision = evaluate_update_decision(
        current_ver,
        current_commit,
        binary_channel,
        configured_channel,
        matching_receipt
            .as_ref()
            .map(|(ver, ch)| (ver.as_str(), *ch)),
        &resolved.manifest.version,
        manifest_channel,
        resolved.manifest.commit.as_deref(),
        false,
    )?;
    if decision.update_available() {
        Ok(Some(PassiveUpdateNotice {
            latest_version: resolved.manifest.version,
            channel: manifest_channel,
            tag: resolved.manifest.tag,
            is_channel_switch: decision.is_channel_switch,
            release_url: resolved.manifest.release_url,
        }))
    } else {
        Ok(None)
    }
}

/// Passive background refresh stub for non-macOS platforms.
#[cfg(not(target_os = "macos"))]
pub fn refresh_passive_cache_once(
    _target_channel: ReleaseChannel,
) -> Result<Option<PassiveUpdateNotice>> {
    Ok(None)
}

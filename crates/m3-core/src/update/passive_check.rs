//! Non-blocking passive update check cached under Application Support (`updater/last-check.json`).

use super::semver::{display_tag, parse_semver};
use super::{ReleaseChannel, current_binary_channel, default_channel, evaluate_update_decision};
use crate::app_config;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Cache TTL for `beta` channel (1 hour).
pub const PASSIVE_CHECK_TTL_BETA_SECS: i64 = 3600;
/// Cache TTL for `stable` channel (6 hours).
pub const PASSIVE_CHECK_TTL_STABLE_SECS: i64 = 6 * 3600;
const MAX_CACHE_BYTES: u64 = 64 * 1024;

/// Persisted passive update check entry at `updater/last-check.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LastCheckCache {
    pub checked_at_rfc3339: String,
    #[serde(default = "default_channel")]
    pub channel: String,
    pub latest_version: String,
    pub tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_url: Option<String>,
}

/// Notice returned to the desktop shell or toolbar when a newer release (or pending channel
/// switch) is available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassiveUpdateNotice {
    pub latest_version: String,
    pub channel: ReleaseChannel,
    pub tag: String,
    pub is_channel_switch: bool,
    pub release_url: Option<String>,
}

/// Resolve `<updater_dir>/last-check.json` under explicit `paths`.
pub fn passive_check_cache_path_in(paths: &app_config::M3Paths) -> PathBuf {
    paths.updater_dir().join("last-check.json")
}

/// Resolve `.../M3/updater/last-check.json`.
pub fn passive_check_cache_path() -> Result<PathBuf> {
    Ok(app_config::M3Paths::resolve()?
        .updater_dir()
        .join("last-check.json"))
}

/// Return `true` when background startup update checks should be skipped.
pub fn should_skip_passive_check() -> bool {
    let no_update_check = std::env::var("M3_NO_UPDATE_CHECK").ok();
    let ci = std::env::var("CI").ok();
    should_skip_passive_check_with(cfg!(test), no_update_check.as_deref(), ci.as_deref())
}

/// Pure helper evaluating passive check skip rules for deterministic tests.
pub fn should_skip_passive_check_with(
    in_test: bool,
    no_update_check_env: Option<&str>,
    ci_env: Option<&str>,
) -> bool {
    in_test || str_flag_is_truthy(no_update_check_env) || str_flag_is_truthy(ci_env)
}

fn str_flag_is_truthy(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        let trimmed = raw.trim();
        !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
    })
}

/// TTL duration for the requested channel.
pub fn ttl_for_channel(channel: ReleaseChannel) -> Duration {
    match channel {
        ReleaseChannel::Beta => Duration::seconds(PASSIVE_CHECK_TTL_BETA_SECS),
        ReleaseChannel::Stable => Duration::seconds(PASSIVE_CHECK_TTL_STABLE_SECS),
    }
}

/// Evaluate cached `last-check.json` synchronously (`< 1ms`) against the running binary channel
/// and selected target channel, returning `(notice, needs_refresh)`.
pub fn evaluate_cache_for_notice_with_target(
    cache_path: &Path,
    current_version: &str,
    current_channel: ReleaseChannel,
    target_channel: ReleaseChannel,
    now: DateTime<Utc>,
) -> (Option<PassiveUpdateNotice>, bool) {
    evaluate_cache_for_notice_with_provenance(
        cache_path,
        current_version,
        "",
        current_channel,
        None,
        None,
        target_channel,
        now,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "pure cache evaluator accepts explicit build provenance for deterministic testing"
)]
pub(crate) fn evaluate_cache_for_notice_with_provenance(
    cache_path: &Path,
    current_version: &str,
    current_commit: &str,
    current_channel: ReleaseChannel,
    configured_channel: Option<ReleaseChannel>,
    matching_receipt: Option<(&str, ReleaseChannel)>,
    target_channel: ReleaseChannel,
    now: DateTime<Utc>,
) -> (Option<PassiveUpdateNotice>, bool) {
    let Ok(metadata) = std::fs::symlink_metadata(cache_path) else {
        return (None, true);
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > MAX_CACHE_BYTES
    {
        return (None, true);
    }
    let Ok(bytes) = std::fs::read(cache_path) else {
        return (None, true);
    };
    let Ok(cache) = serde_json::from_slice::<LastCheckCache>(&bytes) else {
        return (None, true);
    };
    let Ok(cache_channel) = ReleaseChannel::parse(&cache.channel) else {
        return (None, true);
    };
    if cache_channel != target_channel {
        return (None, true);
    }
    if parse_semver(&cache.latest_version).is_err() {
        return (None, true);
    }
    let Ok(checked_at) = DateTime::parse_from_rfc3339(&cache.checked_at_rfc3339) else {
        return (None, true);
    };

    let age = now.signed_duration_since(checked_at.with_timezone(&Utc));
    let ttl = ttl_for_channel(target_channel);
    let needs_refresh = age < Duration::zero() || age >= ttl;

    let Ok(decision) = evaluate_update_decision(
        current_version,
        current_commit,
        current_channel,
        configured_channel,
        matching_receipt,
        &cache.latest_version,
        target_channel,
        cache.commit.as_deref(),
        false,
    ) else {
        return (None, true);
    };
    let notice = if decision.update_available() {
        let tag = if cache.tag.trim().is_empty() {
            display_tag(&cache.latest_version)
        } else {
            cache.tag.clone()
        };
        Some(PassiveUpdateNotice {
            latest_version: cache.latest_version,
            channel: target_channel,
            tag,
            is_channel_switch: decision.is_channel_switch,
            release_url: cache.release_url,
        })
    } else {
        None
    };

    (notice, needs_refresh)
}

/// Evaluate the passive cache path under explicit `paths` for the currently running binary.
pub fn evaluate_local_passive_notice_in(
    paths: &app_config::M3Paths,
) -> (Option<PassiveUpdateNotice>, bool) {
    let cache_path = passive_check_cache_path_in(paths);
    let binary_channel = current_binary_channel();
    let current_commit = super::current_build_commit();
    let configured_channel = super::channel::read_configured_channel_in(paths);
    let matching_receipt = super::channel::read_matching_receipt_in(paths, current_commit);
    let (target_channel, _) = super::channel::effective_channel_in(paths);
    evaluate_cache_for_notice_with_provenance(
        &cache_path,
        super::current_binary_version(),
        current_commit,
        binary_channel,
        configured_channel,
        matching_receipt
            .as_ref()
            .map(|(ver, ch)| (ver.as_str(), *ch)),
        target_channel,
        Utc::now(),
    )
}

/// Evaluate the configured passive cache path for the currently running binary.
pub fn evaluate_local_passive_notice() -> (Option<PassiveUpdateNotice>, bool) {
    let Ok(paths) = app_config::M3Paths::resolve() else {
        return (None, false);
    };
    evaluate_local_passive_notice_in(&paths)
}

/// Atomically persist `last-check.json`, refusing non-regular files or symlinks.
pub fn write_cache_atomic(cache_path: &Path, cache: &LastCheckCache) -> Result<()> {
    let parent = cache_path
        .parent()
        .context("passive check cache path has no parent directory")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("create updater cache directory `{}`", parent.display()))?;
    if let Ok(meta) = std::fs::symlink_metadata(cache_path) {
        ensure!(
            meta.is_file() && !meta.file_type().is_symlink(),
            "refusing to write updater cache over non-regular file `{}`",
            cache_path.display()
        );
    }
    crate::store::write_json_atomic(cache_path, cache).with_context(|| {
        format!(
            "atomically publish updater cache `{}`",
            cache_path.display()
        )
    })
}

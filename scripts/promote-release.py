#!/usr/bin/env python3
"""Promote an already-built, signed, and notarized M3 beta release to Stable without rebuilding."""

from __future__ import annotations

import argparse
import copy
import hashlib
import io
import json
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tarfile
import tomllib

SUPPORTED_TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
)
DEFAULT_REPO = "thinksmart-systems/m3"
WORKSPACE_CRATE_TOMLS = (
    "apps/m3-nsh/Cargo.toml",
    "crates/m3-core/Cargo.toml",
    "crates/m3-cli/Cargo.toml",
)
STRICT_SEMVER_RE = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
PRERELEASE_SEMVER_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)-([0-9A-Za-z.-]+)$"
)
SHA256_LINE_RE = re.compile(r"^([0-9a-fA-F]{64})[ \t]+\*?(.+)$")
HEX_SHORT_OR_FULL_RE = re.compile(r"^[0-9a-f]{7,40}$")
HEX40_RE = re.compile(r"^[0-9a-f]{40}$")
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
DIGEST_SHA256_RE = re.compile(r"^sha256:([0-9a-f]{64})$")
CF_BUNDLE_VERSION_RE = re.compile(r"^\d+(?:\.\d+){0,2}$")


class PromotionError(ValueError):
    """Raised when any fail-closed promotion precondition or verification fails."""


def require_regular_file(path: Path, label: str) -> None:
    if not path.exists() or path.is_symlink() or not path.is_file():
        raise PromotionError(f"Missing or non-regular {label}: {path}")


def compute_sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while True:
            chunk = handle.read(65536)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def compute_bytes_sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def atomic_write_text(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = path.with_name(f".{path.name}.tmp")
    tmp_path.write_text(content, encoding="utf-8")
    tmp_path.replace(path)


def run_git(repo_root: Path, args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        text=True,
    )
    if check and proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit {proc.returncode}"
        raise PromotionError(f"git {' '.join(args)} failed: {detail}")
    return proc


def parse_checksums_file(path: Path) -> dict[str, str]:
    require_regular_file(path, "checksums.txt")
    entries: dict[str, str] = {}
    for raw_line in path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line:
            continue
        match = SHA256_LINE_RE.match(line)
        if not match:
            raise PromotionError(f"Malformed checksum line in {path}: {line!r}")
        digest = match.group(1).lower()
        name = Path(match.group(2).strip()).name
        if name in entries:
            raise PromotionError(f"Duplicate checksum entry for {name!r} in {path}")
        entries[name] = digest
    if not entries:
        raise PromotionError(f"Empty checksums file: {path}")
    return entries


def verify_sidecar_sha256(sidecar: Path, asset_name: str, expected_digest: str) -> None:
    require_regular_file(sidecar, f"SHA-256 sidecar for {asset_name}")
    lines = [line.strip() for line in sidecar.read_text(encoding="utf-8").splitlines() if line.strip()]
    if len(lines) != 1:
        raise PromotionError(f"Expected 1 checksum line in {sidecar}, got {len(lines)}")
    match = re.match(r"^([0-9a-fA-F]{64})(?:[ \t]+\*?(.+))?$", lines[0])
    if not match:
        raise PromotionError(f"Malformed SHA-256 sidecar {sidecar}: {lines[0]!r}")
    recorded_digest = match.group(1).lower()
    recorded_name = match.group(2)
    if recorded_name is not None and Path(recorded_name.strip()).name != asset_name:
        raise PromotionError(
            f"Sidecar {sidecar} references {recorded_name!r}, expected {asset_name!r}"
        )
    if recorded_digest != expected_digest:
        raise PromotionError(
            f"Sidecar SHA-256 mismatch for {asset_name}: sidecar {recorded_digest} != actual {expected_digest}"
        )


def parse_signing_proof(path: Path) -> dict[str, str]:
    require_regular_file(path, "signing proof")
    proof: dict[str, str] = {}
    for raw_line in path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line:
            continue
        if "=" not in line:
            raise PromotionError(f"Malformed signing proof line in {path}: {line!r}")
        key, value = line.split("=", 1)
        proof[key.strip()] = value.strip()
    return proof


def verify_notary_report(path: Path) -> dict:
    require_regular_file(path, "Apple notarization report")
    raw = path.read_text(encoding="utf-8")
    brace = raw.find("{")
    if brace < 0:
        raise PromotionError(f"Apple notarization report {path} does not contain JSON")
    try:
        report = json.loads(raw[brace:])
    except json.JSONDecodeError as exc:
        raise PromotionError(f"Invalid JSON in Apple notarization report {path}: {exc}") from exc
    if not isinstance(report, dict):
        raise PromotionError(f"Apple notarization report {path} must be a JSON object")
    if report.get("status") != "Accepted":
        raise PromotionError(
            f"Apple notarization report {path} status is {report.get('status')!r} (expected 'Accepted')"
        )
    return report


def parse_release_metadata(path: Path) -> tuple[str | None, dict[str, dict]]:
    require_regular_file(path, "beta release metadata JSON")
    try:
        doc = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        raise PromotionError(f"Invalid beta release metadata JSON {path}: {exc}") from exc
    if not isinstance(doc, dict):
        raise PromotionError(f"Beta release metadata {path} must be a JSON object")
    tag_name = doc.get("tagName") or doc.get("tag_name")
    if tag_name is not None and tag_name != "beta":
        raise PromotionError(f"Beta release metadata tagName is {tag_name!r}, expected 'beta'")
    raw_commitish = doc.get("targetCommitish") or doc.get("target_commitish")
    commitish = raw_commitish.strip().lower() if isinstance(raw_commitish, str) and raw_commitish.strip() else None
    assets: dict[str, dict] = {}
    for item in doc.get("assets", []):
        if isinstance(item, dict) and isinstance(item.get("name"), str):
            assets[item["name"]] = item
    return commitish, assets


def verify_github_asset_digest(
    release_assets: dict[str, dict],
    asset_name: str,
    local_path: Path,
    actual_sha256: str,
    *,
    required: bool,
) -> None:
    entry = release_assets.get(asset_name)
    if entry is None:
        if required:
            raise PromotionError(
                f"GitHub beta release metadata missing required asset entry {asset_name!r}"
            )
        return
    expected_size = entry.get("size")
    actual_size = local_path.stat().st_size
    if isinstance(expected_size, int) and expected_size != actual_size:
        raise PromotionError(
            f"GitHub release asset size mismatch for {asset_name}: remote {expected_size} != local {actual_size}"
        )
    digest_raw = entry.get("digest")
    if not isinstance(digest_raw, str) or not digest_raw.strip():
        if required:
            raise PromotionError(
                f"GitHub release metadata missing SHA-256 digest for {asset_name!r}"
            )
        return
    match = DIGEST_SHA256_RE.match(digest_raw.strip().lower())
    if not match:
        raise PromotionError(
            f"GitHub release asset {asset_name!r} has unsupported digest format {digest_raw!r}"
        )
    if match.group(1) != actual_sha256:
        raise PromotionError(
            f"GitHub release asset digest mismatch for {asset_name}: remote {match.group(1)} != local {actual_sha256}"
        )


def resolve_and_verify_git_provenance(
    repo_root: Path,
    main_ref: str,
    beta_commit: str,
    beta_target_sha: str | None,
    release_commitish: str | None,
    requested_version: str | None,
    beta_base_version: str,
    check_remote_tags: bool,
) -> tuple[str, str, str]:
    if not HEX_SHORT_OR_FULL_RE.match(beta_commit):
        raise PromotionError(f"Invalid beta latest.json commit {beta_commit!r}")
    if beta_target_sha is not None:
        if not HEX40_RE.match(beta_target_sha):
            raise PromotionError(f"Invalid beta latest.json target_sha {beta_target_sha!r}")
        if not beta_target_sha.startswith(beta_commit):
            raise PromotionError(
                f"Beta latest.json target_sha {beta_target_sha!r} does not start with commit {beta_commit!r}"
            )
        candidate_ref = beta_target_sha
    elif release_commitish is not None and HEX40_RE.match(release_commitish):
        if not release_commitish.startswith(beta_commit):
            raise PromotionError(
                f"Beta release targetCommitish {release_commitish!r} does not match latest.json commit {beta_commit!r}"
            )
        candidate_ref = release_commitish
    else:
        candidate_ref = beta_commit

    resolved_sha = run_git(repo_root, ["rev-parse", "--verify", f"{candidate_ref}^{{commit}}"]).stdout.strip().lower()
    if not HEX40_RE.match(resolved_sha):
        raise PromotionError(f"Could not resolve full 40-char commit SHA for {candidate_ref!r}")
    if beta_target_sha is not None and resolved_sha != beta_target_sha:
        raise PromotionError(
            f"Resolved commit {resolved_sha!r} != latest.json target_sha {beta_target_sha!r}"
        )
    if not resolved_sha.startswith(beta_commit):
        raise PromotionError(
            f"Resolved commit {resolved_sha!r} does not match latest.json commit {beta_commit!r}"
        )
    if release_commitish is not None and HEX40_RE.match(release_commitish) and release_commitish != resolved_sha:
        raise PromotionError(
            f"Beta release targetCommitish {release_commitish!r} != resolved target_sha {resolved_sha!r}"
        )

    ancestor = run_git(repo_root, ["merge-base", "--is-ancestor", resolved_sha, main_ref], check=False)
    if ancestor.returncode != 0:
        raise PromotionError(
            f"Promoted commit {resolved_sha} is not an ancestor of {main_ref!r}"
        )

    crate_versions: dict[str, str] = {}
    for rel_toml in WORKSPACE_CRATE_TOMLS:
        raw_toml = run_git(repo_root, ["show", f"{resolved_sha}:{rel_toml}"]).stdout
        try:
            parsed = tomllib.loads(raw_toml)
        except tomllib.TOMLDecodeError as exc:
            raise PromotionError(f"Failed to parse {rel_toml} at {resolved_sha}: {exc}") from exc
        ver = str(parsed.get("package", {}).get("version", "")).strip()
        if not STRICT_SEMVER_RE.match(ver):
            raise PromotionError(
                f"Invalid package.version {ver!r} in {rel_toml} at {resolved_sha} (expected X.Y.Z)"
            )
        crate_versions[rel_toml] = ver

    nsh_version = crate_versions["apps/m3-nsh/Cargo.toml"]
    for rel_toml, ver in crate_versions.items():
        if ver != nsh_version:
            raise PromotionError(
                f"{rel_toml} version {ver!r} != apps/m3-nsh/Cargo.toml {nsh_version!r} at {resolved_sha}"
            )

    if requested_version is not None:
        if not STRICT_SEMVER_RE.match(requested_version):
            raise PromotionError(
                f"Requested --version {requested_version!r} must be strict MAJOR.MINOR.PATCH without 'v'"
            )
        if requested_version != nsh_version:
            raise PromotionError(
                f"Requested --version {requested_version!r} != Cargo.toml version {nsh_version!r} at {resolved_sha}"
            )
        stable_version = requested_version
    else:
        stable_version = nsh_version

    if beta_base_version != stable_version:
        raise PromotionError(
            f"Source beta base version {beta_base_version!r} != target stable version {stable_version!r}"
        )

    stable_tag = f"v{stable_version}"
    local_tag = run_git(repo_root, ["rev-parse", "-q", "--verify", f"refs/tags/{stable_tag}"], check=False)
    if local_tag.returncode == 0:
        raise PromotionError(
            f"Tag {stable_tag!r} already exists locally at {local_tag.stdout.strip()}; refusing to overwrite"
        )
    if check_remote_tags:
        remote_tag = run_git(repo_root, ["ls-remote", "--tags", "origin", f"refs/tags/{stable_tag}"])
        if remote_tag.stdout.strip():
            raise PromotionError(
                f"Tag {stable_tag!r} already exists on origin ({remote_tag.stdout.strip()}); refusing to overwrite"
            )

    return resolved_sha, resolved_sha[:7], stable_version


def normalize_archive_entry(raw_name: str, archive_path: Path) -> str | None:
    if raw_name in ("", "."):
        return None
    parts = Path(raw_name).parts
    if raw_name.startswith("/") or ".." in parts:
        raise PromotionError(f"Unsafe archive entry path in {archive_path}: {raw_name!r}")
    if any(part.startswith("._") for part in parts):
        raise PromotionError(f"Forbidden AppleDouble entry in {archive_path}: {raw_name!r}")
    normalized = raw_name[2:] if raw_name.startswith("./") else raw_name
    normalized = normalized.rstrip("/")
    if not normalized:
        return None
    top = Path(normalized).parts[0]
    if top != "M3.app" and normalized != "manifest.json":
        raise PromotionError(
            f"Unexpected top-level archive entry {raw_name!r} in {archive_path}"
        )
    return normalized


def repack_and_verify_archive(
    beta_archive: Path,
    stable_archive: Path,
    beta_version: str,
    stable_version: str,
    target: str,
    target_sha: str,
) -> dict:
    beta_files: dict[str, tuple[int, int, str]] = {}
    beta_dirs: set[str] = set()
    beta_manifest_bytes: bytes | None = None
    manifest_raw_name = "manifest.json"
    manifest_mtime = 0
    plist_bytes: bytes | None = None
    app_json_bytes: bytes | None = None
    primary_binary_path: str | None = None

    tmp_archive = stable_archive.with_name(f".{stable_archive.name}.tmp")
    stable_archive.parent.mkdir(parents=True, exist_ok=True)
    if tmp_archive.exists():
        tmp_archive.unlink()

    try:
        with tarfile.open(beta_archive, "r:gz") as src_tar, tarfile.open(tmp_archive, "w:gz") as dst_tar:
            for member in src_tar.getmembers():
                if member.issym() or member.islnk():
                    raise PromotionError(
                        f"Forbidden symlink/hardlink in {beta_archive}: {member.name!r}"
                    )
                if not (member.isdir() or member.isreg()):
                    raise PromotionError(
                        f"Unsupported tar entry type in {beta_archive}: {member.name!r}"
                    )
                normalized = normalize_archive_entry(member.name, beta_archive)
                if normalized is None:
                    continue
                if normalized == "manifest.json":
                    if beta_manifest_bytes is not None:
                        raise PromotionError(f"Duplicate manifest.json entry in {beta_archive}")
                    if not member.isreg():
                        raise PromotionError(f"manifest.json in {beta_archive} must be a regular file")
                    extracted = src_tar.extractfile(member)
                    if extracted is None:
                        raise PromotionError(f"Could not read manifest.json from {beta_archive}")
                    beta_manifest_bytes = extracted.read()
                    manifest_raw_name = member.name
                    manifest_mtime = member.mtime
                    continue

                member_copy = copy.deepcopy(member)
                if member.isdir():
                    beta_dirs.add(normalized)
                    dst_tar.addfile(member_copy)
                else:
                    if normalized in beta_files:
                        raise PromotionError(
                            f"Duplicate file entry {normalized!r} in {beta_archive}"
                        )
                    extracted = src_tar.extractfile(member)
                    if extracted is None:
                        raise PromotionError(f"Could not read {member.name!r} from {beta_archive}")
                    data = extracted.read()
                    if len(data) != member.size:
                        raise PromotionError(
                            f"Short read on {member.name!r} in {beta_archive}: {len(data)} != {member.size}"
                        )
                    digest = compute_bytes_sha256(data)
                    beta_files[normalized] = (member.size, member.mode, digest)
                    if normalized in ("M3.app/Contents/MacOS/m3-desktop", "M3.app/Contents/MacOS/m3-nsh"):
                        if primary_binary_path is not None:
                            raise PromotionError(
                                f"Ambiguous multiple primary binaries in {beta_archive}: "
                                f"{primary_binary_path!r} and {normalized!r}"
                            )
                        primary_binary_path = normalized
                    elif normalized == "M3.app/Contents/Info.plist":
                        plist_bytes = data
                    elif normalized == "M3.app/Contents/Resources/nsh/app.json":
                        app_json_bytes = data
                    dst_tar.addfile(member_copy, io.BytesIO(data))

            if beta_manifest_bytes is None:
                raise PromotionError(f"Beta archive {beta_archive} missing manifest.json")
            try:
                beta_meta = json.loads(beta_manifest_bytes.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                raise PromotionError(f"Invalid manifest.json in {beta_archive}: {exc}") from exc

            if beta_meta.get("schema_version") != 1:
                raise PromotionError(f"Unsupported manifest schema_version in {beta_archive}")
            if beta_meta.get("version") != beta_version:
                raise PromotionError(
                    f"Beta archive manifest version {beta_meta.get('version')!r} != {beta_version!r}"
                )
            if beta_meta.get("channel") != "beta":
                raise PromotionError(
                    f"Beta archive manifest channel {beta_meta.get('channel')!r} != 'beta'"
                )
            if beta_meta.get("target") != target:
                raise PromotionError(
                    f"Beta archive manifest target {beta_meta.get('target')!r} != {target!r}"
                )
            if beta_meta.get("signed") is not True or beta_meta.get("notarized") is not True:
                raise PromotionError(
                    f"Beta archive {beta_archive} manifest does not attest signed=true and notarized=true"
                )
            archive_commit = str(beta_meta.get("commit", "")).strip().lower()
            if not archive_commit or not target_sha.startswith(archive_commit):
                raise PromotionError(
                    f"Beta archive manifest commit {archive_commit!r} does not match target_sha {target_sha!r}"
                )
            if "bundle_version" in beta_meta and str(beta_meta.get("bundle_version")).strip() != stable_version:
                raise PromotionError(
                    f"Beta archive bundle_version {beta_meta.get('bundle_version')!r} != {stable_version!r}"
                )

            if primary_binary_path is None:
                raise PromotionError(
                    f"Beta archive {beta_archive} missing M3.app/Contents/MacOS/{{m3-desktop,m3-nsh}}"
                )
            bin_size, _, actual_bin_sha = beta_files[primary_binary_path]
            if bin_size <= 0:
                raise PromotionError(f"Primary binary {primary_binary_path} is empty")
            recorded_bin_sha = str(beta_meta.get("binary_sha256", "")).lower()
            if not HEX64_RE.match(recorded_bin_sha) or recorded_bin_sha != actual_bin_sha:
                raise PromotionError(
                    f"Beta archive binary_sha256 mismatch: manifest {recorded_bin_sha!r} != actual {actual_bin_sha!r}"
                )

            alan_entry = beta_files.get("M3.app/Contents/Resources/bin/alan")
            if alan_entry is None or alan_entry[0] <= 0:
                raise PromotionError(
                    f"Beta archive {beta_archive} missing non-empty M3.app/Contents/Resources/bin/alan"
                )
            if "alan_sha256" in beta_meta:
                recorded_alan_sha = str(beta_meta.get("alan_sha256", "")).lower()
                if not HEX64_RE.match(recorded_alan_sha) or recorded_alan_sha != alan_entry[2]:
                    raise PromotionError(
                        f"Beta archive alan_sha256 mismatch: manifest {recorded_alan_sha!r} != actual {alan_entry[2]!r}"
                    )

            codesig_entry = beta_files.get("M3.app/Contents/_CodeSignature/CodeResources")
            if codesig_entry is None or codesig_entry[0] <= 0:
                raise PromotionError(
                    f"Beta archive {beta_archive} missing M3.app/Contents/_CodeSignature/CodeResources"
                )
            staple_entry = beta_files.get("M3.app/Contents/CodeResources")
            if staple_entry is None or staple_entry[0] <= 0:
                raise PromotionError(
                    f"Beta archive {beta_archive} missing stapled notarization ticket M3.app/Contents/CodeResources"
                )

            if plist_bytes is None:
                raise PromotionError(f"Beta archive {beta_archive} missing M3.app/Contents/Info.plist")
            try:
                plist_data = plistlib.loads(plist_bytes)
            except Exception as exc:
                raise PromotionError(f"Invalid M3.app/Contents/Info.plist in {beta_archive}: {exc}") from exc
            if not isinstance(plist_data, dict):
                raise PromotionError(f"M3.app/Contents/Info.plist root must be a dict")
            short_ver = str(plist_data.get("CFBundleShortVersionString", "")).strip()
            if short_ver != stable_version:
                raise PromotionError(
                    f"M3.app is not channel-neutral for {stable_version}: "
                    f"Info.plist CFBundleShortVersionString is {short_ver!r} (expected {stable_version!r})"
                )
            bundle_ver = str(plist_data.get("CFBundleVersion", "")).strip()
            if not CF_BUNDLE_VERSION_RE.match(bundle_ver):
                raise PromotionError(
                    f"M3.app Info.plist CFBundleVersion {bundle_ver!r} is not a valid 1..3-integer build number"
                )

            if app_json_bytes is not None:
                try:
                    app_json = json.loads(app_json_bytes.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                    raise PromotionError(f"Invalid Resources/nsh/app.json in {beta_archive}: {exc}") from exc
                if str(app_json.get("version", "")).strip() != stable_version:
                    raise PromotionError(
                        f"M3.app Resources/nsh/app.json version is {app_json.get('version')!r}, "
                        f"expected channel-neutral {stable_version!r}"
                    )

            promoted_meta = dict(beta_meta)
            promoted_meta["schema_version"] = 1
            promoted_meta["version"] = stable_version
            promoted_meta["bundle_version"] = stable_version
            promoted_meta["channel"] = "stable"
            promoted_meta["target"] = target
            promoted_meta["commit"] = target_sha[:7]
            promoted_meta["promoted_from"] = beta_version
            promoted_meta["binary_sha256"] = actual_bin_sha
            promoted_meta["signed"] = True
            promoted_meta["notarized"] = True
            promoted_bytes = (json.dumps(promoted_meta, indent=2) + "\n").encode("utf-8")

            manifest_info = tarfile.TarInfo(name=manifest_raw_name)
            manifest_info.size = len(promoted_bytes)
            manifest_info.mode = 0o644
            manifest_info.mtime = manifest_mtime
            dst_tar.addfile(manifest_info, io.BytesIO(promoted_bytes))
    except Exception:
        if tmp_archive.exists():
            tmp_archive.unlink()
        raise

    tmp_archive.replace(stable_archive)

    # Read-back verification: prove M3.app tree in stable_archive is 100% byte-for-byte identical.
    stable_files: dict[str, tuple[int, int, str]] = {}
    stable_dirs: set[str] = set()
    with tarfile.open(stable_archive, "r:gz") as check_tar:
        for member in check_tar.getmembers():
            normalized = normalize_archive_entry(member.name, stable_archive)
            if normalized is None or normalized == "manifest.json":
                continue
            if member.isdir():
                stable_dirs.add(normalized)
            elif member.isreg():
                extracted = check_tar.extractfile(member)
                if extracted is None:
                    raise PromotionError(f"Read-back failed for {member.name!r} in {stable_archive}")
                data = extracted.read()
                stable_files[normalized] = (member.size, member.mode, compute_bytes_sha256(data))

    if stable_dirs != beta_dirs:
        raise PromotionError(
            f"Promoted archive directory tree diverged from beta archive: "
            f"{sorted(stable_dirs ^ beta_dirs)}"
        )
    if stable_files != beta_files:
        raise PromotionError("Promoted archive M3.app files are not byte-for-byte identical to beta archive")

    return {
        "binary_path": primary_binary_path,
        "binary_sha256": actual_bin_sha,
        "alan_sha256": alan_entry[2],
        "file_count": len(stable_files),
        "bundle_version": stable_version,
        "build_number": str(promoted_meta.get("build_number", "")).strip() or None,
    }


def write_promoted_signing_proof(
    dst_path: Path,
    beta_proof: dict[str, str],
    target: str,
    stable_version: str,
    beta_version: str,
    short_commit: str,
) -> None:
    lines = [
        f"target={target}",
        f"version={stable_version}",
        f"bundle_version={stable_version}",
    ]
    build_number = beta_proof.get("build_number")
    if build_number:
        lines.append(f"build_number={build_number}")
    lines.extend([
        "channel=stable",
        f"promoted_from={beta_version}",
        f"commit={short_commit}",
        "signed=true",
        "notarized=true",
        "notary_status=Accepted",
    ])
    atomic_write_text(dst_path, "\n".join(lines) + "\n")


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--beta-dir", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--beta-release-json", type=Path)
    parser.add_argument("--require-release-digest", action="store_true")
    parser.add_argument("--version")
    parser.add_argument("--source-beta-version")
    parser.add_argument("--repo-root", type=Path, default=Path("."))
    parser.add_argument("--main-ref", default="origin/main")
    parser.add_argument("--check-remote-tags", action="store_true")
    parser.add_argument("--repo", default=DEFAULT_REPO)
    parser.add_argument("--targets", default="aarch64-apple-darwin")
    parser.add_argument("--published-at")
    parser.add_argument("--summary-out", type=Path)
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    if not args.beta_dir.is_dir():
        raise PromotionError(f"--beta-dir is not a directory: {args.beta_dir}")

    target_list = [t.strip() for t in args.targets.split(",") if t.strip()]
    if not target_list:
        raise PromotionError("--targets cannot be empty")
    for target in target_list:
        if target not in SUPPORTED_TARGETS:
            raise PromotionError(f"Unsupported target {target!r}")

    if args.require_release_digest and args.beta_release_json is None:
        raise PromotionError("--require-release-digest requires --beta-release-json")

    release_commitish: str | None = None
    release_assets: dict[str, dict] = {}
    if args.beta_release_json is not None:
        release_commitish, release_assets = parse_release_metadata(args.beta_release_json)

    beta_latest_path = args.beta_dir / "latest.json"
    require_regular_file(beta_latest_path, "beta latest.json")
    if release_assets:
        verify_github_asset_digest(
            release_assets,
            "latest.json",
            beta_latest_path,
            compute_sha256(beta_latest_path),
            required=args.require_release_digest,
        )
    try:
        beta_latest = json.loads(beta_latest_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        raise PromotionError(f"Invalid beta latest.json: {exc}") from exc

    if beta_latest.get("schema_version") != 1:
        raise PromotionError(f"Unsupported beta latest.json schema_version: {beta_latest.get('schema_version')!r}")
    if beta_latest.get("product") != "m3":
        raise PromotionError(f"Unexpected beta latest.json product: {beta_latest.get('product')!r}")
    if beta_latest.get("channel") != "beta":
        raise PromotionError(f"Expected beta latest.json channel='beta', got {beta_latest.get('channel')!r}")
    if beta_latest.get("tag") != "beta":
        raise PromotionError(f"Expected beta latest.json tag='beta', got {beta_latest.get('tag')!r}")

    beta_version = str(beta_latest.get("version", "")).strip()
    pre_match = PRERELEASE_SEMVER_RE.match(beta_version)
    if not pre_match:
        raise PromotionError(
            f"Beta latest.json version {beta_version!r} is not a valid prerelease SemVer"
        )
    if args.source_beta_version and args.source_beta_version.strip():
        requested_beta = args.source_beta_version.strip()
        if requested_beta != beta_version:
            raise PromotionError(
                f"Requested --source-beta-version {requested_beta!r} != current beta latest.json version {beta_version!r}"
            )
    beta_base_version = f"{pre_match.group(1)}.{pre_match.group(2)}.{pre_match.group(3)}"

    beta_commit = str(beta_latest.get("commit", "")).strip().lower()
    raw_target_sha = beta_latest.get("target_sha")
    beta_target_sha = raw_target_sha.strip().lower() if isinstance(raw_target_sha, str) and raw_target_sha.strip() else None

    requested_version = args.version.strip() if args.version and args.version.strip() else None
    target_sha, short_commit, stable_version = resolve_and_verify_git_provenance(
        repo_root=args.repo_root,
        main_ref=args.main_ref,
        beta_commit=beta_commit,
        beta_target_sha=beta_target_sha,
        release_commitish=release_commitish,
        requested_version=requested_version,
        beta_base_version=beta_base_version,
        check_remote_tags=args.check_remote_tags,
    )

    checksums_path = args.beta_dir / "checksums.txt"
    checksums_map = parse_checksums_file(checksums_path)
    if release_assets:
        verify_github_asset_digest(
            release_assets,
            "checksums.txt",
            checksums_path,
            compute_sha256(checksums_path),
            required=args.require_release_digest,
        )

    args.output_dir.mkdir(parents=True, exist_ok=True)
    targets_summary: dict[str, dict] = {}
    targets_map = beta_latest.get("targets")
    if not isinstance(targets_map, dict):
        raise PromotionError("Beta latest.json missing 'targets' object")

    for target in target_list:
        beta_asset = f"m3-{beta_version}-{target}.tar.gz"
        entry = targets_map.get(target)
        if not isinstance(entry, dict):
            raise PromotionError(f"Beta latest.json missing target {target!r}")
        if entry.get("asset") != beta_asset:
            raise PromotionError(
                f"Beta latest.json target {target!r} asset {entry.get('asset')!r} != {beta_asset!r}"
            )
        if entry.get("signed") is not True or entry.get("notarized") is not True:
            raise PromotionError(
                f"Beta latest.json target {target!r} must have signed=true and notarized=true"
            )
        expected_sha = str(entry.get("sha256", "")).strip().lower()
        if not HEX64_RE.match(expected_sha):
            raise PromotionError(f"Beta latest.json target {target!r} has invalid sha256 {expected_sha!r}")
        expected_size = entry.get("size")
        if not isinstance(expected_size, int) or expected_size <= 0:
            raise PromotionError(f"Beta latest.json target {target!r} has invalid size {expected_size!r}")

        beta_archive = args.beta_dir / beta_asset
        require_regular_file(beta_archive, f"beta archive for {target}")
        if beta_archive.stat().st_size != expected_size:
            raise PromotionError(
                f"Beta archive size mismatch for {beta_asset}: "
                f"actual {beta_archive.stat().st_size} != manifest {expected_size}"
            )
        actual_sha = compute_sha256(beta_archive)
        if actual_sha != expected_sha:
            raise PromotionError(
                f"Beta archive SHA-256 mismatch for {beta_asset}: "
                f"actual {actual_sha} != latest.json {expected_sha}"
            )
        if checksums_map.get(beta_asset) != actual_sha:
            raise PromotionError(
                f"Beta archive SHA-256 mismatch against checksums.txt for {beta_asset}: "
                f"checksums.txt {checksums_map.get(beta_asset)!r} != actual {actual_sha}"
            )
        verify_sidecar_sha256(args.beta_dir / f"{beta_asset}.sha256", beta_asset, actual_sha)
        if release_assets:
            verify_github_asset_digest(
                release_assets,
                beta_asset,
                beta_archive,
                actual_sha,
                required=args.require_release_digest,
            )

        proof_path = args.beta_dir / f"signing-proof-{target}.txt"
        beta_proof = parse_signing_proof(proof_path)
        if release_assets:
            verify_github_asset_digest(
                release_assets,
                proof_path.name,
                proof_path,
                compute_sha256(proof_path),
                required=args.require_release_digest,
            )
        if beta_proof.get("target") != target:
            raise PromotionError(f"Signing proof target {beta_proof.get('target')!r} != {target!r}")
        if beta_proof.get("version") != beta_version:
            raise PromotionError(
                f"Signing proof version {beta_proof.get('version')!r} != {beta_version!r}"
            )
        if beta_proof.get("channel") != "beta":
            raise PromotionError(f"Signing proof channel {beta_proof.get('channel')!r} != 'beta'")
        if beta_proof.get("signed") != "true":
            raise PromotionError("Signing proof does not attest signed=true")
        if beta_proof.get("notarized") != "true":
            raise PromotionError("Signing proof does not attest notarized=true")
        if beta_proof.get("notary_status") != "Accepted":
            raise PromotionError(
                f"Signing proof notary_status is {beta_proof.get('notary_status')!r} (expected 'Accepted')"
            )
        if "bundle_version" in beta_proof and beta_proof["bundle_version"] != stable_version:
            raise PromotionError(
                f"Signing proof bundle_version {beta_proof['bundle_version']!r} != {stable_version!r}"
            )
        if "commit" in beta_proof and not target_sha.startswith(beta_proof["commit"].lower()):
            raise PromotionError(
                f"Signing proof commit {beta_proof['commit']!r} does not match target_sha {target_sha!r}"
            )

        notary_path = args.beta_dir / f"notary-{target}.json"
        verify_notary_report(notary_path)
        if release_assets:
            verify_github_asset_digest(
                release_assets,
                notary_path.name,
                notary_path,
                compute_sha256(notary_path),
                required=args.require_release_digest,
            )

        stable_asset = f"m3-{stable_version}-{target}.tar.gz"
        stable_archive = args.output_dir / stable_asset
        repack_info = repack_and_verify_archive(
            beta_archive=beta_archive,
            stable_archive=stable_archive,
            beta_version=beta_version,
            stable_version=stable_version,
            target=target,
            target_sha=target_sha,
        )
        stable_archive_sha = compute_sha256(stable_archive)
        atomic_write_text(
            args.output_dir / f"{stable_asset}.sha256",
            f"{stable_archive_sha}  {stable_asset}\n",
        )
        shutil.copyfile(notary_path, args.output_dir / f"notary-{target}.json")
        write_promoted_signing_proof(
            dst_path=args.output_dir / f"signing-proof-{target}.txt",
            beta_proof=beta_proof,
            target=target,
            stable_version=stable_version,
            beta_version=beta_version,
            short_commit=short_commit,
        )
        targets_summary[target] = {
            "archive": stable_asset,
            "archive_sha256": stable_archive_sha,
            "size": stable_archive.stat().st_size,
            "binary_sha256": repack_info["binary_sha256"],
            "alan_sha256": repack_info["alan_sha256"],
            "bundle_file_count": repack_info["file_count"],
        }

    manifest_script = Path(__file__).resolve().with_name("generate-release-manifest.py")
    manifest_cmd = [
        sys.executable,
        str(manifest_script),
        "--assets-dir",
        str(args.output_dir),
        "--version",
        stable_version,
        "--tag",
        f"v{stable_version}",
        "--channel",
        "stable",
        "--commit",
        short_commit,
        "--target-sha",
        target_sha,
        "--promoted-from",
        beta_version,
        "--repo",
        args.repo,
        "--targets",
        ",".join(target_list),
        "--verify-archives",
        "--require-apple-notarized",
    ]
    if args.published_at:
        manifest_cmd.extend(["--published-at", args.published_at])
    manifest_proc = subprocess.run(manifest_cmd, capture_output=True, text=True)
    if manifest_proc.returncode != 0:
        detail = manifest_proc.stderr.strip() or manifest_proc.stdout.strip()
        raise PromotionError(f"generate-release-manifest.py failed: {detail}")

    summary = {
        "schema_version": 1,
        "product": "m3",
        "channel": "stable",
        "version": stable_version,
        "tag": f"v{stable_version}",
        "commit": short_commit,
        "target_sha": target_sha,
        "promoted_from": beta_version,
        "targets": targets_summary,
    }
    if args.summary_out is not None:
        atomic_write_text(args.summary_out, json.dumps(summary, indent=2) + "\n")

    print(
        f"Promoted beta {beta_version} -> stable v{stable_version} "
        f"(commit={short_commit}, targets={','.join(target_list)})"
    )
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except PromotionError as exc:
        print(f"error: {exc}", file=sys.stderr)
        sys.exit(1)

#!/usr/bin/env python3
"""Offline self-tests for scripts/promote-release.py and scripts/generate-release-manifest.py."""

from __future__ import annotations

import hashlib
import io
import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

ROOT_DIR = Path(__file__).resolve().parent.parent
PROMOTE_SCRIPT = ROOT_DIR / "scripts" / "promote-release.py"
MANIFEST_SCRIPT = ROOT_DIR / "scripts" / "generate-release-manifest.py"
TARGET = "aarch64-apple-darwin"


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    return sha256_bytes(path.read_bytes())


def git(cwd: Path, *args: str) -> str:
    proc = subprocess.run(
        ["git", "-C", str(cwd), *args],
        check=True,
        capture_output=True,
        text=True,
    )
    return proc.stdout.strip()


def write_crate_tomls(repo: Path, version: str) -> None:
    for rel, name in (
        ("apps/m3-nsh/Cargo.toml", "m3-nsh"),
        ("crates/m3-core/Cargo.toml", "m3-core"),
        ("crates/m3-cli/Cargo.toml", "m3-cli"),
    ):
        path = repo / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            f'[package]\nname = "{name}"\nversion = "{version}"\nedition = "2024"\n',
            encoding="utf-8",
        )


def add_tar_bytes(tar: tarfile.TarFile, name: str, data: bytes, mode: int, mtime: int = 1700000000) -> None:
    info = tarfile.TarInfo(name=name)
    info.size = len(data)
    info.mode = mode
    info.mtime = mtime
    tar.addfile(info, io.BytesIO(data))


def add_tar_dir(tar: tarfile.TarFile, name: str, mode: int = 0o755, mtime: int = 1700000000) -> None:
    info = tarfile.TarInfo(name=name)
    info.type = tarfile.DIRTYPE
    info.mode = mode
    info.mtime = mtime
    tar.addfile(info)


def snapshot_bundle_entries(archive_path: Path) -> dict[str, tuple[int, int, str]]:
    out: dict[str, tuple[int, int, str]] = {}
    with tarfile.open(archive_path, "r:gz") as tar:
        for member in tar.getmembers():
            norm = member.name[2:] if member.name.startswith("./") else member.name
            norm = norm.rstrip("/")
            if norm == "manifest.json" or not norm:
                continue
            if member.isreg():
                extracted = tar.extractfile(member)
                assert extracted is not None
                out[norm] = (member.size, member.mode, sha256_bytes(extracted.read()))
    return out


class PromoteReleaseTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="m3-promote-test-"))
        self.addCleanup(lambda: shutil.rmtree(self.tmp, ignore_errors=True))

    def create_fixture(
        self,
        *,
        cargo_version: str = "0.6.2",
        beta_version: str = "0.6.2-beta.20261226.42",
        plist_short_version: str = "0.6.2",
        app_json_version: str = "0.6.2",
        include_bundle_version: bool = True,
        include_stapled_ticket: bool = True,
        notary_status: str = "Accepted",
        proof_notarized: str = "true",
        commit_on_side_branch: bool = False,
        advance_main_after: bool = False,
    ) -> dict[str, Path | str]:
        case_dir = Path(tempfile.mkdtemp(dir=self.tmp))
        origin = case_dir / "origin.git"
        repo = case_dir / "repo"
        beta_dir = case_dir / "beta-assets"
        out_dir = case_dir / "stable-assets"
        origin.mkdir()
        repo.mkdir()
        beta_dir.mkdir()

        git(origin, "init", "--bare", "-b", "main")
        git(repo, "init", "-b", "main")
        git(repo, "config", "user.email", "test@example.com")
        git(repo, "config", "user.name", "M3 Test")
        git(repo, "remote", "add", "origin", str(origin))

        write_crate_tomls(repo, cargo_version)
        git(repo, "add", "-A")
        git(repo, "commit", "-m", f"prepare {cargo_version}")
        git(repo, "push", "-u", "origin", "main")

        if commit_on_side_branch:
            git(repo, "checkout", "-b", "side-experiment")
            (repo / "README.md").write_text("unmerged side branch\n", encoding="utf-8")
            git(repo, "add", "README.md")
            git(repo, "commit", "-m", "side commit")
            target_sha = git(repo, "rev-parse", "HEAD")
            git(repo, "checkout", "main")
        else:
            target_sha = git(repo, "rev-parse", "HEAD")
            if advance_main_after:
                (repo / "NOTES.md").write_text("docs update after beta\n", encoding="utf-8")
                git(repo, "add", "NOTES.md")
                git(repo, "commit", "-m", "docs follow-up")
                git(repo, "push", "origin", "main")

        git(repo, "fetch", "origin", "main")
        short_commit = target_sha[:7]

        bin_bytes = b"#!/bin/sh\necho 'm3 0.6.2'\n"
        alan_bytes = b"#!/bin/sh\necho 'alan 0.1.14'\n"
        codesig_bytes = b"<plist><dict><key>files</key><dict/></dict></plist>\n"
        staple_bytes = b"STAPLED-APPLE-NOTARIZATION-TICKET-BYTES\x00\x01\x02"
        plist_bytes = plistlib.dumps(
            {
                "CFBundleIdentifier": "systems.thinksmart.m3",
                "CFBundleExecutable": "m3-desktop",
                "CFBundleShortVersionString": plist_short_version,
                "CFBundleVersion": "42",
            }
        )
        app_json_bytes = (
            json.dumps(
                {
                    "name": "M3",
                    "id": "systems.thinksmart.m3",
                    "version": app_json_version,
                    "build": 42,
                },
                indent=2,
            )
            + "\n"
        ).encode("utf-8")
        bin_sha = sha256_bytes(bin_bytes)
        alan_sha = sha256_bytes(alan_bytes)

        archive_manifest: dict[str, object] = {
            "schema_version": 1,
            "version": beta_version,
            "build_number": "42",
            "channel": "beta",
            "target": TARGET,
            "commit": short_commit,
            "bundle_id": "systems.thinksmart.m3",
            "binary_sha256": bin_sha,
            "alan_sha256": alan_sha,
            "signed": True,
            "notarized": proof_notarized == "true",
        }
        if include_bundle_version:
            archive_manifest["bundle_version"] = plist_short_version
        manifest_bytes = (json.dumps(archive_manifest, indent=2) + "\n").encode("utf-8")

        beta_asset = f"m3-{beta_version}-{TARGET}.tar.gz"
        beta_archive = beta_dir / beta_asset
        with tarfile.open(beta_archive, "w:gz") as tar:
            for d in (
                "M3.app",
                "M3.app/Contents",
                "M3.app/Contents/MacOS",
                "M3.app/Contents/Resources",
                "M3.app/Contents/Resources/bin",
                "M3.app/Contents/Resources/nsh",
                "M3.app/Contents/_CodeSignature",
            ):
                add_tar_dir(tar, d)
            add_tar_bytes(tar, "M3.app/Contents/Info.plist", plist_bytes, 0o644)
            add_tar_bytes(tar, "M3.app/Contents/MacOS/m3-desktop", bin_bytes, 0o755)
            add_tar_bytes(tar, "M3.app/Contents/Resources/bin/alan", alan_bytes, 0o755)
            add_tar_bytes(tar, "M3.app/Contents/Resources/nsh/app.json", app_json_bytes, 0o644)
            add_tar_bytes(tar, "M3.app/Contents/_CodeSignature/CodeResources", codesig_bytes, 0o644)
            if include_stapled_ticket:
                add_tar_bytes(tar, "M3.app/Contents/CodeResources", staple_bytes, 0o644)
            add_tar_bytes(tar, "manifest.json", manifest_bytes, 0o644)

        beta_archive_sha = sha256_file(beta_archive)
        (beta_dir / f"{beta_asset}.sha256").write_text(
            f"{beta_archive_sha}  {beta_asset}\n",
            encoding="utf-8",
        )

        proof_path = beta_dir / f"signing-proof-{TARGET}.txt"
        proof_lines = [
            f"target={TARGET}",
            f"version={beta_version}",
        ]
        if include_bundle_version:
            proof_lines.append(f"bundle_version={plist_short_version}")
        proof_lines.extend(
            [
                "build_number=42",
                "channel=beta",
                f"commit={short_commit}",
                "signed=true",
                f"notarized={proof_notarized}",
                f"notary_status={notary_status}",
            ]
        )
        proof_path.write_text("\n".join(proof_lines) + "\n", encoding="utf-8")

        notary_path = beta_dir / f"notary-{TARGET}.json"
        notary_path.write_text(
            json.dumps(
                {
                    "status": notary_status,
                    "message": "Processing complete",
                    "id": "3a85600b-7056-454b-8fc1-d503ad30bbd4",
                }
            )
            + "\n",
            encoding="utf-8",
        )

        gen_cmd = [
            sys.executable,
            str(MANIFEST_SCRIPT),
            "--assets-dir",
            str(beta_dir),
            "--version",
            beta_version,
            "--tag",
            "beta",
            "--channel",
            "beta",
            "--commit",
            short_commit,
            "--target-sha",
            target_sha,
            "--targets",
            TARGET,
            "--published-at",
            "2026-12-26T10:00:00Z",
            "--verify-archives",
        ]
        if proof_notarized == "true":
            gen_cmd.append("--require-apple-notarized")
        subprocess.run(gen_cmd, check=True, capture_output=True, text=True)

        release_json = case_dir / "beta-release.json"
        assets_list = []
        for asset_file in (
            beta_archive,
            beta_dir / f"{beta_asset}.sha256",
            beta_dir / "latest.json",
            beta_dir / "checksums.txt",
            proof_path,
            notary_path,
        ):
            assets_list.append(
                {
                    "name": asset_file.name,
                    "size": asset_file.stat().st_size,
                    "digest": f"sha256:{sha256_file(asset_file)}",
                }
            )
        release_json.write_text(
            json.dumps(
                {
                    "tagName": "beta",
                    "targetCommitish": target_sha,
                    "assets": assets_list,
                },
                indent=2,
            )
            + "\n",
            encoding="utf-8",
        )

        return {
            "origin": origin,
            "repo": repo,
            "beta_dir": beta_dir,
            "out_dir": out_dir,
            "beta_archive": beta_archive,
            "release_json": release_json,
            "target_sha": target_sha,
            "short_commit": short_commit,
            "beta_version": beta_version,
            "bin_sha": bin_sha,
            "alan_sha": alan_sha,
        }

    def run_promote(
        self,
        fx: dict[str, Path | str],
        extra_args: list[str] | None = None,
    ) -> subprocess.CompletedProcess[str]:
        summary_path = self.tmp / "summary.json"
        cmd = [
            sys.executable,
            str(PROMOTE_SCRIPT),
            "--beta-dir",
            str(fx["beta_dir"]),
            "--output-dir",
            str(fx["out_dir"]),
            "--beta-release-json",
            str(fx["release_json"]),
            "--require-release-digest",
            "--repo-root",
            str(fx["repo"]),
            "--main-ref",
            "origin/main",
            "--check-remote-tags",
            "--published-at",
            "2026-12-26T11:00:00Z",
            "--summary-out",
            str(summary_path),
            *(extra_args or []),
        ]
        return subprocess.run(cmd, capture_output=True, text=True)

    def test_happy_path_preserves_app_bundle_byte_for_byte(self) -> None:
        fx = self.create_fixture(advance_main_after=True)
        res = self.run_promote(fx)
        self.assertEqual(res.returncode, 0, msg=res.stderr)

        out_dir = Path(fx["out_dir"])
        beta_archive = Path(fx["beta_archive"])
        stable_archive = out_dir / f"m3-0.6.2-{TARGET}.tar.gz"
        self.assertTrue(stable_archive.is_file())

        # Every file inside M3.app (binary, alan, Info.plist, _CodeSignature, stapled CodeResources)
        # MUST be byte-for-byte and mode identical to the signed+notarized beta tarball.
        beta_entries = snapshot_bundle_entries(beta_archive)
        stable_entries = snapshot_bundle_entries(stable_archive)
        self.assertEqual(beta_entries, stable_entries)
        self.assertEqual(stable_entries["M3.app/Contents/MacOS/m3-desktop"][2], fx["bin_sha"])
        self.assertEqual(stable_entries["M3.app/Contents/Resources/bin/alan"][2], fx["alan_sha"])
        self.assertIn("M3.app/Contents/_CodeSignature/CodeResources", stable_entries)
        self.assertIn("M3.app/Contents/CodeResources", stable_entries)

        # Outer manifest.json inside stable archive is updated to stable with promoted_from provenance.
        with tarfile.open(stable_archive, "r:gz") as tar:
            outer_manifest = json.loads(tar.extractfile("manifest.json").read().decode("utf-8"))
        self.assertEqual(outer_manifest["version"], "0.6.2")
        self.assertEqual(outer_manifest["bundle_version"], "0.6.2")
        self.assertEqual(outer_manifest["channel"], "stable")
        self.assertEqual(outer_manifest["promoted_from"], fx["beta_version"])
        self.assertEqual(outer_manifest["binary_sha256"], fx["bin_sha"])
        self.assertTrue(outer_manifest["signed"])
        self.assertTrue(outer_manifest["notarized"])

        # Promoted latest.json, checksums.txt, sidecar, signing-proof, notary.json.
        latest = json.loads((out_dir / "latest.json").read_text(encoding="utf-8"))
        self.assertEqual(latest["channel"], "stable")
        self.assertEqual(latest["tag"], "v0.6.2")
        self.assertEqual(latest["version"], "0.6.2")
        self.assertEqual(latest["commit"], fx["short_commit"])
        self.assertEqual(latest["target_sha"], fx["target_sha"])
        self.assertEqual(latest["promoted_from"], fx["beta_version"])
        self.assertEqual(latest["targets"][TARGET]["sha256"], sha256_file(stable_archive))
        self.assertTrue(latest["targets"][TARGET]["signed"])
        self.assertTrue(latest["targets"][TARGET]["notarized"])

        sidecar = (out_dir / f"m3-0.6.2-{TARGET}.tar.gz.sha256").read_text(encoding="utf-8").strip()
        self.assertEqual(sidecar, f"{sha256_file(stable_archive)}  m3-0.6.2-{TARGET}.tar.gz")
        checksums = (out_dir / "checksums.txt").read_text(encoding="utf-8").strip()
        self.assertEqual(checksums, sidecar)

        proof = (out_dir / f"signing-proof-{TARGET}.txt").read_text(encoding="utf-8")
        self.assertIn("channel=stable\n", proof)
        self.assertIn("version=0.6.2\n", proof)
        self.assertIn(f"promoted_from={fx['beta_version']}\n", proof)
        self.assertIn("notary_status=Accepted\n", proof)
        self.assertEqual(
            (out_dir / f"notary-{TARGET}.json").read_bytes(),
            (Path(fx["beta_dir"]) / f"notary-{TARGET}.json").read_bytes(),
        )

    def test_rejects_tampered_beta_archive_sha256(self) -> None:
        fx = self.create_fixture()
        beta_archive = Path(fx["beta_archive"])
        raw = bytearray(beta_archive.read_bytes())
        raw[-1] ^= 0xFF
        beta_archive.write_bytes(bytes(raw))
        res = self.run_promote(fx)
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("SHA-256 mismatch", res.stderr)

    def test_rejects_mismatched_checksums_and_github_digest(self) -> None:
        fx = self.create_fixture()
        checksums = Path(fx["beta_dir"]) / "checksums.txt"
        checksums.write_text("0" * 64 + f"  {Path(fx['beta_archive']).name}\n", encoding="utf-8")
        res = self.run_promote(fx)
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("checksums.txt", res.stderr)

        fx2 = self.create_fixture()
        rel_path = Path(fx2["release_json"])
        doc = json.loads(rel_path.read_text(encoding="utf-8"))
        for item in doc["assets"]:
            if item["name"].endswith(".tar.gz"):
                item["digest"] = "sha256:" + "f" * 64
        rel_path.write_text(json.dumps(doc), encoding="utf-8")
        res2 = self.run_promote(fx2)
        self.assertNotEqual(res2.returncode, 0)
        self.assertIn("GitHub release asset digest mismatch", res2.stderr)

    def test_rejects_missing_or_unaccepted_notarization(self) -> None:
        fx_notary = self.create_fixture(notary_status="Invalid")
        res = self.run_promote(fx_notary)
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("Accepted", res.stderr)

        fx_proof = self.create_fixture(proof_notarized="false")
        res2 = self.run_promote(fx_proof)
        self.assertNotEqual(res2.returncode, 0)
        self.assertIn("notarized", res2.stderr)

        fx_ticket = self.create_fixture(include_stapled_ticket=False)
        res3 = self.run_promote(fx_ticket)
        self.assertNotEqual(res3.returncode, 0)
        self.assertIn("CodeResources", res3.stderr)

    def test_rejects_non_channel_neutral_info_plist(self) -> None:
        fx = self.create_fixture(
            plist_short_version="0.6.2-beta.20261226.42",
            app_json_version="0.6.2-beta.20261226.42",
            include_bundle_version=False,
        )
        res = self.run_promote(fx)
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("CFBundleShortVersionString", res.stderr)

    def test_rejects_version_and_source_beta_mismatches(self) -> None:
        fx = self.create_fixture()
        res_ver = self.run_promote(fx, ["--version", "0.6.3"])
        self.assertNotEqual(res_ver.returncode, 0)
        self.assertIn("Cargo.toml version", res_ver.stderr)

        res_v_prefix = self.run_promote(fx, ["--version", "v0.6.2"])
        self.assertNotEqual(res_v_prefix.returncode, 0)
        self.assertIn("MAJOR.MINOR.PATCH", res_v_prefix.stderr)

        res_beta = self.run_promote(fx, ["--source-beta-version", "0.6.2-beta.20261226.99"])
        self.assertNotEqual(res_beta.returncode, 0)
        self.assertIn("source-beta-version", res_beta.stderr)

    def test_rejects_unmerged_side_branch_commit(self) -> None:
        fx = self.create_fixture(commit_on_side_branch=True)
        res = self.run_promote(fx)
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("not an ancestor", res.stderr)

    def test_refuses_existing_local_or_remote_tag(self) -> None:
        fx = self.create_fixture()
        repo = Path(fx["repo"])
        git(repo, "tag", "v0.6.2", str(fx["target_sha"]))
        res_local = self.run_promote(fx)
        self.assertNotEqual(res_local.returncode, 0)
        self.assertIn("already exists locally", res_local.stderr)

        git(repo, "push", "origin", "refs/tags/v0.6.2")
        git(repo, "tag", "-d", "v0.6.2")
        res_remote = self.run_promote(fx)
        self.assertNotEqual(res_remote.returncode, 0)
        self.assertIn("already exists on origin", res_remote.stderr)

    def test_manifest_generator_verifies_binary_sha_and_stable_plist(self) -> None:
        fx = self.create_fixture(
            plist_short_version="0.6.2-beta.20261226.42",
            app_json_version="0.6.2-beta.20261226.42",
            include_bundle_version=False,
        )
        # Rename archive to look like a stable 0.6.2 build while Info.plist still carries -beta.
        bad_dir = self.tmp / "bad-stable"
        bad_dir.mkdir()
        stable_name = f"m3-0.6.2-{TARGET}.tar.gz"
        with tarfile.open(Path(fx["beta_archive"]), "r:gz") as src, tarfile.open(
            bad_dir / stable_name, "w:gz"
        ) as dst:
            for member in src.getmembers():
                if member.name == "manifest.json":
                    meta = json.loads(src.extractfile(member).read().decode("utf-8"))
                    meta["version"] = "0.6.2"
                    meta["channel"] = "stable"
                    meta["bundle_version"] = "0.6.2"
                    add_tar_bytes(dst, "manifest.json", json.dumps(meta).encode("utf-8"), 0o644)
                elif member.isdir():
                    dst.addfile(member)
                else:
                    add_tar_bytes(dst, member.name, src.extractfile(member).read(), member.mode)

        res = subprocess.run(
            [
                sys.executable,
                str(MANIFEST_SCRIPT),
                "--assets-dir",
                str(bad_dir),
                "--version",
                "0.6.2",
                "--tag",
                "v0.6.2",
                "--channel",
                "stable",
                "--targets",
                TARGET,
                "--verify-archives",
            ],
            capture_output=True,
            text=True,
        )
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("CFBundleShortVersionString", res.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)

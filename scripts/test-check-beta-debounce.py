#!/usr/bin/env python3
"""Offline self-tests for scripts/check-beta-debounce.py."""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT_DIR = Path(__file__).resolve().parent.parent
DEBOUNCE_SCRIPT = ROOT_DIR / "scripts" / "check-beta-debounce.py"

SPEC = importlib.util.spec_from_file_location("check_beta_debounce", DEBOUNCE_SCRIPT)
assert SPEC is not None and SPEC.loader is not None
debounce = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(debounce)


def git(cwd: Path, *args: str) -> str:
    proc = subprocess.run(
        ["git", "-C", str(cwd), *args],
        check=True,
        capture_output=True,
        text=True,
    )
    return proc.stdout.strip()


class BetaDebounceUnitTests(unittest.TestCase):
    def test_path_classification(self) -> None:
        # Ignored non-shippable paths
        for ignored in (
            "README.md",
            "docs/munger-workflow.md",
            "openspec/changes/foo/proposal.md",
            "website/src/App.tsx",
            "formal/m3_safety.qnt",
            "workbench/journal.json",
            ".scratch/notes.txt",
            "spikes/nautilus-trend/main.py",
            ".github/release-drafter.yml",
            ".github/dependabot.yml",
            ".github/PULL_REQUEST_TEMPLATE.md",
            ".github/ISSUE_TEMPLATE/bug.yml",
            ".github/workflows/website.yml",
            ".github/workflows/release-drafter.yml",
            ".github/workflows/kani-weekly.yml",
            ".github/workflows/mutation-weekly.yml",
            ".github/workflows/fuzz-weekly.yml",
            ".github/workflows/perf-weekly.yml",
            "skills/m3/SKILL.md",
        ):
            self.assertTrue(debounce.is_ignored_beta_path(ignored), f"expected ignored: {ignored}")

        # Eligible shippable or release-impacting paths (fail-closed)
        for eligible in (
            "crates/m3-core/src/lib.rs",
            "crates/m3-core/README.md",
            "apps/m3-nsh/src/main.rs",
            "apps/m3-nsh/README.md",
            "packages/m3-fileserver/alan-package.toml",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "scripts/assemble-macos-release.sh",
            "scripts/fetch-alan-bundle.sh",
            ".github/workflows/release-beta.yml",
            ".github/workflows/_release-build.yml",
            ".github/workflows/promote-stable.yml",
        ):
            self.assertFalse(debounce.is_ignored_beta_path(eligible), f"expected eligible: {eligible}")

    def test_evaluate_decisions(self) -> None:
        head = "a" * 40
        prev = "b" * 40

        dispatch = debounce.evaluate_beta_debounce(
            event_name="workflow_dispatch",
            head_sha=head,
            previous_beta_latest={"target_sha": head},
        )
        self.assertTrue(dispatch["should_build"])
        self.assertEqual(dispatch["reason"], "manual_dispatch")

        no_prev = debounce.evaluate_beta_debounce(
            event_name="push",
            head_sha=head,
            previous_beta_latest=None,
        )
        self.assertTrue(no_prev["should_build"])
        self.assertEqual(no_prev["reason"], "no_previous_beta")

        same_full = debounce.evaluate_beta_debounce(
            event_name="push",
            head_sha=head,
            previous_beta_latest={"target_sha": head},
        )
        self.assertFalse(same_full["should_build"])
        self.assertEqual(same_full["reason"], "same_sha")

        same_short = debounce.evaluate_beta_debounce(
            event_name="push",
            head_sha=head,
            previous_beta_latest={"commit": head[:7]},
        )
        self.assertFalse(same_short["should_build"])
        self.assertEqual(same_short["reason"], "same_sha")

        non_ancestor = debounce.evaluate_beta_debounce(
            event_name="push",
            head_sha=head,
            previous_beta_sha=prev,
            is_ancestor=False,
        )
        self.assertTrue(non_ancestor["should_build"])
        self.assertEqual(non_ancestor["reason"], "previous_beta_not_ancestor")

        docs_only = debounce.evaluate_beta_debounce(
            event_name="push",
            head_sha=head,
            previous_beta_sha=prev,
            changed_files=["README.md", "docs/architecture.md", "website/src/index.ts"],
            is_ancestor=True,
        )
        self.assertFalse(docs_only["should_build"])
        self.assertEqual(docs_only["reason"], "only_ignored_paths")
        self.assertEqual(docs_only["changed_count"], 3)

        mixed = debounce.evaluate_beta_debounce(
            event_name="push",
            head_sha=head,
            previous_beta_sha=prev,
            changed_files=["README.md", "crates/m3-core/src/calculator.rs"],
            is_ancestor=True,
        )
        self.assertTrue(mixed["should_build"])
        self.assertEqual(mixed["reason"], "eligible_changes")
        self.assertEqual(mixed["eligible_files"], ["crates/m3-core/src/calculator.rs"])


class BetaDebounceRepoIntegrationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="m3-beta-debounce-test-"))
        self.addCleanup(lambda: shutil.rmtree(self.tmp, ignore_errors=True))
        self.repo = self.tmp / "repo"
        self.repo.mkdir()
        git(self.repo, "init", "-b", "main")
        git(self.repo, "config", "user.email", "test@example.com")
        git(self.repo, "config", "user.name", "M3 Test")
        (self.repo / "crates/m3-core/src").mkdir(parents=True)
        (self.repo / "crates/m3-core/src/lib.rs").write_text("pub fn v1() {}\n", encoding="utf-8")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-m", "initial")
        self.sha1 = git(self.repo, "rev-parse", "HEAD")

    def run_cli(self, event: str, beta_latest: dict | None, head_ref: str = "HEAD") -> tuple[dict, dict[str, str]]:
        manifest_path = self.tmp / "beta-latest.json"
        if beta_latest is None:
            manifest_path.unlink(missing_ok=True)
        else:
            manifest_path.write_text(json.dumps(beta_latest), encoding="utf-8")
        gh_out = self.tmp / "github_output.txt"
        gh_out.write_text("", encoding="utf-8")

        cmd = [
            sys.executable,
            str(DEBOUNCE_SCRIPT),
            "--repo",
            str(self.repo),
            "--event",
            event,
            "--head-ref",
            head_ref,
            "--github-output",
            str(gh_out),
        ]
        if beta_latest is not None:
            cmd.extend(["--beta-latest", str(manifest_path)])
        proc = subprocess.run(cmd, check=True, capture_output=True, text=True)
        decision = json.loads(proc.stdout)
        outputs = dict(
            line.split("=", 1)
            for line in gh_out.read_text(encoding="utf-8").splitlines()
            if "=" in line
        )
        return decision, outputs

    def test_cli_end_to_end_same_sha_docs_and_code_changes(self) -> None:
        # 1. No previous beta -> builds
        d0, out0 = self.run_cli("push", None)
        self.assertTrue(d0["should_build"])
        self.assertEqual(out0["should_build"], "true")
        self.assertEqual(out0["reason"], "no_previous_beta")

        # 2. Same SHA -> skips
        d1, out1 = self.run_cli("push", {"target_sha": self.sha1})
        self.assertFalse(d1["should_build"])
        self.assertEqual(out1["should_build"], "false")
        self.assertEqual(out1["reason"], "same_sha")

        # 3. Docs/website-only commit -> skips
        (self.repo / "docs").mkdir()
        (self.repo / "docs/notes.md").write_text("docs update\n", encoding="utf-8")
        (self.repo / "website").mkdir()
        (self.repo / "website/index.html").write_text("<html/>\n", encoding="utf-8")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-m", "docs and website only")
        d2, out2 = self.run_cli("push", {"target_sha": self.sha1})
        self.assertFalse(d2["should_build"])
        self.assertEqual(out2["should_build"], "false")
        self.assertEqual(out2["reason"], "only_ignored_paths")
        self.assertEqual(out2["changed_count"], "2")
        self.assertEqual(out2["eligible_count"], "0")

        # 4. workflow_dispatch always builds even on docs-only delta
        d3, out3 = self.run_cli("workflow_dispatch", {"target_sha": self.sha1})
        self.assertTrue(d3["should_build"])
        self.assertEqual(out3["should_build"], "true")
        self.assertEqual(out3["reason"], "manual_dispatch")

        # 5. Rust source change after docs commit -> builds
        (self.repo / "crates/m3-core/src/lib.rs").write_text("pub fn v2() {}\n", encoding="utf-8")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-m", "core change")
        d4, out4 = self.run_cli("push", {"target_sha": self.sha1})
        self.assertTrue(d4["should_build"])
        self.assertEqual(out4["should_build"], "true")
        self.assertEqual(out4["reason"], "eligible_changes")
        self.assertEqual(out4["eligible_count"], "1")

        # 6. Unknown / non-ancestor beta SHA fails closed -> builds
        d5, out5 = self.run_cli("push", {"target_sha": "f" * 40})
        self.assertTrue(d5["should_build"])
        self.assertEqual(out5["should_build"], "true")
        self.assertEqual(out5["reason"], "previous_beta_not_ancestor")


if __name__ == "__main__":
    unittest.main(verbosity=2)

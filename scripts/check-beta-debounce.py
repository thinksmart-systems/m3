#!/usr/bin/env python3
"""Debounce guard for automated (push / schedule) M3 Release Beta runs.

Python 3 stdlib-only so docs/website/non-shippable or same-SHA pushes exit early
on Ubuntu with zero macOS runner spend and zero Apple notarization churn.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from typing import Any

BETA_DEBOUNCED_EVENTS: frozenset[str] = frozenset({"push", "schedule"})

# Paths under these prefixes are compiled into or packaged with M3 releases;
# never ignore markdown or data files inside them.
BETA_COMPILED_PREFIXES: tuple[str, ...] = (
    "crates/",
    "apps/m3-nsh/",
    "packages/",
)

BETA_IGNORED_PREFIXES: tuple[str, ...] = (
    "docs/",
    "openspec/",
    "website/",
    "formal/",
    "workbench/",
    ".scratch/",
    "spikes/",
    ".github/ISSUE_TEMPLATE/",
)

BETA_IGNORED_EXACT_PATHS: frozenset[str] = frozenset(
    {
        ".github/release-drafter.yml",
        ".github/dependabot.yml",
        ".github/PULL_REQUEST_TEMPLATE.md",
        ".github/workflows/release-drafter.yml",
        ".github/workflows/website.yml",
        ".github/workflows/kani-weekly.yml",
        ".github/workflows/mutation-weekly.yml",
        ".github/workflows/fuzz-weekly.yml",
        ".github/workflows/perf-weekly.yml",
    }
)

GIT_ENV_OVERRIDES: tuple[str, ...] = (
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
    "GIT_CONFIG_GLOBAL",
)

HEX40_RE = re.compile(r"^[0-9a-f]{40}$")
HEX_PREFIX_RE = re.compile(r"^[0-9a-f]{7,40}$")


def clean_git_env(base_env: dict[str, str] | None = None) -> dict[str, str]:
    source = base_env if base_env is not None else os.environ
    return {k: v for k, v in source.items() if k not in GIT_ENV_OVERRIDES}


def normalize_repo_path(raw_path: str | None) -> str:
    normalized = str(raw_path or "").strip().replace("\\", "/")
    while normalized.startswith("./"):
        normalized = normalized[2:]
    while normalized.startswith("/"):
        normalized = normalized[1:]
    return normalized


def is_ignored_beta_path(file_path: str | None) -> bool:
    normalized = normalize_repo_path(file_path)
    if not normalized:
        return True
    if any(normalized.startswith(prefix) for prefix in BETA_COMPILED_PREFIXES):
        return False
    if normalized.endswith(".md"):
        return True
    if normalized in BETA_IGNORED_EXACT_PATHS:
        return True
    return any(normalized.startswith(prefix) for prefix in BETA_IGNORED_PREFIXES)


def extract_beta_commit_sha(latest_manifest: dict[str, Any] | None) -> str | None:
    if not isinstance(latest_manifest, dict):
        return None
    for field in ("target_sha", "commit_sha", "commit"):
        value = latest_manifest.get(field)
        if isinstance(value, str):
            trimmed = value.strip().lower()
            if HEX_PREFIX_RE.fullmatch(trimmed):
                return trimmed
    return None


def evaluate_beta_debounce(
    *,
    event_name: str,
    head_sha: str,
    previous_beta_latest: dict[str, Any] | None = None,
    previous_beta_sha: str | None = None,
    changed_files: list[str] | None = None,
    is_ancestor: bool = True,
) -> dict[str, Any]:
    normalized_event = str(event_name or "").strip()
    normalized_head = str(head_sha or "").strip().lower()
    if not HEX40_RE.fullmatch(normalized_head):
        raise ValueError(f"Invalid head_sha (expected 40-char hex): {head_sha!r}")

    prev_raw = (
        previous_beta_sha
        if previous_beta_sha is not None
        else extract_beta_commit_sha(previous_beta_latest)
    )
    prev_sha = prev_raw.strip().lower() if isinstance(prev_raw, str) and prev_raw.strip() else None

    if normalized_event == "workflow_dispatch":
        return {
            "should_build": True,
            "reason": "manual_dispatch",
            "head_sha": normalized_head,
            "previous_beta_sha": prev_sha,
            "changed_count": 0,
            "eligible_files": [],
        }

    if normalized_event not in BETA_DEBOUNCED_EVENTS:
        return {
            "should_build": True,
            "reason": "non_debounced_event",
            "head_sha": normalized_head,
            "previous_beta_sha": prev_sha,
            "changed_count": 0,
            "eligible_files": [],
        }

    if not prev_sha:
        return {
            "should_build": True,
            "reason": "no_previous_beta",
            "head_sha": normalized_head,
            "previous_beta_sha": None,
            "changed_count": 0,
            "eligible_files": [],
        }

    if normalized_head == prev_sha or (
        len(prev_sha) >= 7 and normalized_head.startswith(prev_sha)
    ):
        return {
            "should_build": False,
            "reason": "same_sha",
            "head_sha": normalized_head,
            "previous_beta_sha": prev_sha,
            "changed_count": 0,
            "eligible_files": [],
        }

    if not is_ancestor:
        return {
            "should_build": True,
            "reason": "previous_beta_not_ancestor",
            "head_sha": normalized_head,
            "previous_beta_sha": prev_sha,
            "changed_count": 0,
            "eligible_files": [],
        }

    normalized_files = [p for p in (normalize_repo_path(f) for f in (changed_files or [])) if p]
    eligible_files = [f for f in normalized_files if not is_ignored_beta_path(f)]
    if not eligible_files:
        return {
            "should_build": False,
            "reason": "no_changed_files" if not normalized_files else "only_ignored_paths",
            "head_sha": normalized_head,
            "previous_beta_sha": prev_sha,
            "changed_count": len(normalized_files),
            "eligible_files": [],
        }

    return {
        "should_build": True,
        "reason": "eligible_changes",
        "head_sha": normalized_head,
        "previous_beta_sha": prev_sha,
        "changed_count": len(normalized_files),
        "eligible_files": eligible_files,
    }


def _run_git(
    repo_root: Path, args: list[str], *, allow_fail: bool = False
) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        ["git", "-C", str(repo_root), *args],
        env=clean_git_env(),
        text=True,
        capture_output=True,
    )
    if not allow_fail and proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit {proc.returncode}"
        raise RuntimeError(f"git {' '.join(args)} failed: {detail}")
    return proc


def inspect_repo_beta_debounce(
    *,
    repo_root: str | Path = ".",
    event_name: str,
    head_ref: str = "HEAD",
    beta_latest_path: str | Path | None = None,
    previous_beta_latest: dict[str, Any] | None = None,
) -> dict[str, Any]:
    resolved_root = Path(repo_root).resolve()
    head_sha = (
        _run_git(resolved_root, ["rev-parse", "--verify", f"{head_ref}^{{commit}}"])
        .stdout.strip()
        .lower()
    )

    manifest = previous_beta_latest
    if manifest is None and beta_latest_path:
        mpath = Path(beta_latest_path)
        if mpath.is_file():
            manifest = json.loads(mpath.read_text(encoding="utf-8"))

    normalized_event = str(event_name or "").strip()
    raw_prev = extract_beta_commit_sha(manifest)
    if not raw_prev or normalized_event not in BETA_DEBOUNCED_EVENTS:
        return evaluate_beta_debounce(
            event_name=normalized_event,
            head_sha=head_sha,
            previous_beta_latest=manifest,
            previous_beta_sha=raw_prev,
        )

    resolved_prev = _run_git(
        resolved_root, ["rev-parse", "--verify", f"{raw_prev}^{{commit}}"], allow_fail=True
    )
    if resolved_prev.returncode != 0:
        return evaluate_beta_debounce(
            event_name=normalized_event,
            head_sha=head_sha,
            previous_beta_latest=manifest,
            previous_beta_sha=raw_prev,
            is_ancestor=False,
        )

    prev_full_sha = resolved_prev.stdout.strip().lower()
    if prev_full_sha == head_sha:
        return evaluate_beta_debounce(
            event_name=normalized_event,
            head_sha=head_sha,
            previous_beta_latest=manifest,
            previous_beta_sha=prev_full_sha,
            is_ancestor=True,
            changed_files=[],
        )

    ancestor_check = _run_git(
        resolved_root,
        ["merge-base", "--is-ancestor", prev_full_sha, head_sha],
        allow_fail=True,
    )
    if ancestor_check.returncode != 0:
        return evaluate_beta_debounce(
            event_name=normalized_event,
            head_sha=head_sha,
            previous_beta_latest=manifest,
            previous_beta_sha=prev_full_sha,
            is_ancestor=False,
        )

    diff_proc = _run_git(
        resolved_root,
        ["diff", "--name-only", "--no-renames", "-z", f"{prev_full_sha}..{head_sha}"],
    )
    changed_files = [item for item in diff_proc.stdout.split("\0") if item]
    return evaluate_beta_debounce(
        event_name=normalized_event,
        head_sha=head_sha,
        previous_beta_latest=manifest,
        previous_beta_sha=prev_full_sha,
        is_ancestor=True,
        changed_files=changed_files,
    )


def write_github_output(output_file: str | Path | None, decision: dict[str, Any]) -> None:
    if not output_file:
        return
    lines = [
        f"should_build={'true' if decision['should_build'] else 'false'}",
        f"reason={decision['reason']}",
        f"head_sha={decision['head_sha']}",
        f"previous_beta_sha={decision['previous_beta_sha'] or ''}",
        f"changed_count={decision['changed_count']}",
        f"eligible_count={len(decision['eligible_files'])}",
    ]
    with Path(output_file).open("a", encoding="utf-8") as fh:
        fh.write("\n".join(lines) + "\n")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Debounce guard for automated M3 Release Beta runs."
    )
    parser.add_argument("--repo", default=".")
    parser.add_argument(
        "--event",
        default=os.environ.get("EVENT_NAME") or os.environ.get("GITHUB_EVENT_NAME") or "push",
    )
    parser.add_argument("--head-ref", default=os.environ.get("GITHUB_SHA") or "HEAD")
    parser.add_argument("--beta-latest", "--beta-manifest", dest="beta_latest", default=None)
    parser.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT") or "")
    args = parser.parse_args(argv)

    try:
        decision = inspect_repo_beta_debounce(
            repo_root=args.repo,
            event_name=args.event,
            head_ref=args.head_ref,
            beta_latest_path=args.beta_latest,
        )
        write_github_output(args.github_output, decision)
    except (ValueError, RuntimeError, OSError, json.JSONDecodeError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(decision, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

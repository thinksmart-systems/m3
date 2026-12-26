#!/usr/bin/env bash
set -euo pipefail

ROOT="${M3_QUALITY_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
BASELINE="$ROOT/scripts/rust-source-size-baseline.txt"
BASELINE_REL="scripts/rust-source-size-baseline.txt"
MAX_LINES=1500

export LC_ALL=C

base_ref="${M3_QUALITY_BASE_REF:-HEAD}"
if [[ "$base_ref" == "0000000000000000000000000000000000000000" ]]; then
    base_ref="HEAD"
fi

if [[ ! -f "$BASELINE" ]]; then
    printf 'error: missing Rust source-size baseline: %s\n' "$BASELINE" >&2
    exit 1
fi

exec python3 - "$ROOT" "$BASELINE" "$BASELINE_REL" "$MAX_LINES" "$base_ref" "${M3_QUALITY_GIT_DIR:-}" <<'PY'
import os
import re
import subprocess
import sys

root, baseline_path, baseline_rel, max_lines_s, base_ref, git_dir = sys.argv[1:7]
max_lines = int(max_lines_s)
int_re = re.compile(r"^[0-9]+$")


def split_lines_lf(text):
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    return lines


def parse_baseline(text, strict=True):
    limit = {}
    prev = ""
    failed = False
    for lineno, raw in enumerate(split_lines_lf(text), 1):
        stripped = raw.strip()
        if not stripped or stripped.startswith("#"):
            continue
        fields = raw.split()
        if strict:
            if len(fields) != 2 or not int_re.match(fields[1]):
                print(
                    f"error: malformed baseline entry at line {lineno}: {raw}",
                    file=sys.stderr,
                )
                failed = True
                continue
            path, count_s = fields
            if prev != "" and path.encode("utf-8") <= prev.encode("utf-8"):
                print(
                    f"error: baseline entries must be unique and sorted: {path}",
                    file=sys.stderr,
                )
                failed = True
            prev = path
            limit[path] = int(count_s)
        else:
            limit[fields[0]] = int(fields[1])
    return limit, failed


with open(baseline_path, "r", encoding="utf-8", errors="surrogateescape") as fh:
    baseline_text = fh.read()

limit, failed = parse_baseline(baseline_text, strict=True)


def iter_rs_files(scan_root):
    paths = []
    for top in ("crates", "apps"):
        top_abs = os.path.join(scan_root, top)
        if not os.path.isdir(top_abs):
            continue
        stack = [(top_abs, top)]
        while stack:
            cur_abs, cur_rel = stack.pop()
            with os.scandir(cur_abs) as it:
                for entry in it:
                    rel = f"{cur_rel}/{entry.name}"
                    if entry.is_dir(follow_symlinks=False):
                        stack.append((entry.path, rel))
                    elif entry.name.endswith(".rs") and entry.is_file(follow_symlinks=False):
                        paths.append((rel, entry.path))
    paths.sort(key=lambda item: item[0].encode("utf-8", "surrogateescape"))
    return paths


seen = set()
for rel, abs_path in iter_rs_files(root):
    with open(abs_path, "rb") as fh:
        lines = fh.read().count(b"\n")
    seen.add(rel)
    if rel in limit and limit[rel] <= max_lines:
        print(
            f"error: {rel} has a stale <= {max_lines}-line debt limit; remove or correct it",
            file=sys.stderr,
        )
        failed = True
    elif rel in limit and lines <= max_lines:
        print(
            f"error: {rel} is {lines} lines; remove its debt entry now that it is <= {max_lines}",
            file=sys.stderr,
        )
        failed = True
    elif lines > max_lines and rel not in limit:
        print(
            f"error: {rel} is {lines} lines; new Rust files must be <= {max_lines} lines",
            file=sys.stderr,
        )
        failed = True
    elif rel in limit and lines != limit[rel]:
        print(
            f"error: {rel} is {lines} lines but its ratchet is {limit[rel]}; update the baseline in the same change",
            file=sys.stderr,
        )
        failed = True

for path in limit:
    if path not in seen:
        print(
            f"error: baseline entry {path} no longer exists; remove it",
            file=sys.stderr,
        )
        failed = True

if failed:
    sys.exit(1)

git_cmd = ["git"]
if git_dir:
    git_cmd.append(f"--git-dir={git_dir}")

if (
    subprocess.run(
        git_cmd + ["cat-file", "-e", f"{base_ref}^{{commit}}"],
        cwd=root,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ).returncode
    != 0
):
    print(
        f"error: Rust source-size ratchet base is not a commit: {base_ref}",
        file=sys.stderr,
    )
    sys.exit(1)

if (
    subprocess.run(
        git_cmd + ["cat-file", "-e", f"{base_ref}:{baseline_rel}"],
        cwd=root,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ).returncode
    == 0
):
    base_text = subprocess.check_output(
        git_cmd + ["show", f"{base_ref}:{baseline_rel}"],
        cwd=root,
        text=True,
        errors="surrogateescape",
    )
    previous, _ = parse_baseline(base_text, strict=False)
    ratchet_failed = False
    for raw in split_lines_lf(baseline_text):
        stripped = raw.strip()
        if not stripped or stripped.startswith("#"):
            continue
        fields = raw.split()
        path, count = fields[0], int(fields[1])
        if path not in previous:
            print(
                f"error: {path} is a new Rust source-size debt entry; split it to <= {max_lines} lines",
                file=sys.stderr,
            )
            ratchet_failed = True
            continue
        if count > previous[path]:
            print(
                f"error: {path} source-size debt grew from {previous[path]} to {count} lines",
                file=sys.stderr,
            )
            ratchet_failed = True
    if ratchet_failed:
        sys.exit(1)
else:
    print(f"Rust source-size ratchet baseline established relative to {base_ref}.")

print(f"Rust source-size ratchet passed ({max_lines}-line target).")
PY

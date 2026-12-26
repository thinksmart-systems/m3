#!/usr/bin/env bash
set -euo pipefail

ROOT="${M3_QUALITY_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
BASELINE="$ROOT/scripts/rust-dependency-baseline.txt"
BASELINE_REL="scripts/rust-dependency-baseline.txt"

export LC_ALL=C

base_ref="${M3_QUALITY_BASE_REF:-HEAD}"
if [[ "$base_ref" == "0000000000000000000000000000000000000000" ]]; then
    base_ref="HEAD"
fi

if [[ ! -f "$BASELINE" ]]; then
    printf 'error: missing Rust dependency baseline: %s\n' "$BASELINE" >&2
    exit 1
fi

exec python3 - "$ROOT" "$BASELINE" "$BASELINE_REL" "$base_ref" "${M3_QUALITY_GIT_DIR:-}" <<'PY'
import json
import os
import re
import subprocess
import sys

root, baseline_path, baseline_rel, base_ref, git_dir = sys.argv[1:6]

PKG_RE = re.compile(r"^m3-[a-z0-9-]+$")
UI_CORE_FORBIDDEN_RE = re.compile(
    r"^(nsh(-.*)?|m3-nsh|m3-cli|gpui|egui|iced|tauri|winit|ratatui)$"
)
UI_CLI_FORBIDDEN_RE = re.compile(
    r"^(nsh(-.*)?|m3-nsh|gpui|egui|iced|tauri|winit|ratatui)$"
)
CORE_SRC_FORBIDDEN_RE = re.compile(
    r"\b(nsh_core|nsh_base|nsh_ui_sdk|nsh_ui_agent|nsh_platform_macos|m3_nsh)\b"
)
BROKER_FORBIDDEN_RE = re.compile(
    r"^(longport(-.*)?|longbridge(-.*)?|apca|alpaca(-.*)?|ibapi|ibkr(-.*)?|"
    r"interactive[-_]brokers|futu(-.*)?|moomoo(-.*)?|tiger[-_]?open|"
    r"binance(-.*)?|coinbase(-.*)?|kraken(-.*)?|schwab|tradier|etrade|"
    r"robinhood|webull)$",
    re.IGNORECASE,
)


def split_lines_lf(text):
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    return lines


def validate_dependency_baseline(text):
    failed = False
    previous_package = ""
    expectations = []
    for lineno, raw in enumerate(split_lines_lf(text), 1):
        stripped = raw.strip()
        if not stripped or stripped.startswith("#"):
            continue
        parts = raw.split("|")
        if len(parts) != 2:
            print(
                f"error: dependency baseline line {lineno} must contain exactly one | separator",
                file=sys.stderr,
            )
            failed = True
            continue
        pkg, deps_field = parts
        if not PKG_RE.match(pkg):
            print(
                f"error: dependency baseline line {lineno} has invalid package {pkg}",
                file=sys.stderr,
            )
            failed = True
        if previous_package != "" and pkg.encode("utf-8") <= previous_package.encode("utf-8"):
            print(
                f"error: dependency baseline packages must be unique and sorted: {pkg}",
                file=sys.stderr,
            )
            failed = True
        previous_package = pkg
        if deps_field.startswith(" ") or deps_field.endswith(" ") or "  " in deps_field:
            print(
                f"error: dependency baseline for {pkg} has invalid spacing",
                file=sys.stderr,
            )
            failed = True
        previous_dep = ""
        for dep in deps_field.split(" "):
            if dep == "":
                continue
            if dep == "m3-nsh":
                print(
                    f"error: {pkg} cannot accept the desktop app crate m3-nsh as a dependency",
                    file=sys.stderr,
                )
                failed = True
            elif not PKG_RE.match(dep):
                print(
                    f"error: dependency baseline for {pkg} has invalid dependency {dep}",
                    file=sys.stderr,
                )
                failed = True
            if previous_dep != "" and dep.encode("utf-8") <= previous_dep.encode("utf-8"):
                print(
                    f"error: dependencies for {pkg} must be unique and sorted: {dep}",
                    file=sys.stderr,
                )
                failed = True
            previous_dep = dep
        expectations.append((pkg, deps_field))
    return expectations, failed


with open(baseline_path, "r", encoding="utf-8", errors="surrogateescape") as fh:
    baseline_text = fh.read()

expectations, invalid = validate_dependency_baseline(baseline_text)
if invalid:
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
        f"error: Rust dependency ratchet base is not a commit: {base_ref}",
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
    base_expectations, base_invalid = validate_dependency_baseline(base_text)
    if base_invalid:
        sys.exit(1)
    previous_edges = {
        (pkg, dep)
        for pkg, deps_field in base_expectations
        for dep in deps_field.split(" ")
        if dep
    }
    expanded = False
    for pkg, deps_field in expectations:
        for dep in deps_field.split(" "):
            if dep and (pkg, dep) not in previous_edges:
                print(
                    f"error: Rust dependency allowance expanded: {pkg} -> {dep}",
                    file=sys.stderr,
                )
                expanded = True
    if expanded:
        sys.exit(1)
else:
    print(f"Rust dependency ratchet baseline established relative to {base_ref}.")

# Single `cargo metadata --locked --format-version 1` pass for all graph queries.
meta_proc = subprocess.run(
    ["cargo", "metadata", "--locked", "--format-version", "1"],
    cwd=root,
    stdout=subprocess.PIPE,
    text=True,
)
if meta_proc.returncode != 0:
    sys.exit(meta_proc.returncode)

meta = json.loads(meta_proc.stdout)
pkg_by_id = {pkg["id"]: pkg for pkg in meta["packages"]}
resolve = meta.get("resolve") or {}
node_by_id = {node["id"]: node for node in resolve.get("nodes", [])}
ws_member_ids = list(meta.get("workspace_members", []))
ws_by_name = {pkg_by_id[pkg_id]["name"]: pkg_id for pkg_id in ws_member_ids}


def normal_dep_ids(pkg_id):
    node = node_by_id.get(pkg_id)
    if node is None:
        return []
    out = []
    for dep in node.get("deps", []):
        kinds = dep.get("dep_kinds")
        if not kinds or any(kind.get("kind") is None for kind in kinds):
            out.append(dep["pkg"])
    return out


def direct_m3_dependencies(pkg_name):
    pkg_id = ws_by_name.get(pkg_name)
    if pkg_id is None:
        return None
    deps = sorted(
        {
            pkg_by_id[dep_id]["name"]
            for dep_id in normal_dep_ids(pkg_id)
            if pkg_by_id[dep_id]["name"].startswith("m3-")
        }
    )
    return " ".join(deps)


def transitive_normal_names(start_ids, include_starts=False):
    visited = set()
    stack = []
    if include_starts:
        for pkg_id in start_ids:
            if pkg_id not in visited:
                visited.add(pkg_id)
                stack.append(pkg_id)
    else:
        for pkg_id in start_ids:
            for dep_id in normal_dep_ids(pkg_id):
                if dep_id not in visited:
                    visited.add(dep_id)
                    stack.append(dep_id)
    while stack:
        cur = stack.pop()
        for dep_id in normal_dep_ids(cur):
            if dep_id not in visited:
                visited.add(dep_id)
                stack.append(dep_id)
    return sorted({pkg_by_id[pkg_id]["name"] for pkg_id in visited})


failed = False

expected_packages = sorted({pkg for pkg, _ in expectations})
workspace_packages = sorted(ws_by_name.keys())
if workspace_packages != expected_packages:
    print(
        "error: Rust architecture inventory does not cover the complete workspace",
        file=sys.stderr,
    )
    print("  expected inventory:", file=sys.stderr)
    for pkg in expected_packages:
        print(pkg, file=sys.stderr)
    print("  actual workspace:", file=sys.stderr)
    for pkg in workspace_packages:
        print(pkg, file=sys.stderr)
    failed = True

for pkg, expected in expectations:
    actual = direct_m3_dependencies(pkg)
    if actual is None:
        print(
            f"error: baseline package {pkg} not found in workspace",
            file=sys.stderr,
        )
        failed = True
        continue
    if actual != expected:
        print(
            f"error: {pkg} normal M3 workspace dependencies\n"
            f"  expected: {expected or '<none>'}\n"
            f"  actual:   {actual or '<none>'}",
            file=sys.stderr,
        )
        failed = True

# 1. Enforce m3-core has zero UI / NSH dependencies (direct or transitive).
if "m3-core" in ws_by_name:
    core_deps = transitive_normal_names([ws_by_name["m3-core"]], include_starts=False)
    core_forbidden = [d for d in core_deps if UI_CORE_FORBIDDEN_RE.match(d)]
    if core_forbidden:
        print(
            "error: m3-core must have zero UI/nsh dependencies; found:",
            file=sys.stderr,
        )
        for dep in core_forbidden:
            print(dep, file=sys.stderr)
        failed = True
else:
    print("error: m3-core not found in workspace", file=sys.stderr)
    failed = True

core_src = os.path.join(root, "crates", "m3-core", "src")
if os.path.isdir(core_src):
    src_hits = []
    stack = [(core_src, "crates/m3-core/src")]
    files = []
    while stack:
        cur_abs, cur_rel = stack.pop()
        with os.scandir(cur_abs) as it:
            for entry in it:
                rel = f"{cur_rel}/{entry.name}"
                if entry.is_dir(follow_symlinks=False):
                    stack.append((entry.path, rel))
                elif entry.is_file(follow_symlinks=False):
                    files.append((rel, entry.path))
    files.sort(key=lambda item: item[0].encode("utf-8", "surrogateescape"))
    for rel, abs_path in files:
        with open(abs_path, "r", encoding="utf-8", errors="replace") as fh:
            for lineno, line in enumerate(fh, 1):
                if CORE_SRC_FORBIDDEN_RE.search(line):
                    src_hits.append(f"{rel}:{lineno}:{line.rstrip(chr(10))}")
    if src_hits:
        for hit in src_hits:
            print(hit, file=sys.stderr)
        print(
            "error: m3-core source references a forbidden UI/nsh crate",
            file=sys.stderr,
        )
        failed = True

# 2. Enforce m3-cli depends only on m3-core among workspace crates and has zero UI/NSH deps
#    except the pure-protocol `nsh-ui-agent` crate (zero UI deps: serde/serde_json/libc only).
#    `m3-core` stays 100% pure (zero `nsh-*` including `nsh-ui-agent`), and UI crates
#    (`nsh-core`, `nsh-base`, `nsh-ui-sdk`, `nsh-platform-*`, `m3-nsh`, etc.) remain forbidden.
if "m3-cli" in ws_by_name:
    cli_m3_deps = direct_m3_dependencies("m3-cli")
    if cli_m3_deps != "m3-core":
        print(
            f"error: m3-cli must depend only on m3-core among workspace crates "
            f"(found: {cli_m3_deps or '<none>'})",
            file=sys.stderr,
        )
        failed = True

    cli_deps = transitive_normal_names([ws_by_name["m3-cli"]], include_starts=False)
    cli_forbidden = [
        d
        for d in cli_deps
        if d != "nsh-ui-agent" and UI_CLI_FORBIDDEN_RE.match(d)
    ]
    if cli_forbidden:
        print(
            "error: m3-cli must have zero UI/nsh dependencies "
            "(only pure-protocol nsh-ui-agent is permitted); found:",
            file=sys.stderr,
        )
        for dep in cli_forbidden:
            print(dep, file=sys.stderr)
        failed = True
else:
    print("error: m3-cli not found in workspace", file=sys.stderr)
    failed = True

# 3. Staged Safety Gate: zero brokerage SDK crates across the entire workspace.
all_deps = transitive_normal_names(ws_member_ids, include_starts=True)
broker_forbidden = [d for d in all_deps if BROKER_FORBIDDEN_RE.match(d)]
if broker_forbidden:
    print(
        "error: Staged Safety Gate violation — forbidden brokerage SDK crate(s) found:",
        file=sys.stderr,
    )
    for dep in broker_forbidden:
        print(dep, file=sys.stderr)
    failed = True

if failed:
    sys.exit(1)

print("Rust architecture dependency gate passed.")
PY

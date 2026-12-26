set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

# Format all Rust crates
fmt:
    cargo fmt --all

# Verify Rust formatting without modifying files
fmt-check:
    cargo fmt --all -- --check

# Run Clippy with workspace deny rules and warnings-as-errors
lint:
    cargo clippy --workspace --locked --all-targets -- -D warnings

# Run all workspace unit and integration tests (uses cargo-nextest when installed)
test:
    @if command -v cargo-nextest >/dev/null 2>&1; then \
        cargo nextest run --workspace --locked; \
    else \
        cargo test --workspace --locked; \
    fi

# Run the lake screening latency test in isolation
perf-check:
    cargo test -p m3-core -- --ignored --test-threads=1

# Check Rust source-file size ratchet (<= 1,500 lines for new files)
source-size:
    ./scripts/check-rust-source-size.sh

# Check workspace crate-DAG ratchet and Staged Safety Gate
arch:
    ./scripts/check-rust-architecture.sh

# Run self-tests for governance ratchet scripts
governance-test:
    ./scripts/test-governance-scripts.sh

# Test Alan release selection, host capabilities and archive integrity offline
alan-bundle-test:
    bash scripts/test-alan-bundle.sh

# Test zero-rebuild beta-to-stable promotion and manifest verification offline
promote-test:
    python3 scripts/test-promote-release.py

# Check licenses, advisories, bans, and dependency sources with cargo-deny
deny:
    cargo deny check

# Check standalone fuzz targets compile
fuzz-check:
    cargo check --manifest-path fuzz/Cargo.toml

# Check for unused Cargo dependencies with cargo-machete
unused-deps:
    cargo machete

# Type-check all workspace targets, run governance self-tests, and verify XBRL Decimal math
check:
    cargo check --workspace --locked --all-targets
    ./scripts/test-governance-scripts.sh
    python3 scripts/test-promote-release.py
    python3 scripts/verify-xbrl-decimal.py

# Check Quint formal specifications under formal/ in parallel (requires quint CLI)
formal-check:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v quint >/dev/null 2>&1; then
        echo "error: quint is not installed (install with: npm install -g @informalsystems/quint@0.35.0)" >&2
        exit 1
    fi
    shopt -s nullglob
    specs=(formal/*.qnt)
    if (( ${#specs[@]} == 0 )); then
        echo "error: no Quint specifications found under formal/*.qnt" >&2
        exit 1
    fi
    tmp_dir="$(mktemp -d)"
    trap 'rm -rf "$tmp_dir"' EXIT

    pids=()
    for i in "${!specs[@]}"; do
        spec="${specs[$i]}"
        (
            spec_tmp="$tmp_dir/spec-$i"
            mkdir -p "$spec_tmp"
            if ! quint typecheck "$spec" >"$spec_tmp/typecheck.log" 2>&1; then
                cat "$spec_tmp/typecheck.log"
                exit 1
            fi
            quint test --backend=typescript "$spec" >"$spec_tmp/test.log" 2>&1 & pid_test=$!
            quint run --backend=typescript --max-steps=50 --max-samples=500 --invariant=safety_invariant --verbosity=1 "$spec" >"$spec_tmp/run.log" 2>&1 & pid_run=$!
            rc=0
            if ! wait "$pid_test"; then rc=1; fi
            if ! wait "$pid_run"; then rc=1; fi
            cat "$spec_tmp/typecheck.log" "$spec_tmp/test.log" "$spec_tmp/run.log"
            exit "$rc"
        ) >"$tmp_dir/$i.log" 2>&1 &
        pids+=($!)
    done

    failed=0
    for i in "${!pids[@]}"; do
        spec="${specs[$i]}"
        if wait "${pids[$i]}"; then
            printf '=== PASS: %s ===\n' "$spec"
            cat "$tmp_dir/$i.log"
        else
            printf '=== FAIL: %s ===\n' "$spec" >&2
            cat "$tmp_dir/$i.log" >&2
            failed=1
        fi
    done
    exit "$failed"

# Verify rustdoc builds cleanly with warnings denied
doc-check:
    RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps

# Check Rust AST invariants with ast-grep (falls back to sg or npx @ast-grep/cli)
ast-check:
    #!/usr/bin/env bash
    set -euo pipefail
    if command -v ast-grep >/dev/null 2>&1; then
        ast-grep test -c ast-grep/sgconfig.yml
        ast-grep scan -c ast-grep/sgconfig.yml crates apps
    elif command -v sg >/dev/null 2>&1 && sg --version 2>/dev/null | grep -qi "ast-grep"; then
        sg test -c ast-grep/sgconfig.yml
        sg scan -c ast-grep/sgconfig.yml crates apps
    elif command -v npx >/dev/null 2>&1; then
        npx -y --package @ast-grep/cli ast-grep test -c ast-grep/sgconfig.yml
        npx -y --package @ast-grep/cli ast-grep scan -c ast-grep/sgconfig.yml crates apps
    else
        echo "error: ast-grep is not installed (install with: brew install ast-grep or cargo install ast-grep --locked)" >&2
        exit 1
    fi

# Run independent static gates in parallel (fmt-check, source-size, arch, ast-check)
fast-check:
    #!/usr/bin/env bash
    set -euo pipefail
    tmp_dir="$(mktemp -d)"
    trap 'rm -rf "$tmp_dir"' EXIT

    labels=("fmt-check" "source-size" "arch" "ast-check")
    pids=()

    cargo fmt --all -- --check >"$tmp_dir/0.log" 2>&1 & pids+=($!)
    ./scripts/check-rust-source-size.sh >"$tmp_dir/1.log" 2>&1 & pids+=($!)
    ./scripts/check-rust-architecture.sh >"$tmp_dir/2.log" 2>&1 & pids+=($!)
    just ast-check >"$tmp_dir/3.log" 2>&1 & pids+=($!)

    failed=0
    for i in "${!pids[@]}"; do
        if ! wait "${pids[$i]}"; then
            printf '=== FAIL: %s ===\n' "${labels[$i]}" >&2
            cat "$tmp_dir/$i.log" >&2
            failed=1
        fi
    done
    if [[ "$failed" -ne 0 ]]; then
        exit 1
    fi
    printf 'fast-check passed (fmt-check, source-size, arch, ast-check).\n'

# Run parallel static gates plus targeted clippy & tests for crates affected since `base`
verify-fast base="origin/main" *flags="":
    #!/usr/bin/env bash
    set -euo pipefail
    base_ref="{{base}}"
    dry_run=0
    if [[ "$base_ref" == "--dry-run" ]]; then
        base_ref="origin/main"
        dry_run=1
    fi
    for flag in {{flags}}; do
        case "$flag" in
            --dry-run) dry_run=1 ;;
            *)
                printf 'error: unknown verify-fast flag: %s\n' "$flag" >&2
                exit 2
                ;;
        esac
    done

    if [[ "$dry_run" -eq 0 ]]; then
        just fast-check
    fi

    selection="$(python3 - "$base_ref" <<'PY'
    import json
    import os
    import subprocess
    import sys

    base = sys.argv[1]
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--no-deps", "--format-version", "1"],
            text=True,
        )
    )
    ws_root = os.path.realpath(meta["workspace_root"])
    ws_ids = set(meta["workspace_members"])
    ws_pkgs = [p for p in meta["packages"] if p["id"] in ws_ids]
    ws_names = {p["name"] for p in ws_pkgs}

    pkg_dirs = []
    rev_deps = {p["name"]: set() for p in ws_pkgs}
    for p in ws_pkgs:
        pkg_dir = os.path.relpath(os.path.dirname(os.path.realpath(p["manifest_path"])), ws_root)
        pkg_dir = pkg_dir.replace(os.sep, "/").rstrip("/")
        pkg_dirs.append((pkg_dir, p["name"]))
        for dep in p.get("dependencies", []):
            dep_name = dep["name"]
            if dep_name in ws_names:
                rev_deps[dep_name].add(p["name"])
    pkg_dirs.sort(key=lambda item: len(item[0]), reverse=True)

    if (
        subprocess.run(
            ["git", "rev-parse", "--verify", base + "^{commit}"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ).returncode
        != 0
    ):
        print("FULL\tmissing_base_ref")
        sys.exit(0)

    def git_lines(args):
        out = subprocess.check_output(["git"] + args, text=True)
        return [line for line in out.splitlines() if line]

    try:
        changed = set()
        changed.update(git_lines(["diff", "--name-only", "--no-renames", f"{base}...HEAD"]))
        changed.update(git_lines(["diff", "--name-only", "--no-renames"]))
        changed.update(git_lines(["diff", "--name-only", "--no-renames", "--cached"]))
        changed.update(git_lines(["ls-files", "--others", "--exclude-standard"]))
    except subprocess.CalledProcessError:
        print("FULL\tgit_diff_failed")
        sys.exit(0)

    if not changed:
        print("NONE\tno_changes")
        sys.exit(0)

    full_exact = {
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "clippy.toml",
        "deny.toml",
        "justfile",
        ".github/workflows/ci.yml",
    }
    full_prefixes = ("scripts/", ".cargo/", ".config/", ".githooks/", "ast-grep/")
    scripts_changed = any(
        p.startswith("scripts/") or p == ".githooks/pre-commit"
        for p in changed
    )

    for path in sorted(changed):
        if path in full_exact or path.startswith(full_prefixes):
            flag = "FULL_GOV" if scripts_changed else "FULL"
            print(f"{flag}\t{path}")
            sys.exit(0)

    direct = set()
    for path in sorted(changed):
        matched = False
        for pkg_dir, pkg_name in pkg_dirs:
            if pkg_dir == "." or path == pkg_dir or path.startswith(pkg_dir + "/"):
                direct.add(pkg_name)
                matched = True
                break
        if not matched and (path.endswith(".rs") or path.endswith("Cargo.toml")):
            if not path.startswith("fuzz/"):
                print(f"FULL\t{path}")
                sys.exit(0)

    if not direct:
        print("NONE\tno_rust_crates_affected")
        sys.exit(0)

    affected = set(direct)
    stack = list(direct)
    while stack:
        cur = stack.pop()
        for rdep in rev_deps.get(cur, ()):
            if rdep not in affected:
                affected.add(rdep)
                stack.append(rdep)

    print("CRATES\t" + " ".join(sorted(affected)))
    PY
    )"

    IFS=$'\t' read -r mode detail <<< "$selection"
    case "$mode" in
        NONE)
            printf 'verify-fast: %s relative to %s; skipping targeted clippy/tests.\n' "$detail" "$base_ref"
            ;;
        FULL|FULL_GOV)
            printf 'verify-fast: fail-closed to full workspace (trigger: %s).\n' "$detail"
            if [[ "$dry_run" -eq 1 ]]; then
                printf 'verify-fast (dry-run): would run fast-check'
                if [[ "$mode" == "FULL_GOV" ]]; then
                    printf ' + governance-test'
                fi
                printf ' + cargo clippy --workspace + cargo nextest run --workspace\n'
                exit 0
            fi
            if [[ "$mode" == "FULL_GOV" ]]; then
                ./scripts/test-governance-scripts.sh
            fi
            cargo clippy --workspace --locked --all-targets -- -D warnings
            if command -v cargo-nextest >/dev/null 2>&1; then
                cargo nextest run --workspace --locked
            else
                cargo test --workspace --locked
            fi
            ;;
        CRATES)
            printf 'verify-fast: targeting affected crates: %s\n' "$detail"
            if [[ "$dry_run" -eq 1 ]]; then
                printf 'verify-fast (dry-run): would run fast-check + cargo clippy/nextest for: %s\n' "$detail"
                exit 0
            fi
            pkg_args=()
            for crate in $detail; do
                pkg_args+=(-p "$crate")
            done
            cargo clippy "${pkg_args[@]}" --locked --all-targets -- -D warnings
            if command -v cargo-nextest >/dev/null 2>&1; then
                cargo nextest run "${pkg_args[@]}" --locked
            else
                cargo test "${pkg_args[@]}" --locked
            fi
            ;;
        *)
            printf 'error: unexpected verify-fast mode: %s\n' "$mode" >&2
            exit 1
            ;;
    esac

# Canonical non-mutating quality gate
quality: fast-check lint governance-test doc-check

# Install repository-managed git hooks
hooks-install:
    chmod +x .githooks/pre-commit
    git config core.hooksPath .githooks
    @echo "Installed git hooks from .githooks"

#!/usr/bin/env bash
set -euo pipefail

ROOT="${M3_QUALITY_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
BASELINE="$ROOT/scripts/rust-dependency-baseline.txt"
BASELINE_REL="scripts/rust-dependency-baseline.txt"
failed=0
base_baseline="$(mktemp)"
trap 'rm -f "$base_baseline"' EXIT

export LC_ALL=C

git_command=(git)
if [[ -n "${M3_QUALITY_GIT_DIR:-}" ]]; then
    git_command+=(--git-dir="$M3_QUALITY_GIT_DIR")
fi
base_ref="${M3_QUALITY_BASE_REF:-HEAD}"
if [[ "$base_ref" == "0000000000000000000000000000000000000000" ]]; then
    base_ref="HEAD"
fi

validate_dependency_baseline() {
    local baseline="$1"
    awk -F '|' '
        /^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
        NF != 2 {
            printf "error: dependency baseline line %d must contain exactly one | separator\n", NR > "/dev/stderr"
            failed = 1
            next
        }
        $1 !~ /^m3-[a-z0-9-]+$/ {
            printf "error: dependency baseline line %d has invalid package %s\n", NR, $1 > "/dev/stderr"
            failed = 1
        }
        previous_package != "" && $1 <= previous_package {
            printf "error: dependency baseline packages must be unique and sorted: %s\n", $1 > "/dev/stderr"
            failed = 1
        }
        {
            previous_package = $1
            if ($2 ~ /^ / || $2 ~ / $/ || $2 ~ /  /) {
                printf "error: dependency baseline for %s has invalid spacing\n", $1 > "/dev/stderr"
                failed = 1
            }
            count = split($2, dependencies, " ")
            previous_dependency = ""
            for (i = 1; i <= count; i++) {
                dependency = dependencies[i]
                if (dependency == "") {
                    continue
                }
                if (dependency == "m3-nsh") {
                    printf "error: %s cannot accept the desktop app crate m3-nsh as a dependency\n", $1 > "/dev/stderr"
                    failed = 1
                } else if (dependency !~ /^m3-[a-z0-9-]+$/) {
                    printf "error: dependency baseline for %s has invalid dependency %s\n", $1, dependency > "/dev/stderr"
                    failed = 1
                }
                if (previous_dependency != "" && dependency <= previous_dependency) {
                    printf "error: dependencies for %s must be unique and sorted: %s\n", $1, dependency > "/dev/stderr"
                    failed = 1
                }
                previous_dependency = dependency
            }
        }
        END { exit failed }
    ' "$baseline"
}

direct_m3_dependencies() {
    cargo tree -p "$1" --locked --depth 1 --edges normal --prefix none \
        --no-dedupe \
        --target all \
        | awk 'NR > 1 && $1 ~ /^m3-/ { print $1 }' \
        | sort -u \
        | paste -sd ' ' -
}

transitive_dependencies() {
    cargo tree -p "$1" --locked --edges normal --prefix none \
        | awk 'NR > 1 { print $1 }' \
        | sort -u
}

workspace_transitive_dependencies() {
    cargo tree --workspace --locked --edges normal --prefix none \
        | awk 'NF { print $1 }' \
        | sort -u
}

check_dependencies() {
    local package="$1"
    local expected="$2"
    local actual
    actual="$(direct_m3_dependencies "$package")"
    if [[ "$actual" != "$expected" ]]; then
        printf 'error: %s normal M3 workspace dependencies\n  expected: %s\n  actual:   %s\n' \
            "$package" "${expected:-<none>}" "${actual:-<none>}" >&2
        failed=1
    fi
}

cd "$ROOT"

if [[ ! -f "$BASELINE" ]]; then
    printf 'error: missing Rust dependency baseline: %s\n' "$BASELINE" >&2
    exit 1
fi

validate_dependency_baseline "$BASELINE"

if ! "${git_command[@]}" cat-file -e "$base_ref^{commit}" 2>/dev/null; then
    printf 'error: Rust dependency ratchet base is not a commit: %s\n' "$base_ref" >&2
    exit 1
fi

if "${git_command[@]}" cat-file -e "$base_ref:$BASELINE_REL" 2>/dev/null; then
    "${git_command[@]}" show "$base_ref:$BASELINE_REL" >"$base_baseline"
    validate_dependency_baseline "$base_baseline"
    awk -F '|' '
        /^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
        NR == FNR {
            count = split($2, dependencies, " ")
            for (i = 1; i <= count; i++) {
                if (dependencies[i] != "") {
                    previous[$1 SUBSEP dependencies[i]] = 1
                }
            }
            next
        }
        {
            count = split($2, dependencies, " ")
            for (i = 1; i <= count; i++) {
                dependency = dependencies[i]
                if (dependency != "" && !(($1 SUBSEP dependency) in previous)) {
                    printf "error: Rust dependency allowance expanded: %s -> %s\n", $1, dependency > "/dev/stderr"
                    failed = 1
                }
            }
        }
        END { exit failed }
    ' "$base_baseline" "$BASELINE"
else
    printf 'Rust dependency ratchet baseline established relative to %s.\n' "$base_ref"
fi

dependency_expectations=()
while IFS= read -r expectation; do
    if [[ -z "$expectation" || "$expectation" == \#* ]]; then
        continue
    fi
    dependency_expectations+=("$expectation")
done < "$BASELINE"

expected_packages="$({
    for expectation in "${dependency_expectations[@]}"; do
        printf '%s\n' "${expectation%%|*}"
    done
} | sort -u)"
workspace_packages="$(
    cargo tree --workspace --locked --depth 0 --prefix none \
        | awk 'NF { print $1 }' \
        | sort -u
)"
if [[ "$workspace_packages" != "$expected_packages" ]]; then
    printf 'error: Rust architecture inventory does not cover the complete workspace\n' >&2
    printf '  expected inventory:\n%s\n' "$expected_packages" >&2
    printf '  actual workspace:\n%s\n' "$workspace_packages" >&2
    failed=1
fi

for expectation in "${dependency_expectations[@]}"; do
    check_dependencies "${expectation%%|*}" "${expectation#*|}"
done

# 1. Enforce m3-core has zero UI / NSH dependencies (direct or transitive).
ui_forbidden_regex='^(nsh(-.*)?|m3-nsh|m3-cli|gpui|egui|iced|tauri|winit|ratatui)$'
core_deps="$(transitive_dependencies m3-core)"
if printf '%s\n' "$core_deps" | grep -E "$ui_forbidden_regex" >/dev/null 2>&1; then
    printf 'error: m3-core must have zero UI/nsh dependencies; found:\n' >&2
    printf '%s\n' "$core_deps" | grep -E "$ui_forbidden_regex" >&2
    failed=1
fi

if [[ -d crates/m3-core/src ]] && grep -rnE '\b(nsh_core|nsh_base|nsh_ui_sdk|nsh_ui_agent|nsh_platform_macos|m3_nsh)\b' crates/m3-core/src >&2; then
    printf 'error: m3-core source references a forbidden UI/nsh crate\n' >&2
    failed=1
fi

# 2. Enforce m3-cli depends only on m3-core among workspace crates and has zero UI/NSH deps
#    except the pure-protocol `nsh-ui-agent` crate (zero UI deps: serde/serde_json/libc only).
#    `m3-core` stays 100% pure (zero `nsh-*` including `nsh-ui-agent`), and UI crates
#    (`nsh-core`, `nsh-base`, `nsh-ui-sdk`, `nsh-platform-*`, `m3-nsh`, etc.) remain forbidden.
cli_m3_deps="$(direct_m3_dependencies m3-cli)"
if [[ "$cli_m3_deps" != "m3-core" ]]; then
    printf 'error: m3-cli must depend only on m3-core among workspace crates (found: %s)\n' "${cli_m3_deps:-<none>}" >&2
    failed=1
fi

cli_deps="$(transitive_dependencies m3-cli)"
cli_forbidden_deps="$(
    printf '%s\n' "$cli_deps" \
        | grep -v '^nsh-ui-agent$' \
        | grep -E '^(nsh(-.*)?|m3-nsh|gpui|egui|iced|tauri|winit|ratatui)$' \
        || true
)"
if [[ -n "$cli_forbidden_deps" ]]; then
    printf 'error: m3-cli must have zero UI/nsh dependencies (only pure-protocol nsh-ui-agent is permitted); found:\n' >&2
    printf '%s\n' "$cli_forbidden_deps" >&2
    failed=1
fi

# 3. Staged Safety Gate: zero brokerage SDK crates across the entire workspace.
broker_forbidden_regex='^(longport(-.*)?|longbridge(-.*)?|apca|alpaca(-.*)?|ibapi|ibkr(-.*)?|interactive[-_]brokers|futu(-.*)?|moomoo(-.*)?|tiger[-_]?open|binance(-.*)?|coinbase(-.*)?|kraken(-.*)?|schwab|tradier|etrade|robinhood|webull)$'
all_deps="$(workspace_transitive_dependencies)"
if printf '%s\n' "$all_deps" | grep -Ei "$broker_forbidden_regex" >/dev/null 2>&1; then
    printf 'error: Staged Safety Gate violation — forbidden brokerage SDK crate(s) found:\n' >&2
    printf '%s\n' "$all_deps" | grep -Ei "$broker_forbidden_regex" >&2
    failed=1
fi

if [[ "$failed" -ne 0 ]]; then
    exit 1
fi

printf 'Rust architecture dependency gate passed.\n'

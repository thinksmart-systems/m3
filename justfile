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
    python3 scripts/verify-xbrl-decimal.py

# Check Quint formal specifications under formal/ (requires quint CLI)
formal-check:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v quint >/dev/null 2>&1; then
        echo "error: quint is not installed (install with: npm install -g @informalsystems/quint@0.35.0)" >&2
        exit 1
    fi
    for spec in formal/human_sovereignty.qnt formal/annual_filing_selection.qnt; do
        quint typecheck "$spec"
        quint test --backend=typescript "$spec"
        quint run --backend=typescript --max-steps=50 --max-samples=500 --invariant=safety_invariant --verbosity=1 "$spec"
    done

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

# Canonical non-mutating quality gate
quality: fmt-check lint source-size arch governance-test doc-check ast-check

# Install repository-managed git hooks
hooks-install:
    chmod +x .githooks/pre-commit
    git config core.hooksPath .githooks
    @echo "Installed git hooks from .githooks"

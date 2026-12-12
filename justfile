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

# Check Rust source-file size ratchet (<= 1,500 lines for new files)
source-size:
    ./scripts/check-rust-source-size.sh

# Check workspace crate-DAG ratchet and Staged Safety Gate
arch:
    ./scripts/check-rust-architecture.sh

# Run self-tests for governance ratchet scripts
governance-test:
    ./scripts/test-governance-scripts.sh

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
    @if ! command -v quint >/dev/null 2>&1; then \
        echo "error: quint is not installed (install with: npm install -g @informalsystems/quint@0.35.0)" >&2; \
        exit 1; \
    fi; \
    echo "Typechecking and simulating Quint models..."; \
    quint typecheck formal/human_sovereignty.qnt; \
    quint run --max-steps=50 --max-samples=500 --invariant=safety_invariant formal/human_sovereignty.qnt; \
    quint typecheck formal/backtest_pit.qnt; \
    quint run --max-steps=50 --max-samples=500 --invariant=safety_invariant formal/backtest_pit.qnt

# Canonical non-mutating quality gate
quality: fmt-check lint source-size arch governance-test

# Install repository-managed git hooks
hooks-install:
    chmod +x .githooks/pre-commit
    git config core.hooksPath .githooks
    @echo "Installed git hooks from .githooks"

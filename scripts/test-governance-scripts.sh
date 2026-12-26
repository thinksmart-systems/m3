#!/usr/bin/env bash
set -euo pipefail

unset M3_QUALITY_BASE_REF M3_QUALITY_ROOT M3_QUALITY_GIT_DIR

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SIZE_SCRIPT="$ROOT/scripts/check-rust-source-size.sh"
ARCH_SCRIPT="$ROOT/scripts/check-rust-architecture.sh"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

fail() {
    printf 'FAIL: %s\n' "$1" >&2
    exit 1
}

init_git_repo() {
    local dir="$1"
    (
        cd "$dir"
        git init -q
        git config user.email "test@example.com"
        git config user.name "M3 Governance Test"
        git add -A
        git commit -q -m "initial"
    )
}

printf '1. Checking clean real repository state...\n'
"$SIZE_SCRIPT" >/dev/null || fail "check-rust-source-size.sh failed on clean repository"
"$ARCH_SCRIPT" >/dev/null || fail "check-rust-architecture.sh failed on clean repository"

printf '2. Testing check-rust-source-size.sh synthetic pass & violations...\n'
SIZE_REPO="$TMP_DIR/size-repo"
mkdir -p "$SIZE_REPO/crates/m3-core/src" "$SIZE_REPO/scripts"
printf 'pub fn ok() {}\n' > "$SIZE_REPO/crates/m3-core/src/lib.rs"
cat > "$SIZE_REPO/scripts/rust-source-size-baseline.txt" <<'EOF'
# Rust source files above the 1,500-line target.
EOF
init_git_repo "$SIZE_REPO"

M3_QUALITY_ROOT="$SIZE_REPO" "$SIZE_SCRIPT" >/dev/null \
    || fail "check-rust-source-size.sh failed on clean synthetic repo"

# Violation A: new file exceeding 1,500 lines
awk 'BEGIN { for (i = 1; i <= 1501; i++) print "// line " i }' > "$SIZE_REPO/crates/m3-core/src/too_big.rs"
if M3_QUALITY_ROOT="$SIZE_REPO" "$SIZE_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-source-size.sh unexpectedly passed on new >1500-line file"
fi
rm -f "$SIZE_REPO/crates/m3-core/src/too_big.rs"

# Violation B: existing baseline entry grows
awk 'BEGIN { for (i = 1; i <= 1600; i++) print "// line " i }' > "$SIZE_REPO/crates/m3-core/src/legacy.rs"
cat > "$SIZE_REPO/scripts/rust-source-size-baseline.txt" <<'EOF'
# Rust source files above the 1,500-line target.
crates/m3-core/src/legacy.rs 1600
EOF
(
    cd "$SIZE_REPO"
    git add -A
    git commit -q -m "add legacy baseline"
)
M3_QUALITY_ROOT="$SIZE_REPO" "$SIZE_SCRIPT" >/dev/null \
    || fail "check-rust-source-size.sh failed on matching legacy baseline"

awk 'BEGIN { for (i = 1; i <= 1605; i++) print "// line " i }' > "$SIZE_REPO/crates/m3-core/src/legacy.rs"
cat > "$SIZE_REPO/scripts/rust-source-size-baseline.txt" <<'EOF'
# Rust source files above the 1,500-line target.
crates/m3-core/src/legacy.rs 1605
EOF
if M3_QUALITY_ROOT="$SIZE_REPO" "$SIZE_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-source-size.sh unexpectedly passed when baseline debt grew"
fi

printf '3. Testing check-rust-architecture.sh synthetic pass & violations...\n'
ARCH_REPO="$TMP_DIR/arch-repo"
mkdir -p \
    "$ARCH_REPO/crates/m3-core/src" \
    "$ARCH_REPO/crates/m3-cli/src" \
    "$ARCH_REPO/apps/m3-nsh/src" \
    "$ARCH_REPO/vendor/nsh-core/src" \
    "$ARCH_REPO/vendor/nsh-ui-agent/src" \
    "$ARCH_REPO/vendor/longport/src" \
    "$ARCH_REPO/scripts"

cat > "$ARCH_REPO/Cargo.toml" <<'EOF'
[workspace]
members = ["crates/m3-core", "crates/m3-cli", "apps/m3-nsh"]
exclude = ["vendor/nsh-core", "vendor/nsh-ui-agent", "vendor/longport"]
resolver = "3"
EOF

cat > "$ARCH_REPO/crates/m3-core/Cargo.toml" <<'EOF'
[package]
name = "m3-core"
version = "0.1.0"
edition = "2024"
EOF
printf 'pub fn core_fn() {}\n' > "$ARCH_REPO/crates/m3-core/src/lib.rs"

cat > "$ARCH_REPO/crates/m3-cli/Cargo.toml" <<'EOF'
[package]
name = "m3-cli"
version = "0.1.0"
edition = "2024"

[dependencies]
m3-core = { path = "../m3-core" }
EOF
printf 'pub fn cli_fn() { m3_core::core_fn(); }\n' > "$ARCH_REPO/crates/m3-cli/src/lib.rs"

cat > "$ARCH_REPO/apps/m3-nsh/Cargo.toml" <<'EOF'
[package]
name = "m3-nsh"
version = "0.1.0"
edition = "2024"

[dependencies]
m3-core = { path = "../../crates/m3-core" }
m3-cli = { path = "../../crates/m3-cli" }
EOF
printf 'pub fn app_fn() { m3_cli::cli_fn(); }\n' > "$ARCH_REPO/apps/m3-nsh/src/lib.rs"

cat > "$ARCH_REPO/vendor/nsh-core/Cargo.toml" <<'EOF'
[package]
name = "nsh-core"
version = "0.1.0"
edition = "2024"
EOF
printf 'pub fn ui() {}\n' > "$ARCH_REPO/vendor/nsh-core/src/lib.rs"

cat > "$ARCH_REPO/vendor/nsh-ui-agent/Cargo.toml" <<'EOF'
[package]
name = "nsh-ui-agent"
version = "0.1.0"
edition = "2024"
EOF
printf 'pub fn protocol() {}\n' > "$ARCH_REPO/vendor/nsh-ui-agent/src/lib.rs"

cat > "$ARCH_REPO/vendor/longport/Cargo.toml" <<'EOF'
[package]
name = "longport"
version = "0.1.0"
edition = "2024"
EOF
printf 'pub fn trade() {}\n' > "$ARCH_REPO/vendor/longport/src/lib.rs"

cat > "$ARCH_REPO/scripts/rust-dependency-baseline.txt" <<'EOF'
# Exact normal M3 workspace-crate dependencies.
m3-cli|m3-core
m3-core|
m3-nsh|m3-cli m3-core
EOF

if [[ -f "$ROOT/rust-toolchain.toml" ]]; then
    cp "$ROOT/rust-toolchain.toml" "$ARCH_REPO/rust-toolchain.toml"
fi
(cd "$ARCH_REPO" && cargo generate-lockfile --offline >/dev/null 2>&1)
init_git_repo "$ARCH_REPO"

M3_QUALITY_ROOT="$ARCH_REPO" "$ARCH_SCRIPT" >/dev/null \
    || fail "check-rust-architecture.sh failed on clean synthetic workspace"

# Violation A: m3-core depends on nsh-core
cat >> "$ARCH_REPO/crates/m3-core/Cargo.toml" <<'EOF'

[dependencies]
nsh-core = { path = "../../vendor/nsh-core" }
EOF
(cd "$ARCH_REPO" && cargo generate-lockfile --offline >/dev/null 2>&1)
if M3_QUALITY_ROOT="$ARCH_REPO" "$ARCH_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-architecture.sh unexpectedly passed when m3-core depended on nsh-core"
fi
(cd "$ARCH_REPO" && git checkout -- crates/m3-core/Cargo.toml Cargo.lock)

# Violation B: brokerage SDK crate (longport) introduced in workspace
cat >> "$ARCH_REPO/crates/m3-cli/Cargo.toml" <<'EOF'
longport = { path = "../../vendor/longport" }
EOF
(cd "$ARCH_REPO" && cargo generate-lockfile --offline >/dev/null 2>&1)
if M3_QUALITY_ROOT="$ARCH_REPO" "$ARCH_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-architecture.sh unexpectedly passed when brokerage SDK crate was added"
fi
(cd "$ARCH_REPO" && git checkout -- crates/m3-cli/Cargo.toml Cargo.lock)

# Violation C: unauthorized workspace crate edge (m3-core -> m3-cli)
cat >> "$ARCH_REPO/crates/m3-core/Cargo.toml" <<'EOF'

[dependencies]
m3-cli = { path = "../m3-cli" }
EOF
if M3_QUALITY_ROOT="$ARCH_REPO" "$ARCH_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-architecture.sh unexpectedly passed on unauthorized workspace edge"
fi
(cd "$ARCH_REPO" && git checkout -- crates/m3-core/Cargo.toml Cargo.lock)

# Violation D: m3-core source references nsh_core
printf 'use nsh_core::ui;\n' >> "$ARCH_REPO/crates/m3-core/src/lib.rs"
if M3_QUALITY_ROOT="$ARCH_REPO" "$ARCH_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-architecture.sh unexpectedly passed on forbidden nsh_core source reference"
fi
(cd "$ARCH_REPO" && git checkout -- crates/m3-core/src/lib.rs)

# Positive case: m3-cli depending on pure-protocol nsh-ui-agent passes
cat >> "$ARCH_REPO/crates/m3-cli/Cargo.toml" <<'EOF'
nsh-ui-agent = { path = "../../vendor/nsh-ui-agent" }
EOF
(cd "$ARCH_REPO" && cargo generate-lockfile --offline >/dev/null 2>&1)
M3_QUALITY_ROOT="$ARCH_REPO" "$ARCH_SCRIPT" >/dev/null \
    || fail "check-rust-architecture.sh unexpectedly rejected pure-protocol nsh-ui-agent in m3-cli"
(cd "$ARCH_REPO" && git checkout -- crates/m3-cli/Cargo.toml Cargo.lock)

# Violation E: m3-cli depends on nsh-core (UI crate remains forbidden)
cat >> "$ARCH_REPO/crates/m3-cli/Cargo.toml" <<'EOF'
nsh-core = { path = "../../vendor/nsh-core" }
EOF
(cd "$ARCH_REPO" && cargo generate-lockfile --offline >/dev/null 2>&1)
if M3_QUALITY_ROOT="$ARCH_REPO" "$ARCH_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-architecture.sh unexpectedly passed when m3-cli depended on nsh-core"
fi
(cd "$ARCH_REPO" && git checkout -- crates/m3-cli/Cargo.toml Cargo.lock)

# Violation F: m3-core depends on nsh-ui-agent (m3-core stays 100% pure)
cat >> "$ARCH_REPO/crates/m3-core/Cargo.toml" <<'EOF'

[dependencies]
nsh-ui-agent = { path = "../../vendor/nsh-ui-agent" }
EOF
(cd "$ARCH_REPO" && cargo generate-lockfile --offline >/dev/null 2>&1)
if M3_QUALITY_ROOT="$ARCH_REPO" "$ARCH_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-architecture.sh unexpectedly passed when m3-core depended on nsh-ui-agent"
fi
(cd "$ARCH_REPO" && git checkout -- crates/m3-core/Cargo.toml Cargo.lock)

# Positive case: all-zero git push `before` SHA falls back cleanly to HEAD
(cd "$SIZE_REPO" && git checkout -- .)
if ! M3_QUALITY_ROOT="$ARCH_REPO" M3_QUALITY_BASE_REF="0000000000000000000000000000000000000000" "$ARCH_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-architecture.sh failed on all-zero base ref fallback"
fi
if ! M3_QUALITY_ROOT="$SIZE_REPO" M3_QUALITY_BASE_REF="0000000000000000000000000000000000000000" "$SIZE_SCRIPT" >/dev/null 2>&1; then
    fail "check-rust-source-size.sh failed on all-zero base ref fallback"
fi

printf 'All governance script self-tests passed.\n'

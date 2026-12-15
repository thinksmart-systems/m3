#!/usr/bin/env bash
set -euo pipefail

# Offline self-tests for scripts/fetch-alan-bundle.sh and
# scripts/generate-release-manifest.py bundled-alan archive verification.

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
FETCH_SCRIPT="$ROOT_DIR/scripts/fetch-alan-bundle.sh"
MANIFEST_SCRIPT="$ROOT_DIR/scripts/generate-release-manifest.py"

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/m3-test-alan-bundle.XXXXXX")"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

sha256_file() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print tolower($1)}'
  else
    sha256sum "$1" | awk '{print tolower($1)}'
  fi
}

echo "1. Testing ALAN_BUNDLE_BIN override (valid, missing, non-executable)..."
FAKE_BIN="$TMP_DIR/fake-alan"
cat > "$FAKE_BIN" <<'EOF'
#!/bin/sh
echo "alan 0.1.11-test"
EOF
chmod 755 "$FAKE_BIN"

OUT_BIN="$TMP_DIR/out1/Resources/bin/alan"
ALAN_BUNDLE_BIN="$FAKE_BIN" "$FETCH_SCRIPT" --dest "$OUT_BIN" >/dev/null
test -x "$OUT_BIN" || fail "staged ALAN_BUNDLE_BIN is not executable"
test "$("$OUT_BIN" --version)" = "alan 0.1.11-test" || fail "staged ALAN_BUNDLE_BIN output mismatch"

if ALAN_BUNDLE_BIN="$TMP_DIR/does-not-exist" "$FETCH_SCRIPT" --dest "$TMP_DIR/out-missing/alan" >/dev/null 2>&1; then
  fail "expected failure on missing ALAN_BUNDLE_BIN"
fi

NON_EXEC="$TMP_DIR/non-exec-alan"
cp "$FAKE_BIN" "$NON_EXEC"
chmod 644 "$NON_EXEC"
if ALAN_BUNDLE_BIN="$NON_EXEC" "$FETCH_SCRIPT" --dest "$TMP_DIR/out-nonexec/alan" >/dev/null 2>&1; then
  fail "expected failure on non-executable ALAN_BUNDLE_BIN"
fi

echo "2. Testing checksum-verified archive download (sidecar + pinned SHA-256 + tamper rejection)..."
VERSION="0.1.11"
TARGET="aarch64-apple-darwin"
REL_DIR="$TMP_DIR/releases/v${VERSION}"
mkdir -p "$REL_DIR" "$TMP_DIR/payload"
cp "$FAKE_BIN" "$TMP_DIR/payload/alan"
cat > "$TMP_DIR/payload/manifest.json" <<EOF
{"product":"alan-host","version":"$VERSION","target":"$TARGET","binaries":["alan"]}
EOF
ASSET="alan-host-${VERSION}-${TARGET}.tar.gz"
COPYFILE_DISABLE=1 tar -C "$TMP_DIR/payload" -czf "$REL_DIR/$ASSET" ./alan ./manifest.json
GOOD_SHA="$(sha256_file "$REL_DIR/$ASSET")"
printf '%s  %s\n' "$GOOD_SHA" "$ASSET" > "$REL_DIR/${ASSET}.sha256"

OUT_DL="$TMP_DIR/out-dl/Resources/bin/alan"
ALAN_BUNDLE_VERSION="$VERSION" \
ALAN_BUNDLE_TARGET="$TARGET" \
ALAN_BUNDLE_BASE_URL="file://$TMP_DIR/releases" \
  "$FETCH_SCRIPT" --dest "$OUT_DL" >/dev/null
test -x "$OUT_DL" || fail "downloaded alan binary is not executable"
test "$("$OUT_DL" --version)" = "alan 0.1.11-test" || fail "downloaded alan output mismatch"

OUT_PIN="$TMP_DIR/out-pin/Resources/bin/alan"
ALAN_BUNDLE_VERSION="$VERSION" \
ALAN_BUNDLE_TARGET="$TARGET" \
ALAN_BUNDLE_SHA256="$GOOD_SHA" \
ALAN_BUNDLE_BASE_URL="file://$TMP_DIR/releases" \
  "$FETCH_SCRIPT" --dest "$OUT_PIN" >/dev/null
test -x "$OUT_PIN" || fail "pinned-sha alan binary is not executable"

BAD_SHA="0000000000000000000000000000000000000000000000000000000000000000"
if ALAN_BUNDLE_VERSION="$VERSION" \
   ALAN_BUNDLE_TARGET="$TARGET" \
   ALAN_BUNDLE_SHA256="$BAD_SHA" \
   ALAN_BUNDLE_BASE_URL="file://$TMP_DIR/releases" \
   "$FETCH_SCRIPT" --dest "$TMP_DIR/out-badpin/alan" >/dev/null 2>&1; then
  fail "expected failure on mismatched ALAN_BUNDLE_SHA256"
fi
test ! -e "$TMP_DIR/out-badpin/alan" || fail "partial binary left behind after pinned SHA mismatch"

printf '%s  %s\n' "$BAD_SHA" "$ASSET" > "$REL_DIR/${ASSET}.sha256"
if ALAN_BUNDLE_VERSION="$VERSION" \
   ALAN_BUNDLE_TARGET="$TARGET" \
   ALAN_BUNDLE_BASE_URL="file://$TMP_DIR/releases" \
   "$FETCH_SCRIPT" --dest "$TMP_DIR/out-badsid/alan" >/dev/null 2>&1; then
  fail "expected failure on mismatched .sha256 sidecar"
fi
test ! -e "$TMP_DIR/out-badsid/alan" || fail "partial binary left behind after sidecar mismatch"

echo "3. Testing symlink rejection inside archive..."
mkdir -p "$TMP_DIR/symlink-payload"
ln -s /bin/sh "$TMP_DIR/symlink-payload/alan"
SYM_ARCHIVE="$REL_DIR/$ASSET"
COPYFILE_DISABLE=1 tar -C "$TMP_DIR/symlink-payload" -czf "$SYM_ARCHIVE" ./alan
SYM_SHA="$(sha256_file "$SYM_ARCHIVE")"
printf '%s  %s\n' "$SYM_SHA" "$ASSET" > "$REL_DIR/${ASSET}.sha256"
if ALAN_BUNDLE_VERSION="$VERSION" \
   ALAN_BUNDLE_TARGET="$TARGET" \
   ALAN_BUNDLE_BASE_URL="file://$TMP_DIR/releases" \
   "$FETCH_SCRIPT" --dest "$TMP_DIR/out-sym/alan" >/dev/null 2>&1; then
  fail "expected failure on symlinked ./alan in archive"
fi

echo "4. Testing generate-release-manifest.py bundled alan archive verification..."
make_m3_archive() {
  local dir="$1"
  local include_alan="$2"
  local stage="$dir/stage"
  mkdir -p "$stage/M3.app/Contents/MacOS" "$stage/M3.app/Contents/Resources/bin"
  printf '#!/bin/sh\necho m3\n' > "$stage/M3.app/Contents/MacOS/m3-desktop"
  printf '<plist version="1.0"><dict/></plist>\n' > "$stage/M3.app/Contents/Info.plist"
  if [ "$include_alan" = "1" ]; then
    printf '#!/bin/sh\necho alan\n' > "$stage/M3.app/Contents/Resources/bin/alan"
  fi
  local bin_sha
  bin_sha="$(sha256_file "$stage/M3.app/Contents/MacOS/m3-desktop")"
  cat > "$stage/manifest.json" <<EOF
{
  "schema_version": 1,
  "version": "0.6.1",
  "channel": "stable",
  "target": "aarch64-apple-darwin",
  "commit": "abcdef0",
  "bundle_id": "systems.thinksmart.m3",
  "binary_sha256": "$bin_sha",
  "signed": false,
  "notarized": false
}
EOF
  local assets="$dir/assets"
  mkdir -p "$assets"
  local name="m3-0.6.1-aarch64-apple-darwin.tar.gz"
  COPYFILE_DISABLE=1 tar -C "$stage" -czf "$assets/$name" M3.app manifest.json
  printf '%s  %s\n' "$(sha256_file "$assets/$name")" "$name" > "$assets/${name}.sha256"
}

make_m3_archive "$TMP_DIR/m3-good" 1
python3 "$MANIFEST_SCRIPT" \
  --assets-dir "$TMP_DIR/m3-good/assets" \
  --version 0.6.1 \
  --tag v0.6.1 \
  --channel stable \
  --targets aarch64-apple-darwin \
  --verify-archives >/dev/null

make_m3_archive "$TMP_DIR/m3-missing-alan" 0
if python3 "$MANIFEST_SCRIPT" \
  --assets-dir "$TMP_DIR/m3-missing-alan/assets" \
  --version 0.6.1 \
  --tag v0.6.1 \
  --channel stable \
  --targets aarch64-apple-darwin \
  --verify-archives >/dev/null 2>&1; then
  fail "expected generate-release-manifest.py to fail when M3.app/Contents/Resources/bin/alan is missing"
fi

echo "All Alan bundle self-tests passed."

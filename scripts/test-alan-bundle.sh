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

# Exercise the release defaults even if a developer has local overrides set.
unset ALAN_BUNDLE_BIN ALAN_BUNDLE_TAG ALAN_BUNDLE_VERSION ALAN_BUNDLE_TARGET ALAN_BUNDLE_SHA256
export ALAN_BUNDLE_BASE_URL="file://$TMP_DIR/releases"
export ALAN_BUNDLE_METADATA_URL="file://$TMP_DIR/beta.json"
export GH_TOKEN=offline-test GITHUB_TOKEN=offline-test
TARGET=aarch64-apple-darwin
OUT="$TMP_DIR/M3.app/Contents/Resources/bin/alan"
FAKE_BIN="$TMP_DIR/fake-alan"
cat > "$FAKE_BIN" <<'EOF'
#!/bin/sh
[ "$*" = "host serve --help" ] || exit 2
[ -z "${GH_TOKEN:-}${GITHUB_TOKEN:-}" ] || exit 3
echo "Usage: alan host serve --app-id --definition --no-auto-mount --ephemeral --mount"
EOF
chmod 755 "$FAKE_BIN"

stage() {
  rm -f "$OUT"
  "$FETCH_SCRIPT" --dest "$OUT" >/dev/null
  test -x "$OUT" || fail "staged alan is not executable"
  cmp "$OUT" "$FAKE_BIN" || fail "wrong staged alan"
}

reject() {
  if "$FETCH_SCRIPT" --dest "$OUT" >"$TMP_DIR/log" 2>&1; then
    fail "expected rejection: $1"
  fi
  grep -Fq -- "$1" "$TMP_DIR/log" || { cat "$TMP_DIR/log" >&2; fail "expected error: $1"; }
  cmp "$FAKE_BIN" "$OUT" || fail "failed staging replaced the previous binary"
}

make_release() {
  local tag="$1" version="$2"
  local dir="$TMP_DIR/releases/$tag" asset="alan-host-$version-$TARGET.tar.gz"
  mkdir -p "$dir"
  cat > "$TMP_DIR/payload/manifest.json" <<EOF
{"product":"alan-host","version":"$version","target":"$TARGET","binaries":["alan"]}
EOF
  COPYFILE_DISABLE=1 tar -C "$TMP_DIR/payload" -czf "$dir/$asset" ./manifest.json ./alan
  digest="$(sha256_file "$dir/$asset")"
  sidecar="$dir/$asset.sha256"
  printf '%s  %s\n' "$digest" "$asset" > "$sidecar"
}

echo "1. Checking executable override and capability failures..."
ALAN_BUNDLE_BIN="$FAKE_BIN" stage
ALAN_BUNDLE_BIN="$TMP_DIR/missing" reject "must be a regular file"
touch "$TMP_DIR/non-exec"
ALAN_BUNDLE_BIN="$TMP_DIR/non-exec" reject "not executable"
sed 's/ --mount"/ --mounts"/' "$FAKE_BIN" > "$TMP_DIR/incomplete"
chmod 755 "$TMP_DIR/incomplete"
ALAN_BUNDLE_BIN="$TMP_DIR/incomplete" reject "missing --mount"

echo "2. Resolving the newest beta host bundle and its exact sidecar..."
mkdir "$TMP_DIR/payload"
cp "$FAKE_BIN" "$TMP_DIR/payload/alan"
latest=0.1.13-beta.20261215.185
previous=0.1.13-beta.20261215.184
archive="alan-host-$latest-$TARGET.tar.gz"
make_release beta "$latest"
cat > "$TMP_DIR/beta.json" <<EOF
{"assets":[
  {"name":"alan-host-0.1.13-beta.20261215.182-$TARGET.tar.gz"},
  {"name":"$archive"},
  {"name":"$archive.sha256"},
  {"name":"alan-$latest-$TARGET.tar.gz"},
  {"name":"alan-$latest-$TARGET.tar.gz.sha256"},
  {"name":"alan-host-0.1.12-beta.20261215.999-$TARGET.tar.gz"},
  {"name":"alan-host-0.1.13-beta.20261215.99-$TARGET.tar.gz"},
  {"name":"alan-host-9.0.0-x86_64-apple-darwin.tar.gz"},
  {"name":"alan-host-$previous-$TARGET.tar.gz"},
  {"name":"alan-host-$previous-$TARGET.tar.gz.sha256"}
]}
EOF
# Only the expected asset exists on disk. The default and explicit beta must agree.
stage
ALAN_BUNDLE_TAG=beta stage
BAD_SHA="0000000000000000000000000000000000000000000000000000000000000000"
printf '%s\n' "$BAD_SHA" > "$sidecar"
reject "SHA-256 mismatch"
ALAN_BUNDLE_SHA256="$digest" reject "SHA-256 mismatch"
printf '%s  other.tar.gz\n' "$digest" > "$sidecar"
reject "sidecar references"

echo "3. Rejecting incompatible or incomplete beta updates without falling back..."
cp "$TMP_DIR/incomplete" "$TMP_DIR/payload/alan"
make_release beta "$latest"
reject "missing --mount"
cp "$FAKE_BIN" "$TMP_DIR/payload/alan"
make_release beta "$previous"
grep -Fv "\"$archive.sha256\"" "$TMP_DIR/beta.json" > "$TMP_DIR/incomplete.json"
ALAN_BUNDLE_METADATA_URL="file://$TMP_DIR/incomplete.json" reject "missing $archive.sha256"
printf '{"assets":[{"name":"alan-%s-%s.tar.gz"}]}\n' "$latest" "$TARGET" > "$TMP_DIR/beta.json"
reject "no Alan host archive"

echo "4. Checking explicit beta pins, stable versions and independent tag overrides..."
rm "$TMP_DIR/beta.json"
ALAN_BUNDLE_VERSION="$previous" stage
rm "$sidecar"
ALAN_BUNDLE_VERSION="$previous" ALAN_BUNDLE_SHA256="$digest" stage
ALAN_BUNDLE_VERSION="$previous" ALAN_BUNDLE_SHA256="$BAD_SHA" reject "SHA-256 mismatch"
ALAN_BUNDLE_VERSION="host-$latest" reject "invalid Alan release version"
ALAN_BUNDLE_TAG=candidate reject "ALAN_BUNDLE_VERSION is required"
make_release v0.1.12 0.1.12
ALAN_BUNDLE_VERSION=0.1.12 stage
mv "$TMP_DIR/releases/v0.1.12" "$TMP_DIR/releases/candidate"
ALAN_BUNDLE_TAG=candidate ALAN_BUNDLE_VERSION=0.1.12 stage

echo "5. Rejecting checksum-valid legacy CLI and unsafe archives..."
printf '#!/bin/sh\necho "unrecognized subcommand serve" >&2\nexit 2\n' > "$TMP_DIR/payload/alan"
make_release v0.1.11 0.1.11
ALAN_BUNDLE_VERSION=0.1.11 reject "alan host serve --help"
rm "$TMP_DIR/payload/alan"
ln -s /bin/sh "$TMP_DIR/payload/alan"
make_release v0.1.12 0.1.12
ALAN_BUNDLE_VERSION=0.1.12 reject "forbidden symlink/hardlink"

echo "6. Testing generate-release-manifest.py bundled alan archive verification..."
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

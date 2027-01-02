#!/usr/bin/env bash
set -euo pipefail

# Build, optionally Developer-ID sign & notarize, verify, and package M3.app + manifest.json
# for macOS release distribution.

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_CRATE_DIR="$ROOT_DIR/apps/m3-nsh"

M3_TARGET="${M3_TARGET:-aarch64-apple-darwin}"
M3_BUILD_CHANNEL="${M3_BUILD_CHANNEL:-stable}"
M3_RELEASE_VERSION="${M3_RELEASE_VERSION:-$(python3 -c 'import sys, tomllib; print(tomllib.load(open(sys.argv[1],"rb"))["package"]["version"])' "$APP_CRATE_DIR/Cargo.toml")}"
M3_BUNDLE_VERSION="${M3_RELEASE_VERSION%%+*}"
M3_BUNDLE_VERSION="${M3_BUNDLE_VERSION%%-*}"
M3_BUILD_NUMBER="${M3_BUILD_NUMBER:-$M3_BUNDLE_VERSION}"
M3_BUILD_COMMIT="${M3_BUILD_COMMIT:-$(git -C "$ROOT_DIR" rev-parse --short=7 HEAD 2>/dev/null || true)}"
M3_RELEASE_OUT_DIR="${M3_RELEASE_OUT_DIR:-$ROOT_DIR/dist}"
M3_REQUIRE_NOTARIZE="${M3_REQUIRE_NOTARIZE:-0}"

case "$M3_BUILD_CHANNEL" in
  stable|beta) ;;
  *)
    echo "error: invalid M3_BUILD_CHANNEL '$M3_BUILD_CHANNEL' (expected stable or beta)" >&2
    exit 1
    ;;
esac

if [ -z "$M3_RELEASE_VERSION" ]; then
  echo "error: M3_RELEASE_VERSION cannot be empty" >&2
  exit 1
fi

if ! python3 - "$M3_BUNDLE_VERSION" "$M3_BUILD_NUMBER" <<'PY'
import re, sys
bundle_ver, build_num = sys.argv[1], sys.argv[2]
if not re.fullmatch(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", bundle_ver):
    raise SystemExit(f"error: base SemVer '{bundle_ver}' from M3_RELEASE_VERSION is invalid")
if not re.fullmatch(r"\d+(?:\.\d+){0,2}", build_num):
    raise SystemExit(f"error: M3_BUILD_NUMBER '{build_num}' must be 1..3 dot-separated integers for CFBundleVersion")
PY
then
  exit 1
fi

mkdir -p "$M3_RELEASE_OUT_DIR"

# Build a channel-neutral dual-mode workspace binary directly with Cargo (nsh CLI is optional so CI runners
# do not require it). Embedding base SemVer + Git commit (without a baked beta channel) allows the exact
# Developer-ID signed, notarized, and stapled M3.app from `beta` to be promoted byte-for-byte to Stable.
echo "Building m3-nsh target=$M3_TARGET release_version=$M3_RELEASE_VERSION bundle_version=$M3_BUNDLE_VERSION build_number=$M3_BUILD_NUMBER channel=$M3_BUILD_CHANNEL commit=$M3_BUILD_COMMIT"
(
  cd "$ROOT_DIR"
  export M3_BUILD_VERSION="$M3_BUNDLE_VERSION"
  export M3_BUILD_CHANNEL="stable"
  export M3_BUILD_COMMIT
  cargo build --release --locked -p m3-nsh --target "$M3_TARGET" -j 4
)

TARGET_DIR="$(cd "$ROOT_DIR" && cargo metadata --no-deps --format-version 1 | python3 -c 'import sys,json; print(json.load(sys.stdin)["target_directory"])')"
APP_BINARY_PATH="$TARGET_DIR/$M3_TARGET/release/m3-nsh"
if [ ! -x "$APP_BINARY_PATH" ]; then
  echo "error: built m3-nsh binary missing at $APP_BINARY_PATH" >&2
  exit 1
fi

STAGE_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/m3-release-stage.XXXXXX")"
cleanup() {
  rm -rf "$STAGE_ROOT"
}
trap cleanup EXIT

BUNDLE_DIR="$STAGE_ROOT/M3.app"
CONTENTS_DIR="$BUNDLE_DIR/Contents"
mkdir -p "$CONTENTS_DIR/MacOS" "$CONTENTS_DIR/Resources/nsh" "$CONTENTS_DIR/Resources/bin"

cp "$APP_CRATE_DIR/Info.plist" "$CONTENTS_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $M3_BUNDLE_VERSION" "$CONTENTS_DIR/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $M3_BUILD_NUMBER" "$CONTENTS_DIR/Info.plist"
/usr/bin/plutil -lint "$CONTENTS_DIR/Info.plist" >/dev/null

cp "$APP_BINARY_PATH" "$CONTENTS_DIR/MacOS/m3-desktop"
chmod 755 "$CONTENTS_DIR/MacOS/m3-desktop"

ALAN_BUNDLE_TARGET="${ALAN_BUNDLE_TARGET:-$M3_TARGET}" \
  "$ROOT_DIR/scripts/fetch-alan-bundle.sh" --dest "$CONTENTS_DIR/Resources/bin/alan"
if [ ! -x "$CONTENTS_DIR/Resources/bin/alan" ]; then
  echo "error: bundled alan binary missing or not executable at $CONTENTS_DIR/Resources/bin/alan" >&2
  exit 1
fi

if [ -f "$APP_CRATE_DIR/assets/AppIcon.icns" ]; then
  cp "$APP_CRATE_DIR/assets/AppIcon.icns" "$CONTENTS_DIR/Resources/AppIcon.icns"
fi

python3 - "$APP_CRATE_DIR/nsh.json" "$CONTENTS_DIR/Resources/nsh/app.json" "$M3_BUNDLE_VERSION" "$M3_BUILD_NUMBER" <<'PY'
import json, pathlib, sys
src, dst, version, build_num = sys.argv[1:]
doc = json.loads(pathlib.Path(src).read_text(encoding="utf-8"))
doc["version"] = version
if build_num.isdigit():
    doc["build"] = int(build_num)
pathlib.Path(dst).write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
PY

SIGNED="false"
NOTARIZED="false"
NOTARY_STATUS="none"

codesign_with_retry() {
  local target="$1"
  shift
  local attempt=1
  while true; do
    local err_file
    err_file="$(mktemp)"
    if codesign "$@" "$target" 2>"$err_file"; then
      rm -f "$err_file"
      return 0
    fi
    if [ "$attempt" -ge 3 ] || ! grep -qi "timestamp" "$err_file"; then
      cat "$err_file" >&2
      rm -f "$err_file"
      return 1
    fi
    echo "codesign timestamp failed for $target, retry $attempt" >&2
    rm -f "$err_file"
    attempt=$((attempt + 1))
    sleep $((attempt * 2))
  done
}

stapler_with_retry() {
  local target="$1"
  local attempt=1
  local max_attempts=5
  while true; do
    local status=0
    if xcrun stapler staple "$target"; then
      return 0
    else
      status=$?
    fi
    if [ "$attempt" -ge "$max_attempts" ]; then
      echo "error: xcrun stapler staple failed after ${max_attempts} attempts (last exit ${status}) for $target" >&2
      return "$status"
    fi
    local delay=$((attempt * 5))
    echo "xcrun stapler staple failed (exit ${status}) for $target; retrying in ${delay}s (attempt $((attempt + 1))/${max_attempts})..." >&2
    sleep "$delay"
    attempt=$((attempt + 1))
  done
}

if [ -n "${M3_SIGN_IDENTITY:-}" ]; then
  echo "Signing M3.app inside-out with Developer ID identity: $M3_SIGN_IDENTITY"
  sign_args=(--force --options runtime --timestamp --sign "$M3_SIGN_IDENTITY")
  if [ -n "${M3_SIGN_KEYCHAIN:-}" ]; then
    sign_args+=(--keychain "$M3_SIGN_KEYCHAIN")
  fi
  codesign_with_retry "$CONTENTS_DIR/Resources/bin/alan" "${sign_args[@]}"
  codesign_with_retry "$CONTENTS_DIR/MacOS/m3-desktop" "${sign_args[@]}"
  codesign_with_retry "$BUNDLE_DIR" "${sign_args[@]}"
  codesign --verify --deep --strict --verbose=2 "$BUNDLE_DIR"
  SIGNED="true"

  if [ -n "${M3_NOTARY_KEY:-}" ] && [ -n "${M3_NOTARY_KEY_ID:-}" ] && [ -n "${M3_NOTARY_ISSUER:-}" ]; then
    NOTARY_ZIP="$STAGE_ROOT/M3-notary.zip"
    NOTARY_JSON="${M3_NOTARY_JSON_OUT:-$M3_RELEASE_OUT_DIR/notary-${M3_TARGET}.json}"
    ditto -c -k --sequesterRsrc --keepParent "$BUNDLE_DIR" "$NOTARY_ZIP"
    xcrun notarytool submit "$NOTARY_ZIP" \
      --key "$M3_NOTARY_KEY" \
      --key-id "$M3_NOTARY_KEY_ID" \
      --issuer "$M3_NOTARY_ISSUER" \
      --wait \
      --output-format json > "$NOTARY_JSON"
    cat "$NOTARY_JSON"
    NOTARY_STATUS="$(python3 -c '
import json, pathlib, sys
raw = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
data = json.loads(raw[raw.find("{"):])
print(data.get("status", "Unknown"))
' "$NOTARY_JSON")"
    if [ "$NOTARY_STATUS" != "Accepted" ]; then
      echo "error: Apple notarization returned status=$NOTARY_STATUS" >&2
      exit 1
    fi
    stapler_with_retry "$BUNDLE_DIR"
    xcrun stapler validate "$BUNDLE_DIR"
    spctl --assess --type execute --verbose=4 "$BUNDLE_DIR"
    NOTARIZED="true"
  elif [ "$M3_REQUIRE_NOTARIZE" = "1" ]; then
    echo "error: M3_REQUIRE_NOTARIZE=1 set but App Store Connect notary credentials missing" >&2
    exit 1
  fi
else
  if [ "$M3_REQUIRE_NOTARIZE" = "1" ]; then
    echo "error: M3_REQUIRE_NOTARIZE=1 set but M3_SIGN_IDENTITY missing" >&2
    exit 1
  fi
  echo "Applying ad-hoc signature to M3.app (Apple Developer ID secrets not configured)"
  codesign --force --sign - "$CONTENTS_DIR/Resources/bin/alan"
  codesign --force --sign - "$CONTENTS_DIR/MacOS/m3-desktop"
  codesign --force --sign - "$BUNDLE_DIR"
  codesign --verify --deep --strict "$BUNDLE_DIR"
fi

if [ -n "${M3_SIGN_PROOF_OUT:-}" ]; then
  {
    printf 'target=%s\n' "$M3_TARGET"
    printf 'version=%s\n' "$M3_RELEASE_VERSION"
    printf 'bundle_version=%s\n' "$M3_BUNDLE_VERSION"
    printf 'build_number=%s\n' "$M3_BUILD_NUMBER"
    printf 'channel=%s\n' "$M3_BUILD_CHANNEL"
    if [ -n "$M3_BUILD_COMMIT" ]; then
      printf 'commit=%s\n' "$M3_BUILD_COMMIT"
    fi
    printf 'signed=%s\n' "$SIGNED"
    printf 'notarized=%s\n' "$NOTARIZED"
    printf 'notary_status=%s\n' "$NOTARY_STATUS"
  } > "$M3_SIGN_PROOF_OUT"
fi

BINARY_SHA256="$(shasum -a 256 "$CONTENTS_DIR/MacOS/m3-desktop" | awk '{print $1}')"
ALAN_SHA256="$(shasum -a 256 "$CONTENTS_DIR/Resources/bin/alan" | awk '{print $1}')"

# Native smoke test on matching host arch before archiving.
host_arch="$(uname -m)"
if { [ "$host_arch" = "arm64" ] && [ "$M3_TARGET" = "aarch64-apple-darwin" ]; } || \
   { [ "$host_arch" = "x86_64" ] && [ "$M3_TARGET" = "x86_64-apple-darwin" ]; }; then
  short_ver="$("$CONTENTS_DIR/MacOS/m3-desktop" -V)"
  if [ "$short_ver" != "m3 $M3_BUNDLE_VERSION" ]; then
    echo "error: m3-desktop (m3-nsh) smoke test failed: expected 'm3 $M3_BUNDLE_VERSION', got '$short_ver'" >&2
    exit 1
  fi
  "$CONTENTS_DIR/MacOS/m3-desktop" --version
  test -x "$CONTENTS_DIR/Resources/bin/alan"
  "$CONTENTS_DIR/Resources/bin/alan" --version
fi

python3 - "$STAGE_ROOT/manifest.json" "$M3_RELEASE_VERSION" "$M3_BUNDLE_VERSION" "$M3_BUILD_NUMBER" "$M3_BUILD_CHANNEL" "$M3_TARGET" "$M3_BUILD_COMMIT" "$BINARY_SHA256" "$ALAN_SHA256" "$SIGNED" "$NOTARIZED" <<'PY'
import json, pathlib, sys
out_path, version, bundle_version, build_number, channel, target, commit, bin_sha, alan_sha, signed, notarized = sys.argv[1:]
doc = {
    "schema_version": 1,
    "version": version,
    "bundle_version": bundle_version,
    "build_number": build_number,
    "channel": channel,
    "target": target,
    "commit": commit,
    "bundle_id": "systems.thinksmart.m3",
    "binary_sha256": bin_sha,
    "alan_sha256": alan_sha,
    "signed": signed == "true",
    "notarized": notarized == "true",
}
pathlib.Path(out_path).write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
PY

ASSET_NAME="m3-${M3_RELEASE_VERSION}-${M3_TARGET}.tar.gz"
ARCHIVE_PATH="$M3_RELEASE_OUT_DIR/$ASSET_NAME"
rm -f "$ARCHIVE_PATH" "${ARCHIVE_PATH}.sha256"

# Prevent macOS tar from embedding AppleDouble (._*) extended-attribute entries.
COPYFILE_DISABLE=1 tar -C "$STAGE_ROOT" --no-xattrs --no-mac-metadata -czf "$ARCHIVE_PATH" M3.app manifest.json 2>/dev/null || \
  COPYFILE_DISABLE=1 tar -C "$STAGE_ROOT" -czf "$ARCHIVE_PATH" M3.app manifest.json

(
  cd "$M3_RELEASE_OUT_DIR"
  shasum -a 256 "$ASSET_NAME" > "${ASSET_NAME}.sha256"
  shasum -a 256 -c "${ASSET_NAME}.sha256"
)

echo "Packaged $ARCHIVE_PATH (binary_sha256=$BINARY_SHA256 signed=$SIGNED notarized=$NOTARIZED)"

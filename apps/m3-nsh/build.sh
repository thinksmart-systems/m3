#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
root_dir="$(cd ../.. && pwd)"

version="${M3_BUILD_VERSION:-$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["package"]["version"])')}"
(
  cd "$root_dir"
  cargo build --release --locked -p m3-nsh -j 4
)
target_dir="$(cd "$root_dir" && cargo metadata --no-deps --format-version 1 | python3 -c 'import sys,json; print(json.load(sys.stdin)["target_directory"])')"

bundle="$PWD/artifacts/M3.app/Contents"
mkdir -p "$bundle/MacOS" "$bundle/Resources/nsh" "$bundle/Resources/bin"

cp Info.plist "$bundle/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $version" "$bundle/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $version" "$bundle/Info.plist"
/usr/bin/plutil -lint "$bundle/Info.plist" >/dev/null

cp "$target_dir/release/m3-nsh" "$bundle/MacOS/m3-desktop"
chmod 755 "$bundle/MacOS/m3-desktop"
rm -f "$bundle/MacOS/m3-nsh" "$bundle/MacOS/m3" "$bundle/MacOS/m3-paper"

# Keep local builds offline unless a release was requested. Probe local installs
# through the same gate as release archives (the Alan installer may use a symlink).
if [[ -n "${ALAN_BUNDLE_BIN:-}" || -n "${ALAN_BUNDLE_VERSION:-}" || -n "${ALAN_BUNDLE_TAG:-}" ||
      -n "${ALAN_BUNDLE_BASE_URL:-}" || -n "${ALAN_BUNDLE_SHA256:-}" ]]; then
  "$root_dir/scripts/fetch-alan-bundle.sh" --dest "$bundle/Resources/bin/alan"
else
  local_alan="${HOME:-}/.local/bin/alan"
  if [ ! -x "$local_alan" ]; then
    local_alan="$(command -v alan || true)"
  fi
  if [ -n "$local_alan" ]; then
    resolved="$(python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$local_alan")"
    ALAN_BUNDLE_BIN="$resolved" "$root_dir/scripts/fetch-alan-bundle.sh" --dest "$bundle/Resources/bin/alan"
  else
    rm -f "$bundle/Resources/bin/alan"
  fi
fi

if [ -f "assets/AppIcon.icns" ]; then
    cp assets/AppIcon.icns "$bundle/Resources/AppIcon.icns"
fi

python3 - "$PWD/nsh.json" "$bundle/Resources/nsh/app.json" "$version" <<'PY'
import json, pathlib, sys
src, dst, version = sys.argv[1:]
doc = json.loads(pathlib.Path(src).read_text(encoding="utf-8"))
doc["version"] = version
pathlib.Path(dst).write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
PY

if [ -x "$bundle/Resources/bin/alan" ]; then
  codesign --force --sign - "$bundle/Resources/bin/alan" >/dev/null 2>&1 || true
fi
codesign --force --sign - "$bundle/MacOS/m3-desktop" >/dev/null 2>&1 || true
codesign --force --sign - "$PWD/artifacts/M3.app" >/dev/null 2>&1 || true
touch "$PWD/artifacts/M3.app"
echo "Built $PWD/artifacts/M3.app (version $version, from $target_dir/release/m3-nsh)"

#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cmp "$root/scripts/install.sh" "$root/website/public/install.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export HOME="$tmp" PATH="$tmp:/usr/bin:/bin:/usr/sbin:/sbin"
unset GITHUB_TOKEN GH_TOKEN M3_GITHUB_TOKEN M3_CHANNEL M3_VERSION M3_GITHUB_REPO M3_APP_SUPPORT_DIR
for cmd in python python3 jq node; do
  printf '#!/bin/sh\necho "$0" >> "$HOME/calls"\nexit 99\n' > "$cmd"
  chmod +x "$cmd"
done
for cmd in gh codesign spctl; do
  printf '#!/bin/sh\nexit 0\n' > "$cmd"
  chmod +x "$cmd"
done
case "$(uname -m)" in
  arm64) target=aarch64-apple-darwin ;;
  x86_64) target=x86_64-apple-darwin ;;
esac
mkdir -p M3.app/Contents/MacOS
cat > M3.app/Contents/MacOS/m3-nsh <<'STUB'
#!/bin/sh
case "$1" in
  -V) echo "m3 1.2.3" ;;
  update) echo "$3" > "$HOME/channel" ;;
esac
STUB
chmod +x M3.app/Contents/MacOS/m3-nsh
COPYFILE_DISABLE=1 tar -czf payload M3.app
name="m3-1.2.3-$target.tar.gz"
base=https://github.com/thinksmart-systems/m3/releases/download
cat > manifest <<MANIFEST
{"schema_version":1,"product":"m3","version":"1.2.3","channel":"stable","tag":"v1.2.3","commit":"1111aaa","targets":{
"$target":{"asset":"$name","size":$(stat -f %z payload),"url":"$base/v1.2.3/$name","signed":true,"notarized":true,
"sha256":"$(shasum -a 256 payload | awk '{print $1}')"}}}
MANIFEST
beta_ver="1.2.3-beta.20261226.42"
beta_name="m3-$beta_ver-$target.tar.gz"
cat > beta_manifest <<MANIFEST
{"schema_version":1,"product":"m3","version":"$beta_ver","channel":"beta","tag":"beta","commit":"deadbee","targets":{
"$target":{"asset":"$beta_name","size":$(stat -f %z payload),"url":"$base/beta/$beta_name","signed":true,"notarized":true,
"sha256":"$(shasum -a 256 payload | awk '{print $1}')"}}}
MANIFEST
cat > release <<RELEASE
{"name":null,"assets":[{"id":7,"name":"latest.json"},{"id":8,"name":"$name"}]}
RELEASE
cat >curl <<'CURL'
#!/bin/bash
set -eu
auth=no
while [[ $# -gt 0 ]]; do
  case "$1" in
    --config) read -r line; [[ "$line" == *"Bearer fake_token"* ]]; auth=yes; shift ;;
    -o) out=$2; shift ;;
    --) shift; break ;;
  esac
  shift
done
[[ "$*" != *fake_token* ]]
case "$1" in
  https://api.github.com/*/tags/v1.2.3) [[ $auth == yes ]]; cp release "$out"; printf '200 ' ;;
  https://api.github.com/*/assets/7) [[ $auth == yes ]]; cp manifest "$out"; printf '200 ' ;;
  https://api.github.com/*/assets/8) [[ $auth == yes ]]; printf '302 https://example.invalid/object' ;;
  https://github.com/*/latest/download/latest.json) [[ $auth == no ]]; cp manifest "$out" ;;
  https://github.com/*/download/beta/latest.json) [[ $auth == no ]]; cp beta_manifest "$out" ;;
  https://example.invalid/object|https://github.com/*/download/v1.2.3/*.tar.gz|https://github.com/*/download/beta/*.tar.gz) [[ $auth == no ]]; cp payload "$out" ;;
  *) exit 2 ;;
esac
CURL
chmod +x curl
install_fixture() {
  bash "$root/scripts/install.sh" --app-dir "$tmp/apps" --bin-dir "$tmp/bin" "$@"
}
install_fixture --dry-run
test ! -e bin/m3
install_fixture
test "$(bin/m3 -V)" = "m3 1.2.3"
test "$(cat channel)" = stable
# Channel-neutral M3.app (`m3 1.2.3`) installs cleanly on rolling beta (`1.2.3-beta.20261226.42`)
# and persists install-receipt.json with channel, version, commit, and digests.
install_fixture --channel beta
test "$(bin/m3 -V)" = "m3 1.2.3"
test "$(cat channel)" = beta
receipt="$HOME/Library/Application Support/M3/updater/install-receipt.json"
test -f "$receipt"
test "$(/usr/bin/plutil -extract schema_version raw -expect integer -o - "$receipt")" = "1"
test "$(/usr/bin/plutil -extract version raw -expect string -o - "$receipt")" = "$beta_ver"
test "$(/usr/bin/plutil -extract channel raw -expect string -o - "$receipt")" = "beta"
test "$(/usr/bin/plutil -extract tag raw -expect string -o - "$receipt")" = "beta"
test "$(/usr/bin/plutil -extract commit raw -expect string -o - "$receipt")" = "deadbee"
test "$(/usr/bin/plutil -extract archive_sha256 raw -expect string -o - "$receipt")" = "$(shasum -a 256 payload | awk '{print $1}')"
test "$(/usr/bin/plutil -extract binary_sha256 raw -expect string -o - "$receipt")" = "$(shasum -a 256 M3.app/Contents/MacOS/m3-nsh | awk '{print $1}')"
M3_GITHUB_TOKEN=fake_token install_fixture --version v1.2.3
test "$(/usr/bin/plutil -extract channel raw -expect string -o - "$receipt")" = "stable"
test "$(/usr/bin/plutil -extract version raw -expect string -o - "$receipt")" = "1.2.3"
test "$(/usr/bin/plutil -extract commit raw -expect string -o - "$receipt")" = "1111aaa"
# Stable release must still reject a binary reporting a different base/prerelease version.
cat > M3.app/Contents/MacOS/m3-nsh <<'STUB'
#!/bin/sh
case "$1" in
  -V) echo "m3 1.2.3-beta.20261226.42" ;;
  update) echo "$3" > "$HOME/channel" ;;
esac
STUB
chmod +x M3.app/Contents/MacOS/m3-nsh
COPYFILE_DISABLE=1 tar -czf payload M3.app
cat > manifest <<MANIFEST
{"schema_version":1,"product":"m3","version":"1.2.3","channel":"stable","tag":"v1.2.3","targets":{
"$target":{"asset":"$name","size":$(stat -f %z payload),"url":"$base/v1.2.3/$name","signed":true,"notarized":true,
"sha256":"$(shasum -a 256 payload | awk '{print $1}')"}}}
MANIFEST
if install_fixture >log 2>&1; then exit 1; fi
grep -F 'extracted binary verification failed' log
printf 'X' | dd of=payload bs=1 count=1 conv=notrunc 2>/dev/null
if install_fixture >log 2>&1; then exit 1; fi
grep -F 'SHA-256 mismatch' log
sed -i '' 's/"product":"m3"/"product":"other"/' manifest
if install_fixture --dry-run >log 2>&1; then exit 1; fi
grep -F 'identity or channel mismatch' log
test "$(bin/m3 -V)" = "m3 1.2.3"
test ! -e "$tmp/calls"

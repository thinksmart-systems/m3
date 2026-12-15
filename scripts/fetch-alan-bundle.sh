#!/usr/bin/env bash
set -euo pipefail

# Both release channels bundle the Alan CLI in M3.app/Contents/Resources/bin/alan.
DEFAULT_VERSION="0.1.12-beta.20261215.180"
DEFAULT_BASE_URL="https://github.com/thinksmart-systems/alan/releases/download"
DEFAULT_ARM64_SHA256="8b0854f510a2c83babe1578129e371cbc484bd02ca17ddcf91f848324d5d71ef"

usage() {
  cat <<EOF
Usage: fetch-alan-bundle.sh --dest <path>

Environment variables:
  ALAN_BUNDLE_BIN       Optional path to a prebuilt executable alan binary (skips download).
  ALAN_BUNDLE_VERSION   Asset version without leading 'v' (default: $DEFAULT_VERSION).
  ALAN_BUNDLE_TAG       Release tag (default: beta for beta builds, v<version> otherwise).
  ALAN_BUNDLE_TARGET    Target triple (default: aarch64-apple-darwin).
  ALAN_BUNDLE_SHA256    Optional pinned 64-hex SHA-256 digest of the tar.gz archive.
  ALAN_BUNDLE_BASE_URL  Override release download base URL
                        (default: $DEFAULT_BASE_URL).
EOF
}

DEST_PATH=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --dest)
      if [ "$#" -lt 2 ]; then
        echo "error: --dest requires a path argument" >&2
        exit 1
      fi
      DEST_PATH="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown argument '$1'" >&2
      usage >&2
      exit 1
      ;;
  esac
done

if [ -z "$DEST_PATH" ]; then
  echo "error: --dest <path> is required" >&2
  exit 1
fi

sha256_file() {
  local path="$1"
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$path" | awk '{print tolower($1)}'
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$path" | awk '{print tolower($1)}'
  else
    echo "error: neither shasum nor sha256sum is available" >&2
    exit 1
  fi
}

# Probe the exact bytes to be installed, without inheriting signing credentials.
# Release builds are native. An unexecutable target must fail before replacement.
install_atomic() (
  local src="$1" dst="$2" stage help flag
  mkdir -p "$(dirname "$dst")"
  stage="$(mktemp -d "${dst}.stage.XXXXXX")"
  trap 'rm -rf "$stage"' EXIT
  cp "$src" "$stage/alan"
  chmod 755 "$stage/alan"
  if ! help="$(env -i PATH=/usr/bin:/bin HOME="$stage" "$stage/alan" host serve --help </dev/null)"; then
    echo "error: incompatible Alan binary: 'alan host serve --help' failed on $(uname -sm)" >&2
    exit 1
  fi
  for flag in --app-id --definition --no-auto-mount --ephemeral --mount; do
    if ! grep -Eq -- "(^|[[:space:]])${flag}([[:space:]]|$)" <<< "$help"; then
      echo "error: incompatible Alan binary: 'alan host serve' missing $flag" >&2
      exit 1
    fi
  done
  mv -f "$stage/alan" "$dst"
)

if [ -n "${ALAN_BUNDLE_BIN:-}" ]; then
  if [ ! -f "$ALAN_BUNDLE_BIN" ] || [ -L "$ALAN_BUNDLE_BIN" ]; then
    echo "error: ALAN_BUNDLE_BIN must be a regular file: $ALAN_BUNDLE_BIN" >&2
    exit 1
  fi
  if [ ! -x "$ALAN_BUNDLE_BIN" ]; then
    echo "error: ALAN_BUNDLE_BIN is not executable: $ALAN_BUNDLE_BIN" >&2
    exit 1
  fi
  install_atomic "$ALAN_BUNDLE_BIN" "$DEST_PATH"
  echo "Staged bundled alan from ALAN_BUNDLE_BIN=$ALAN_BUNDLE_BIN -> $DEST_PATH"
  exit 0
fi

ALAN_BUNDLE_VERSION="${ALAN_BUNDLE_VERSION:-$DEFAULT_VERSION}"
case "$ALAN_BUNDLE_VERSION" in
  *-beta.*) default_tag=beta ;;
  *) default_tag="v$ALAN_BUNDLE_VERSION" ;;
esac
ALAN_BUNDLE_TAG="${ALAN_BUNDLE_TAG:-$default_tag}"
ALAN_BUNDLE_TARGET="${ALAN_BUNDLE_TARGET:-aarch64-apple-darwin}"
ALAN_BUNDLE_BASE_URL="${ALAN_BUNDLE_BASE_URL:-$DEFAULT_BASE_URL}"

for part in "$ALAN_BUNDLE_TAG" "$ALAN_BUNDLE_VERSION" "$ALAN_BUNDLE_TARGET"; do
  if [[ ! "$part" =~ ^[a-zA-Z0-9][a-zA-Z0-9._+-]*$ ]]; then
    echo "error: invalid Alan release tag, version or target: $part" >&2
    exit 1
  fi
done

ASSET_NAME="alan-${ALAN_BUNDLE_VERSION}-${ALAN_BUNDLE_TARGET}.tar.gz"
BASE_TRIMMED="${ALAN_BUNDLE_BASE_URL%/}"
ARCHIVE_URL="${BASE_TRIMMED}/${ALAN_BUNDLE_TAG}/${ASSET_NAME}"
SIDECAR_URL="${ARCHIVE_URL}.sha256"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/m3-alan-bundle.XXXXXX")"
cleanup() {
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

ARCHIVE_PATH="$WORK_DIR/$ASSET_NAME"
SIDECAR_PATH="$WORK_DIR/${ASSET_NAME}.sha256"

echo "Downloading $ARCHIVE_URL"
curl -fsSL --retry 3 --retry-delay 2 -o "$ARCHIVE_PATH" "$ARCHIVE_URL"

ACTUAL_SHA="$(sha256_file "$ARCHIVE_PATH")"

if [ -n "${ALAN_BUNDLE_SHA256:-}" ]; then
  PINNED_SHA="$(printf '%s' "$ALAN_BUNDLE_SHA256" | tr '[:upper:]' '[:lower:]' | tr -d '[:space:]')"
  if [[ ! "$PINNED_SHA" =~ ^[0-9a-f]{64}$ ]]; then
    echo "error: ALAN_BUNDLE_SHA256 is not a valid 64-hex SHA-256 digest: $ALAN_BUNDLE_SHA256" >&2
    exit 1
  fi
  if [ "$ACTUAL_SHA" != "$PINNED_SHA" ]; then
    echo "error: SHA-256 mismatch for $ASSET_NAME: expected pinned $PINNED_SHA, got $ACTUAL_SHA" >&2
    exit 1
  fi
else
  echo "Downloading $SIDECAR_URL"
  curl -fsSL --retry 3 --retry-delay 2 -o "$SIDECAR_PATH" "$SIDECAR_URL"
  EXPECTED_SHA="$(python3 - "$SIDECAR_PATH" "$ASSET_NAME" <<'PY'
import pathlib, re, sys

sidecar_path, asset_name = sys.argv[1:]
lines = [line.strip() for line in pathlib.Path(sidecar_path).read_text(encoding="utf-8").splitlines() if line.strip()]
if len(lines) != 1:
    raise SystemExit(f"error: expected 1 checksum line in {sidecar_path}, got {len(lines)}")
m = re.match(r"^([0-9a-fA-F]{64})(?:[ \t]+\*?(.+))?$", lines[0])
if not m:
    raise SystemExit(f"error: malformed SHA-256 sidecar line: {lines[0]!r}")
digest = m.group(1).lower()
recorded_name = m.group(2)
if recorded_name is not None and pathlib.Path(recorded_name.strip()).name != asset_name:
    raise SystemExit(f"error: sidecar references {recorded_name!r}, expected {asset_name!r}")
print(digest)
PY
)"
  if [ "$ACTUAL_SHA" != "$EXPECTED_SHA" ]; then
    echo "error: SHA-256 mismatch for $ASSET_NAME: sidecar $EXPECTED_SHA != actual $ACTUAL_SHA" >&2
    exit 1
  fi
fi

# The upstream beta tag moves. Also pin the official default archive before executing it.
if [[ "$BASE_TRIMMED" == "$DEFAULT_BASE_URL" && "$ALAN_BUNDLE_VERSION" == "$DEFAULT_VERSION" &&
      "$ALAN_BUNDLE_TARGET" == aarch64-apple-darwin && "$ACTUAL_SHA" != "$DEFAULT_ARM64_SHA256" ]]; then
  echo "error: SHA-256 mismatch for $ASSET_NAME against the repository pin" >&2
  exit 1
fi

EXTRACT_DIR="$WORK_DIR/extract"
mkdir -p "$EXTRACT_DIR"

# Validate archive entries fail-closed (no path traversal, symlinks, or hardlinks) before extracting.
python3 - "$ARCHIVE_PATH" "$EXTRACT_DIR" <<'PY'
import pathlib, sys, tarfile

archive_path = pathlib.Path(sys.argv[1])
extract_dir = pathlib.Path(sys.argv[2])

has_alan = False
with tarfile.open(archive_path, "r:gz") as tar:
    for member in tar.getmembers():
        name = member.name
        if name in ("", "."):
            continue
        parts = pathlib.Path(name).parts
        if name.startswith("/") or ".." in parts:
            raise SystemExit(f"error: unsafe archive entry path: {name!r}")
        if member.issym() or member.islnk():
            raise SystemExit(f"error: forbidden symlink/hardlink in archive: {name!r}")
        normalized = name[2:] if name.startswith("./") else name
        if normalized == "alan":
            if not member.isreg() or member.size <= 0:
                raise SystemExit("error: archive 'alan' entry must be a non-empty regular file")
            has_alan = True
    if not has_alan:
        raise SystemExit("error: archive missing required './alan' binary")
    for member in tar.getmembers():
        normalized = member.name[2:] if member.name.startswith("./") else member.name
        if normalized == "alan":
            src = tar.extractfile(member)
            if src is None:
                raise SystemExit("error: could not extract './alan' from archive")
            out = extract_dir / "alan"
            out.write_bytes(src.read())
            break
PY

EXTRACTED_BIN="$EXTRACT_DIR/alan"
if [ ! -f "$EXTRACTED_BIN" ] || [ -L "$EXTRACTED_BIN" ] || [ ! -s "$EXTRACTED_BIN" ]; then
  echo "error: extracted alan binary missing or invalid" >&2
  exit 1
fi

install_atomic "$EXTRACTED_BIN" "$DEST_PATH"
echo "Staged checksum-verified alan $ALAN_BUNDLE_VERSION ($ALAN_BUNDLE_TARGET, sha256=$ACTUAL_SHA) -> $DEST_PATH"

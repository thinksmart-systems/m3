#!/usr/bin/env bash
set -euo pipefail

# M3 macOS installer (supports public GitHub Releases by default; optional gh/token for rate limits, plus --local builds).
# Installs M3.app to /Applications/M3.app (by default) and symlinks ~/.local/bin/m3,
# verifies SHA-256 checksums before swapping, and persists workspace + release channel.

DEFAULT_REPO="thinksmart-systems/m3"
REPO="${M3_GITHUB_REPO:-$DEFAULT_REPO}"
CHANNEL="${M3_CHANNEL:-stable}"
REQUESTED_VERSION="${M3_VERSION:-}"
APP_DIR="${M3_APP_DIR:-/Applications}"
BIN_DIR="${M3_BIN_DIR:-$HOME/.local/bin}"
WORKSPACE_DIR=""
USE_LOCAL=0
DRY_RUN=0
FORCE=0

usage() {
  cat <<'EOF'
Usage: install.sh [OPTIONS]

Install M3.app and the `m3` CLI symlink on macOS from verified GitHub Releases (or local build).

Options:
  --channel <stable|beta>   Release channel to install and track (default: stable)
  --version <VER_OR_TAG>    Install a specific version (e.g. 0.2.0 or v0.2.0)
  --local                   Install from local apps/m3-nsh/artifacts/M3.app
  --workspace <DIR>         Bind persistent workspace root (default: auto-initialized empty workspace)
  --app-dir <DIR>           Target Applications directory (default: /Applications)
  --bin-dir <DIR>           Target CLI symlink directory (default: ~/.local/bin)
  --dry-run                 Resolve manifest & verify target paths without modifying disk
  --force                   Overwrite existing non-symlink CLI file or symlink M3.app
  -h, --help                Show this help message

Environment:
  M3_GITHUB_TOKEN / GH_TOKEN / GITHUB_TOKEN   Optional token for GitHub API rate limits or private forks (falls back to `gh auth token`)
  M3_GITHUB_REPO                              GitHub owner/repo (default: thinksmart-systems/m3)
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --channel)
      CHANNEL="${2:?--channel requires value}"
      shift 2
      ;;
    --channel=*)
      CHANNEL="${1#--channel=}"
      shift
      ;;
    --version)
      REQUESTED_VERSION="${2:?--version requires value}"
      shift 2
      ;;
    --version=*)
      REQUESTED_VERSION="${1#--version=}"
      shift
      ;;
    --workspace)
      WORKSPACE_DIR="${2:?--workspace requires value}"
      shift 2
      ;;
    --workspace=*)
      WORKSPACE_DIR="${1#--workspace=}"
      shift
      ;;
    --app-dir)
      APP_DIR="${2:?--app-dir requires value}"
      shift 2
      ;;
    --app-dir=*)
      APP_DIR="${1#--app-dir=}"
      shift
      ;;
    --bin-dir)
      BIN_DIR="${2:?--bin-dir requires value}"
      shift 2
      ;;
    --bin-dir=*)
      BIN_DIR="${1#--bin-dir=}"
      shift
      ;;
    --local)
      USE_LOCAL=1
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --force)
      FORCE=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option '$1'" >&2
      usage >&2
      exit 1
      ;;
  esac
done

case "$CHANNEL" in
  stable|beta) ;;
  *)
    echo "error: invalid channel '$CHANNEL' (expected stable or beta)" >&2
    exit 1
    ;;
esac

SCRIPT_DIR=""
REPO_ROOT_GUESS=""
if [ -f "$0" ]; then
  SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
  REPO_ROOT_GUESS="$(cd "$SCRIPT_DIR/.." && pwd)"
fi
if [ -z "$WORKSPACE_DIR" ]; then
  if [ -f "$PWD/workbench/watchlist.json" ]; then
    WORKSPACE_DIR="$PWD"
  elif [ -n "$REPO_ROOT_GUESS" ] && [ -f "$REPO_ROOT_GUESS/workbench/watchlist.json" ]; then
    WORKSPACE_DIR="$REPO_ROOT_GUESS"
  fi
fi
if [ -n "$WORKSPACE_DIR" ] && [ ! -f "$WORKSPACE_DIR/workbench/watchlist.json" ]; then
  echo "error: --workspace '$WORKSPACE_DIR' missing workbench/watchlist.json" >&2
  exit 1
fi

ARCH="$(uname -m)"
case "$ARCH" in
  arm64) TARGET="aarch64-apple-darwin" ;;
  x86_64) TARGET="x86_64-apple-darwin" ;;
  *)
    echo "error: unsupported macOS architecture '$ARCH'" >&2
    exit 1
    ;;
esac

resolve_token() {
  for var in M3_GITHUB_TOKEN GH_TOKEN GITHUB_TOKEN; do
    eval "val=\${$var-}"
    if [ -n "$val" ]; then
      printf '%s' "$val"
      return 0
    fi
  done
  for gh_bin in gh /opt/homebrew/bin/gh /usr/local/bin/gh; do
    if command -v "$gh_bin" >/dev/null 2>&1 || [ -x "$gh_bin" ]; then
      tok="$("$gh_bin" auth token 2>/dev/null || true)"
      if [ -n "$tok" ]; then
        printf '%s' "$tok"
        return 0
      fi
    fi
  done
  return 0
}

TARGET_APP="${APP_DIR%/}/M3.app"
CLI_LINK="${BIN_DIR%/}/m3"

if [ -L "$TARGET_APP" ] && [ "$FORCE" -ne 1 ]; then
  echo "error: refusing to overwrite symlink '$TARGET_APP' without --force" >&2
  exit 1
fi
if [ -e "$CLI_LINK" ] && [ ! -L "$CLI_LINK" ] && [ "$FORCE" -ne 1 ]; then
  echo "error: refusing to replace non-symlink '$CLI_LINK' without --force" >&2
  exit 1
fi

mkdir -p "$APP_DIR"
STAGE_ROOT="$(mktemp -d "${APP_DIR%/}/.m3-install-stage.XXXXXX")"
BACKUP_APP=""
cleanup() {
  rm -rf "$STAGE_ROOT"
}
trap cleanup EXIT

STAGED_APP=""
INSTALLED_VERSION=""

resolve_bundle_primary_bin() {
  local app_bundle="$1"
  for candidate in m3-nsh m3-desktop; do
    if [ -x "$app_bundle/Contents/MacOS/$candidate" ]; then
      printf '%s' "$app_bundle/Contents/MacOS/$candidate"
      return 0
    fi
  done
  return 1
}

resolve_bundle_cli_bin() {
  local app_bundle="$1"
  for candidate in m3 m3-nsh m3-desktop; do
    if [ -x "$app_bundle/Contents/MacOS/$candidate" ]; then
      printf '%s' "$app_bundle/Contents/MacOS/$candidate"
      return 0
    fi
  done
  return 1
}

if [ "$USE_LOCAL" -eq 1 ]; then
  if [ -z "$REPO_ROOT_GUESS" ]; then
    echo "error: --local requires running install.sh directly from the repository checkout" >&2
    exit 1
  fi
  LOCAL_APP="$REPO_ROOT_GUESS/apps/m3-nsh/artifacts/M3.app"
  LOCAL_BIN="$(resolve_bundle_primary_bin "$LOCAL_APP" || true)"
  if [ -z "$LOCAL_BIN" ]; then
    echo "error: local bundle not found at '$LOCAL_APP'; run ./apps/m3-nsh/build.sh first" >&2
    exit 1
  fi
  INSTALLED_VERSION="$("$LOCAL_BIN" -V | awk '{print $2}')"
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "Dry run (--local): version=$INSTALLED_VERSION channel=$CHANNEL target_app=$TARGET_APP cli_link=$CLI_LINK workspace=${WORKSPACE_DIR:-<unchanged>}"
    exit 0
  fi
  ditto "$LOCAL_APP" "$STAGE_ROOT/M3.app"
  STAGED_APP="$STAGE_ROOT/M3.app"
else
  TOKEN="$(resolve_token)"

  fail() { echo "error: $*" >&2; exit 1; }
  [[ "$REPO" =~ ^[a-zA-Z0-9_-]+/[a-zA-Z0-9._-]+$ ]] || fail "invalid repository"
  PIN="${REQUESTED_VERSION#v}"
  version_pattern='^[0-9]+\.[0-9]+\.[0-9]+(-[0-9a-zA-Z.-]+)?$'
  [[ -z "$REQUESTED_VERSION" || "$PIN" =~ $version_pattern ]] || fail "invalid version"
  [[ "$TOKEN" != *[!A-Za-z0-9_.-]* ]] || fail "invalid GitHub token"

  # Read typed JSON with macOS system tools, including nullable GitHub API responses.
  field() { /usr/bin/plutil -extract "$2" raw -expect "$3" -o - "$1"; }
  download() {
    curl -q -gfsSL --proto '=https' --proto-redir '=https' --retry 2 \
      --connect-timeout 20 --max-time 300 -o "$2" -- "$1"
  }
  api() {
    local status
    # Never hand authorization to a redirect or place the token in argv.
    status="$(printf 'header = "Authorization: Bearer %s"\n' "$TOKEN" |
      curl -q -gfsS --config - --proto '=https' --connect-timeout 20 --max-time 300 \
        -H "Accept: $2" -o "$3" -w '%{http_code} %{redirect_url}' \
        -- "https://api.github.com/repos/$REPO/releases/$1")" || fail "GitHub API request failed"
    case "$status" in
      "200 "*) ;;
      30[12378]" https://"*) download "${status#* }" "$3" ;;
      *) fail "unexpected GitHub response" ;;
    esac
  }
  asset_id() {
    local n i name id
    n="$(field "$RELEASE" assets array)" || fail "missing GitHub assets"
    for ((i=0; i<n; i++)); do
      name="$(field "$RELEASE" "assets.$i.name" string)" || fail "invalid release asset"
      if [[ "$name" == "$1" ]]; then
        id="$(field "$RELEASE" "assets.$i.id" integer)" || fail "invalid asset ID"
        [[ "$id" =~ ^[0-9]+$ ]] || fail "invalid asset ID"
        printf '%s' "$id"
        return
      fi
    done
    fail "missing release asset $1"
  }

  RELEASE="$STAGE_ROOT/release.json"
  MANIFEST="$STAGE_ROOT/latest.json"
  BASE="https://github.com/$REPO/releases"
  SELECTOR=latest
  PUBLIC=latest/download
  if [ -n "$PIN" ]; then
    SELECTOR="tags/v$PIN"
    PUBLIC="download/v$PIN"
  elif [ "$CHANNEL" = beta ]; then
    SELECTOR=tags/beta
    PUBLIC=download/beta
  fi
  if [ -n "$TOKEN" ]; then
    api "$SELECTOR" application/vnd.github+json "$RELEASE"
    ID="$(asset_id latest.json)"
    api "assets/$ID" application/octet-stream "$MANIFEST"
  else
    download "$BASE/$PUBLIC/latest.json" "$MANIFEST"
  fi

  meta() { field "$MANIFEST" "$1" "$2"; }
  [[ "$(meta schema_version integer)" == 1 && "$(meta product string)" == m3 &&
     "$(meta channel string)" == "$CHANNEL" ]] || fail "release identity or channel mismatch"
  INSTALLED_VERSION="$(meta version string)"
  [[ "$INSTALLED_VERSION" =~ $version_pattern && ( -z "$PIN" || "$PIN" == "$INSTALLED_VERSION" ) ]] ||
    fail "release version mismatch"
  TAG="$(meta tag string)"
  [[ "$TAG" == "v$INSTALLED_VERSION" || ( "$CHANNEL" == beta && "$TAG" == beta && -z "$PIN" ) ]] ||
    fail "release tag mismatch"
  ASSET_NAME="m3-$INSTALLED_VERSION-$TARGET.tar.gz"
  ITEM="targets.$TARGET"
  [[ "$(meta "$ITEM.signed" bool)" == true && "$(meta "$ITEM.notarized" bool)" == true ]] ||
    fail "release must be signed and notarized"
  [[ "$(meta "$ITEM.asset" string)" == "$ASSET_NAME" ]] || fail "missing or unexpected asset for $TARGET"
  EXPECTED_SHA="$(meta "$ITEM.sha256" string)"
  SIZE="$(meta "$ITEM.size" integer)"
  [[ "$EXPECTED_SHA" =~ ^[a-f0-9]{64}$ && "$SIZE" =~ ^[1-9][0-9]*$ ]] || fail "invalid digest or size"
  if [ -n "$TOKEN" ]; then
    ID="$(asset_id "$ASSET_NAME")"
  else
    URL="$BASE/download/$TAG/$ASSET_NAME"
    [[ "$(meta "$ITEM.url" string)" == "$URL" ]] || fail "asset URL mismatch"
  fi

  if [ "$DRY_RUN" -eq 1 ]; then
    echo "Dry run: version=$INSTALLED_VERSION channel=$CHANNEL asset=$ASSET_NAME sha256=$EXPECTED_SHA target_app=$TARGET_APP cli_link=$CLI_LINK workspace=${WORKSPACE_DIR:-<unchanged>}"
    exit 0
  fi
  ARCHIVE_PATH="$STAGE_ROOT/$ASSET_NAME"
  echo "Downloading $ASSET_NAME (version $INSTALLED_VERSION)..."
  if [ -n "$TOKEN" ]; then
    api "assets/$ID" application/octet-stream "$ARCHIVE_PATH"
  else
    download "$URL" "$ARCHIVE_PATH"
  fi
  [[ "$(stat -f %z "$ARCHIVE_PATH")" == "$SIZE" ]] || fail "archive size mismatch"
  [[ "$(shasum -a 256 "$ARCHIVE_PATH" | awk '{print $1}')" == "$EXPECTED_SHA" ]] ||
    fail "archive SHA-256 mismatch"
  tar -tzf "$ARCHIVE_PATH" | awk '/^\// || /(^|\/)\.\.(\/|$)/ {exit 1}' || fail "unsafe archive path"
  tar -xzf "$ARCHIVE_PATH" -C "$STAGE_ROOT"
  STAGED_APP="$STAGE_ROOT/M3.app"
  [[ -d "$STAGED_APP" && ! -L "$STAGED_APP" ]] || fail "invalid app bundle"
  STAGED_BIN="$(resolve_bundle_primary_bin "$STAGED_APP" || true)"
  if [ -z "$STAGED_BIN" ]; then
    echo "error: extracted archive missing M3.app/Contents/MacOS/{m3-nsh|m3-desktop}" >&2
    exit 1
  fi
  codesign --verify --deep --strict "$STAGED_APP"
  spctl --assess --type execute "$STAGED_APP"
  smoke_matches_version() {
    local actual="$1"
    local expected_base="${INSTALLED_VERSION%%+*}"
    expected_base="${expected_base%%-*}"
    if [ "$actual" = "m3 $INSTALLED_VERSION" ]; then
      return 0
    fi
    if [ "$expected_base" != "$INSTALLED_VERSION" ] && [ "$actual" = "m3 $expected_base" ]; then
      return 0
    fi
    return 1
  }
  smoke_out="$("$STAGED_BIN" -V)"
  if ! smoke_matches_version "$smoke_out"; then
    echo "error: extracted binary verification failed: got '$smoke_out', expected 'm3 $INSTALLED_VERSION'" >&2
    exit 1
  fi
  if [ -x "$STAGED_APP/Contents/MacOS/m3" ]; then
    cli_smoke_out="$("$STAGED_APP/Contents/MacOS/m3" -V)"
    if ! smoke_matches_version "$cli_smoke_out"; then
      echo "error: extracted CLI binary verification failed: got '$cli_smoke_out', expected 'm3 $INSTALLED_VERSION'" >&2
      exit 1
    fi
  fi
fi

# Atomic bundle swap with rollback on failure.
if [ -e "$TARGET_APP" ] || [ -L "$TARGET_APP" ]; then
  if [ -L "$TARGET_APP" ]; then
    rm -f "$TARGET_APP"
  else
    BACKUP_APP="${APP_DIR%/}/.M3.app.backup.$$"
    rm -rf "$BACKUP_APP"
    mv "$TARGET_APP" "$BACKUP_APP"
  fi
fi

if ! mv "$STAGED_APP" "$TARGET_APP"; then
  if [ -n "$BACKUP_APP" ] && [ -e "$BACKUP_APP" ]; then
    mv "$BACKUP_APP" "$TARGET_APP" || true
  fi
  echo "error: failed to install '$TARGET_APP'" >&2
  exit 1
fi
if [ -n "$BACKUP_APP" ] && [ -e "$BACKUP_APP" ]; then
  rm -rf "$BACKUP_APP" || true
fi

mkdir -p "$BIN_DIR"
CLI_TARGET="$(resolve_bundle_cli_bin "$TARGET_APP" || true)"
if [ -z "$CLI_TARGET" ]; then
  echo "error: installed bundle missing CLI binary under '$TARGET_APP/Contents/MacOS/'" >&2
  exit 1
fi
TMP_LINK="${CLI_LINK}.tmp.$$"
ln -s "$CLI_TARGET" "$TMP_LINK"
mv -f "$TMP_LINK" "$CLI_LINK"

LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [ -x "$LSREGISTER" ]; then
  "$LSREGISTER" -f "$TARGET_APP" >/dev/null 2>&1 || true
fi

if [ -n "$WORKSPACE_DIR" ]; then
  "$CLI_LINK" workspace set "$WORKSPACE_DIR" >/dev/null
fi
"$CLI_LINK" update channel "$CHANNEL" >/dev/null

# Persist install-receipt.json for release installs so channel-neutral bundles retain
# their installed channel, release version, and commit across subsequent channel switches.
if [ "$USE_LOCAL" -eq 0 ]; then
  APP_SUPPORT_DIR="${M3_APP_SUPPORT_DIR:-}"
  if [ -z "$APP_SUPPORT_DIR" ]; then
    APP_SUPPORT_DIR="$HOME/Library/Application Support/M3"
  fi
  UPDATER_DIR="${APP_SUPPORT_DIR%/}/updater"
  RECEIPT_PATH="$UPDATER_DIR/install-receipt.json"
  if [ ! -L "$RECEIPT_PATH" ] && [ ! -d "$RECEIPT_PATH" ]; then
    mkdir -p "$UPDATER_DIR"
    INSTALLED_PRIMARY_BIN="$(resolve_bundle_primary_bin "$TARGET_APP" || true)"
    INSTALLED_BIN_SHA=""
    if [ -n "$INSTALLED_PRIMARY_BIN" ]; then
      INSTALLED_BIN_SHA="$(shasum -a 256 "$INSTALLED_PRIMARY_BIN" | awk '{print tolower($1)}')"
    fi
    INSTALLED_COMMIT="$(field "$MANIFEST" commit string 2>/dev/null || true)"
    if [ -z "$INSTALLED_COMMIT" ] && [ -f "$STAGE_ROOT/manifest.json" ] && [ ! -L "$STAGE_ROOT/manifest.json" ]; then
      INSTALLED_COMMIT="$(field "$STAGE_ROOT/manifest.json" commit string 2>/dev/null || true)"
    fi
    if [[ ! "$INSTALLED_COMMIT" =~ ^[0-9a-fA-F]{7,40}$ ]]; then
      INSTALLED_COMMIT=""
    fi
    RECEIPT_PLIST="$STAGE_ROOT/install-receipt.plist"
    RECEIPT_TMP="$UPDATER_DIR/.install-receipt.json.tmp.$$"
    /usr/bin/plutil -create xml1 "$RECEIPT_PLIST"
    /usr/bin/plutil -insert schema_version -integer 1 "$RECEIPT_PLIST"
    /usr/bin/plutil -insert version -string "$INSTALLED_VERSION" "$RECEIPT_PLIST"
    /usr/bin/plutil -insert channel -string "$CHANNEL" "$RECEIPT_PLIST"
    /usr/bin/plutil -insert tag -string "$TAG" "$RECEIPT_PLIST"
    if [ -n "$INSTALLED_COMMIT" ]; then
      /usr/bin/plutil -insert commit -string "$INSTALLED_COMMIT" "$RECEIPT_PLIST"
    fi
    /usr/bin/plutil -insert archive_sha256 -string "$EXPECTED_SHA" "$RECEIPT_PLIST"
    /usr/bin/plutil -insert binary_sha256 -string "$INSTALLED_BIN_SHA" "$RECEIPT_PLIST"
    /usr/bin/plutil -insert app_bundle_path -string "$TARGET_APP" "$RECEIPT_PLIST"
    /usr/bin/plutil -insert cli_link_path -string "$CLI_LINK" "$RECEIPT_PLIST"
    /usr/bin/plutil -insert installed_at_rfc3339 -string "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$RECEIPT_PLIST"
    /usr/bin/plutil -convert json -r -o "$RECEIPT_TMP" "$RECEIPT_PLIST"
    mv -f "$RECEIPT_TMP" "$RECEIPT_PATH"
  fi
fi

echo "Installed M3 v$INSTALLED_VERSION to $TARGET_APP"
echo "CLI symlink: $CLI_LINK"
echo "Channel: $CHANNEL"
if [ -n "$WORKSPACE_DIR" ]; then
  echo "Workspace: $WORKSPACE_DIR"
else
  echo "Workspace: ~/Library/Application Support/M3/workspace (auto-initialized empty on first launch)"
fi

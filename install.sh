#!/bin/sh
# Install xmrtui (and xmrtui-mcp) from a GitHub release.
#
#   curl -fsSL https://raw.githubusercontent.com/moralpriest/xmrtui/main/install.sh | sh
#
# Environment:
#   XMRTUI_INSTALL_DIR  where the binaries go       (default: ~/.local/bin, or $PREFIX/bin on Termux)
#   XMRTUI_VERSION      release tag, or "latest"    (default: latest)
#   GITHUB_TOKEN        optional token (private forks, or to avoid GitHub API rate limits on Tor exits)
#
# The release tarball's SHA-256 is verified before anything is installed (fails closed).
set -eu

REPO="${XMRTUI_REPO:-moralpriest/xmrtui}"
VERSION="${XMRTUI_VERSION:-latest}"

is_android=0
case "$(uname -o 2>/dev/null || true)" in
  Android) is_android=1 ;;
esac
case "${PREFIX:-}" in
  *com.termux*) is_android=1 ;;
esac
if [ -d /data/data/com.termux/files/usr ]; then
  is_android=1
fi

say() { printf 'xmrtui: %s\n' "$*"; }
fail() { printf 'xmrtui: %s\n' "$*" >&2; exit 1; }

if [ -n "${XMRTUI_INSTALL_DIR:-}" ]; then
  BIN_DIR="$XMRTUI_INSTALL_DIR"
else
  BIN_DIR=""
  case "${PREFIX:-}" in
    *com.termux*)
      if [ -d "$PREFIX/bin" ]; then
        BIN_DIR="$PREFIX/bin"
      fi
      ;;
  esac
  if [ -z "$BIN_DIR" ]; then
    if [ -z "${HOME:-}" ]; then
      fail "neither XMRTUI_INSTALL_DIR nor HOME is set; set XMRTUI_INSTALL_DIR to choose an install directory"
    fi
    BIN_DIR="$HOME/.local/bin"
  fi
fi

source_build_hint() {
  printf '  cargo install --git https://github.com/%s.git --locked xmrtui-tui\n  cargo install --git https://github.com/%s.git --locked xmrtui-mcp' "$REPO" "$REPO"
}

fetch() {
  if [ -n "${GITHUB_TOKEN:-}" ]; then
    curl --proto '=https' --tlsv1.2 -fsSL \
      -H "Authorization: Bearer $GITHUB_TOKEN" \
      -H "Accept: application/vnd.github+json" "$@"
  else
    curl --proto '=https' --tlsv1.2 -fsSL \
      -H "Accept: application/vnd.github+json" "$@"
  fi
}

# Release assets are served through the API, not their browser URL: a
# private repository answers that URL with 404 even when the token is valid.
# The API redirects to storage, and the accept header asks for the bytes.
fetch_asset() {
  if [ -n "${GITHUB_TOKEN:-}" ]; then
    curl --proto '=https' --tlsv1.2 -fsSL \
      -H "Authorization: Bearer $GITHUB_TOKEN" \
      -H "Accept: application/octet-stream" -o "$2" "$1"
  else
    curl --proto '=https' --tlsv1.2 -fsSL \
      -H "Accept: application/octet-stream" -o "$2" "$1"
  fi
}

# The asset's API id, found by matching its name in the release JSON. The
# "url" carrying the id comes before the name in GitHub's object layout.
asset_id() {
  printf '%s\n' "$json" | awk -v want="\"name\": \"$1\"" '
    /releases\/assets\// { if (match($0, /assets\/[0-9]+/)) id = substr($0, RSTART + 7, RLENGTH - 7) }
    index($0, want) { print id; exit }
  '
}

os=$(uname -s)
arch=$(uname -m)

case "$os" in
  Linux)
    if [ "$is_android" -eq 1 ]; then
      case "$arch" in
        aarch64 | arm64) target="aarch64-linux-android" ;;
        *) fail "no prebuilt binary for Android $arch; build from source:
$(source_build_hint)" ;;
      esac
    else
      case "$arch" in
        x86_64 | amd64) target="x86_64-unknown-linux-gnu" ;;
        *) fail "no prebuilt binary for Linux $arch; build from source:
$(source_build_hint)" ;;
      esac
    fi
    ;;
  Darwin)
    case "$arch" in
      arm64 | aarch64) target="aarch64-apple-darwin" ;;
      *) fail "no prebuilt binary for macOS $arch; build from source:
$(source_build_hint)" ;;
    esac
    ;;
  *)
    fail "no prebuilt binary for $os; build from source:
$(source_build_hint)"
    ;;
esac

if [ "$VERSION" = "latest" ]; then
  api="https://api.github.com/repos/$REPO/releases/latest"
else
  case "$VERSION" in v*) ;; *) VERSION="v$VERSION" ;; esac
  api="https://api.github.com/repos/$REPO/releases/tags/$VERSION"
fi

json=$(fetch "$api" 2>/dev/null) ||
  fail "could not read $api (GitHub API rate limit — common on Tor exits — or network/auth error; set GITHUB_TOKEN, retry later, or build from source):
$(source_build_hint)"

tag=$(printf '%s\n' "$json" |
  sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1)
[ -n "$tag" ] || fail "could not find a release tag in $api"

url=$(printf '%s\n' "$json" |
  sed -n 's/.*"browser_download_url": *"\([^"]*\)".*/\1/p' |
  grep -- "-$target\.tar\.gz$" | head -n 1)
[ -n "$url" ] || fail "release $tag has no prebuilt $target build yet; build from source:
$(source_build_hint)"

asset=${url##*/}
asset=${asset%.tar.gz}

tarball_id=$(asset_id "$asset.tar.gz")
sha_id=$(asset_id "$asset.tar.gz.sha256")
[ -n "$tarball_id" ] && [ -n "$sha_id" ] ||
  fail "release $tag is missing the archive or its checksum"

api_assets="https://api.github.com/repos/$REPO/releases/assets"

if command -v sha256sum >/dev/null 2>&1; then
  hash_cmd="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
  hash_cmd="shasum"
else
  fail "cannot verify SHA-256 checksum (neither sha256sum nor shasum found); nothing installed"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "downloading $tag ($target)"
fetch_asset "$api_assets/$tarball_id" "$tmp/$asset.tar.gz" ||
  fail "download failed: $asset.tar.gz"
fetch_asset "$api_assets/$sha_id" "$tmp/$asset.tar.gz.sha256" ||
  fail "download failed: $asset.tar.gz.sha256"

if [ "$hash_cmd" = "sha256sum" ]; then
  ( cd "$tmp" && sha256sum -c "$asset.tar.gz.sha256" ) >/dev/null ||
    fail "checksum mismatch, nothing installed"
else
  ( cd "$tmp" && shasum -a 256 -c "$asset.tar.gz.sha256" ) >/dev/null ||
    fail "checksum mismatch, nothing installed"
fi

tar -xzf "$tmp/$asset.tar.gz" -C "$tmp"
[ -x "$tmp/$asset/xmrtui" ] || fail "archive is missing the xmrtui binary"

mkdir -p "$BIN_DIR"
installed=""
for bin in xmrtui xmrtui-mcp; do
  [ -f "$tmp/$asset/$bin" ] || continue
  install -m 755 "$tmp/$asset/$bin" "$BIN_DIR/$bin"
  installed="${installed:+$installed, }$bin"
done

say "installed $tag ($installed) to $BIN_DIR"

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    printf '\n%s is not on PATH. Add it:\n  export PATH="%s:$PATH"\n' \
      "$BIN_DIR" "$BIN_DIR"
    ;;
esac

case ", $installed," in
  *", xmrtui-mcp,"*) say "start TUI: xmrtui  |  MCP server: xmrtui-mcp" ;;
  *) say "start TUI: xmrtui" ;;
esac

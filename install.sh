#!/bin/sh
set -eu

RELEASES_PAGE="https://github.com/Archbaer/DoDeploy/releases/latest"
RELEASE_DOWNLOAD_BASE="https://github.com/Archbaer/DoDeploy/releases/download"

VERSION="${DODEPLOY_VERSION:-latest}"
BASE_URL="${DODEPLOY_BASE_URL:-}"
MODIFY_PATH=1
home_dir="${HOME:-}"
if [ -n "$home_dir" ]; then
  INSTALL_DIR="${home_dir}/.local/bin"
else
  INSTALL_DIR=""
fi

usage() {
  cat <<'EOF'
Install dodeploy from GitHub Releases.

Usage:
  install.sh [options]

Options:
  --version VERSION   Version to install (default: latest GitHub release; v prefix optional)
  --dir DIR           Install directory (default: $HOME/.local/bin)
  --base-url URL      Base URL containing release assets (for mirrors/tests)
  --no-modify-path    Do not edit your shell profile to add DIR to PATH
  -h, --help          Show this help

Environment:
  DODEPLOY_VERSION    Default for --version
  DODEPLOY_BASE_URL   Default for --base-url
EOF
}

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

tmpdir=""
tmpbin=""
cleanup() {
  if [ -n "${tmpdir:-}" ] && [ -d "$tmpdir" ]; then
    rm -rf "$tmpdir"
  fi
  if [ -n "${tmpbin:-}" ]; then
    rm -f "$tmpbin" 2>/dev/null || true
  fi
}
trap cleanup 0
trap 'exit 1' 1 2 15

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      [ "$#" -ge 2 ] || die "--version requires a value"
      VERSION=$2
      shift 2
      ;;
    --version=*)
      VERSION=${1#*=}
      shift
      ;;
    --dir)
      [ "$#" -ge 2 ] || die "--dir requires a value"
      INSTALL_DIR=$2
      shift 2
      ;;
    --dir=*)
      INSTALL_DIR=${1#*=}
      shift
      ;;
    --base-url)
      [ "$#" -ge 2 ] || die "--base-url requires a value"
      BASE_URL=$2
      shift 2
      ;;
    --base-url=*)
      BASE_URL=${1#*=}
      shift
      ;;
    --no-modify-path)
      MODIFY_PATH=0
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown option: $1 (try --help)"
      ;;
  esac
done

[ -n "$INSTALL_DIR" ] || die "HOME is not set; pass --dir DIR"
case "$INSTALL_DIR" in
  /*) ;;
  *) INSTALL_DIR="$(pwd)/${INSTALL_DIR}" ;;
esac

command -v curl >/dev/null 2>&1 || die "curl is required"
command -v tar >/dev/null 2>&1 || die "tar is required"

os=$(uname -s 2>/dev/null || true)
arch=$(uname -m 2>/dev/null || true)
case "$os" in
  Darwin)
    case "$arch" in
      arm64|aarch64) target="aarch64-apple-darwin" ;;
      x86_64|amd64) target="x86_64-apple-darwin" ;;
      *) die "unsupported architecture: ${arch:-unknown} on macOS (supported: arm64, x86_64)" ;;
    esac
    ;;
  Linux)
    case "$arch" in
      x86_64|amd64) target="x86_64-unknown-linux-musl" ;;
      aarch64|arm64) target="aarch64-unknown-linux-musl" ;;
      *) die "unsupported architecture: ${arch:-unknown} on Linux (supported: x86_64, aarch64)" ;;
    esac
    ;;
  *)
    die "unsupported OS: ${os:-unknown} (supported: macOS, Linux)"
    ;;
esac

if [ "$VERSION" = "latest" ]; then
  if [ -n "$BASE_URL" ]; then
    die "--version is required when --base-url or DODEPLOY_BASE_URL is set"
  fi
  latest_url=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$RELEASES_PAGE" 2>/dev/null || true)
  case "$latest_url" in
    */tag/*) latest_tag=${latest_url##*/tag/} ;;
    *) die "could not resolve the latest dodeploy release from $RELEASES_PAGE" ;;
  esac
  VERSION=${latest_tag#v}
fi

VERSION=${VERSION#v}
case "$VERSION" in
  ""|*[!0-9A-Za-z.+-]*) die "invalid version: '$VERSION'" ;;
esac

if [ -z "$BASE_URL" ]; then
  BASE_URL="${RELEASE_DOWNLOAD_BASE}/v${VERSION}"
fi
while [ "${BASE_URL%/}" != "$BASE_URL" ]; do
  BASE_URL=${BASE_URL%/}
done

asset="dodeploy-v${VERSION}-${target}.tar.gz"
checksums_url="${BASE_URL}/SHA256SUMS"
asset_url="${BASE_URL}/${asset}"

tmpdir=$(mktemp -d "${TMPDIR:-/tmp}/dodeploy-install.XXXXXX") || die "failed to create a temporary directory"

download() {
  dl_url=$1
  dl_dest=$2
  if ! curl -fsSL "$dl_url" -o "$dl_dest"; then
    die "failed to download $dl_url"
  fi
}

download "$checksums_url" "$tmpdir/SHA256SUMS"
[ -s "$tmpdir/SHA256SUMS" ] || die "checksum file is empty: $checksums_url"

expected=$(awk -v file="$asset" '$2 == file || $2 == ("*" file) { print $1; exit }' "$tmpdir/SHA256SUMS")
[ -n "$expected" ] || die "checksum for $asset not found in $checksums_url"
expected=$(printf '%s' "$expected" | tr 'A-F' 'a-f')
case "$expected" in
  *[!0-9a-f]*|"") die "invalid checksum for $asset in $checksums_url" ;;
esac
[ "${#expected}" -eq 64 ] || die "invalid checksum for $asset in $checksums_url"

download "$asset_url" "$tmpdir/$asset"

if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum "$tmpdir/$asset" | awk '{ print $1 }')
elif command -v shasum >/dev/null 2>&1; then
  actual=$(shasum -a 256 "$tmpdir/$asset" | awk '{ print $1 }')
elif command -v openssl >/dev/null 2>&1; then
  actual=$(openssl dgst -sha256 "$tmpdir/$asset" | awk '{ print $NF }')
else
  die "no SHA-256 tool found (need sha256sum, shasum or openssl)"
fi
actual=$(printf '%s' "$actual" | tr 'A-F' 'a-f')

if [ "$actual" != "$expected" ]; then
  die "checksum mismatch for $asset
  expected: $expected
  actual:   $actual"
fi

extract_dir="$tmpdir/extract"
mkdir -p "$extract_dir"
if ! tar -xzf "$tmpdir/$asset" -C "$extract_dir" dodeploy 2>/dev/null; then
  die "failed to extract dodeploy from $asset"
fi
[ -f "$extract_dir/dodeploy" ] || die "archive $asset does not contain dodeploy"

if ! mkdir -p "$INSTALL_DIR" 2>/dev/null; then
  die "cannot create install directory: $INSTALL_DIR"
fi
if [ ! -w "$INSTALL_DIR" ]; then
  die "install directory is not writable: $INSTALL_DIR (choose a writable --dir; sudo is not needed)"
fi

tmpbin="${INSTALL_DIR}/.dodeploy.tmp.$$"
if ! cp "$extract_dir/dodeploy" "$tmpbin" 2>/dev/null ||
  ! chmod 0755 "$tmpbin" 2>/dev/null ||
  ! mv -f "$tmpbin" "${INSTALL_DIR}/dodeploy" 2>/dev/null; then
  rm -f "$tmpbin" 2>/dev/null || true
  die "failed to install dodeploy into $INSTALL_DIR"
fi
tmpbin=""

installed_bin="${INSTALL_DIR}/dodeploy"
printf 'Installed dodeploy %s to %s\n' "$VERSION" "$installed_bin"

is_on_path=0
case ":${PATH:-}:" in
  *":${INSTALL_DIR}:"*) is_on_path=1 ;;
esac

quoted_dir=""
if command -v sed >/dev/null 2>&1; then
  quoted_dir=$(printf "'%s'" "$(printf '%s' "$INSTALL_DIR" | sed "s/'/'\\\\''/g")")
else
  quoted_dir="'${INSTALL_DIR}'"
fi
path_line="export PATH=${quoted_dir}:\"\$PATH\""

print_guidance() {
  printf '\nAdd %s to your PATH:\n  %s\n' "$INSTALL_DIR" "$path_line"
}

if [ "$is_on_path" -eq 1 ]; then
  printf '%s is already on PATH.\n' "$INSTALL_DIR"
elif [ "$MODIFY_PATH" -eq 0 ]; then
  print_guidance
elif [ -z "$home_dir" ]; then
  printf 'HOME is not set; add %s to PATH manually:\n  %s\n' "$INSTALL_DIR" "$path_line"
else
  shell_name=${SHELL:-}
  shell_name=${shell_name##*/}
  case "$shell_name" in
    zsh) rc_file="${ZDOTDIR:-$home_dir}/.zshrc" ;;
    bash)
      if [ -f "${home_dir}/.bash_profile" ]; then
        rc_file="${home_dir}/.bash_profile"
      elif [ -f "${home_dir}/.bashrc" ]; then
        rc_file="${home_dir}/.bashrc"
      elif [ "$os" = "Darwin" ]; then
        rc_file="${home_dir}/.bash_profile"
      else
        rc_file="${home_dir}/.bashrc"
      fi
      ;;
    *) rc_file="${home_dir}/.profile" ;;
  esac

  if [ -f "$rc_file" ] && grep -Fqx "$path_line" "$rc_file" 2>/dev/null; then
    printf 'PATH entry already present in %s. Open a new shell to use dodeploy.\n' "$rc_file"
  elif mkdir -p "$(dirname "$rc_file")" 2>/dev/null &&
    printf '\n# dodeploy\n%s\n' "$path_line" >> "$rc_file" 2>/dev/null; then
    printf 'Added %s to PATH in %s. Open a new shell or run: . %s\n' "$INSTALL_DIR" "$rc_file" "$rc_file"
  else
    printf 'Could not update %s; add %s to PATH manually:\n  %s\n' "$rc_file" "$INSTALL_DIR" "$path_line"
  fi
fi

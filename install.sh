#!/usr/bin/env bash
# Nexus CLI installer
#
# Usage:
#   curl -fsSL https://nexus.gatewarden.eu/install.sh | bash
#
# Options (via env vars):
#   NEXUS_VERSION   Pin a specific version tag, e.g. "v0.1.1" (default: latest release)
#   NEXUS_BIN_DIR   Custom install directory (default: ~/.local/bin or ~/.cargo/bin)
#   NEXUS_MAN_DIR   Manual page directory (default: <bin dir>/../share/man/man1)
#   NEXUS_NO_MAN    Set to 1 to skip installing the manual pages
#   GITHUB_TOKEN    GitHub PAT (optional: only needed for private repo or higher rate limits)
#
# The installer tries to download a pre-built binary from GitHub Releases.
# If no binary exists for the current platform it falls back to `cargo install`.

set -euo pipefail

REPO="gwnexus/nexus-cli"
BINARY_NAME="nexus"

# ── colours (disabled when piped) ──────────────────────────────────
if [ -t 1 ]; then
  BOLD="\033[1m"  GREEN="\033[32m"  YELLOW="\033[33m"
  RED="\033[31m"   CYAN="\033[36m"   RESET="\033[0m"
else
  BOLD="" GREEN="" YELLOW="" RED="" CYAN="" RESET=""
fi

info()  { printf "${BOLD}${CYAN}info${RESET}  %s\n" "$1"; }
ok()    { printf "${BOLD}${GREEN}  ok${RESET}  %s\n" "$1"; }
warn()  { printf "${BOLD}${YELLOW}warn${RESET}  %s\n" "$1"; }
err()   { printf "${BOLD}${RED} err${RESET}  %s\n" "$1" >&2; }
die()   { err "$1"; exit 1; }

# ── detect platform ────────────────────────────────────────────────
detect_platform() {
  local os arch
  os="$(uname -s)"
  arch="$(uname -m)"

  case "$os" in
    Linux*)  OS="linux"  ;;
    Darwin*) OS="darwin" ;;
    *)       die "Unsupported OS: $os" ;;
  esac

  case "$arch" in
    x86_64|amd64)  ARCH="x86_64"  ;;
    aarch64|arm64) ARCH="aarch64" ;;
    *)             die "Unsupported architecture: $arch" ;;
  esac

  # Map to Rust target triple (must match release.yml matrix)
  case "${OS}-${ARCH}" in
    darwin-aarch64) TARGET="aarch64-apple-darwin"       ;;
    darwin-x86_64)  TARGET="x86_64-apple-darwin"        ;;
    linux-x86_64)   TARGET="x86_64-unknown-linux-gnu"   ;;
    linux-aarch64)  TARGET="aarch64-unknown-linux-gnu"  ;;
    *)              die "No target triple for ${OS}-${ARCH}" ;;
  esac

  info "Platform: ${OS}/${ARCH} -> ${TARGET}"
}

# ── resolve install dir ───────────────────────────────────────────
resolve_bin_dir() {
  if [ -n "${NEXUS_BIN_DIR:-}" ]; then
    BIN_DIR="$NEXUS_BIN_DIR"
  elif [ -d "$HOME/.local/bin" ]; then
    BIN_DIR="$HOME/.local/bin"
  elif [ -d "$HOME/.cargo/bin" ]; then
    BIN_DIR="$HOME/.cargo/bin"
  else
    BIN_DIR="$HOME/.local/bin"
  fi
  mkdir -p "$BIN_DIR"
}

# ── authenticated curl helper ─────────────────────────────────────
# The token goes to curl on stdin (--config -), never on its command line,
# where other users of the machine could read it in the process list.
auth_curl() {
  if [ -n "${GITHUB_TOKEN:-}" ]; then
    printf 'header = "Authorization: token %s"\n' "$GITHUB_TOKEN" \
      | curl --proto '=https' --config - "$@"
  else
    curl --proto '=https' "$@"
  fi
}

# ── check GitHub auth ─────────────────────────────────────────────
check_github_auth() {
  if [ -z "${GITHUB_TOKEN:-}" ]; then
    # Try gh CLI token
    if command -v gh &>/dev/null && gh auth status &>/dev/null 2>&1; then
      GITHUB_TOKEN="$(gh auth token 2>/dev/null || true)"
    fi
  fi

  if [ -n "${GITHUB_TOKEN:-}" ]; then
    info "GitHub auth: ok (authenticated: higher rate limits)"
  else
    info "GitHub auth: anonymous (public repo: no token needed)"
  fi
}

# ── put the binary in place ───────────────────────────────────────
place_binary() {
  # Onto a directory, mv would put the file inside it and succeed.
  [ ! -d "${BIN_DIR}/${BINARY_NAME}" ] \
    && chmod +x "$1" && mv "$1" "${BIN_DIR}/${BINARY_NAME}" \
    || die "Cannot write ${BIN_DIR}/${BINARY_NAME}; nothing was installed"
}

# Tag of the release that was looked up; a source build uses the same one.
RELEASE_TAG=""

# ── try binary download (GitHub Releases) ─────────────────────────
try_binary_download() {
  local version="${NEXUS_VERSION:-latest}"
  local api_base="https://api.github.com/repos/${REPO}"
  local api_url

  if [ "$version" = "latest" ]; then
    api_url="${api_base}/releases/latest"
  else
    api_url="${api_base}/releases/tags/${version}"
  fi

  info "Checking for pre-built binary (${version})..."

  local release_json http_code release_file
  release_file="$(mktemp)"
  http_code="$(auth_curl -sL -w "%{http_code}" -o "$release_file" \
    -H "Accept: application/vnd.github+json" \
    "$api_url" 2>/dev/null || echo "000")"

  if [ "$http_code" != "200" ]; then
    rm -f "$release_file"
    # Only "no release published" falls back to a build; any other
    # failure (auth, server, network) stops.
    if [ "$http_code" = "404" ]; then
      warn "No release found (HTTP 404) -- falling back to source build"
      return 1
    fi
    die "Release lookup failed (HTTP ${http_code}); nothing was installed"
  fi

  release_json="$(cat "$release_file")"
  rm -f "$release_file"
  RELEASE_TAG="$(echo "$release_json" \
    | python3 -c "import sys,json; print(json.load(sys.stdin).get('tag_name',''))")" \
    || die "Cannot read the release metadata (python3 is required)"

  # Expected asset name: nexus-<target>.tar.gz  (matches release.yml)
  local asset_name="nexus-${TARGET}.tar.gz"
  local asset_id
  asset_id="$(echo "$release_json" \
    | python3 -c "
import sys, json
data = json.load(sys.stdin)
assets = data['assets']
if not isinstance(assets, list):
    sys.exit('release metadata has no asset list')
for a in assets:
    if a['name'] == '${asset_name}':
        print(a['id'])
        break
")" || die "Cannot read the release metadata (python3 is required)"

  # Only a lookup that worked and found no binary falls back to a build.
  if [ -z "$asset_id" ]; then
    warn "No asset '${asset_name}' in release -- falling back to source build"
    return 1
  fi

  info "Downloading ${asset_name} (asset ${asset_id})..."

  local tmp_dir
  tmp_dir="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '$tmp_dir'" EXIT

  # Private repo: download via API (browser_download_url requires browser auth)
  # Integrity failures stop the installer: they are never a reason to
  # fall back to a source build (this function runs under `if !`, where
  # `set -e` does not apply, so every step is checked explicitly).
  auth_curl -fsSL \
    -H "Accept: application/octet-stream" \
    -o "${tmp_dir}/${asset_name}" \
    "${api_base}/releases/assets/${asset_id}" \
    || die "Download of ${asset_name} failed"

  # Verify the checksum (mandatory: a release without it is not installed)
  local sha_id
  sha_id="$(echo "$release_json" \
    | python3 -c "
import sys, json
data = json.load(sys.stdin)
assets = data['assets']
if not isinstance(assets, list):
    sys.exit('release metadata has no asset list')
for a in assets:
    if a['name'] == '${asset_name}.sha256':
        print(a['id'])
        break
")" || die "Cannot read the release metadata (python3 is required)"

  if [ -z "$sha_id" ]; then
    die "No checksum '${asset_name}.sha256' in release; nothing was installed"
  fi
  auth_curl -fsSL \
    -H "Accept: application/octet-stream" \
    -o "${tmp_dir}/${asset_name}.sha256" \
    "${api_base}/releases/assets/${sha_id}" \
    || die "Download of ${asset_name}.sha256 failed"

  info "Verifying SHA256 checksum..."
  # The archive is hashed here and compared with the one line of the
  # checksum file that names it (comment lines ignored); other lines play
  # no part.
  local expected actual
  expected="$(awk -v name="${asset_name}" \
    '!/^#/ && ($2 == name || $2 == "*" name) { print tolower($1); exit }' \
    "${tmp_dir}/${asset_name}.sha256")" \
    || die "Cannot read the checksum file"
  case "$expected" in
    *[!0-9a-f]* | "") die "Checksum file does not list ${asset_name}; nothing was installed" ;;
  esac
  [ "${#expected}" -eq 64 ] \
    || die "Checksum file does not list ${asset_name}; nothing was installed"
  if command -v sha256sum &>/dev/null; then
    actual="$(sha256sum "${tmp_dir}/${asset_name}" | awk '{ print tolower($1) }')" \
      || die "Cannot hash ${asset_name}"
  elif command -v shasum &>/dev/null; then
    actual="$(shasum -a 256 "${tmp_dir}/${asset_name}" | awk '{ print tolower($1) }')" \
      || die "Cannot hash ${asset_name}"
  else
    die "Neither sha256sum nor shasum found; cannot verify the download"
  fi
  [ "$actual" = "$expected" ] \
    || die "Checksum verification of ${asset_name} failed; nothing was installed"

  tar -tzf "${tmp_dir}/${asset_name}" >/dev/null \
    || die "Archive ${asset_name} is unreadable"

  # Extract: tar.gz contains nexus-<target>/nexus
  tar -xzf "${tmp_dir}/${asset_name}" -C "$tmp_dir" \
    || die "Extracting ${asset_name} failed; nothing was installed"

  local extracted_binary="${tmp_dir}/nexus-${TARGET}/${BINARY_NAME}"
  if [ ! -f "$extracted_binary" ]; then
    # Fallback: binary might be at root level
    extracted_binary="${tmp_dir}/${BINARY_NAME}"
  fi

  if [ ! -f "$extracted_binary" ]; then
    warn "Binary not found in archive -- falling back to source build"
    return 1
  fi

  place_binary "$extracted_binary"
  ok "Installed ${BINARY_NAME} ${RELEASE_TAG:-?} -> ${BIN_DIR}/${BINARY_NAME}"
  return 0
}

# ── build from source (fallback) ──────────────────────────────────
build_from_source() {
  if ! command -v cargo &>/dev/null; then
    die "No pre-built binary for ${TARGET} and Rust toolchain not found.
  Install Rust first: https://rustup.rs
  Then re-run this installer."
  fi

  local rust_ver major minor
  rust_ver="$(rustc --version | awk '{print $2}')"
  major="$(echo "$rust_ver" | cut -d. -f1)"
  minor="$(echo "$rust_ver" | cut -d. -f2)"
  if [ "$major" -lt 1 ] || { [ "$major" -eq 1 ] && [ "$minor" -lt 86 ]; }; then
    die "Rust >= 1.86 required (found ${rust_ver}). Run: rustup update stable"
  fi

  info "Building from source with cargo (Rust ${rust_ver})..."

  # Public repository: no token in the URL (cargo may print it).
  local repo_url="https://github.com/${REPO}.git"
  local version="${NEXUS_VERSION:-latest}"
  [ "$version" = "latest" ] && version="$RELEASE_TAG"

  # cargo writes to <root>/bin; the binary then goes to the chosen directory.
  local build_root
  build_root="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '$build_root'" EXIT
  set -- --git "$repo_url" --root "$build_root"
  [ -n "$version" ] && set -- "$@" --tag "$version"

  # RUSTFLAGS="" avoids nix/devbox linker issues on macOS
  RUSTFLAGS="" cargo install "$@" nexusctl --locked 2>&1 || {
    warn "Retrying without --locked..."
    RUSTFLAGS="" cargo install "$@" nexusctl 2>&1
  }

  place_binary "${build_root}/bin/${BINARY_NAME}"
  ok "Built from source (${version:-default branch}) -> ${BIN_DIR}/${BINARY_NAME}"
}

# ── verify ────────────────────────────────────────────────────────
verify_install() {
  local bin="${BIN_DIR}/${BINARY_NAME}" found
  [ -x "$bin" ] || die "Installation failed -- '${bin}' not found"
  ok "$("$bin" --version 2>/dev/null || echo "unknown")"
  found="$(command -v "$BINARY_NAME" || true)"
  if [ -z "$found" ]; then
    warn "${BIN_DIR} is not in your PATH. Add it:"
    echo ""
    echo "  export PATH=\"${BIN_DIR}:\$PATH\""
    echo ""
  elif ! [ "$found" -ef "$bin" ]; then
    warn "Another ${BINARY_NAME} comes first in your PATH: ${found}"
  fi
}

# ── manual pages ──────────────────────────────────────────────────
# Written by the installed binary itself (`nexus man --out-dir`), next to
# the bin directory, where man finds them through PATH: ~/.local/bin ->
# ~/.local/share/man. Best effort: an older binary without `man` skips it.
install_man_pages() {
  [ "${NEXUS_NO_MAN:-}" = "1" ] && return 0
  local bin="${BIN_DIR}/${BINARY_NAME}"
  [ -x "$bin" ] || return 0
  local man_dir="${NEXUS_MAN_DIR:-$(dirname "$BIN_DIR")/share/man/man1}"
  if "$bin" man --out-dir "$man_dir" >/dev/null 2>&1; then
    ok "Manual pages -> ${man_dir} (man nexus)"
  else
    warn "Manual pages not installed (run '${BINARY_NAME} man --out-dir <dir>' later)"
  fi
}

# ── main ──────────────────────────────────────────────────────────
main() {
  echo ""
  printf "${BOLD}Nexus CLI Installer${RESET}\n"
  echo "============================="
  echo ""

  detect_platform
  resolve_bin_dir
  check_github_auth

  if ! try_binary_download; then
    build_from_source
  fi

  verify_install
  install_man_pages

  echo ""
  ok "Done! Run '${BINARY_NAME} --help' to get started."
  echo ""
  echo "  Quick start:"
  echo "    ${BINARY_NAME} login          # authenticate with Nexus platform"
  echo "    ${BINARY_NAME} init           # scaffold your project"
  echo "    ${BINARY_NAME} preflight      # verify environment readiness"
  echo ""
}

main "$@"

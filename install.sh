#!/usr/bin/env bash
# Install toly from a GitHub release, falling back to a source build.
# Supports updating an existing installation.
set -euo pipefail

REPO="Lucas-BRT/toly"
BIN_NAME="toly"
INSTALL_DIR="${TOLY_INSTALL_DIR:-${HOME}/.local/bin}"

log() { printf '%s\n' "$*" >&2; }
die() { log "error: $*"; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"; }

detect_target() {
  case "$(uname -s)" in
    Linux) ;;
    *) die "unsupported OS: $(uname -s) (Linux only)" ;;
  esac
  case "$(uname -m)" in
    x86_64 | amd64) printf 'x86_64-unknown-linux-gnu' ;;
    aarch64 | arm64) printf 'aarch64-unknown-linux-gnu' ;;
    *) die "unsupported architecture: $(uname -m)" ;;
  esac
}

latest_tag() {
  local tag
  tag="$(curl -fsSL -H "Accept: application/vnd.github+json" \
    "https://api.github.com/repos/${REPO}/releases/latest" 2>/dev/null |
    sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' |
    head -n 1)" || return 0
  printf '%s' "$tag"
}

resolve_tag() {
  local requested="${TOLY_VERSION:-}"
  if [ -n "$requested" ]; then
    printf '%s' "$requested"
    return
  fi
  if [ "${TOLY_CHANNEL:-stable}" = "preview" ] || [ "${TOLY_CHANNEL:-stable}" = "dev" ]; then
    printf 'preview'
    return
  fi
  local latest
  latest="$(latest_tag)"
  if [ -n "$latest" ]; then
    printf '%s' "$latest"
    return
  fi
  die "could not look up the latest release; set TOLY_VERSION to the release tag to install"
}

get_installed_version() {
  if [ -x "${INSTALL_DIR}/${BIN_NAME}" ]; then
    "${INSTALL_DIR}/${BIN_NAME}" --version 2>&1 | head -1 | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' || true
  fi
}

install_from_release() (
  local tag="$1"
  local target asset release_url
  target="$(detect_target)" || exit 2
  asset="${BIN_NAME}-${target}.tar.gz"
  release_url="https://github.com/${REPO}/releases/download/${tag}"
  scratch="$(mktemp -d)" || exit 2
  trap 'rm -rf -- "$scratch"' EXIT

  log "Downloading ${BIN_NAME} ${tag} (${target})"
  if ! curl -fsSL "${release_url}/${asset}" -o "${scratch}/${asset}"; then
    exit 1
  fi
  curl -fsSL "${release_url}/${asset}.sha256" -o "${scratch}/checksum" || exit 2
  read -r digest _ < "${scratch}/checksum" || exit 2
  [[ "$digest" =~ ^[[:xdigit:]]{64}$ ]] || exit 2
  (
    cd "$scratch" &&
    printf '%s  %s\n' "$digest" "$asset" | sha256sum --check --status &&
    tar -xzf "$asset" -- "$BIN_NAME"
  ) || exit 2
  install -Dm755 "${scratch}/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}" || exit 2
)

install_from_source() (
  local tag="$1"
  need cargo
  scratch="$(mktemp -d)"
  trap 'rm -rf -- "$scratch"' EXIT
  log "Building ${BIN_NAME} from source (release asset unavailable)."
  cargo install --git "https://github.com/${REPO}" --tag "$tag" --locked \
    --root "$scratch" "$BIN_NAME"
  install -Dm755 "${scratch}/bin/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
)

# ---------- Main flow ----------

# Resolve the desired tag (respects TOLY_VERSION if set).
need curl
need tar
need sha256sum
desired_tag="$(resolve_tag)"

# Check if already installed on the desired tag.
installed_version="$(get_installed_version)"

if [ "$desired_tag" != "preview" ] && [ -n "$installed_version" ] && [ "$installed_version" = "${desired_tag#v}" ]; then
  # Already installed the desired version.
  log "toly ${desired_tag} is already installed."
  exit 0
fi

# Decide message based on whether we have an existing install.
if [ -n "$installed_version" ]; then
  log "Updating toly from ${installed_version} to ${desired_tag}..."
else
  log "Installing toly ${desired_tag}..."
fi

# Attempt release install; fall back to source build.
if install_from_release "$desired_tag"; then
  log "Installation complete."
else
  result=$?
  if [[ "$result" != 1 ]]; then
    die "could not verify, unpack, or install the release asset"
  fi
  log "Release asset unavailable; building from source..."
  install_from_source "$desired_tag"
fi

# Ensure PATH message (only if we actually installed something).
case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *) log "Add ${INSTALL_DIR} to PATH to run ${BIN_NAME} directly." ;;
esac

# Configure shell activation and completion (non-fatal).
# Data of tayassu, the former name, has to be moved before any other command works.
if [ -d "${XDG_CONFIG_HOME:-${HOME}/.config}/tayassu" ] &&
  [ ! -L "${XDG_CONFIG_HOME:-${HOME}/.config}/tayassu" ]; then
  log "Found data from tayassu. Close its sessions, then run: ${BIN_NAME} migrate"
  exit 0
fi
"${INSTALL_DIR}/${BIN_NAME}" setup completion || log "Warning: could not configure shell completion; run 'toly setup completion' to retry."
log "Optional: run 'toly setup shell' to enable provider wrappers."

# Print final version.
"${INSTALL_DIR}/${BIN_NAME}" --version

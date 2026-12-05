#!/usr/bin/env bash
# Install toly from a GitHub release, falling back to a source build.
# Supports updating an existing installation.
set -euo pipefail

REPO="Lucas-BRT/toly"
BIN_NAME="toly"
INSTALL_DIR="${TOLY_INSTALL_DIR:-${HOME}/.local/bin}"
if [ "$INSTALL_DIR" != "/" ]; then
  INSTALL_DIR="${INSTALL_DIR%/}"
fi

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
    if [ "$requested" = "dev" ]; then
      printf 'preview'
      return
    fi
    printf '%s' "$requested"
    return
  fi
  local channel="${TOLY_CHANNEL:-stable}"
  case "$channel" in
    preview | dev)
      printf 'preview'
      return
      ;;
    stable) ;;
    *)
      die "unsupported TOLY_CHANNEL: ${channel} (expected 'stable' or 'preview')"
      ;;
  esac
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
    "${INSTALL_DIR}/${BIN_NAME}" --version 2>&1 |
      head -n 1 |
      grep -oE '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z]+(\.[0-9A-Za-z]+)*)?(\+[0-9A-Za-z]+(\.[0-9A-Za-z]+)*)?' |
      head -n 1 || true
  fi
}

install_from_release() (
  local tag="$1"
  local target asset release_url mirror_channel digest verified=false
  target="$(detect_target)" || exit 2
  asset="${BIN_NAME}-${target}.tar.gz"
  release_url="https://github.com/${REPO}/releases/download/${tag}"
  scratch="$(mktemp -d)" || exit 2
  trap 'rm -rf -- "$scratch"' EXIT

  log "Downloading ${BIN_NAME} ${tag} (${target})"
  verify_archive() (
    cd "$scratch" || exit 1
    read -r digest _ < checksum || exit 1
    [[ "$digest" =~ ^[[:xdigit:]]{64}$ ]] || exit 1
    printf '%s  %s\n' "$digest" "$asset" | sha256sum --check --status
  )
  if [ -n "${TOLY_MIRROR_URL:-}" ]; then
    mirror_channel=stable
    if [ "$tag" = preview ]; then
      mirror_channel=preview
    fi
    if curl -fsSL "${release_url}/${asset}.sha256" -o "${scratch}/checksum" &&
      curl -fsSL --proto '=https,http' "${TOLY_MIRROR_URL%/}/releases/${mirror_channel}/${asset}" -o "${scratch}/${asset}" &&
      verify_archive; then
      verified=true
    fi
  fi
  if [ "$verified" = false ]; then
    curl -fsSL "${release_url}/${asset}" -o "${scratch}/${asset}" || exit 1
    curl -fsSL "${release_url}/${asset}.sha256" -o "${scratch}/checksum" || exit 2
    verify_archive || exit 2
  fi
  (cd "$scratch" && tar -xzf "$asset" -- "$BIN_NAME") || exit 2
  install -Dm755 "${scratch}/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}" || exit 2
)

install_from_source() (
  local tag="$1"
  local channel="stable"
  if [ "$tag" = "preview" ]; then
    channel="preview"
  fi
  need cargo
  scratch="$(mktemp -d)"
  trap 'rm -rf -- "$scratch"' EXIT
  log "Building ${BIN_NAME} from source (${channel} channel; release asset unavailable)."
  TOLY_RELEASE_CHANNEL="$channel" cargo install --git "https://github.com/${REPO}" --tag "$tag" --locked \
    --root "$scratch" "$BIN_NAME"
  install -Dm755 "${scratch}/bin/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
)

path_has_install_dir() {
  case ":${PATH}:" in
    *":${INSTALL_DIR}:"*) return 0 ;;
    *) return 1 ;;
  esac
}

resolved_toly_path() {
  command -v "$BIN_NAME" 2>/dev/null || true
}

preferred_toly_cmd() {
  local bin_path="${INSTALL_DIR}/${BIN_NAME}"
  local resolved
  resolved="$(resolved_toly_path)"
  if path_has_install_dir && { [ -z "$resolved" ] || [ "$resolved" = "$bin_path" ]; }; then
    printf '%s' "$BIN_NAME"
  else
    printf '%s' "$bin_path"
  fi
}

print_path_guidance() {
  local bin_path="${INSTALL_DIR}/${BIN_NAME}"
  local resolved
  resolved="$(resolved_toly_path)"

  if ! path_has_install_dir; then
    log "PATH: ${INSTALL_DIR} is not in PATH."
    case "${SHELL:-}" in
      */fish)
        log "  Add it to PATH: fish_add_path ${INSTALL_DIR}"
        ;;
      */zsh)
        log "  Add to ~/.zshrc (then reload): export PATH=\"${INSTALL_DIR}:\$PATH\""
        ;;
      */bash)
        log "  Add to ~/.bashrc (then reload): export PATH=\"${INSTALL_DIR}:\$PATH\""
        ;;
      *)
        log "  Add to your shell profile (then reload): export PATH=\"${INSTALL_DIR}:\$PATH\""
        ;;
    esac
    log "  To run right now without changing PATH: ${bin_path}"
  fi

  if [ -n "$resolved" ] && [ "$resolved" != "$bin_path" ]; then
    log "Warning: '${BIN_NAME}' in PATH resolves to ${resolved} instead of ${bin_path}."
    log "  Put ${INSTALL_DIR} ahead of ${resolved%/*} in PATH (or remove ${resolved}) so '${BIN_NAME}' uses this install."
  fi
}

configure_completion() {
  local repeat="$1"
  local bin_path="${INSTALL_DIR}/${BIN_NAME}"
  local toly_cmd
  toly_cmd="$(preferred_toly_cmd)"

  # Data of tayassu, the former name, has to be moved before any other command works.
  if [ -d "${XDG_CONFIG_HOME:-${HOME}/.config}/tayassu" ] &&
    [ ! -L "${XDG_CONFIG_HOME:-${HOME}/.config}/tayassu" ]; then
    log "Found data from tayassu. Close its sessions, then run: ${toly_cmd} migrate"
    return 10
  fi

  if "$bin_path" setup completion; then
    if [ "$repeat" -eq 1 ]; then
      log "Shell completion checked (provider wrappers left opt-in)."
      log "If completion is missing in a new shell, restart your shell or run: ${toly_cmd} setup completion"
    fi
  else
    log "Warning: could not configure shell completion."
    log "  Repair completion without enabling provider wrappers: ${toly_cmd} setup completion"
  fi
  log "Optional: run '${toly_cmd} setup shell' to enable provider wrappers."
  return 0
}

# ---------- Main flow ----------

# Resolve the desired tag (respects TOLY_VERSION and TOLY_CHANNEL if set).
need curl
need tar
need sha256sum
desired_tag="$(resolve_tag)"

# Check if already installed on the desired tag.
installed_version="$(get_installed_version)"
already_installed=0

if [ "$desired_tag" != "preview" ] && [ -n "$installed_version" ] && [ "$installed_version" = "${desired_tag#v}" ]; then
  already_installed=1
  log "toly ${desired_tag} is already installed at ${INSTALL_DIR}/${BIN_NAME}."
else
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
fi

# Always check PATH and completion (including on same-version repeat) without forcing wrappers.
print_path_guidance

completion_rc=0
configure_completion "$already_installed" || completion_rc=$?
if [ "$completion_rc" -eq 10 ]; then
  exit 0
fi

# Print final version.
"${INSTALL_DIR}/${BIN_NAME}" --version

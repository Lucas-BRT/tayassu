# Recipes to install toly from this checkout and to work on it. `just` lists them.

# Where `cargo install` puts the binary.
install_root := env_var_or_default("CARGO_INSTALL_ROOT", env_var_or_default("CARGO_HOME", env_var("HOME") / ".cargo"))
toly := install_root / "bin" / "toly"

# List the recipes.
default:
    @just --list --unsorted

# Build this checkout, install it and set up shell completion.
[group('install')]
install:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo install --locked --force --path apps/toly
    # If an existing install.sh / `toly update` binary lives in ~/.local/bin/toly and the caller
    # did not target an isolated CARGO_INSTALL_ROOT, keep ~/.local/bin/toly in sync so branch
    # builds tested via `just install` take effect without breaking `toly update`.
    local_bin="$HOME/.local/bin/toly"
    if [ -z "${CARGO_INSTALL_ROOT:-}" ] && [ -x "$local_bin" ] && [ ! -L "$local_bin" ] && [ "$local_bin" != "{{ toly }}" ]; then
      install -Dm755 "{{ toly }}" "$local_bin"
      echo "Synced branch build to $local_bin (kept compatible with 'toly update')."
    fi
    case ":$PATH:" in
      *":{{ install_root }}/bin:"*) ;;
      *) echo "Add {{ install_root }}/bin to PATH to run toly directly." ;;
    esac
    resolved="$(command -v toly || true)"
    if [ -n "$resolved" ] && [ "$resolved" != "{{ toly }}" ] && [ "$resolved" != "$local_bin" ]; then
      echo "Warning: 'toly' in PATH resolves to $resolved instead of {{ toly }}." >&2
    fi
    # Until data of tayassu, the former name, is moved, toly only runs `migrate`.
    old="${XDG_CONFIG_HOME:-$HOME/.config}/tayassu"
    if [ -d "$old" ] && [ ! -L "$old" ]; then
      echo "Found data from tayassu. Close its sessions, then run: {{ toly }} migrate"
      exit 0
    fi
    "{{ toly }}" setup completion ||
      echo "Warning: no shell completion; retry with 'toly setup completion'."
    "{{ toly }}" --version

# Pull the current branch (fast-forward only) and install it.
[group('install')]
update:
    git pull --ff-only
    just install

# Show what uninstalling would remove, without removing anything.
[group('install')]
uninstall-preview:
    "{{ toly }}" uninstall --dry-run

# Remove the binary, shell hooks and timer; accounts and logins are kept. Asks first.
[group('install')]
uninstall *flags:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ ! -x "{{ toly }}" ]; then
      echo "toly is not installed at {{ toly }}" >&2
      exit 1
    fi
    # Stops here, with nothing removed, if the confirmation is refused.
    "{{ toly }}" uninstall {{ flags }}
    # `--dry-run` leaves the binary, and Cargo's record of it has to stay too.
    if [ ! -e "{{ toly }}" ] && cargo install --list --root "{{ install_root }}" | grep -q '^toly '; then
      # Cargo refuses to forget a package whose binary is missing: give it a stand-in.
      : > "{{ toly }}"
      cargo uninstall --root "{{ install_root }}" toly
    fi

# Uninstall and DELETE configuration, state, profiles and their logins. Asks first.
[group('install')]
purge:
    just uninstall --purge

# Wrap the provider commands so that they go through toly (optional).
[group('setup')]
shell-wrappers:
    "{{ toly }}" setup shell

# Install the systemd timer that probes quotas in the background (optional).
[group('setup')]
probe-timer:
    "{{ toly }}" setup

# Run this checkout without installing it, for example `just run ls`.
[group('develop')]
run *args:
    cargo run --locked --release -p toly -- {{ args }}

# Preview the armadillos; needs a terminal of at least 80x24.
[group('develop')]
mascot *args:
    cargo run --locked --release -p toly-mascot-preview -- {{ args }}

# Run the tests (needs cargo-nextest).
[group('develop')]
test *args:
    cargo nextest run --locked --workspace {{ args }}

# Check formatting and lints, as the pre-push hook does.
[group('develop')]
lint:
    cargo fmt --check
    cargo clippy --locked --workspace --all-targets -- -D warnings

# Format the code.
[group('develop')]
fmt:
    cargo fmt

# Everything CI checks.
[group('develop')]
check: lint test

# Use the versioned Git hooks in this clone.
[group('develop')]
hooks:
    git config core.hooksPath .githooks

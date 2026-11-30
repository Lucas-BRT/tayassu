#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
export TEST_FIXTURES="$scratch"
# The installer looks into the home, so the test must not see the developer's.
export HOME="$scratch/home"
unset XDG_CONFIG_HOME
export TOLY_VERSION=v9.8.7
export TOLY_INSTALL_DIR="$scratch/install"
export PATH="$scratch/bin:$PATH"
mkdir -p "$scratch/bin" "$scratch/assets" "$scratch/home"

cat > "$scratch/toly" <<'MOCK'
#!/usr/bin/env bash
case "$*" in
  --version) printf 'toly 9.8.7\n' ;;
  'setup completion') touch "${0%/*}/completion-configured" ;;
  *) exit 1 ;;
esac
MOCK
cat > "$scratch/bin/uname" <<'MOCK'
#!/usr/bin/env bash
case "$1" in
  -s) printf 'Linux\n' ;;
  -m) printf 'x86_64\n' ;;
esac
MOCK
cat > "$scratch/bin/curl" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1" == -fsSL && "$2" == *"/${TOLY_VERSION}/"* && "$3" == -o ]]
cp -- "$TEST_FIXTURES/assets/${2##*/}" "$4"
MOCK
cat > "$scratch/bin/cargo" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1" == install && "$4" == --tag && "$5" == "$TOLY_VERSION" && "$6" == --locked && "$7" == --root ]]
touch "$TEST_FIXTURES/source-used"
install -Dm755 "$TEST_FIXTURES/toly" "$8/bin/toly"
MOCK
chmod +x "$scratch/bin/"*

asset=toly-x86_64-unknown-linux-gnu.tar.gz
bash "$repo_dir/tools/package-release.sh" "$scratch/toly" x86_64-unknown-linux-gnu "$scratch/assets"
bash "$repo_dir/install.sh"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7" ]]
[[ -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$scratch/source-used" ]]

export TOLY_INSTALL_DIR="$scratch/invalid"
printf '%064d  %s\n' 0 "$asset" > "$scratch/assets/$asset.sha256"
if bash "$repo_dir/install.sh"; then
  printf 'installer accepted a bad checksum\n' >&2
  exit 1
fi
[[ ! -e "$TOLY_INSTALL_DIR/toly" && ! -e "$scratch/source-used" ]]

export TOLY_INSTALL_DIR="$scratch/fallback"
mv "$scratch/assets/$asset" "$scratch/unused.tar.gz"
bash "$repo_dir/install.sh"
[[ -e "$scratch/source-used" ]]
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7" ]]
[[ -e "$TOLY_INSTALL_DIR/completion-configured" ]]

# With data of the former name, the installer asks for a migration and configures nothing.
mkdir -p "$HOME/.config/tayassu"
export TOLY_INSTALL_DIR="$scratch/legacy"
bash "$repo_dir/install.sh" 2> "$scratch/legacy.log"
grep -q 'toly migrate' "$scratch/legacy.log"
[[ ! -e "$TOLY_INSTALL_DIR/completion-configured" ]]

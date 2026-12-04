#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT

export TEST_FIXTURES="$scratch"
# The installer looks into HOME, so the test must never see the developer's home.
export HOME="$scratch/home"
unset XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME ZDOTDIR TOLY_HOST_HOME
unset TOLY_CHANNEL
unset TOLY_VERSION
unset TOLY_RELEASE_CHANNEL

mkdir -p "$scratch/bin" "$scratch/assets/v9.8.7" "$scratch/assets/preview" "$scratch/home"

# Keep a clean base PATH without any host-installed `toly`, while keeping system tools.
base_path="$scratch/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
export PATH="$base_path"

write_mock_toly() {
  local dest="$1"
  local version="$2"
  cat > "$dest" <<MOCK
#!/usr/bin/env bash
set -euo pipefail
case "\$*" in
  --version)
    printf 'toly %s\n' '${version}'
    ;;
  'setup completion')
    printf 'completion\n' >> "\${0%/*}/setup-calls.log"
    if [[ -e "\${TEST_FIXTURES}/fail-completion" ]]; then
      exit 1
    fi
    touch "\${0%/*}/completion-configured"
    ;;
  'setup shell')
    printf 'shell\n' >> "\${0%/*}/setup-calls.log"
    touch "\${0%/*}/wrappers-forced"
    ;;
  *)
    exit 1
    ;;
esac
MOCK
  chmod +x "$dest"
}

write_mock_toly "$scratch/toly-stable" "9.8.7"
write_mock_toly "$scratch/toly-old" "9.8.0"
write_mock_toly "$scratch/toly-preview" "9.8.7-preview.abc1234"
write_mock_toly "$scratch/toly-preview-source" "9.8.7-preview"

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
# Handle GitHub latest-release API lookup.
if [[ "$*" == *"api.github.com/repos/Lucas-BRT/toly/releases/latest"* ]]; then
  printf '{"tag_name": "v9.8.7"}\n'
  exit 0
fi

# Handle release asset and checksum downloads.
url=""
out=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    -o)
      out="$2"
      shift 2
      ;;
    http://*|https://*)
      url="$1"
      shift
      ;;
    *)
      shift
      ;;
  esac
done

[[ -n "$url" && -n "$out" ]]
printf '%s\n' "$url" >> "$TEST_FIXTURES/curl-downloads.log"

tag="${url%/toly-*}"
tag="${tag##*/}"
file="${url##*/}"
src="$TEST_FIXTURES/assets/$tag/$file"
[[ -f "$src" ]] || exit 22
cp -- "$src" "$out"
MOCK

cat > "$scratch/bin/cargo" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1" == install && "$4" == --tag && "$6" == --locked && "$7" == --root ]]
tag="$5"
root="$8"
printf '%s:%s\n' "$tag" "${TOLY_RELEASE_CHANNEL:-unset}" >> "$TEST_FIXTURES/source-used.log"
if [[ "${TOLY_RELEASE_CHANNEL:-}" == "preview" ]]; then
  install -Dm755 "$TEST_FIXTURES/toly-preview-source" "$root/bin/toly"
else
  install -Dm755 "$TEST_FIXTURES/toly-stable" "$root/bin/toly"
fi
MOCK

chmod +x "$scratch/bin/"*

asset=toly-x86_64-unknown-linux-gnu.tar.gz
bash "$repo_dir/tools/package-release.sh" "$scratch/toly-stable" x86_64-unknown-linux-gnu "$scratch/assets/v9.8.7"
bash "$repo_dir/tools/package-release.sh" "$scratch/toly-preview" x86_64-unknown-linux-gnu "$scratch/assets/preview"

reset_logs() {
  rm -f "$scratch/curl-downloads.log" "$scratch/source-used.log" "$scratch/fail-completion"
}

# 1. Fresh stable install via default channel (latest API lookup), INSTALL_DIR not in PATH.
reset_logs
export TOLY_INSTALL_DIR="$scratch/stable"
SHELL=/bin/bash bash "$repo_dir/install.sh" 2> "$scratch/stable-fresh.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7" ]]
[[ -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]
[[ ! -e "$scratch/source-used.log" ]]
grep -Fq "is not in PATH" "$scratch/stable-fresh.log"
grep -Fq "Add to ~/.bashrc" "$scratch/stable-fresh.log"
grep -Fq "setup shell" "$scratch/stable-fresh.log"

# 2. Same-version repeat prints useful PATH and completion repair instructions, skips download,
#    retries completion, and never forces wrappers.
reset_logs
rm -f "$TOLY_INSTALL_DIR/completion-configured"
SHELL=/bin/zsh bash "$repo_dir/install.sh" 2> "$scratch/stable-repeat.log"
[[ ! -e "$scratch/curl-downloads.log" ]]
[[ ! -e "$scratch/source-used.log" ]]
[[ -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]
grep -Fq "already installed" "$scratch/stable-repeat.log"
grep -Fq "is not in PATH" "$scratch/stable-repeat.log"
grep -Fq "Add to ~/.zshrc" "$scratch/stable-repeat.log"
grep -Fq "setup completion" "$scratch/stable-repeat.log"

# 2b. Fish PATH guidance on repeat and trailing-slash TOLY_INSTALL_DIR when already in PATH.
reset_logs
SHELL=/usr/bin/fish bash "$repo_dir/install.sh" 2> "$scratch/fish-repeat.log"
grep -Fq "fish_add_path $TOLY_INSTALL_DIR" "$scratch/fish-repeat.log"

reset_logs
PATH="$TOLY_INSTALL_DIR:$base_path" TOLY_INSTALL_DIR="$scratch/stable/" \
  bash "$repo_dir/install.sh" 2> "$scratch/in-path-repeat.log"
if grep -Fq "is not in PATH" "$scratch/in-path-repeat.log"; then
  printf 'installer falsely warned about PATH when INSTALL_DIR was in PATH\n' >&2
  exit 1
fi
grep -Fq "setup completion" "$scratch/in-path-repeat.log"

# 3. Same-version repeat warns when another `toly` binary shadows INSTALL_DIR in PATH.
reset_logs
mkdir -p "$scratch/shadow-bin"
write_mock_toly "$scratch/shadow-bin/toly" "0.1.0"
PATH="$scratch/shadow-bin:$TOLY_INSTALL_DIR:$base_path" SHELL=/usr/bin/fish \
  bash "$repo_dir/install.sh" 2> "$scratch/shadow.log"
grep -Fq "resolves to $scratch/shadow-bin/toly" "$scratch/shadow.log"
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]

# 4. Failed completion on initial install is non-fatal; same-version repeat repairs it without
#    re-downloading or forcing wrappers.
reset_logs
export TOLY_INSTALL_DIR="$scratch/retry-completion"
touch "$scratch/fail-completion"
TOLY_VERSION=v9.8.7 bash "$repo_dir/install.sh" 2> "$scratch/completion-fail.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7" ]]
[[ ! -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]
grep -q "could not configure shell completion" "$scratch/completion-fail.log"
grep -q "setup completion" "$scratch/completion-fail.log"

reset_logs
TOLY_VERSION=v9.8.7 bash "$repo_dir/install.sh" 2> "$scratch/completion-retry.log"
[[ ! -e "$scratch/curl-downloads.log" ]]
[[ ! -e "$scratch/source-used.log" ]]
[[ -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]
grep -q "already installed" "$scratch/completion-retry.log"

# 5. Bad checksum aborts without installing or falling back to source.
reset_logs
export TOLY_INSTALL_DIR="$scratch/invalid"
cp "$scratch/assets/v9.8.7/$asset.sha256" "$scratch/valid-stable.sha256"
printf '%064d  %s\n' 0 "$asset" > "$scratch/assets/v9.8.7/$asset.sha256"
if TOLY_VERSION=v9.8.7 bash "$repo_dir/install.sh" 2> "$scratch/bad-checksum.log"; then
  printf 'installer accepted a bad checksum\n' >&2
  exit 1
fi
mv "$scratch/valid-stable.sha256" "$scratch/assets/v9.8.7/$asset.sha256"
[[ ! -e "$TOLY_INSTALL_DIR/toly" && ! -e "$scratch/source-used.log" ]]

# 6. Stable source fallback stamps stable even if ambient TOLY_RELEASE_CHANNEL=preview.
reset_logs
export TOLY_INSTALL_DIR="$scratch/fallback-stable"
mv "$scratch/assets/v9.8.7/$asset" "$scratch/stable-asset.bak"
TOLY_VERSION=v9.8.7 TOLY_RELEASE_CHANNEL=preview bash "$repo_dir/install.sh" 2> "$scratch/fallback-stable.log"
mv "$scratch/stable-asset.bak" "$scratch/assets/v9.8.7/$asset"
grep -qx 'v9.8.7:stable' "$scratch/source-used.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7" ]]
[[ -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]

# 7. Preview release install via TOLY_CHANNEL=preview and repeat always fetches rolling preview.
reset_logs
export TOLY_INSTALL_DIR="$scratch/preview-release"
TOLY_CHANNEL=preview bash "$repo_dir/install.sh" 2> "$scratch/preview-fresh.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7-preview.abc1234" ]]
[[ -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]
[[ ! -e "$scratch/source-used.log" ]]

reset_logs
TOLY_CHANNEL=dev bash "$repo_dir/install.sh" 2> "$scratch/preview-repeat.log"
[[ -e "$scratch/curl-downloads.log" ]]
grep -q '/preview/' "$scratch/curl-downloads.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7-preview.abc1234" ]]

# 8. Preview source fallback stamps preview (regression test for stamping stable).
reset_logs
export TOLY_INSTALL_DIR="$scratch/fallback-preview"
mv "$scratch/assets/preview/$asset" "$scratch/preview-asset.bak"
TOLY_CHANNEL=preview bash "$repo_dir/install.sh" 2> "$scratch/fallback-preview.log"
grep -qx 'preview:preview' "$scratch/source-used.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7-preview" ]]
[[ -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]

reset_logs
export TOLY_INSTALL_DIR="$scratch/fallback-preview-version"
TOLY_VERSION=dev bash "$repo_dir/install.sh" 2> "$scratch/fallback-preview-version.log"
mv "$scratch/preview-asset.bak" "$scratch/assets/preview/$asset"
grep -qx 'preview:preview' "$scratch/source-used.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7-preview" ]]
[[ -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]

# 9. Channel switches and upgrades:
#    9a. Older stable -> newer stable updates.
reset_logs
export TOLY_INSTALL_DIR="$scratch/switch"
mkdir -p "$TOLY_INSTALL_DIR"
cp "$scratch/toly-old" "$TOLY_INSTALL_DIR/toly"
TOLY_VERSION=v9.8.7 bash "$repo_dir/install.sh" 2> "$scratch/upgrade-stable.log"
grep -q "Updating toly from 9.8.0 to v9.8.7" "$scratch/upgrade-stable.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7" ]]

#    9b. Stable -> preview updates.
reset_logs
TOLY_CHANNEL=preview bash "$repo_dir/install.sh" 2> "$scratch/stable-to-preview.log"
grep -q "Updating toly from 9.8.7 to preview" "$scratch/stable-to-preview.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7-preview.abc1234" ]]

#    9c. Preview -> stable updates (must NOT treat 9.8.7-preview.* as already on v9.8.7).
reset_logs
TOLY_CHANNEL=stable bash "$repo_dir/install.sh" 2> "$scratch/preview-to-stable.log"
grep -q "Updating toly from 9.8.7-preview.abc1234 to v9.8.7" "$scratch/preview-to-stable.log"
[[ "$("$TOLY_INSTALL_DIR/toly" --version)" == "toly 9.8.7" ]]

# 10. Unsupported TOLY_CHANNEL fails cleanly.
reset_logs
export TOLY_INSTALL_DIR="$scratch/bad-channel"
if TOLY_CHANNEL=nightly bash "$repo_dir/install.sh" 2> "$scratch/bad-channel.log"; then
  printf 'installer accepted an unsupported channel\n' >&2
  exit 1
fi
grep -q "unsupported TOLY_CHANNEL" "$scratch/bad-channel.log"
[[ ! -e "$TOLY_INSTALL_DIR/toly" ]]

# 11. With data of the former name, both fresh install and same-version repeat ask for a
#     migration and configure nothing.
reset_logs
mkdir -p "$HOME/.config/tayassu"
export TOLY_INSTALL_DIR="$scratch/legacy"
TOLY_VERSION=v9.8.7 bash "$repo_dir/install.sh" 2> "$scratch/legacy-fresh.log"
grep -q 'toly migrate' "$scratch/legacy-fresh.log"
[[ ! -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]

reset_logs
TOLY_VERSION=v9.8.7 bash "$repo_dir/install.sh" 2> "$scratch/legacy-repeat.log"
[[ ! -e "$scratch/curl-downloads.log" ]]
grep -q 'already installed' "$scratch/legacy-repeat.log"
grep -q 'toly migrate' "$scratch/legacy-repeat.log"
[[ ! -e "$TOLY_INSTALL_DIR/completion-configured" ]]
[[ ! -e "$TOLY_INSTALL_DIR/wrappers-forced" ]]

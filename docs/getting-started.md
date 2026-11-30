# Getting started

This tutorial installs tayassu, brings your existing logins into isolated
profiles and starts an agent through it. It uses Claude Code as the example;
replace `claude` with another provider if you use a different one.

## Requirements

- Linux on x86_64 or ARM64.
- At least one provider CLI already installed: `agy` (Antigravity), `claude`
  (Claude Code), `codex`, `copilot` (GitHub Copilot) or `opencode`. Your own CLI
  can be registered as a [custom provider](advanced.md#custom-providers).
- For the install script: `bash`, `curl`, `tar` and `sha256sum`.
- Optional: a `systemd` user session for background probing, and `notify-send`
  for desktop notifications.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/Lucas-BRT/tayassu/main/install.sh | bash
```

The script:

- downloads the release archive for your architecture, verifies its SHA-256
  checksum and installs the binary into `~/.local/bin`;
- if the archive cannot be downloaded, builds that tag from source with `cargo`;
- sets up shell tab completion;
- does **not** wrap your provider commands. That is
  [opt-in](advanced.md#shell-integration).

Restart your shell to load completion. If `tayassu` is not found, add
`~/.local/bin` to your `PATH`.

To choose another version or directory, set one of these variables on the `bash`
side of the pipe:

| Variable | Meaning |
| --- | --- |
| `TAYASSU_VERSION` | Release tag to install, for example `v0.6.1`. |
| `TAYASSU_INSTALL_DIR` | Destination directory. Default `$HOME/.local/bin`. |

```bash
curl -fsSL https://raw.githubusercontent.com/Lucas-BRT/tayassu/main/install.sh |
  TAYASSU_VERSION=v0.6.1 bash
```

### Build from source

You need `cargo`; with `rustup`, the toolchain pinned in `rust-toolchain.toml` is
selected automatically.

```bash
git clone https://github.com/Lucas-BRT/tayassu.git
cd tayassu
cargo install --locked --path apps/tayassu
```

This builds the branch you have checked out, and `tayassu update` will not
replace a binary installed by Cargo.

## Bring in your existing logins

Preview first. This lists the CLIs found and the files that would be copied, and
changes nothing:

```bash
tayassu import --dry-run
```

Then import:

```bash
tayassu import
```

Each CLI found becomes an account named `<provider>-host`, so Claude Code becomes
`claude-host`. Your original files stay where they are.

Importing is how you reuse a login on purpose. An account created with
[`add`](everyday-use.md#add-an-account) asks for its own login instead.

Some accounts need a fresh login inside their new profile. When `import` prints
`next: run ...`, run that command, for example:

```bash
tayassu login claude-host
```

Antigravity accounts always need this step.

## Check your accounts

```bash
tayassu probe
tayassu ls
```

`probe` asks each provider for its current state and saves it. `ls` shows the
saved state and works offline. See
[reading the account table](everyday-use.md#read-the-account-table).

## Run an agent

First see which account would be used, without starting anything:

```bash
tayassu run claude --dry-run
```

Then start the agent. Everything after `--` goes to the provider CLI:

```bash
tayassu run claude -- --help
tayassu run claude
```

The agent runs in your current directory with the selected account's profile.

## Next steps

- [Add a second account](everyday-use.md#connect-two-accounts-from-the-same-provider)
  from the same provider.
- [Turn on background probing](advanced.md#background-probing).
- Read the [safety notes](safety.md), especially before removing anything.

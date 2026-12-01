# Troubleshooting

Start with these two commands. Neither starts an agent session.

```bash
toly doctor
toly ls
```

To see why a given account is or is not chosen, use
`toly run <provider> --dry-run`. For more detail, prefix a command with
`RUST_LOG=debug`. Remove tokens and personal data from logs before you share them.

## Installation

- **`toly: command not found`:** add `~/.local/bin`, or your
  `TOLY_INSTALL_DIR`, to `PATH`.
- **`could not look up the latest release`:** you are offline or hit GitHub's
  request limit. Set `TOLY_VERSION` to the
  [release](https://github.com/Lucas-BRT/toly/releases) you want and run the
  script again, as shown in [install](getting-started.md#install).
- **`found data from tayassu`:** [migrate](getting-started.md#coming-from-tayassu)
  first.
- **`could not verify, unpack, or install the release asset`:** the script stops
  instead of building from source. Retry, and check that the destination
  directory is writable.

## Accounts and login

- **Nothing found by `import`:** check that the CLI is on `PATH`, in
  `~/.local/bin` or in `~/.opencode/bin`, then run `toly import --dry-run`.
- **`import` says `a login is saved in ...`:** an account of that name was
  removed without `--purge`. `toly import --replace-login` writes over the saved
  login; copy the profile folder elsewhere first if you may need it.
- **State `AUTH`:** run `toly login <id>`. Some providers need a new login
  after their files are copied.
- **State `ERROR`:** the line under the account shows the reason. Run
  `toly doctor`, then `toly probe <id>`. Custom accounts show this after a
  probe, which is expected.
- **A `copilot` account stays `unverified`:** toly could not read quota from
  the CLI. Check the login with `toly run copilot <id>`.

## Running

- **"no available account":** the message lists why accounts were skipped and,
  when known, the next time one becomes available. `toly cooldown ls` lists
  cooldowns, and `toly cooldown clear <id>` removes a wrong one.
- **`--require-quota` or `auto run` selects nothing:** they need a measured
  percentage or an unlimited plan. See
  [quota sources](configuration.md#quota-sources).
- **No failover after a limit:** see
  [when failover happens](advanced.md#failover-after-a-rate-limit). `auto run`
  never fails over.
- **Wrong account, or a wrapper misbehaves:** call the CLI directly with
  `command <cli>`, or inspect the choice with
  `toly run <provider> --dry-run`.
- **Codex app server does not become ready:** on Linux, toly can restore a
  missing control link when the profile's daemon is still listening. If the daemon
  is not available, try `toly run codex -- --no-daemon`. For resume and fork
  arguments, follow the Codex error message.
- **A provider stopped working after an upgrade:** run
  `toly providers update`, then `toly doctor`.

## Background probing

- **Quota never refreshes:** `setup` does not enable the timer. Check
  `systemctl --user status toly-probe.timer` and see
  [background probing](advanced.md#background-probing).
- **Probes stopped after an update, or the interval went back to 15 minutes:**
  see [updates and the probe timer](advanced.md#updates-and-the-probe-timer).
- **A CLI works in your shell but not in the timer:** the `systemd` user session
  may have a different `PATH`. Set `binary_override` to the full path of the
  executable. Read the errors with
  `journalctl --user -u toly-probe.service`.
- **No `systemd` user session:** run `toly probe` yourself.

## Profiles

- **`created without sharing = "allowlist"`:** the account predates login
  separation and still behaves as before. See
  [older accounts](safety.md#older-accounts).
- **A new account does not see a tool's settings:** check
  [what is left out](safety.md#what-is-shared), and whether the account has
  `isolate_tools`. For `custom`, an entry without `login_paths` does not get your
  home.
- **A new Codex account lost a custom model provider:** `model_providers` is not
  copied, because it can hold tokens. Add it to the profile's `config.toml`.
- **Broken profile links:** run `toly doctor --strict`.
- **`mirror moved an existing entry aside`:** a profile already had its own entry
  where a link to your home belongs. It was renamed with a `.toly-backup`
  suffix. Compare it, then merge or delete it.
- **Orphaned profile directory:** it belongs to no configured account, usually
  after `rm` without `--purge`. It may still contain credentials.

## Updates

- **GitHub rate limit:** wait until the time shown, or set
  `TOLY_GITHUB_TOKEN`. If the GitHub CLI is signed in:

  ```bash
  TOLY_GITHUB_TOKEN="$(gh auth token --hostname github.com)" toly update
  ```

- **"looks managed by Cargo":** update the way you installed it. In a clone,
  `just update` pulls the current branch and installs it. The message suggests
  `cargo install --locked --git https://github.com/Lucas-BRT/toly`, which builds
  the repository's default branch: until the first release under the Toly name,
  that branch is still tayassu.

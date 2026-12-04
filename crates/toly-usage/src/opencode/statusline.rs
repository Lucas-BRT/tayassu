//! Hybrid TUI status line plugin for `OpenCode` (`>= 2.x`).
//!
//! `OpenCode` loads TUI plugins listed in `<state_root>/.config/opencode/cli.json`
//! under `"plugins"`. When enabled, `toly` writes `.toly-statusline.tsx` alongside
//! `cli.json` and registers `./.toly-statusline.tsx` in `"plugins"`, mounting:
//! - `home.footer.status`: full horizontal status line
//! - `prompt.footer.status`: responsive full/compact line based on available width
//! - `sidebar.footer`: vertical per-window breakdown

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use toly_core::AccountId;
use toly_providers::ProviderError;
use toly_providers::isolation::write_bytes_atomic;

use crate::UsageError;

/// Subdirectory under the profile's `state_root` where `OpenCode` reads `cli.json`.
const CONFIG_DIR: &str = ".config/opencode";
/// `OpenCode` CLI/TUI configuration filename.
const CLI_CONFIG_FILE: &str = "cli.json";
/// Plugin directory written by `toly` next to `cli.json` (`OpenCode` ignores single-file local plugins).
const PLUGIN_DIR: &str = ".toly-statusline";
/// Package manifest inside [`PLUGIN_DIR`] pointing `./tui` to [`PLUGIN_ENTRY`].
const PLUGIN_MANIFEST: &str = "package.json";
/// TUI plugin entrypoint inside [`PLUGIN_DIR`].
const PLUGIN_ENTRY: &str = "tui.tsx";
/// Relative directory specifier added to `"plugins"` in `cli.json`.
const PLUGIN_SPEC: &str = "./.toly-statusline";
/// Legacy single-file plugin name cleaned up on install/restore.
const LEGACY_PLUGIN_FILE: &str = ".toly-statusline.tsx";
/// Legacy single-file specifier cleaned up from `cli.json`.
const LEGACY_PLUGIN_SPEC: &str = "./.toly-statusline.tsx";
/// Package manifest contents exposing the TUI entrypoint to every resolution
/// strategy `OpenCode` may use (package root, `main`, or the `./tui` export).
const PLUGIN_MANIFEST_JSON: &str = r#"{"name":"toly-statusline","type":"module","main":"./tui.tsx","exports":{".":"./tui.tsx","./tui":"./tui.tsx"}}"#;
/// Backup metadata file inside `profile_dir` tracking what `toly` added.
const BACKUP_FILE: &str = ".toly-opencode-statusline-backup.json";
/// Polling interval (ms) for checking `config.toml` and `state.json` mtime changes.
const POLL_INTERVAL_MS: u64 = 2000;
/// JSON key in `cli.json` holding TUI plugin specifiers.
const PLUGINS_KEY: &str = "plugins";
/// Minimum prompt footer width (columns) before switching to compact segments.
const COMPACT_WIDTH_THRESHOLD: u16 = 48;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct BackupState {
    existed: bool,
    created_plugins_key: bool,
}

struct CliJson {
    root: Map<String, Value>,
    existed: bool,
}

/// Manages `toly`'s hybrid TUI status line plugin inside one `OpenCode` profile.
#[derive(Debug, Clone)]
pub struct OpencodeStatusLine {
    profile_dir: PathBuf,
    state_root: PathBuf,
}

impl OpencodeStatusLine {
    /// Creates a manager for an `OpenCode` account's `profile_dir` and `state_root`.
    #[must_use]
    pub fn new(profile_dir: &Path, state_root: &Path) -> Self {
        Self {
            profile_dir: profile_dir.to_path_buf(),
            state_root: state_root.to_path_buf(),
        }
    }

    fn config_dir(&self) -> PathBuf {
        self.state_root.join(CONFIG_DIR)
    }

    fn cli_config_path(&self) -> PathBuf {
        self.config_dir().join(CLI_CONFIG_FILE)
    }

    fn plugin_dir(&self) -> PathBuf {
        self.config_dir().join(PLUGIN_DIR)
    }

    fn plugin_manifest_path(&self) -> PathBuf {
        self.plugin_dir().join(PLUGIN_MANIFEST)
    }

    fn plugin_path(&self) -> PathBuf {
        self.plugin_dir().join(PLUGIN_ENTRY)
    }

    fn legacy_plugin_path(&self) -> PathBuf {
        self.config_dir().join(LEGACY_PLUGIN_FILE)
    }

    fn backup_path(&self) -> PathBuf {
        self.profile_dir.join(BACKUP_FILE)
    }

    /// Installs `.toly-statusline/` (`package.json` + `tui.tsx`) and registers it in `cli.json`.
    ///
    /// Returns `Ok(false)` without modifying files if `cli.json` or any plugin target
    /// is a symlink, or if `cli.json` cannot be parsed as a JSON object with a `"plugins"` array.
    ///
    /// # Errors
    ///
    /// Returns [`UsageError`] on I/O or serialization failure.
    pub fn install(
        &self,
        toly: &Path,
        account: &AccountId,
        config_file: &Path,
        state_file: &Path,
    ) -> Result<bool, UsageError> {
        let cli_path = self.cli_config_path();
        let plugin_dir = self.plugin_dir();
        let manifest_path = self.plugin_manifest_path();
        let plugin_path = self.plugin_path();
        if is_symlink(&cli_path)?
            || is_symlink(&plugin_dir)?
            || is_symlink(&manifest_path)?
            || is_symlink(&plugin_path)?
        {
            return Ok(false);
        }

        let Some(CliJson { mut root, existed }) = read_cli_json(&cli_path)? else {
            return Ok(false);
        };
        let created_plugins_key = !root.contains_key(PLUGINS_KEY);
        let plugins_val = root
            .entry(PLUGINS_KEY.to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(plugins) = plugins_val.as_array_mut() else {
            return Ok(false);
        };

        let legacy_path = self.legacy_plugin_path();
        if !is_symlink(&legacy_path)? {
            remove_if_present(&legacy_path)?;
        }

        let plugin_source = render_plugin_source(toly, account, config_file, state_file)?;
        write_bytes_atomic(&manifest_path, PLUGIN_MANIFEST_JSON.as_bytes())?;
        write_bytes_atomic(&plugin_path, plugin_source.as_bytes())?;

        let before = plugins.len();
        plugins.retain(|entry| entry.as_str() != Some(LEGACY_PLUGIN_SPEC));
        let removed_legacy = plugins.len() != before;
        let already_registered = plugins
            .iter()
            .any(|entry| entry.as_str() == Some(PLUGIN_SPEC));
        if !already_registered || removed_legacy {
            let backup_path = self.backup_path();
            if !backup_path.exists() {
                let backup = serde_json::to_vec_pretty(&BackupState {
                    existed,
                    created_plugins_key,
                })
                .map_err(|err| io_err(&backup_path, err.into()))?;
                write_bytes_atomic(&backup_path, &backup)?;
            }
            if !already_registered {
                plugins.push(Value::String(PLUGIN_SPEC.to_owned()));
            }
            let body =
                serde_json::to_vec_pretty(&root).map_err(|err| io_err(&cli_path, err.into()))?;
            write_bytes_atomic(&cli_path, &body)?;
        }

        Ok(true)
    }

    /// Removes `.toly-statusline/` and unregisters it from `cli.json`.
    ///
    /// # Errors
    ///
    /// Returns [`UsageError`] on I/O failure.
    pub fn restore(&self) -> Result<(), UsageError> {
        let plugin_dir = self.plugin_dir();
        if !is_symlink(&plugin_dir)? {
            remove_dir_if_present(&plugin_dir)?;
        }
        let legacy_path = self.legacy_plugin_path();
        if !is_symlink(&legacy_path)? {
            remove_if_present(&legacy_path)?;
        }

        let backup_path = self.backup_path();
        let backup = fs::read_to_string(&backup_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<BackupState>(&raw).ok());

        let cli_path = self.cli_config_path();
        if !is_symlink(&cli_path)?
            && let Some(CliJson {
                mut root,
                existed: true,
            }) = read_cli_json(&cli_path)?
            && let Some(Value::Array(plugins)) = root.get_mut(PLUGINS_KEY)
        {
            let before = plugins.len();
            plugins.retain(|entry| {
                entry.as_str() != Some(PLUGIN_SPEC) && entry.as_str() != Some(LEGACY_PLUGIN_SPEC)
            });
            let changed = plugins.len() != before;
            if changed {
                let empty_plugins = plugins.is_empty();
                if empty_plugins && backup.is_some_and(|b| b.created_plugins_key) {
                    root.remove(PLUGINS_KEY);
                }
                if root.is_empty() && backup.is_some_and(|b| !b.existed) {
                    remove_if_present(&cli_path)?;
                } else {
                    let body = serde_json::to_vec_pretty(&root)
                        .map_err(|err| io_err(&cli_path, err.into()))?;
                    write_bytes_atomic(&cli_path, &body)?;
                }
            }
        }

        remove_if_present(&backup_path)?;
        Ok(())
    }
}

fn is_symlink(path: &Path) -> Result<bool, UsageError> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(meta.file_type().is_symlink()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(io_err(path, err).into()),
    }
}

fn read_cli_json(path: &Path) -> Result<Option<CliJson>, UsageError> {
    match fs::read_to_string(path) {
        Ok(raw) => {
            let Ok(Value::Object(root)) = serde_json::from_str(&raw) else {
                return Ok(None);
            };
            Ok(Some(CliJson {
                root,
                existed: true,
            }))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Some(CliJson {
            root: Map::new(),
            existed: false,
        })),
        Err(err) => Err(io_err(path, err).into()),
    }
}

fn remove_if_present(path: &Path) -> Result<(), UsageError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(io_err(path, err).into()),
    }
}

fn remove_dir_if_present(path: &Path) -> Result<(), UsageError> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(io_err(path, err).into()),
    }
}

fn io_err(path: &Path, source: std::io::Error) -> ProviderError {
    ProviderError::Io {
        path: path.to_path_buf(),
        source,
    }
}

const PLUGIN_TEMPLATE: &str = r##"import { Plugin } from "@opencode/plugin/tui";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { statSync } from "node:fs";

const TOLY_BIN = __TOLY_BIN__;
const ACCOUNT_ID = __ACCOUNT_ID__;
const CONFIG_PATH = __CONFIG_PATH__;
const STATE_PATH = __STATE_PATH__;
const POLL_MS = __POLL_MS__;
const COMPACT_WIDTH = __COMPACT_WIDTH__;

type Segment = { text: string; color: string | null };
type Payload = {
  segments: Segment[];
  compact_segments: Segment[];
  sidebar_lines: Segment[][];
};

const EMPTY: Payload = { segments: [], compact_segments: [], sidebar_lines: [] };

function mtimeOf(path: string): number {
  try {
    return statSync(path).mtimeMs;
  } catch {
    return 0;
  }
}

function resolveColor(ctx: any, token: string | null | undefined): string | undefined {
  if (!token) return undefined;
  if (token.startsWith("#")) return token;
  switch (token) {
    case "accent":
    case "cyan":
      return ctx.theme?.text?.accent ?? "#60a5fa";
    case "healthy":
    case "green":
      return ctx.theme?.status?.success ?? "#4ade80";
    case "low":
    case "yellow":
      return ctx.theme?.status?.warning ?? "#facc15";
    case "critical":
    case "red":
      return ctx.theme?.status?.error ?? "#f87171";
    case "muted":
      return ctx.theme?.text?.muted ?? "#9ca3af";
    default:
      return undefined;
  }
}

function SegmentRow(props: { ctx: any; items: Segment[] }) {
  return (
    <box flexDirection="row" gap={1} flexShrink={1}>
      <For each={props.items}>
        {(seg) => (
          <text fg={resolveColor(props.ctx, seg.color)}>{seg.text}</text>
        )}
      </For>
    </box>
  );
}

export default Plugin.define({
  id: "toly.statusline",
  setup(ctx) {
    const STARTED_AT = new Date().toISOString();
    const [payload, setPayload] = createSignal<Payload>(EMPTY);
    const [promptWidth, setPromptWidth] = createSignal(0);
    let lastStamp = "";

    async function refresh(force: boolean) {
      const stamp = `${mtimeOf(CONFIG_PATH)}:${mtimeOf(STATE_PATH)}`;
      if (!force && stamp === lastStamp) return;
      lastStamp = stamp;
      try {
        const proc = Bun.spawn(
          [
            TOLY_BIN,
            "__statusline-json",
            ACCOUNT_ID,
            "--config",
            CONFIG_PATH,
            "--state",
            STATE_PATH,
            "--started-at",
            STARTED_AT,
          ],
          { stdout: "pipe", stderr: "ignore" },
        );
        const text = await new Response(proc.stdout).text();
        if (text.trim()) {
          setPayload(JSON.parse(text) as Payload);
        }
      } catch {
        // Never disrupt OpenCode TUI if toly fails to respond.
      }
    }

    void refresh(true);
    const timer = setInterval(() => void refresh(false), POLL_MS);
    onCleanup(() => clearInterval(timer));

    ctx.ui.slot({
      append: "home.footer.status",
      render: () => (
        <Show when={payload().segments.length > 0}>
          <SegmentRow ctx={ctx} items={payload().segments} />
        </Show>
      ),
    });

    ctx.ui.slot({
      append: "prompt.footer.status",
      render: () => (
        <box
          flexDirection="row"
          gap={1}
          flexShrink={1}
          minWidth={0}
          onSizeChange={function (this: any) {
            const w = this.width ?? 0;
            queueMicrotask(() => setPromptWidth(w));
          }}
        >
          <Show when={payload().segments.length > 0}>
            <SegmentRow
              ctx={ctx}
              items={
                promptWidth() > 0 && promptWidth() < COMPACT_WIDTH
                  ? payload().compact_segments
                  : payload().segments
              }
            />
          </Show>
        </box>
      ),
    });

    ctx.ui.slot({
      append: "sidebar.footer",
      render: () => (
        <Show when={payload().sidebar_lines.length > 0}>
          <box flexDirection="column">
            <For each={payload().sidebar_lines}>
              {(line) => <SegmentRow ctx={ctx} items={line} />}
            </For>
          </box>
        </Show>
      ),
    });
  },
});
"##;

fn render_plugin_source(
    toly: &Path,
    account: &AccountId,
    config_file: &Path,
    state_file: &Path,
) -> Result<String, UsageError> {
    let dummy = Path::new("toly-statusline");
    let toly_lit = serde_json::to_string(&toly.to_string_lossy().as_ref())
        .map_err(|err| io_err(dummy, err.into()))?;
    let account_lit =
        serde_json::to_string(account.as_str()).map_err(|err| io_err(dummy, err.into()))?;
    let config_lit = serde_json::to_string(&config_file.to_string_lossy().as_ref())
        .map_err(|err| io_err(dummy, err.into()))?;
    let state_lit = serde_json::to_string(&state_file.to_string_lossy().as_ref())
        .map_err(|err| io_err(dummy, err.into()))?;

    Ok(PLUGIN_TEMPLATE
        .replace("__TOLY_BIN__", &toly_lit)
        .replace("__ACCOUNT_ID__", &account_lit)
        .replace("__CONFIG_PATH__", &config_lit)
        .replace("__STATE_PATH__", &state_lit)
        .replace("__POLL_MS__", &POLL_INTERVAL_MS.to_string())
        .replace("__COMPACT_WIDTH__", &COMPACT_WIDTH_THRESHOLD.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn manager(dir: &TempDir) -> OpencodeStatusLine {
        let profile = dir.path().join("profile");
        let state_root = profile.join("home");
        fs::create_dir_all(&state_root).expect("state root");
        OpencodeStatusLine::new(&profile, &state_root)
    }

    #[test]
    fn install_and_restore_clean_up_fresh_profile() {
        let dir = TempDir::new().expect("temp dir");
        let mgr = manager(&dir);
        let account: AccountId = "opencode-work".parse().expect("id");

        let installed = mgr
            .install(
                Path::new("/usr/bin/toly"),
                &account,
                Path::new("/cfg/config.toml"),
                Path::new("/state/state.json"),
            )
            .expect("install");
        assert!(installed);
        assert!(mgr.plugin_dir().is_dir());
        assert!(mgr.plugin_manifest_path().is_file());
        assert!(mgr.plugin_path().is_file());
        // `OpenCode` imports the registered spec itself, so the package root must resolve.
        let manifest: Value = serde_json::from_str(PLUGIN_MANIFEST_JSON).expect("manifest");
        assert_eq!(manifest["exports"]["."], "./tui.tsx");
        assert_eq!(manifest["exports"]["./tui"], "./tui.tsx");
        let cli_json: Value =
            serde_json::from_str(&fs::read_to_string(mgr.cli_config_path()).expect("cli.json"))
                .expect("json");
        assert_eq!(cli_json["plugins"], serde_json::json!([PLUGIN_SPEC]));
        let plugin_src = fs::read_to_string(mgr.plugin_path()).expect("tsx");
        assert!(plugin_src.contains("home.footer.status"));
        assert!(plugin_src.contains("prompt.footer.status"));
        assert!(plugin_src.contains("sidebar.footer"));

        // Re-install is idempotent.
        assert!(
            mgr.install(
                Path::new("/usr/bin/toly"),
                &account,
                Path::new("/cfg/config.toml"),
                Path::new("/state/state.json"),
            )
            .expect("reinstall")
        );
        let cli_json: Value =
            serde_json::from_str(&fs::read_to_string(mgr.cli_config_path()).expect("cli.json"))
                .expect("json");
        assert_eq!(cli_json["plugins"], serde_json::json!([PLUGIN_SPEC]));

        mgr.restore().expect("restore");
        assert!(!mgr.plugin_dir().exists());
        assert!(!mgr.plugin_path().exists());
        assert!(!mgr.cli_config_path().exists());
        assert!(!mgr.backup_path().exists());
    }

    #[test]
    fn install_and_restore_preserve_existing_user_plugins() {
        let dir = TempDir::new().expect("temp dir");
        let mgr = manager(&dir);
        fs::create_dir_all(mgr.config_dir()).expect("config dir");
        fs::write(
            mgr.cli_config_path(),
            r#"{"theme":"catppuccin","plugins":["@user/plugin"]}"#,
        )
        .expect("write cli.json");
        let account: AccountId = "opencode-work".parse().expect("id");

        assert!(
            mgr.install(
                Path::new("/usr/bin/toly"),
                &account,
                Path::new("/cfg/config.toml"),
                Path::new("/state/state.json"),
            )
            .expect("install")
        );
        let during: Value =
            serde_json::from_str(&fs::read_to_string(mgr.cli_config_path()).expect("cli.json"))
                .expect("json");
        assert_eq!(
            during["plugins"],
            serde_json::json!(["@user/plugin", PLUGIN_SPEC])
        );

        mgr.restore().expect("restore");
        let after: Value =
            serde_json::from_str(&fs::read_to_string(mgr.cli_config_path()).expect("cli.json"))
                .expect("json");
        assert_eq!(after["theme"], "catppuccin");
        assert_eq!(after["plugins"], serde_json::json!(["@user/plugin"]));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_cli_json_is_left_untouched() {
        let dir = TempDir::new().expect("temp dir");
        let mgr = manager(&dir);
        fs::create_dir_all(mgr.config_dir()).expect("config dir");
        let target = dir.path().join("host-cli.json");
        fs::write(&target, "{}").expect("target");
        std::os::unix::fs::symlink(&target, mgr.cli_config_path()).expect("symlink");
        let account: AccountId = "opencode-work".parse().expect("id");

        assert!(
            !mgr.install(
                Path::new("/usr/bin/toly"),
                &account,
                Path::new("/cfg/config.toml"),
                Path::new("/state/state.json"),
            )
            .expect("install")
        );
        assert_eq!(fs::read_to_string(&target).expect("target"), "{}");
        assert!(!mgr.plugin_path().exists());
    }

    #[test]
    fn invalid_cli_json_is_left_untouched() {
        let dir = TempDir::new().expect("temp dir");
        let mgr = manager(&dir);
        fs::create_dir_all(mgr.config_dir()).expect("config dir");
        fs::write(mgr.cli_config_path(), "{not json").expect("write invalid");
        let account: AccountId = "opencode-work".parse().expect("id");

        assert!(
            !mgr.install(
                Path::new("/usr/bin/toly"),
                &account,
                Path::new("/cfg/config.toml"),
                Path::new("/state/state.json"),
            )
            .expect("install")
        );
        assert_eq!(
            fs::read_to_string(mgr.cli_config_path()).expect("read"),
            "{not json"
        );
        assert!(!mgr.plugin_path().exists());
    }
}

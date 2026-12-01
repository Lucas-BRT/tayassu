//! Status line configuration and live rate-limit parsing for Codex CLI.
//!
//! Codex CLI (`>= 0.171.0`) supports an experimental MCP status line provider
//! (`[features] tui_extensions_statusline = true` + `[tui] status_line_provider`).
//! `toly` installs its own MCP server entry in the profile's `config.toml` when
//! `statusline_bridge` is enabled and restores what it replaced when disabled.

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use toly_core::{MAX_REMAINING_PERCENT, ModelBucket, QuotaWindow, RemainingPercent};
use toly_providers::ProviderError;
use toly_providers::isolation::write_bytes_atomic;

/// Codex configuration file inside a `CODEX_HOME` profile.
const CONFIG_FILE: &str = "config.toml";
/// File in the profile directory holding the settings `toly` replaced.
const SAVED_FILE: &str = ".toly-statusline.json";
/// MCP server name registered by `toly` in Codex `config.toml`.
pub const MCP_SERVER_NAME: &str = "toly_statusline";
/// MCP tool name exposed by `toly` for Codex's status line picker/provider.
pub const TOOL_NAME: &str = "statusline";
/// Codex feature flag enabling MCP status line providers.
const FEATURE_KEY: &str = "tui_extensions_statusline";
/// Codex `[tui]` key selecting the active status line provider.
const PROVIDER_KEY: &str = "status_line_provider";
/// Codex built-in status line value that `toly` may replace.
const BUILTIN_PROVIDER: &str = "builtin";
/// Default Codex rate-limit bucket key.
const CODEX_DEFAULT_LIMIT_ID: &str = "codex";

/// Parses the `params._meta["com.openai/codex-statusline-state"]` snapshot into quota windows.
#[must_use]
pub fn parse_codex_statusline(state: &Value) -> Vec<QuotaWindow> {
    let Some(limits) = state["account"]["rate_limits"].as_array() else {
        return Vec::new();
    };
    let mut windows = Vec::new();
    for snapshot in limits {
        let Some(limit_id) = snapshot["limit_id"].as_str() else {
            continue;
        };
        let bucket = if limit_id == CODEX_DEFAULT_LIMIT_ID {
            ModelBucket::default_bucket()
        } else if let Ok(parsed) = limit_id.parse() {
            parsed
        } else {
            continue;
        };
        for (fallback_name, key) in [
            ("primary", "primary_limit"),
            ("secondary", "secondary_limit"),
        ] {
            let meter = &snapshot[key];
            if meter.is_null() {
                continue;
            }
            let Some(used) = meter["used_percent"].as_f64() else {
                continue;
            };
            let Some(remaining) = remaining_percent(used) else {
                continue;
            };
            let window_name = meter["window_minutes"]
                .as_u64()
                .map_or_else(|| fallback_name.to_owned(), |minutes| format!("{minutes}m"));
            let resets_at = meter["resets_at"]
                .as_i64()
                .and_then(|seconds| DateTime::from_timestamp(seconds, 0));
            windows.push(QuotaWindow {
                window_name,
                bucket: bucket.clone(),
                remaining: Some(remaining),
                resets_at,
            });
        }
    }
    windows
}

fn remaining_percent(used_percent: f64) -> Option<RemainingPercent> {
    if !used_percent.is_finite() {
        return None;
    }
    let left = (f64::from(MAX_REMAINING_PERCENT) - used_percent).clamp(0.0, 100.0);
    RemainingPercent::rounded_up(left)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SavedState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_feature: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_provider: Option<toml::Value>,
}

/// Manages `toly`'s MCP status line registration inside one Codex profile.
#[derive(Debug, Clone)]
pub struct CodexStatusLine {
    config: PathBuf,
    saved: PathBuf,
}

impl CodexStatusLine {
    /// Creates a manager for a Codex profile directory (`CODEX_HOME`).
    #[must_use]
    pub fn new(profile_dir: &Path) -> Self {
        Self {
            config: profile_dir.join(CONFIG_FILE),
            saved: profile_dir.join(SAVED_FILE),
        }
    }

    /// Registers `toly`'s MCP status line in `config.toml`, keeping any prior choice saved.
    ///
    /// Returns `false` when `config.toml` is a symlink, unparseable TOML, or already points
    /// at a different custom `status_line_provider`.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::Io`] if reading or writing fails.
    pub fn install(&self, command: &str, args: &[&str]) -> Result<bool, ProviderError> {
        let Some(mut root) = self.read_config()? else {
            return Ok(false);
        };
        if has_foreign_provider(&root) {
            return Ok(false);
        }
        if !self.saved.exists() {
            let saved = SavedState {
                previous_feature: root
                    .get("features")
                    .and_then(toml::Value::as_table)
                    .and_then(|table| table.get(FEATURE_KEY))
                    .cloned(),
                previous_provider: root
                    .get("tui")
                    .and_then(toml::Value::as_table)
                    .and_then(|table| table.get(PROVIDER_KEY))
                    .cloned(),
            };
            let bytes = serde_json::to_vec_pretty(&saved).map_err(|source| ProviderError::Io {
                path: self.saved.clone(),
                source: std::io::Error::other(source),
            })?;
            write_bytes_atomic(&self.saved, &bytes)?;
        }

        let before = toml::to_string_pretty(&root).ok();
        ensure_table(&mut root, "features")
            .insert(FEATURE_KEY.to_owned(), toml::Value::Boolean(true));

        let mut server = toml::map::Map::new();
        server.insert(
            "command".to_owned(),
            toml::Value::String(command.to_owned()),
        );
        server.insert(
            "args".to_owned(),
            toml::Value::Array(
                args.iter()
                    .map(|arg| toml::Value::String((*arg).to_owned()))
                    .collect(),
            ),
        );
        ensure_table(&mut root, "mcp_servers")
            .insert(MCP_SERVER_NAME.to_owned(), toml::Value::Table(server));

        let mut provider = toml::map::Map::new();
        provider.insert(
            "server".to_owned(),
            toml::Value::String(MCP_SERVER_NAME.to_owned()),
        );
        provider.insert("tool".to_owned(), toml::Value::String(TOOL_NAME.to_owned()));
        ensure_table(&mut root, "tui")
            .insert(PROVIDER_KEY.to_owned(), toml::Value::Table(provider));

        let after = toml::to_string_pretty(&root).map_err(|source| ProviderError::Io {
            path: self.config.clone(),
            source: std::io::Error::other(source),
        })?;
        if before.as_deref() != Some(after.as_str()) {
            write_bytes_atomic(&self.config, after.as_bytes())?;
        }
        Ok(true)
    }

    /// Restores the `config.toml` entries that [`Self::install`] replaced.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::Io`] if reading, writing, or removing the saved state fails.
    pub fn restore(&self) -> Result<(), ProviderError> {
        if !self.saved.exists() {
            return Ok(());
        }
        let Some(mut root) = self.read_config()? else {
            return Ok(());
        };
        let saved = self.read_saved();
        if let Some(servers) = root
            .get_mut("mcp_servers")
            .and_then(toml::Value::as_table_mut)
        {
            servers.remove(MCP_SERVER_NAME);
            if servers.is_empty() {
                root.remove("mcp_servers");
            }
        }
        if is_our_provider(&root)
            && let Some(tui) = root.get_mut("tui").and_then(toml::Value::as_table_mut)
        {
            match saved.previous_provider {
                Some(prev) => {
                    tui.insert(PROVIDER_KEY.to_owned(), prev);
                }
                None => {
                    tui.remove(PROVIDER_KEY);
                }
            }
            if tui.is_empty() {
                root.remove("tui");
            }
        }
        if let Some(features) = root.get_mut("features").and_then(toml::Value::as_table_mut) {
            match saved.previous_feature {
                Some(prev) => {
                    features.insert(FEATURE_KEY.to_owned(), prev);
                }
                None => {
                    features.remove(FEATURE_KEY);
                }
            }
            if features.is_empty() {
                root.remove("features");
            }
        }
        let serialized = toml::to_string_pretty(&root).map_err(|source| ProviderError::Io {
            path: self.config.clone(),
            source: std::io::Error::other(source),
        })?;
        write_bytes_atomic(&self.config, serialized.as_bytes())?;
        fs::remove_file(&self.saved).map_err(|source| ProviderError::Io {
            path: self.saved.clone(),
            source,
        })
    }

    fn read_saved(&self) -> SavedState {
        fs::read(&self.saved)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn read_config(&self) -> Result<Option<toml::Table>, ProviderError> {
        let io_err = |source| ProviderError::Io {
            path: self.config.clone(),
            source,
        };
        match self.config.symlink_metadata() {
            Ok(meta) if !meta.is_file() => return Ok(None),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(Some(toml::Table::new()));
            }
            Err(error) => return Err(io_err(error)),
        }
        let text = fs::read_to_string(&self.config).map_err(io_err)?;
        Ok(toml::from_str(&text).ok())
    }
}

fn ensure_table<'a>(root: &'a mut toml::Table, key: &str) -> &'a mut toml::Table {
    let is_table = root.get(key).is_some_and(toml::Value::is_table);
    if !is_table {
        root.insert(key.to_owned(), toml::Value::Table(toml::Table::new()));
    }
    root.get_mut(key)
        .and_then(toml::Value::as_table_mut)
        .expect("inserted table")
}

fn is_our_provider(root: &toml::Table) -> bool {
    root.get("tui")
        .and_then(toml::Value::as_table)
        .and_then(|tui| tui.get(PROVIDER_KEY))
        .and_then(toml::Value::as_table)
        .and_then(|provider| provider.get("server"))
        .and_then(toml::Value::as_str)
        == Some(MCP_SERVER_NAME)
}

fn has_foreign_provider(root: &toml::Table) -> bool {
    let Some(provider) = root
        .get("tui")
        .and_then(toml::Value::as_table)
        .and_then(|tui| tui.get(PROVIDER_KEY))
    else {
        return false;
    };
    if provider.as_str() == Some(BUILTIN_PROVIDER) {
        return false;
    }
    !is_our_provider(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn parses_codex_statusline_rate_limits_and_clamps_overuse() {
        let state = json!({
            "account": {
                "rate_limits": [
                    {
                        "limit_id": "codex",
                        "limit_name": null,
                        "primary_limit": {
                            "used_percent": 15.2,
                            "window_minutes": 300,
                            "resets_at": 1_800_000_000
                        },
                        "secondary_limit": {
                            "used_percent": 103.5,
                            "window_minutes": 10080,
                            "resets_at": null
                        }
                    },
                    {
                        "limit_id": "spark",
                        "limit_name": "Spark",
                        "primary_limit": {
                            "used_percent": 20.0,
                            "window_minutes": null,
                            "resets_at": null
                        },
                        "secondary_limit": null
                    }
                ]
            }
        });

        let windows = parse_codex_statusline(&state);
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].bucket, ModelBucket::default_bucket());
        assert_eq!(windows[0].window_name, "300m");
        assert_eq!(
            windows[0].remaining,
            Some(RemainingPercent::try_from(85).expect("pct"))
        );
        assert!(windows[0].resets_at.is_some());

        assert_eq!(windows[1].window_name, "10080m");
        assert_eq!(
            windows[1].remaining,
            Some(RemainingPercent::try_from(0).expect("pct"))
        );

        assert_eq!(windows[2].bucket.as_str(), "spark");
        assert_eq!(windows[2].window_name, "primary");
        assert_eq!(
            windows[2].remaining,
            Some(RemainingPercent::try_from(80).expect("pct"))
        );
    }

    #[test]
    fn install_is_idempotent_and_restore_reverts_config() {
        let dir = TempDir::new().expect("temp dir");
        let config_path = dir.path().join(CONFIG_FILE);
        fs::write(
            &config_path,
            "model = \"gpt-6.2-sol\"\n\n[tui]\nstatus_line_use_colors = true\n",
        )
        .expect("seed config");

        let manager = CodexStatusLine::new(dir.path());
        assert!(
            manager
                .install("/usr/bin/toly", &["__statusline-codex", "codex-host"])
                .expect("install")
        );
        let first = fs::read_to_string(&config_path).expect("read config");
        assert!(
            first.contains("tui_extensions_statusline = true"),
            "{first}"
        );
        assert!(first.contains("[mcp_servers.toly_statusline]"), "{first}");
        assert!(first.contains("status_line_provider"), "{first}");
        assert!(first.contains("status_line_use_colors = true"), "{first}");

        // Second install with a moved binary updates the command cleanly.
        assert!(
            manager
                .install("/opt/toly", &["__statusline-codex", "codex-host"])
                .expect("reinstall")
        );
        let second = fs::read_to_string(&config_path).expect("read config");
        assert!(second.contains("/opt/toly"), "{second}");

        manager.restore().expect("restore");
        let restored = fs::read_to_string(&config_path).expect("restored");
        assert!(!restored.contains("toly_statusline"), "{restored}");
        assert!(!restored.contains("status_line_provider"), "{restored}");
        assert!(
            !restored.contains("tui_extensions_statusline"),
            "{restored}"
        );
        assert!(
            restored.contains("status_line_use_colors = true"),
            "{restored}"
        );
        assert!(!dir.path().join(SAVED_FILE).exists());
    }

    #[test]
    fn foreign_status_line_provider_and_symlinks_are_left_alone() {
        let dir = TempDir::new().expect("temp dir");
        let config_path = dir.path().join(CONFIG_FILE);
        let original = "[tui]\nstatus_line_provider = { server = \"other\", tool = \"line\" }\n";
        fs::write(&config_path, original).expect("write");

        let manager = CodexStatusLine::new(dir.path());
        assert!(
            !manager
                .install("/usr/bin/toly", &["__statusline-codex", "codex-host"])
                .expect("install")
        );
        assert_eq!(fs::read_to_string(&config_path).expect("read"), original);

        #[cfg(unix)]
        {
            let linked_dir = TempDir::new().expect("linked dir");
            let target = linked_dir.path().join("real.toml");
            fs::write(&target, "").expect("target");
            std::os::unix::fs::symlink(&target, linked_dir.path().join(CONFIG_FILE))
                .expect("symlink");
            let linked = CodexStatusLine::new(linked_dir.path());
            assert!(
                !linked
                    .install("/usr/bin/toly", &["__statusline-codex", "codex-host"])
                    .expect("install symlink")
            );
        }
    }
}

use crate::app::{App, Execute};
use anyhow::{Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use std::io::Write;
use toly_core::ProviderKind;
use toly_store::AppConfig;

/// A user-editable `config.toml` setting.
trait ConfigSetting {
    /// Key name as shown to the user.
    fn key(&self) -> &'static str;
    /// Current value rendered as text.
    fn get(&self, config: &AppConfig) -> String;
    /// Parses `raw` and stores it.
    fn set(&self, config: &mut AppConfig, raw: &str) -> Result<()>;
}

/// Settings editable through `toly config`.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum Setting {
    /// Default account selection policy.
    DefaultPolicy,
    /// Autocompact and telemetry policy (`native`/`observe`/`adaptive`).
    Autocompact,
    /// Background release check and terminal update notice (`on`/`off`).
    UpdateCheck,
    /// Show account and quota in launched sessions (`on`/`off`).
    StatuslineBridge,
    /// Status line quota direction (`remaining`/`used`).
    StatuslineDirection,
    /// Status line quota style (`percent`/`ascii`/`blocks`/`compact`).
    StatuslineStyle,
    /// Status line color mode (`mascot`/`theme`/`fixed`/`none`).
    StatuslineColor,
    /// Include reset time in the status line (`on`/`off`).
    StatuslineReset,
    /// Append live cache hit and context telemetry to the status line (`on`/`off`).
    StatuslineTelemetry,
    /// Detail level of status line telemetry (`compact`/`standard`/`full`).
    StatuslineTelemetryDetail,
    /// Style override for status line telemetry (`inherit`/`percent`/`ascii`/`blocks`/`compact`).
    StatuslineTelemetryStyle,
    /// Enable status line for `agy` (`on`/`off`).
    StatuslineAgy,
    /// Enable status line for `claude` (`on`/`off`).
    StatuslineClaude,
    /// Enable status line for `codex` (`on`/`off`).
    StatuslineCodex,
    /// Enable status line for `opencode` (`on`/`off`).
    StatuslineOpencode,
}

impl Setting {
    const ALL: [Self; 15] = [
        Self::DefaultPolicy,
        Self::Autocompact,
        Self::UpdateCheck,
        Self::StatuslineBridge,
        Self::StatuslineDirection,
        Self::StatuslineStyle,
        Self::StatuslineColor,
        Self::StatuslineReset,
        Self::StatuslineTelemetry,
        Self::StatuslineTelemetryDetail,
        Self::StatuslineTelemetryStyle,
        Self::StatuslineAgy,
        Self::StatuslineClaude,
        Self::StatuslineCodex,
        Self::StatuslineOpencode,
    ];
}

const fn on_or_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

fn parse_switch(raw: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Ok(true),
        "off" | "false" | "no" | "0" => Ok(false),
        _ => bail!("invalid boolean '{raw}'; expected on/off"),
    }
}

impl ConfigSetting for Setting {
    fn key(&self) -> &'static str {
        match self {
            Self::DefaultPolicy => "default-policy",
            Self::Autocompact => "autocompact",
            Self::UpdateCheck => "update-check",
            Self::StatuslineBridge => "statusline-bridge",
            Self::StatuslineDirection => "statusline-direction",
            Self::StatuslineStyle => "statusline-style",
            Self::StatuslineColor => "statusline-color",
            Self::StatuslineReset => "statusline-reset",
            Self::StatuslineTelemetry => "statusline-telemetry",
            Self::StatuslineTelemetryDetail => "statusline-telemetry-detail",
            Self::StatuslineTelemetryStyle => "statusline-telemetry-style",
            Self::StatuslineAgy => "statusline-agy",
            Self::StatuslineClaude => "statusline-claude",
            Self::StatuslineCodex => "statusline-codex",
            Self::StatuslineOpencode => "statusline-opencode",
        }
    }

    fn get(&self, config: &AppConfig) -> String {
        let sl = config.effective_statusline();
        match self {
            Self::DefaultPolicy => config.default_policy.to_string(),
            Self::Autocompact => config.autocompact.mode.to_string(),
            Self::UpdateCheck => on_or_off(config.update_check).to_owned(),
            Self::StatuslineBridge => on_or_off(sl.enabled).to_owned(),
            Self::StatuslineDirection => sl.direction.to_string(),
            Self::StatuslineStyle => sl.style.to_string(),
            Self::StatuslineColor => sl.color.to_string(),
            Self::StatuslineReset => on_or_off(sl.show_reset).to_owned(),
            Self::StatuslineTelemetry => on_or_off(sl.show_telemetry).to_owned(),
            Self::StatuslineTelemetryDetail => sl.telemetry_detail.to_string(),
            Self::StatuslineTelemetryStyle => sl.telemetry_style.to_string(),
            Self::StatuslineAgy => on_or_off(sl.providers.agy).to_owned(),
            Self::StatuslineClaude => on_or_off(sl.providers.claude).to_owned(),
            Self::StatuslineCodex => on_or_off(sl.providers.codex).to_owned(),
            Self::StatuslineOpencode => on_or_off(sl.providers.opencode).to_owned(),
        }
    }

    fn set(&self, config: &mut AppConfig, raw: &str) -> Result<()> {
        match self {
            Self::DefaultPolicy => config.default_policy = raw.parse()?,
            Self::Autocompact => {
                config.autocompact.mode = raw.parse().map_err(|err: String| anyhow!(err))?;
            }
            Self::UpdateCheck => config.update_check = parse_switch(raw)?,
            Self::StatuslineBridge => config.set_statusline_enabled(parse_switch(raw)?),
            Self::StatuslineDirection => {
                config.statusline.direction = raw.parse().map_err(|err: String| anyhow!(err))?;
            }
            Self::StatuslineStyle => {
                config.statusline.style = raw.parse().map_err(|err: String| anyhow!(err))?;
            }
            Self::StatuslineColor => {
                config.statusline.color = raw.parse().map_err(|err: String| anyhow!(err))?;
            }
            Self::StatuslineReset => config.statusline.show_reset = parse_switch(raw)?,
            Self::StatuslineTelemetry => config.statusline.show_telemetry = parse_switch(raw)?,
            Self::StatuslineTelemetryDetail => {
                config.statusline.telemetry_detail =
                    raw.parse().map_err(|err: String| anyhow!(err))?;
            }
            Self::StatuslineTelemetryStyle => {
                config.statusline.telemetry_style =
                    raw.parse().map_err(|err: String| anyhow!(err))?;
            }
            Self::StatuslineAgy => config
                .statusline
                .providers
                .set(ProviderKind::Agy, parse_switch(raw)?),
            Self::StatuslineClaude => config
                .statusline
                .providers
                .set(ProviderKind::Claude, parse_switch(raw)?),
            Self::StatuslineCodex => config
                .statusline
                .providers
                .set(ProviderKind::Codex, parse_switch(raw)?),
            Self::StatuslineOpencode => config
                .statusline
                .providers
                .set(ProviderKind::Opencode, parse_switch(raw)?),
        }
        Ok(())
    }
}

/// Read or write global settings without editing `config.toml` by hand.
#[derive(Debug, Args)]
pub struct Config {
    #[command(subcommand)]
    action: ConfigAction,
}

#[derive(Debug, Subcommand)]
enum ConfigAction {
    /// List all settings.
    Ls,
    /// Print one setting.
    Get {
        /// Setting name.
        key: Setting,
    },
    /// Change one setting.
    Set {
        /// Setting name.
        key: Setting,
        /// New value.
        value: String,
    },
}

impl Execute for Config {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        match self.action {
            ConfigAction::Ls => {
                for setting in Setting::ALL {
                    writeln!(out, "{} = {}", setting.key(), setting.get(&app.config))?;
                }
            }
            ConfigAction::Get { key } => writeln!(out, "{}", key.get(&app.config))?,
            ConfigAction::Set { key, value } => {
                app.with_current_config(|locked| {
                    key.set(&mut locked.config, &value)?;
                    locked.save_config()
                })?;
                writeln!(out, "{} = {}", key.key(), key.get(&app.config))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_switch_round_trips_through_its_config_key() -> Result<()> {
        let mut config = AppConfig::default();
        Setting::StatuslineTelemetry.set(&mut config, "on")?;
        assert_eq!(Setting::StatuslineTelemetry.get(&config), "on");
        Setting::StatuslineTelemetry.set(&mut config, "off")?;
        assert_eq!(Setting::StatuslineTelemetry.get(&config), "off");
        Ok(())
    }
}

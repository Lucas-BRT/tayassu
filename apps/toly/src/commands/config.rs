use crate::app::{App, Execute};
use anyhow::{Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use std::io::Write;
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
    /// Background release check and terminal update notice (`on`/`off`).
    UpdateCheck,
    /// Record the quota Claude Code reports to its status line (`on`/`off`).
    StatuslineBridge,
}

impl Setting {
    const ALL: [Self; 3] = [
        Self::DefaultPolicy,
        Self::UpdateCheck,
        Self::StatuslineBridge,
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
            Self::UpdateCheck => "update-check",
            Self::StatuslineBridge => "statusline-bridge",
        }
    }

    fn get(&self, config: &AppConfig) -> String {
        match self {
            Self::DefaultPolicy => config.default_policy.to_string(),
            Self::UpdateCheck => on_or_off(config.update_check).to_owned(),
            Self::StatuslineBridge => on_or_off(config.statusline_bridge).to_owned(),
        }
    }

    fn set(&self, config: &mut AppConfig, raw: &str) -> Result<()> {
        match self {
            Self::DefaultPolicy => config.default_policy = raw.parse()?,
            Self::UpdateCheck => config.update_check = parse_switch(raw)?,
            Self::StatuslineBridge => config.statusline_bridge = parse_switch(raw)?,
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

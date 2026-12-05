use crate::app::{App, Execute};
use anyhow::{Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use std::io::Write;
use toly_core::ProviderKind;
use toly_store::{AppConfig, TelemetryMetric};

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
    /// Release channel tracked by `toly update` (`stable`/`preview`).
    UpdateChannel,
    /// Opt-in sharing of anonymized numeric quota samples to Carcara (`on`/`off`).
    TelemetryShare,
    /// Show account and quota in launched sessions (`on`/`off`).
    StatuslineEnabled,
    /// Status line quota direction (`remaining`/`used`).
    StatuslineDirection,
    /// Status line quota format (`percent`/`ascii`/`blocks`/`compact`).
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
    /// Advanced opt-in: show cache state and compaction suppression diagnostics (`on`/`off`).
    StatuslineCompactDiagnostics,
    /// Advanced opt-in: show qualified estimated compaction savings (`on`/`off`).
    StatuslineCompactSavings,
    /// Advanced opt-in: show estimated compaction break-even turns (`on`/`off`).
    StatuslineCompactBreakEven,
    /// Enable status line for `agy` (`on`/`off`).
    StatuslineAgy,
    /// Enable status line for `claude` (`on`/`off`).
    StatuslineClaude,
    /// Enable status line for `codex` (`on`/`off`).
    StatuslineCodex,
    /// Enable status line for `opencode` (`on`/`off`).
    StatuslineOpencode,
    /// Toggle cache hit metric (`inherit`/`on`/`off`).
    #[value(alias = "statusline-metric-cache")]
    StatuslineMetricHit,
    /// Style for cache hit metric (`inherit`/`percent`/`ascii`/`blocks`/`compact`).
    #[value(alias = "statusline-metric-cache-style")]
    StatuslineMetricHitStyle,
    /// Toggle context occupancy metric (`inherit`/`on`/`off`).
    #[value(alias = "statusline-metric-context")]
    StatuslineMetricCtx,
    /// Style for context occupancy metric (`inherit`/`percent`/`ascii`/`blocks`/`compact`).
    #[value(alias = "statusline-metric-context-style")]
    StatuslineMetricCtxStyle,
    /// Advanced opt-in: toggle token breakdown metric (`inherit`/`on`/`off`).
    StatuslineMetricTokens,
    /// Style for token breakdown metric (`inherit`/`percent`/`ascii`/`blocks`/`compact`).
    StatuslineMetricTokensStyle,
    /// Toggle session cost metric (`inherit`/`on`/`off`).
    StatuslineMetricCost,
    /// Style for session cost metric (`inherit`/`percent`/`ascii`/`blocks`/`compact`).
    StatuslineMetricCostStyle,
    /// Advanced opt-in: toggle TTFT latency diagnostic metric (`inherit`/`on`/`off`).
    StatuslineMetricTtft,
    /// Style for TTFT latency diagnostic metric (`inherit`/`percent`/`ascii`/`blocks`/`compact`).
    StatuslineMetricTtftStyle,
    /// Toggle turn and compaction counts metric (`inherit`/`on`/`off`).
    StatuslineMetricTurns,
    /// Style for turn and compaction counts metric (`inherit`/`percent`/`ascii`/`blocks`/`compact`).
    StatuslineMetricTurnsStyle,
    /// Toggle compaction advice metric (`inherit`/`on`/`off`).
    #[value(alias = "statusline-metric-compact-advice")]
    StatuslineMetricCompactWarning,
    /// Style for compaction advice metric (`inherit`/`percent`/`ascii`/`blocks`/`compact`).
    #[value(alias = "statusline-metric-compact-advice-style")]
    StatuslineMetricCompactWarningStyle,
}

impl Setting {
    const ALL: [Self; 34] = [
        Self::DefaultPolicy,
        Self::Autocompact,
        Self::UpdateCheck,
        Self::UpdateChannel,
        Self::TelemetryShare,
        Self::StatuslineEnabled,
        Self::StatuslineDirection,
        Self::StatuslineStyle,
        Self::StatuslineColor,
        Self::StatuslineReset,
        Self::StatuslineTelemetry,
        Self::StatuslineTelemetryDetail,
        Self::StatuslineTelemetryStyle,
        Self::StatuslineCompactDiagnostics,
        Self::StatuslineCompactSavings,
        Self::StatuslineCompactBreakEven,
        Self::StatuslineAgy,
        Self::StatuslineClaude,
        Self::StatuslineCodex,
        Self::StatuslineOpencode,
        Self::StatuslineMetricHit,
        Self::StatuslineMetricHitStyle,
        Self::StatuslineMetricCtx,
        Self::StatuslineMetricCtxStyle,
        Self::StatuslineMetricTokens,
        Self::StatuslineMetricTokensStyle,
        Self::StatuslineMetricCost,
        Self::StatuslineMetricCostStyle,
        Self::StatuslineMetricTtft,
        Self::StatuslineMetricTtftStyle,
        Self::StatuslineMetricTurns,
        Self::StatuslineMetricTurnsStyle,
        Self::StatuslineMetricCompactWarning,
        Self::StatuslineMetricCompactWarningStyle,
    ];

    const fn metric_target(self) -> Option<(TelemetryMetric, bool)> {
        match self {
            Self::StatuslineMetricHit => Some((TelemetryMetric::Hit, false)),
            Self::StatuslineMetricHitStyle => Some((TelemetryMetric::Hit, true)),
            Self::StatuslineMetricCtx => Some((TelemetryMetric::Ctx, false)),
            Self::StatuslineMetricCtxStyle => Some((TelemetryMetric::Ctx, true)),
            Self::StatuslineMetricTokens => Some((TelemetryMetric::Tokens, false)),
            Self::StatuslineMetricTokensStyle => Some((TelemetryMetric::Tokens, true)),
            Self::StatuslineMetricCost => Some((TelemetryMetric::Cost, false)),
            Self::StatuslineMetricCostStyle => Some((TelemetryMetric::Cost, true)),
            Self::StatuslineMetricTtft => Some((TelemetryMetric::Ttft, false)),
            Self::StatuslineMetricTtftStyle => Some((TelemetryMetric::Ttft, true)),
            Self::StatuslineMetricTurns => Some((TelemetryMetric::Turns, false)),
            Self::StatuslineMetricTurnsStyle => Some((TelemetryMetric::Turns, true)),
            Self::StatuslineMetricCompactWarning => Some((TelemetryMetric::CompactWarning, false)),
            Self::StatuslineMetricCompactWarningStyle => {
                Some((TelemetryMetric::CompactWarning, true))
            }
            _ => None,
        }
    }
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

fn parse_metric_toggle(raw: &str) -> Result<Option<bool>> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "inherit" | "default" | "auto" => Ok(None),
        _ => parse_switch(raw).map(Some),
    }
}

impl ConfigSetting for Setting {
    fn key(&self) -> &'static str {
        match self {
            Self::DefaultPolicy => "default-policy",
            Self::Autocompact => "autocompact",
            Self::UpdateCheck => "update-check",
            Self::UpdateChannel => "update-channel",
            Self::TelemetryShare => "telemetry-share",
            Self::StatuslineEnabled => "statusline-enabled",
            Self::StatuslineDirection => "statusline-direction",
            Self::StatuslineStyle => "statusline-style",
            Self::StatuslineColor => "statusline-color",
            Self::StatuslineReset => "statusline-reset",
            Self::StatuslineTelemetry => "statusline-telemetry",
            Self::StatuslineTelemetryDetail => "statusline-telemetry-detail",
            Self::StatuslineTelemetryStyle => "statusline-telemetry-style",
            Self::StatuslineCompactDiagnostics => "statusline-compact-diagnostics",
            Self::StatuslineCompactSavings => "statusline-compact-savings",
            Self::StatuslineCompactBreakEven => "statusline-compact-break-even",
            Self::StatuslineAgy => "statusline-agy",
            Self::StatuslineClaude => "statusline-claude",
            Self::StatuslineCodex => "statusline-codex",
            Self::StatuslineOpencode => "statusline-opencode",
            Self::StatuslineMetricHit => "statusline-metric-hit",
            Self::StatuslineMetricHitStyle => "statusline-metric-hit-style",
            Self::StatuslineMetricCtx => "statusline-metric-ctx",
            Self::StatuslineMetricCtxStyle => "statusline-metric-ctx-style",
            Self::StatuslineMetricTokens => "statusline-metric-tokens",
            Self::StatuslineMetricTokensStyle => "statusline-metric-tokens-style",
            Self::StatuslineMetricCost => "statusline-metric-cost",
            Self::StatuslineMetricCostStyle => "statusline-metric-cost-style",
            Self::StatuslineMetricTtft => "statusline-metric-ttft",
            Self::StatuslineMetricTtftStyle => "statusline-metric-ttft-style",
            Self::StatuslineMetricTurns => "statusline-metric-turns",
            Self::StatuslineMetricTurnsStyle => "statusline-metric-turns-style",
            Self::StatuslineMetricCompactWarning => "statusline-metric-compact-warning",
            Self::StatuslineMetricCompactWarningStyle => "statusline-metric-compact-warning-style",
        }
    }

    fn get(&self, config: &AppConfig) -> String {
        let sl = config.effective_statusline();
        if let Some((metric, is_style)) = self.metric_target() {
            let entry = sl.telemetry_metrics.get(metric);
            return if is_style {
                entry.style.to_string()
            } else {
                match entry.enabled {
                    Some(v) => on_or_off(v).to_owned(),
                    None => format!(
                        "inherit ({})",
                        on_or_off(sl.inherited_metric_enabled(metric))
                    ),
                }
            };
        }
        match self {
            Self::DefaultPolicy => config.default_policy.to_string(),
            Self::Autocompact => config.autocompact.mode.to_string(),
            Self::UpdateCheck => on_or_off(config.update_check).to_owned(),
            Self::UpdateChannel => config.update_channel.to_string(),
            Self::TelemetryShare => on_or_off(config.telemetry_share).to_owned(),
            Self::StatuslineEnabled => on_or_off(sl.enabled).to_owned(),
            Self::StatuslineDirection => sl.direction.to_string(),
            Self::StatuslineStyle => sl.style.to_string(),
            Self::StatuslineColor => sl.color.to_string(),
            Self::StatuslineReset => on_or_off(sl.show_reset).to_owned(),
            Self::StatuslineTelemetry => on_or_off(sl.show_telemetry).to_owned(),
            Self::StatuslineTelemetryDetail => sl.telemetry_detail.to_string(),
            Self::StatuslineTelemetryStyle => sl.telemetry_style.to_string(),
            Self::StatuslineCompactDiagnostics => on_or_off(sl.show_compact_diagnostics).to_owned(),
            Self::StatuslineCompactSavings => on_or_off(sl.show_compact_savings).to_owned(),
            Self::StatuslineCompactBreakEven => on_or_off(sl.show_compact_break_even).to_owned(),
            Self::StatuslineAgy => on_or_off(sl.providers.agy).to_owned(),
            Self::StatuslineClaude => on_or_off(sl.providers.claude).to_owned(),
            Self::StatuslineCodex => on_or_off(sl.providers.codex).to_owned(),
            Self::StatuslineOpencode => on_or_off(sl.providers.opencode).to_owned(),
            _ => String::new(),
        }
    }

    fn set(&self, config: &mut AppConfig, raw: &str) -> Result<()> {
        if let Some((metric, is_style)) = self.metric_target() {
            let entry = config.statusline.telemetry_metrics.get_mut(metric);
            if is_style {
                entry.style = raw.parse().map_err(|err: String| anyhow!(err))?;
            } else {
                entry.enabled = parse_metric_toggle(raw)?;
            }
            return Ok(());
        }
        match self {
            Self::DefaultPolicy => config.default_policy = raw.parse()?,
            Self::Autocompact => {
                config.autocompact.mode = raw.parse().map_err(|err: String| anyhow!(err))?;
            }
            Self::UpdateCheck => config.update_check = parse_switch(raw)?,
            Self::UpdateChannel => {
                config.update_channel = raw.parse().map_err(|err: String| anyhow!(err))?;
            }
            Self::TelemetryShare => config.telemetry_share = parse_switch(raw)?,
            Self::StatuslineEnabled => config.set_statusline_enabled(parse_switch(raw)?),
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
            Self::StatuslineCompactDiagnostics => {
                config.statusline.show_compact_diagnostics = parse_switch(raw)?;
            }
            Self::StatuslineCompactSavings => {
                config.statusline.show_compact_savings = parse_switch(raw)?;
            }
            Self::StatuslineCompactBreakEven => {
                config.statusline.show_compact_break_even = parse_switch(raw)?;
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
            _ => {}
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

    #[test]
    fn advanced_compaction_opt_ins_and_readable_aliases_round_trip() -> Result<()> {
        use clap::ValueEnum;

        let mut config = AppConfig::default();
        for (setting, field_check) in [
            (
                Setting::StatuslineCompactDiagnostics,
                (|c: &AppConfig| c.statusline.show_compact_diagnostics) as fn(&AppConfig) -> bool,
            ),
            (
                Setting::StatuslineCompactSavings,
                (|c: &AppConfig| c.statusline.show_compact_savings) as fn(&AppConfig) -> bool,
            ),
            (
                Setting::StatuslineCompactBreakEven,
                (|c: &AppConfig| c.statusline.show_compact_break_even) as fn(&AppConfig) -> bool,
            ),
        ] {
            assert_eq!(setting.get(&config), "off");
            setting.set(&mut config, "on")?;
            assert!(field_check(&config));
            assert_eq!(setting.get(&config), "on");
            setting.set(&mut config, "off")?;
            assert!(!field_check(&config));
        }

        assert!(matches!(
            Setting::from_str("statusline-metric-cache", true),
            Ok(Setting::StatuslineMetricHit)
        ));
        assert!(matches!(
            Setting::from_str("statusline-metric-context", true),
            Ok(Setting::StatuslineMetricCtx)
        ));
        assert!(matches!(
            Setting::from_str("statusline-metric-compact-advice", true),
            Ok(Setting::StatuslineMetricCompactWarning)
        ));
        Ok(())
    }
}

use crate::app::{App, Execute};
use crate::integrations::shell::probe_target_candidates;
use crate::ops::telemetry::{collect_telemetry_for, default_max_sessions};
use crate::probing::probe_accounts;
use anyhow::{Result, bail};
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::Write;
use toly_core::{AccountConfig, AccountId, ProviderKind};

/// Refresh quota windows and cooldowns by probing each provider CLI.
#[derive(Debug, Args)]
pub struct Probe {
    /// Limit probing to a single account id or provider.
    #[arg(value_name = "ACCOUNT|PROVIDER", add = ArgValueCandidates::new(probe_target_candidates))]
    target: Option<String>,
    /// Send a desktop notification (`notify-send`) when a previously active cooldown clears.
    #[arg(long)]
    notify: bool,
}

impl Execute for Probe {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let targets: Vec<AccountConfig> = match self.target.as_deref() {
            Some(raw) => {
                if let Ok(id) = raw.parse::<AccountId>()
                    && let Some(account) = app.config.find_account(&id)
                {
                    vec![account.clone()]
                } else if let Ok(provider) = raw.parse::<ProviderKind>() {
                    let matching: Vec<_> = app
                        .config
                        .accounts
                        .iter()
                        .filter(|account| account.provider == provider && account.enabled)
                        .cloned()
                        .collect();
                    if matching.is_empty() {
                        bail!("no enabled accounts configured for provider '{provider}'");
                    }
                    matching
                } else {
                    bail!("account or provider '{raw}' not found");
                }
            }
            None => app
                .config
                .accounts
                .iter()
                .filter(|account| account.enabled)
                .cloned()
                .collect(),
        };

        if targets.is_empty() {
            writeln!(out, "No enabled accounts configured to probe.")?;
            return Ok(());
        }

        probe_accounts(
            &targets,
            &app.config.accounts,
            &app.paths,
            &mut app.state,
            self.notify,
            Some(out),
            &mut |_| {},
        )?;
        // Pair freshly probed quota readings with exact token deltas into telemetry & ledger.
        let filter = (targets.len() == 1).then(|| &targets[0].id);
        let _ = collect_telemetry_for(&app.config, &app.paths, filter, default_max_sessions());
        Ok(())
    }
}

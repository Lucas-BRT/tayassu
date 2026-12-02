//! Show passive token, cache-hit, context-occupancy, and latency telemetry.

use crate::app::{App, Execute};
use crate::ops::telemetry::{collect_telemetry, default_max_sessions};
use anyhow::Result;
use clap::Args;
use std::io::Write;
use toly_core::AccountId;

/// Inspect local token, cache, and context telemetry across accounts.
#[derive(Debug, Args)]
pub struct Telemetry {
    /// Filter to a single configured account id.
    #[arg(long)]
    account: Option<AccountId>,
    /// Maximum newest session files scanned per account.
    #[arg(long, default_value_t = default_max_sessions())]
    limit: usize,
    /// Emit machine-readable JSON.
    #[arg(long)]
    json: bool,
}

impl Execute for Telemetry {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let summaries = collect_telemetry(app, self.account.as_ref(), self.limit);
        if self.json {
            writeln!(out, "{}", serde_json::to_string_pretty(&summaries)?)?;
            return Ok(());
        }
        if summaries.is_empty() {
            writeln!(out, "No matching accounts configured.")?;
            return Ok(());
        }
        writeln!(
            out,
            "{:<16} {:<9} {:>5} {:>6} {:>9} {:>9} {:>9} {:>8}",
            "ACCOUNT", "PROVIDER", "TURNS", "HIT%", "READ", "WRITE", "NEW", "OUT"
        )?;
        for item in summaries {
            let hit = item
                .usage
                .cache_hit_percent()
                .map_or_else(|| "-".to_owned(), |pct| format!("{pct:.1}%"));
            writeln!(
                out,
                "{:<16} {:<9} {:>5} {:>6} {:>9} {:>9} {:>9} {:>8}",
                item.account_id,
                item.provider,
                item.turns,
                hit,
                item.usage.cache_read,
                item.usage.cache_write_total(),
                item.usage.uncached_input,
                item.usage.output,
            )?;
        }
        Ok(())
    }
}

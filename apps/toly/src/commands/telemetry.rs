//! Show passive token, cache-hit, context-occupancy, and latency telemetry.

use crate::app::{App, Execute};
use crate::ops::telemetry::{collect_telemetry, default_max_sessions};
use anyhow::Result;
use chrono::Utc;
use clap::Args;
use std::io::Write;
use toly_core::{AccountId, BrtConfig, CompactionDecision, DEFAULT_BRT_REMAINING_TURNS};

/// Inspect local token, cache, and context telemetry across accounts.
#[derive(Debug, Args)]
pub struct Telemetry {
    /// Filter to a single configured account id.
    #[arg(long)]
    account: Option<AccountId>,
    /// Show per-session breakdown instead of account totals.
    #[arg(long)]
    sessions: bool,
    /// Filter to sessions whose id starts with this prefix and show per-turn detail.
    #[arg(long)]
    session: Option<String>,
    /// Maximum newest session files scanned per account.
    #[arg(long, default_value_t = default_max_sessions())]
    limit: usize,
    /// Emit machine-readable JSON.
    #[arg(long)]
    json: bool,
}

impl Execute for Telemetry {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let mut summaries = collect_telemetry(app, self.account.as_ref(), self.limit);
        if let Some(prefix) = self.session.as_deref() {
            for item in &mut summaries {
                item.recent_sessions
                    .retain(|ses| ses.session_id.starts_with(prefix));
            }
            summaries.retain(|item| !item.recent_sessions.is_empty());
        }
        if self.json {
            writeln!(out, "{}", serde_json::to_string_pretty(&summaries)?)?;
            return Ok(());
        }
        if summaries.is_empty() {
            writeln!(out, "No matching telemetry found.")?;
            return Ok(());
        }
        if let Some(prefix) = self.session.as_deref() {
            return print_session_turns(
                &summaries,
                prefix,
                app.config.autocompact.mode.collects_telemetry(),
                out,
            );
        }
        if self.sessions {
            return print_sessions(&summaries, out);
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

fn print_sessions(
    summaries: &[toly_core::AccountTelemetrySummary],
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "{:<14} {:<16} {:<18} {:>5} {:>6} {:>9} {:>9} {:>8} {:>4}",
        "ACCOUNT", "SESSION", "MODEL", "TURNS", "HIT%", "READ", "CTX", "OUT", "CMP"
    )?;
    for item in summaries {
        for ses in &item.recent_sessions {
            let id_short: String = ses.session_id.chars().take(16).collect();
            let model: String = ses
                .model
                .as_deref()
                .unwrap_or("-")
                .chars()
                .take(18)
                .collect();
            let hit = ses
                .usage
                .cache_hit_percent()
                .map_or_else(|| "-".to_owned(), |pct| format!("{pct:.1}%"));
            let ctx = ses
                .latest_context
                .map_or_else(|| "-".to_owned(), |c| c.context_tokens.to_string());
            writeln!(
                out,
                "{:<14} {:<16} {:<18} {:>5} {:>6} {:>9} {:>9} {:>8} {:>4}",
                item.account_id,
                id_short,
                model,
                ses.turns,
                hit,
                ses.usage.cache_read,
                ctx,
                ses.usage.output,
                ses.compaction_count(),
            )?;
        }
    }
    Ok(())
}

fn print_session_turns(
    summaries: &[toly_core::AccountTelemetrySummary],
    _prefix: &str,
    show_brt: bool,
    out: &mut dyn Write,
) -> Result<()> {
    for item in summaries {
        for ses in &item.recent_sessions {
            let brt_suffix = if show_brt {
                let brt = match ses.evaluate_brt(
                    Utc::now(),
                    DEFAULT_BRT_REMAINING_TURNS,
                    &BrtConfig::default(),
                ) {
                    Some(CompactionDecision::Compact { .. }) => "compact",
                    Some(CompactionDecision::Defer { .. }) => "defer",
                    None => "-",
                };
                format!("  BRT: {brt}")
            } else {
                String::new()
            };
            writeln!(
                out,
                "Account: {}  Session: {}  Model: {}  Compactions: {}{}",
                item.account_id,
                ses.session_id,
                ses.model.as_deref().unwrap_or("-"),
                ses.compaction_count(),
                brt_suffix,
            )?;
            writeln!(
                out,
                "{:>4} {:>6} {:>9} {:>9} {:>8} {:>8} {:>9} {:>3}",
                "TURN", "HIT%", "READ", "WRITE", "NEW", "OUT", "CTX", "CMP"
            )?;
            for point in &ses.turn_history {
                let hit = point
                    .usage
                    .cache_hit_percent()
                    .map_or_else(|| "-".to_owned(), |pct| format!("{pct:.1}%"));
                let ctx = point
                    .context
                    .map_or_else(|| "-".to_owned(), |c| c.context_tokens.to_string());
                writeln!(
                    out,
                    "{:>4} {:>6} {:>9} {:>9} {:>8} {:>8} {:>9} {:>3}",
                    point.turn,
                    hit,
                    point.usage.cache_read,
                    point.usage.cache_write_total(),
                    point.usage.uncached_input,
                    point.usage.output,
                    ctx,
                    if point.compacted { "yes" } else { "-" },
                )?;
            }
        }
    }
    Ok(())
}

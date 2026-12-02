//! Show passive token, cache-hit, context-occupancy, and latency telemetry.

use crate::app::{App, Execute};
use crate::ops::telemetry::{collect_telemetry, default_max_sessions};
use anyhow::Result;
use chrono::Utc;
use clap::Args;
use std::io::Write;
use toly_core::{AccountId, CompactionDecision, default_model_profile};
use toly_store::{AutocompactSettings, TelemetryStore};

/// Inspect local token, cache, and context telemetry across accounts.
#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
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
    /// Show persisted per-provider/per-model history and compaction events from `telemetry.json`.
    #[arg(long)]
    history: bool,
    /// Show empirical calibration report comparing theoretical vs. observed windows and BRT triggers.
    #[arg(long)]
    report: bool,
    /// Maximum newest session files scanned per account.
    #[arg(long, default_value_t = default_max_sessions())]
    limit: usize,
    /// Emit machine-readable JSON.
    #[arg(long)]
    json: bool,
}

impl Execute for Telemetry {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        if self.report {
            let store = TelemetryStore::load(&app.paths.telemetry_file)?;
            return render_calibration_report(&store, &app.config.autocompact, self.json, out);
        }
        if self.history {
            return print_history(app, self.json, out);
        }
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
            return print_session_turns(&summaries, prefix, &app.config.autocompact, out);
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
    autocompact: &toly_store::AutocompactSettings,
    out: &mut dyn Write,
) -> Result<()> {
    for item in summaries {
        let mode = autocompact.mode_for(item.provider, &item.account_id);
        for ses in &item.recent_sessions {
            let brt_suffix = if mode.collects_telemetry() {
                let profile =
                    autocompact.resolve_model_profile(item.provider, ses.model.as_deref());
                match ses.evaluate_brt_with_profile(Utc::now(), &profile) {
                    Some(CompactionDecision::Compact { .. }) => "  BRT: compact".to_owned(),
                    Some(CompactionDecision::Defer { .. }) if !autocompact.intuitive_warning => {
                        "  BRT: defer".to_owned()
                    }
                    _ => String::new(),
                }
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

fn print_history(app: &App, json: bool, out: &mut dyn Write) -> Result<()> {
    let store = TelemetryStore::load(&app.paths.telemetry_file)?;
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(&store)?)?;
        return Ok(());
    }
    if store.models.is_empty() && store.compaction_events.is_empty() {
        writeln!(out, "No recorded telemetry history yet.")?;
        return Ok(());
    }
    if !store.models.is_empty() {
        writeln!(
            out,
            "{:<30} {:>5} {:>6} {:>4} {:>6} {:>9} {:>9} {:>8}",
            "PROVIDER/MODEL", "SES", "TURNS", "CMP", "HIT%", "PEAK CTX", "WINDOW", "COST$"
        )?;
        for (key, stats) in &store.models {
            let hit = stats
                .avg_cache_hit_percent
                .map_or_else(|| "-".to_owned(), |pct| format!("{pct:.1}%"));
            let win = stats
                .observed_context_window
                .map_or_else(|| "-".to_owned(), |w| w.to_string());
            writeln!(
                out,
                "{:<30} {:>5} {:>6} {:>4} {:>6} {:>9} {:>9} {:>8.2}",
                key,
                stats.sessions,
                stats.turns,
                stats.compactions,
                hit,
                stats.max_context_tokens,
                win,
                stats.total_reported_cost_usd,
            )?;
        }
    }
    if !store.compaction_events.is_empty() {
        writeln!(out, "\nRecent compaction evaluations:")?;
        for ev in store.compaction_events.iter().rev().take(10) {
            let save = ev
                .estimated_savings_usd
                .map_or_else(String::new, |u| format!(" (+${u:.2})"));
            writeln!(
                out,
                "  {} {} {} [{}] ctx={} {}{}",
                ev.timestamp.format("%Y-%m-%d %H:%M"),
                ev.account_id,
                ev.model.as_deref().unwrap_or("-"),
                ev.mode,
                ev.context_tokens,
                ev.decision,
                save,
            )?;
        }
    }
    Ok(())
}

fn render_calibration_report(
    store: &TelemetryStore,
    autocompact: &AutocompactSettings,
    json: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let report = store.calibration_report();
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(&report)?)?;
        return Ok(());
    }
    if report.is_empty() {
        writeln!(out, "No recorded telemetry history yet.")?;
        return Ok(());
    }
    writeln!(
        out,
        "{:<30} {:>4} {:>5} {:>6} {:>6} {:>7} {:>5} {:>5} {:>5} {:>7}",
        "PROVIDER/MODEL", "SES", "MED_T", "THEOR", "OBS", "TRIG@", "OBS_C", "BRT_R", "TRIG", "EST$"
    )?;
    for row in report.values() {
        let base_win = default_model_profile(row.provider, Some(&row.model)).context_window;
        let theor = format!("{}k", base_win / 1_000);
        let obs = row
            .observed_context_window
            .map_or_else(|| "-".to_owned(), |w| format!("{}k", w / 1_000));
        let (eff_profile, _) = autocompact.resolve_model_profile_with_observed(
            row.provider,
            Some(&row.model),
            store.models.get(&row.key),
        );
        let trig_at = eff_profile
            .warm_trigger_tokens()
            .map_or_else(|| "-".to_owned(), |t| format!("{}k", t / 1_000));
        writeln!(
            out,
            "{:<30} {:>4} {:>5} {:>6} {:>6} {:>7} {:>5} {:>5} {:>5} {:>7.2}",
            row.key,
            row.sessions,
            row.median_turns_per_session,
            theor,
            obs,
            trig_at,
            row.observed_compactions,
            row.brt_compact_recommendations,
            row.brt_triggered_count,
            row.total_estimated_savings_usd,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use toly_core::{
        AccountId, AutocompactMode, ContextOccupancy, ProviderKind, SessionTelemetrySummary,
        TokenUsage,
    };
    use toly_store::CompactionEventRecord;

    #[test]
    fn render_calibration_report_compares_theoretical_and_observed_windows() {
        let mut store = TelemetryStore::default();
        let id: AccountId = "claude-main".parse().expect("id");
        let now = Utc::now();
        let mut ses = SessionTelemetrySummary {
            session_id: "ses-1".to_owned(),
            model: Some("claude-opus-5-5".to_owned()),
            ..SessionTelemetrySummary::default()
        };
        for _ in 0..10 {
            ses.record_turn(
                Some(now),
                TokenUsage {
                    uncached_input: 1_000,
                    cache_read: 9_000,
                    output: 100,
                    ..TokenUsage::default()
                },
                Some(ContextOccupancy {
                    context_tokens: 83_501,
                    context_window: Some(200_000),
                }),
            );
        }
        store.record_session_snapshot(&id, ProviderKind::Claude, &ses, now);
        store.record_compaction_event(CompactionEventRecord {
            timestamp: now,
            account_id: id,
            provider: ProviderKind::Claude,
            model: Some("claude-opus-5-5".to_owned()),
            session_id: "ses-1".to_owned(),
            mode: AutocompactMode::Adaptive,
            context_tokens: 83_501,
            context_window: Some(200_000),
            decision: "triggered".to_owned(),
            expected_delta_units: 12_000.0,
            estimated_savings_usd: Some(0.08),
            break_even_turns: Some(5.0),
            cache_cold: false,
            external_triggered: true,
        });

        let mut buf = Vec::new();
        render_calibration_report(
            &store,
            &toly_store::AutocompactSettings::default(),
            false,
            &mut buf,
        )
        .expect("render");
        let text = String::from_utf8(buf).expect("utf8");
        assert!(text.contains("claude/claude-opus-5-5"), "{text}");
        assert!(text.contains("1000k"), "{text}");
        assert!(text.contains("200k"), "{text}");
        assert!(text.contains("0.08"), "{text}");
    }
}

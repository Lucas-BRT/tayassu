//! Show passive token, cache-hit, context-occupancy, and latency telemetry.

use crate::app::{App, Execute};
use crate::ops::autocompact::{
    CALIBRATION_SCAN_SESSIONS, CalibrationApplyOutcome, CalibrationBatchReport, apply_calibration,
    calibrate_all, validate_calibration_account,
};
use crate::ops::telemetry::{collect_telemetry, default_max_sessions};
use anyhow::Result;
use chrono::Utc;
use clap::Args;
use std::io::Write;
use toly_core::{
    AccountId, AccountTelemetrySummary, AutocompactPreset, CalibrationRecommendation,
    CompactionDecision, DynamicContextAttribution, HEAVY_OVERHEAD_THRESHOLD_TOKENS,
    ModelCalibrationReport, StaticContextOverhead, default_model_profile,
};
use toly_store::{AutocompactSettings, TelemetryGroupBy, TelemetryGroupStats, TelemetryStore};

/// Maximum top dynamic items (tool categories, MCP servers, or loaded skills) shown per account.
const MAX_OVERHEAD_TOP_ITEMS: usize = 6;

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
    /// Group captured telemetry by provider, account, model, day, month, or mode.
    #[arg(long)]
    group_by: Option<TelemetryGroupBy>,
    /// Show fixed profile overhead (rules, MCP schemas, skills) and dynamic tool/MCP/skill attribution.
    #[arg(long)]
    overhead: bool,
    /// Run quota-first EOQ auto-calibration across discovered models with counterfactual replay.
    #[arg(long)]
    calibrate: bool,
    /// Compaction preset for `--calibrate` (`economic`, `balanced`, `focus`).
    #[arg(long)]
    preset: Option<AutocompactPreset>,
    /// Persist `--calibrate` recommendations into `config.toml`.
    #[arg(long, requires = "calibrate")]
    apply: bool,
    /// Maximum newest session files scanned per account.
    #[arg(long, default_value_t = default_max_sessions())]
    limit: usize,
    /// Emit machine-readable JSON.
    #[arg(long)]
    json: bool,
}

impl Execute for Telemetry {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        if self.calibrate {
            return run_calibration(&self, app, out);
        }
        if let Some(group_by) = self.group_by {
            let mut store = TelemetryStore::load(&app.paths.telemetry_file)?;
            if store.sessions.is_empty() {
                let _ = collect_telemetry(app, None, self.limit);
                store = TelemetryStore::load(&app.paths.telemetry_file)?;
            }
            return render_grouped_report(
                &store,
                group_by,
                &app.config.autocompact,
                self.json,
                out,
            );
        }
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
        if self.overhead {
            return print_overhead(&summaries, self.json, out);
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

#[derive(serde::Serialize)]
struct OverheadAccountReport {
    account_id: AccountId,
    provider: toly_core::ProviderKind,
    sessions_scanned: usize,
    observed_initial_context_median: Option<u64>,
    measured_fixed_tokens_est: u64,
    harness_residual_tokens_est: Option<u64>,
    static_overhead: StaticContextOverhead,
    dynamic_attribution: DynamicContextAttribution,
}

fn build_overhead_report(item: &AccountTelemetrySummary) -> OverheadAccountReport {
    let mut initial_ctxs: Vec<u64> = item
        .recent_sessions
        .iter()
        .filter_map(|s| {
            s.turn_history
                .first()
                .and_then(|t| t.context.map(|c| c.context_tokens))
                .filter(|&c| c > 0)
        })
        .collect();
    initial_ctxs.sort_unstable();
    let observed_l0 = (!initial_ctxs.is_empty()).then(|| initial_ctxs[initial_ctxs.len() / 2]);
    let measured_fixed = item.static_overhead.total_fixed_tokens_est();
    let harness_residual = observed_l0.map(|l0| l0.saturating_sub(measured_fixed));

    let mut dynamic_attribution = DynamicContextAttribution::default();
    for ses in &item.recent_sessions {
        dynamic_attribution.add_assign(&ses.attribution);
    }

    OverheadAccountReport {
        account_id: item.account_id.clone(),
        provider: item.provider,
        sessions_scanned: item.sessions_scanned,
        observed_initial_context_median: observed_l0,
        measured_fixed_tokens_est: measured_fixed,
        harness_residual_tokens_est: harness_residual,
        static_overhead: item.static_overhead.clone(),
        dynamic_attribution,
    }
}

fn print_overhead(
    summaries: &[AccountTelemetrySummary],
    as_json: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let reports: Vec<OverheadAccountReport> = summaries.iter().map(build_overhead_report).collect();
    if as_json {
        writeln!(out, "{}", serde_json::to_string_pretty(&reports)?)?;
        return Ok(());
    }
    if reports.is_empty() {
        writeln!(out, "No matching telemetry found.")?;
        return Ok(());
    }
    for (idx, report) in reports.iter().enumerate() {
        if idx > 0 {
            writeln!(out)?;
        }
        render_account_overhead(report, out)?;
    }
    Ok(())
}

fn render_account_overhead(report: &OverheadAccountReport, out: &mut dyn Write) -> Result<()> {
    let l0_str = report
        .observed_initial_context_median
        .map_or_else(|| "-".to_owned(), format_k_tokens);
    let residual_str = report
        .harness_residual_tokens_est
        .map_or_else(|| "-".to_owned(), format_k_tokens);
    writeln!(
        out,
        "{} ({}) — fixed est {} | observed L0 med {} | harness residual {}",
        report.account_id,
        report.provider,
        format_k_tokens(report.measured_fixed_tokens_est),
        l0_str,
        residual_str,
    )?;
    render_static_overhead(&report.static_overhead, out)?;
    render_dynamic_overhead(&report.dynamic_attribution, out)?;
    Ok(())
}

fn render_static_overhead(oh: &StaticContextOverhead, out: &mut dyn Write) -> Result<()> {
    if !oh.rules_tokens_by_file.is_empty() {
        let rules: Vec<String> = oh
            .rules_tokens_by_file
            .iter()
            .map(|(file, tok)| format!("{file} ({})", format_k_tokens(*tok)))
            .collect();
        writeln!(
            out,
            "  rules ({}): {}",
            format_k_tokens(oh.rules_total_tokens()),
            rules.join(", ")
        )?;
    }
    if oh.skills.installed_count > 0 {
        let heavy = if oh.skills.catalog_tokens_est >= HEAVY_OVERHEAD_THRESHOLD_TOKENS {
            " [heavy]"
        } else {
            ""
        };
        writeln!(
            out,
            "  skills: {} installed | catalog est {}{heavy} (full bodies {})",
            oh.skills.installed_count,
            format_k_tokens(oh.skills.catalog_tokens_est),
            format_k_tokens(oh.skills.total_body_tokens_est),
        )?;
    }
    if !oh.mcp_servers.is_empty() {
        let mut servers: Vec<_> = oh.mcp_servers.iter().collect();
        servers.sort_by_key(|a| std::cmp::Reverse(a.1.schema_tokens_est));
        writeln!(
            out,
            "  mcp schemas ({} servers, total {}):",
            servers.len(),
            format_k_tokens(oh.mcp_total_tokens())
        )?;
        for (name, srv) in servers.into_iter().take(MAX_OVERHEAD_TOP_ITEMS) {
            let src = if srv.measured_from_schemas {
                "measured"
            } else {
                "est"
            };
            let heavy = if srv.schema_tokens_est >= HEAVY_OVERHEAD_THRESHOLD_TOKENS {
                " [heavy]"
            } else {
                ""
            };
            writeln!(
                out,
                "    - {:<22} {:>3} tools  {:>7} ({src}){heavy}",
                name,
                srv.tool_count,
                format_k_tokens(srv.schema_tokens_est),
            )?;
        }
    }
    Ok(())
}

fn render_dynamic_overhead(
    dyn_attr: &DynamicContextAttribution,
    out: &mut dyn Write,
) -> Result<()> {
    if !dyn_attr.by_category.is_empty() {
        let mut cats: Vec<_> = dyn_attr.by_category.iter().collect();
        cats.sort_by_key(|a| std::cmp::Reverse(a.1.total_tokens_est()));
        let top: Vec<String> = cats
            .into_iter()
            .take(MAX_OVERHEAD_TOP_ITEMS)
            .map(|(cat, stats)| {
                format!(
                    "{cat}: {} ({} calls)",
                    format_k_tokens(stats.total_tokens_est()),
                    stats.calls
                )
            })
            .collect();
        writeln!(out, "  dynamic tools: {}", top.join(" | "))?;
    }
    if !dyn_attr.by_mcp_server.is_empty() {
        let mut mcps: Vec<_> = dyn_attr.by_mcp_server.iter().collect();
        mcps.sort_by_key(|a| std::cmp::Reverse(a.1.total_tokens_est()));
        let top: Vec<String> = mcps
            .into_iter()
            .take(MAX_OVERHEAD_TOP_ITEMS)
            .map(|(srv, stats)| {
                format!(
                    "{srv}: {} ({} calls)",
                    format_k_tokens(stats.total_tokens_est()),
                    stats.calls
                )
            })
            .collect();
        writeln!(out, "  dynamic mcp:   {}", top.join(" | "))?;
    }
    if !dyn_attr.by_skill.is_empty() {
        let mut skills: Vec<_> = dyn_attr.by_skill.iter().collect();
        skills.sort_by_key(|a| std::cmp::Reverse(*a.1));
        let top: Vec<String> = skills
            .into_iter()
            .take(MAX_OVERHEAD_TOP_ITEMS)
            .map(|(name, tok)| format!("{name}: {}", format_k_tokens(*tok)))
            .collect();
        writeln!(out, "  skills loaded: {}", top.join(" | "))?;
    }
    Ok(())
}

fn format_k_tokens(tokens: u64) -> String {
    const THOUSAND: u64 = 1_000;
    if tokens >= THOUSAND {
        #[allow(clippy::cast_precision_loss)]
        let k = tokens as f64 / THOUSAND as f64;
        format!("{k:.1}k")
    } else {
        format!("{tokens}")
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
                    Some(CompactionDecision::Defer { .. }) if !autocompact.hide_defer_advice => {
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
        let samples = store.native_compaction_observations(row.provider, &row.model);
        let versions: std::collections::BTreeSet<_> = samples
            .clone()
            .map(|sample| sample.cli_version.as_str())
            .collect();
        for version in versions {
            let target = eff_profile.calibrated_native_limit(
                samples
                    .clone()
                    .filter(|sample| sample.cli_version == version),
            );
            match target {
                Some(tokens) => writeln!(
                    out,
                    "  {version}: {tokens} tokens recommended for a new launch"
                )?,
                None => writeln!(
                    out,
                    "  {version}: native default (insufficient compatible calibration)"
                )?,
            }
        }
    }
    Ok(())
}

const KILO: f64 = 1_000.0;
const MEGA: f64 = 1_000_000.0;
const EXTRA_COLS_WIDTH: usize = 70;

fn format_units(units: f64) -> String {
    let abs = units.abs();
    if abs >= MEGA {
        format!("{:.1}M", units / MEGA)
    } else if abs >= KILO {
        format!("{:.1}k", units / KILO)
    } else {
        format!("{units:.0}")
    }
}

fn write_group_row(
    out: &mut dyn Write,
    label: &str,
    col_w: usize,
    row: &TelemetryGroupStats,
) -> Result<()> {
    let hit = row
        .cache_hit_percent()
        .map_or_else(|| "-".to_owned(), |pct| format!("{pct:.1}%"));
    let cmp_text = if row.brt_triggered_count > 0 {
        format!("{}/{}", row.compactions, row.brt_triggered_count)
    } else {
        row.compactions.to_string()
    };
    let label_short: String = label.chars().take(col_w).collect();
    writeln!(
        out,
        "{:<col_w$} {:>4} {:>6} {:>6} {:>9} {:>8} {:>8.2} {:>7.2} {:>8.2} {:>5}",
        label_short,
        row.sessions,
        row.turns,
        hit,
        format_units(row.cache_saved_eq_tokens),
        format_units(row.brt_triggered_saved_eq_tokens),
        row.total_saved_usd(),
        row.brt_advised_saved_usd.max(0.0),
        row.effective_cost_usd(),
        cmp_text,
    )?;
    Ok(())
}

fn render_grouped_report(
    store: &TelemetryStore,
    group_by: TelemetryGroupBy,
    autocompact: &AutocompactSettings,
    json: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let report = store.summarize_local(group_by, autocompact);
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(&report)?)?;
        return Ok(());
    }
    if report.groups.is_empty() {
        writeln!(out, "No recorded telemetry history yet.")?;
        return Ok(());
    }
    let col_w = report
        .groups
        .iter()
        .map(|row| row.key.chars().count())
        .max()
        .unwrap_or(16)
        .clamp(16, 38);
    writeln!(out, "Grouped by: {}", report.group_by)?;
    writeln!(
        out,
        "{:<col_w$} {:>4} {:>6} {:>6} {:>9} {:>8} {:>8} {:>7} {:>8} {:>5}",
        "GROUP", "SES", "TURNS", "HIT%", "CACHE_EQ", "BRT_EQ", "SAVED$", "ADV$", "COST$", "CMP"
    )?;
    for row in &report.groups {
        write_group_row(out, &row.key, col_w, row)?;
    }
    writeln!(out, "{}", "-".repeat(col_w + EXTRA_COLS_WIDTH))?;
    write_group_row(out, "TOTAL", col_w, &report.totals)?;
    Ok(())
}

fn run_calibration(cmd: &Telemetry, app: &mut App, out: &mut dyn Write) -> Result<()> {
    validate_calibration_account(&app.config, cmd.account.as_ref())?;
    let preset = cmd.preset.unwrap_or(app.config.autocompact.preset);
    let scan_limit = cmd.limit.max(CALIBRATION_SCAN_SESSIONS);
    let report = calibrate_all(
        &app.config,
        &app.paths,
        preset,
        cmd.account.as_ref(),
        scan_limit,
    );
    let applied = if cmd.apply {
        let (updated, outcome) = apply_calibration(&app.paths, &report)?;
        app.config = updated;
        Some(outcome)
    } else {
        None
    };
    render_auto_calibration(&report, applied, cmd.json, out)
}

#[derive(serde::Serialize)]
struct CalibrationJsonOutput<'a> {
    report: &'a CalibrationBatchReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    applied: Option<CalibrationApplyOutcome>,
}

fn render_auto_calibration(
    report: &CalibrationBatchReport,
    applied: Option<CalibrationApplyOutcome>,
    json: bool,
    out: &mut dyn Write,
) -> Result<()> {
    if json {
        let payload = CalibrationJsonOutput { report, applied };
        writeln!(out, "{}", serde_json::to_string_pretty(&payload)?)?;
        return Ok(());
    }
    if report.models.is_empty() {
        writeln!(out, "No clean telemetry sessions found to calibrate.")?;
        return Ok(());
    }
    writeln!(
        out,
        "Quota-first autocompact calibration (preset={}, accounts={}, sessions={}, quota_samples={})",
        report.preset,
        report.scanned_accounts,
        report.scanned_sessions,
        report.quota_samples_loaded
    )?;
    let col_w = report
        .models
        .iter()
        .map(|m| m.model_key.chars().count())
        .max()
        .unwrap_or(18)
        .clamp(18, 38);
    writeln!(
        out,
        "{:<col_w$} {:<24} {:>8} {:>6} {:>11} {:>10}",
        "MODEL", "RECOMMENDATION", "SAVED", "CONF", "FLOOR/G", "SAMPLES"
    )?;
    for item in &report.models {
        write_calibration_row(out, col_w, item)?;
    }
    if let Some(outcome) = applied {
        writeln!(
            out,
            "\nApplied preset '{}' to config.toml: {} adaptive, {} kept native ({} stale cleared).",
            outcome.preset,
            outcome.adaptive_models_applied,
            outcome.native_models_kept,
            outcome.stale_overrides_cleared
        )?;
    } else {
        writeln!(
            out,
            "\nDry run. Re-run with `toly telemetry --calibrate --preset {} --apply` to save.",
            report.preset
        )?;
    }
    Ok(())
}

fn write_calibration_row(
    out: &mut dyn Write,
    col_w: usize,
    item: &ModelCalibrationReport,
) -> Result<()> {
    let rec = match item.recommendation {
        CalibrationRecommendation::Adaptive {
            warm_trigger_tokens,
            cold_trigger_tokens,
        } => format!(
            "{} warm / {} cold",
            format_k_tokens(warm_trigger_tokens),
            format_k_tokens(cold_trigger_tokens)
        ),
        CalibrationRecommendation::KeepNative { reason } => {
            format!("native ({})", reason.short_label())
        }
    };
    let saved = if item.replay.replayed_sessions > 0 {
        format!("{:+.1}%", item.replay.savings_pct)
    } else {
        "-".to_owned()
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let growth_u64 = item.metrics.growth_per_turn_median.round() as u64;
    let floor_g = format!(
        "{}/{}",
        format_k_tokens(item.metrics.effective_floor_tokens),
        format_k_tokens(growth_u64)
    );
    let samples = format!(
        "{}s/{}t",
        item.metrics.clean_sessions, item.metrics.clean_turns
    );
    writeln!(
        out,
        "{:<col_w$} {:<24} {:>8} {:>6} {:>11} {:>10}",
        item.model_key, rec, saved, item.confidence, floor_g, samples
    )?;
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

    #[test]
    fn render_grouped_report_prints_savings_and_totals() {
        let mut store = TelemetryStore::default();
        let id: AccountId = "claude-main".parse().expect("id");
        let now = Utc::now();
        let mut ses = SessionTelemetrySummary {
            session_id: "ses-1".to_owned(),
            model: Some("claude-opus-5-5".to_owned()),
            reported_cost_usd: Some(0.50),
            ..SessionTelemetrySummary::default()
        };
        ses.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 10_000,
                cache_read: 500_000,
                cache_write_5m: 50_000,
                output: 5_000,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 80_000,
                context_window: Some(1_000_000),
            }),
        );
        store.record_session_snapshot(&id, ProviderKind::Claude, &ses, now);
        store.record_compaction_event(CompactionEventRecord {
            timestamp: now,
            account_id: id,
            provider: ProviderKind::Claude,
            model: Some("claude-opus-5-5".to_owned()),
            session_id: "ses-1".to_owned(),
            mode: AutocompactMode::Adaptive,
            context_tokens: 80_000,
            context_window: Some(1_000_000),
            decision: "triggered".to_owned(),
            expected_delta_units: 60_000.0,
            estimated_savings_usd: Some(0.24),
            break_even_turns: Some(4.0),
            cache_cold: false,
            external_triggered: true,
        });

        let mut buf = Vec::new();
        render_grouped_report(
            &store,
            toly_store::TelemetryGroupBy::Provider,
            &toly_store::AutocompactSettings::default(),
            false,
            &mut buf,
        )
        .expect("render");
        let text = String::from_utf8(buf).expect("utf8");
        assert!(text.contains("claude"), "{text}");
        assert!(text.contains("TOTAL"), "{text}");
        assert!(text.contains("2.09"), "{text}");
    }
}

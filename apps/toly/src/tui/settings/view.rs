//! Drawing the settings screen inside the 80x24 minimum.

use super::{CalibrationPreviewState, Chooser, Preferences, SettingsState, Tab};
use crate::tui::theme::Theme;
use crate::tui::view::{choice_line, panel, render_footer, render_keys, wrapped_line_count};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};
use toly_core::{
    BrtSimulation, CalibrationConfidence, CalibrationRecommendation, ModelTelemetryProfile,
    ProviderKind,
};

/// Left gutter width reserved for Y-axis labels + spine in the Token Economy charts.
const Y_AXIS_WIDTH: u16 = 8;
/// Eighths-block glyphs from bottom-anchored 1/8 to full cell.
const UP_EIGHTHS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
/// Minimum fraction of `max_pos` reserved for the negative savings scale when costs exist.
const MIN_NEG_SCALE_RATIO: f64 = 0.22;

/// Minimum width of the left column to include the `flr/g` column in the calibration table.
const WIDE_CAL_TABLE_WIDTH: u16 = 46;
/// Minimum width of the left column to expand abbreviated headers and badges in the calibration table.
const FULL_CAL_TABLE_WIDTH: u16 = 78;
/// Minimum body height needed to render the calibration table below the primary rows.
const MIN_CAL_TABLE_HEIGHT: u16 = 11;
/// Minimum turns simulated in the synchronized Figura 5 charts.
const MIN_SIM_TURNS: usize = 40;
/// Maximum turns simulated when extending the horizon to capture the net-gain point.
const MAX_SIM_TURNS: usize = 240;
/// Extra spacing after the net-gain crossover turn (numerator / denominator = 1.25x).
const GAIN_TAIL_NUM: usize = 5;
const GAIN_TAIL_DEN: usize = 4;
/// Minimum extra turns rendered after the net-gain crossover turn.
const MIN_GAIN_TAIL_TURNS: usize = 10;
/// Step size for rounding the adaptive turn horizon.
const SIM_TURN_STEP: usize = 10;

/// Rows of the answer to a choice.
const NOTICE_ROWS: u16 = 2;
/// Rows of the warning about older accounts.
const WARNING_ROWS: u16 = 1;
/// Rows of the rule above the footer and the footer.
const BOTTOM_ROWS: u16 = 2;
/// Minimum columns of the name of a setting.
const NAME_WIDTH: usize = 20;
/// Minimum gap in columns between a setting name and its value.
const NAME_VALUE_GAP: usize = 1;

/// Every key of the screen.
const KEYS: &[(&str, &str)] = &[
    ("tab, left/right", "next or previous tab"),
    ("j k, up/down", "select a setting"),
    ("enter", "list its values"),
    ("? or esc", "close this help"),
    ("q or esc", "back"),
    ("ctrl+c", "quit"),
];

struct CalibrationCols {
    full_labels: bool,
    show_flr_g: bool,
    model_w: usize,
    trigger_w: usize,
    save_w: usize,
    conf_w: usize,
    flr_w: usize,
}

impl CalibrationCols {
    fn for_width(width: u16) -> Self {
        let full_labels = width >= FULL_CAL_TABLE_WIDTH;
        let show_flr_g = width >= WIDE_CAL_TABLE_WIDTH;
        let (trigger_w, save_w, conf_w, flr_w, fixed_cols, max_model_w) = if full_labels {
            (19, 7, 10, 14, 54, 40)
        } else if show_flr_g {
            (9, 5, 4, 10, 32, 28)
        } else {
            (9, 5, 4, 0, 21, 28)
        };
        let model_w = usize::from(width)
            .saturating_sub(fixed_cols)
            .clamp(13, max_model_w);
        Self {
            full_labels,
            show_flr_g,
            model_w,
            trigger_w,
            save_w,
            conf_w,
            flr_w,
        }
    }

    fn header(&self) -> String {
        if self.full_labels {
            format!(
                "{:<model_w$} {:<trigger_w$} {:>save_w$} {:>conf_w$} {:>flr_w$}",
                "model",
                "trigger (warm/cold)",
                "est save",
                "confidence",
                "floor / growth",
                model_w = self.model_w,
                trigger_w = self.trigger_w,
                save_w = self.save_w,
                conf_w = self.conf_w,
                flr_w = self.flr_w,
            )
        } else if self.show_flr_g {
            format!(
                "{:<model_w$} {:<trigger_w$} {:>save_w$} {:>conf_w$} {:>9}",
                "model",
                "trig w/c",
                "save",
                "conf",
                "flr/grow",
                model_w = self.model_w,
                trigger_w = self.trigger_w,
                save_w = self.save_w,
                conf_w = self.conf_w,
            )
        } else {
            format!(
                "{:<model_w$} {:<trigger_w$} {:>save_w$} {:>conf_w$}",
                "model",
                "trig w/c",
                "save",
                "conf",
                model_w = self.model_w,
                trigger_w = self.trigger_w,
                save_w = self.save_w,
                conf_w = self.conf_w,
            )
        }
    }
}

/// Everything one frame of the settings screen is drawn from.
pub(in crate::tui) struct SettingsFrame<'a> {
    pub(in crate::tui) state: &'a SettingsState,
    pub(in crate::tui) theme: &'a Theme,
}

impl SettingsFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let block =
            panel(" Settings ".to_owned(), true, self.theme).border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [tabs, _, body, warning, notice, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(WARNING_ROWS),
            Constraint::Length(NOTICE_ROWS),
            Constraint::Length(BOTTOM_ROWS),
        ])
        .areas(inner);
        let padded = |area: Rect| {
            Rect::new(
                area.x + 2,
                area.y,
                area.width.saturating_sub(3),
                area.height,
            )
        };
        frame.render_widget(Paragraph::new(self.tab_line()), padded(tabs));
        if let Some(preferences) = &self.state.preferences {
            let body_area = padded(body);
            let lines = self.state.chooser.as_ref().map_or_else(
                || {
                    self.setting_lines(
                        preferences,
                        usize::from(body.height),
                        usize::from(body_area.width),
                    )
                },
                |chooser| {
                    self.chooser_lines(
                        chooser,
                        preferences,
                        usize::from(body.height),
                        usize::from(body_area.width),
                    )
                },
            );
            let show_cal_table = self.state.tab == Tab::Autocompact
                && !self.state.autocompact_advanced
                && self.state.chooser.is_none()
                && body_area.height >= MIN_CAL_TABLE_HEIGHT;
            if show_cal_table {
                let wrapped = wrapped_line_count(&lines, body_area.width);
                let list_rows = u16::try_from(wrapped)
                    .unwrap_or(body_area.height)
                    .min(body_area.height.saturating_sub(5));
                let [list_area, table_area] =
                    Layout::vertical([Constraint::Length(list_rows), Constraint::Min(5)])
                        .areas(body_area);
                frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), list_area);
                self.render_calibration_table(frame, table_area, preferences);
            } else {
                frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body_area);
            }
            if preferences.older_accounts > 0 {
                let accounts = match preferences.older_accounts {
                    1 => "1 account shares".to_owned(),
                    count => format!("{count} accounts share"),
                };
                let line = Line::styled(
                    format!("! {accounts} as when added: see /doctor"),
                    self.theme.warn(),
                );
                frame.render_widget(Paragraph::new(line), padded(warning));
            }
        }
        if let Some(text) = &self.state.notice {
            let paragraph = Paragraph::new(Line::styled(text.clone(), self.theme.ink()))
                .wrap(Wrap { trim: true });
            frame.render_widget(paragraph, padded(notice));
        }
        let keys: &[(&str, &str)] = if self.state.chooser.is_some() {
            &[("j/k", "choose"), ("enter", "save"), ("esc", "cancel")]
        } else {
            &[
                ("tab", "next"),
                ("enter", "change"),
                ("?", "help"),
                ("esc", "back"),
            ]
        };
        render_footer(frame, bottom, keys, self.theme);
        if self.state.help {
            render_keys(frame, area, KEYS, self.theme);
        } else if let Some(modal) = &self.state.calibration_preview
            && let Some(preferences) = &self.state.preferences
        {
            self.render_calibration_preview_modal(frame, area, preferences, modal);
        } else if self.state.preview_modal
            && let Some(preferences) = &self.state.preferences
        {
            self.render_preview_modal(frame, area, preferences);
        }
    }

    fn tab_line(&self) -> Line<'static> {
        let spans: Vec<_> = Tab::ALL
            .into_iter()
            .flat_map(|tab| {
                let span = if self.state.tab == tab {
                    Span::styled(format!("[{}]", tab.name()), self.theme.heading())
                } else {
                    Span::styled(format!(" {} ", tab.name()), self.theme.muted())
                };
                [span, Span::raw("  ")]
            })
            .collect();
        Line::from(spans)
    }

    fn setting_lines(
        &self,
        preferences: &Preferences,
        body_height: usize,
        list_width: usize,
    ) -> Vec<Line<'static>> {
        let settings = self.state.visible_settings();
        let hint_line = settings
            .get(self.state.line)
            .map(|setting| Line::styled(setting.hint(Some(preferences)), self.theme.muted()));
        let hint_rows = hint_line
            .as_ref()
            .map_or(0, |line| 1 + wrapped_rows(line, list_width));
        let visible_rows = body_height.saturating_sub(hint_rows).max(1);
        let pairs: Vec<(String, String)> = settings
            .iter()
            .map(|setting| {
                (
                    setting.name(Some(preferences)),
                    self.state.setting_value(*setting, preferences),
                )
            })
            .collect();
        let name_width = pairs
            .iter()
            .map(|(name, _)| name.chars().count().saturating_add(NAME_VALUE_GAP))
            .max()
            .unwrap_or(NAME_WIDTH)
            .max(NAME_WIDTH);
        let rendered: Vec<(Line<'static>, usize)> = pairs
            .into_iter()
            .enumerate()
            .map(|(at, (name, value))| {
                let selected = at == self.state.line;
                let text = format!("{name:<name_width$}{value}");
                let mut line = choice_line(self.theme, selected, &text);
                if !selected && SettingsState::is_setting_inactive(settings[at], preferences) {
                    line = line.style(self.theme.muted());
                }
                let rows = wrapped_rows(&line, list_width);
                (line, rows)
            })
            .collect();
        let mut lines = visible_window(rendered, self.state.line, visible_rows, self.theme);
        if let Some(hint) = hint_line {
            lines.push(Line::raw(""));
            lines.push(hint);
        }
        lines
    }

    fn chooser_lines(
        &self,
        chooser: &Chooser,
        preferences: &Preferences,
        body_height: usize,
        list_width: usize,
    ) -> Vec<Line<'static>> {
        let heading = Line::styled(
            chooser.setting.name(Some(preferences)).trim().to_owned(),
            self.theme.heading(),
        );
        let hint_line = Line::styled(chooser.setting.hint(Some(preferences)), self.theme.muted());
        let overhead =
            1 + wrapped_rows(&heading, list_width) + 1 + wrapped_rows(&hint_line, list_width);
        let visible_rows = body_height.saturating_sub(overhead).max(1);
        let rendered: Vec<(Line<'static>, usize)> = chooser
            .choices
            .iter()
            .enumerate()
            .map(|(at, (label, _, in_force))| {
                let now = if *in_force { "  (now)" } else { "" };
                let line = choice_line(self.theme, at == chooser.cursor, &format!("{label}{now}"));
                let rows = wrapped_rows(&line, list_width);
                (line, rows)
            })
            .collect();
        let mut lines = vec![heading, Line::raw("")];
        lines.extend(visible_window(
            rendered,
            chooser.cursor,
            visible_rows,
            self.theme,
        ));
        lines.push(Line::raw(""));
        lines.push(hint_line);
        lines
    }

    fn render_calibration_table(&self, frame: &mut Frame<'_>, area: Rect, now: &Preferences) {
        if area.height < 3 || area.width < 20 {
            return;
        }
        let cols = CalibrationCols::for_width(area.width);
        let selected_key = self.state.selected_model_key(now);
        let mut lines = vec![
            Line::styled("─".repeat(usize::from(area.width)), self.theme.line()),
            Line::styled(cols.header(), self.theme.muted()),
        ];
        if now.calibration_reports.is_empty() {
            lines.push(Line::styled(
                "No session logs calibrated yet; select [auto-calibrate] to preview before saving.",
                self.theme.muted(),
            ));
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
            return;
        }
        let max_rows = usize::from(area.height.saturating_sub(2));
        for report in now.calibration_reports.iter().take(max_rows) {
            let is_selected = report.model_key == selected_key;
            let model_col = compact_model_label(&report.model_key, cols.model_w);
            let l_star_col = match report.recommendation {
                CalibrationRecommendation::Adaptive {
                    warm_trigger_tokens,
                    cold_trigger_tokens,
                } => format!(
                    "{}k/{}k",
                    warm_trigger_tokens / 1_000,
                    cold_trigger_tokens / 1_000
                ),
                CalibrationRecommendation::KeepNative { reason } => reason.short_label().to_owned(),
            };
            let save_col = if report.replay.replayed_sessions > 0 {
                format!("{:+.0}%", report.replay.savings_pct)
            } else {
                "-".to_owned()
            };
            let (conf_badge, conf_style) = match report.confidence {
                CalibrationConfidence::High => (
                    if cols.full_labels { "high" } else { "HI" },
                    self.theme.leaf(),
                ),
                CalibrationConfidence::Medium => (
                    if cols.full_labels { "medium" } else { "MD" },
                    self.theme.warn(),
                ),
                CalibrationConfidence::Low => (
                    if cols.full_labels { "low" } else { "LO" },
                    self.theme.muted(),
                ),
            };
            let base_style = if is_selected {
                self.theme.heading()
            } else {
                self.theme.ink()
            };
            let mut spans = vec![
                Span::styled(format!("{model_col:<w$} ", w = cols.model_w), base_style),
                Span::styled(format!("{l_star_col:<w$} ", w = cols.trigger_w), base_style),
                Span::styled(
                    format!("{save_col:>w$} ", w = cols.save_w),
                    if report.replay.savings_pct > 0.0 {
                        self.theme.leaf()
                    } else {
                        self.theme.muted()
                    },
                ),
                Span::styled(format!("{conf_badge:>w$}", w = cols.conf_w), conf_style),
            ];
            if cols.show_flr_g {
                let flr_g = if cols.full_labels {
                    format!(
                        " {:>13}",
                        format!(
                            "{}k / {:.1}k",
                            report.metrics.effective_floor_tokens / 1_000,
                            report.metrics.growth_per_turn_median / 1_000.0
                        )
                    )
                } else {
                    format!(
                        " {:>4}k/{:.1}k",
                        report.metrics.effective_floor_tokens / 1_000,
                        report.metrics.growth_per_turn_median / 1_000.0
                    )
                };
                spans.push(Span::styled(flr_g, self.theme.muted()));
            }
            lines.push(Line::from(spans));
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn resolve_autocompact_sim(
        &self,
        now: &Preferences,
    ) -> (
        String,
        ModelTelemetryProfile,
        bool,
        Option<(u64, u64)>,
        BrtSimulation,
    ) {
        let (model_key, autocompact) = self.state.preview_autocompact(now);
        let (provider, model_name) = match model_key.split_once('/') {
            Some((prov, model)) => (
                prov.parse::<ProviderKind>().unwrap_or(ProviderKind::Claude),
                model,
            ),
            None => (ProviderKind::Claude, model_key.as_str()),
        };
        let (profile, used_observed) = autocompact.resolve_model_profile_with_observed(
            provider,
            Some(model_name),
            now.observed_models.get(&model_key),
        );
        let eff_mode = autocompact
            .model_mode(provider, Some(model_name))
            .or_else(|| autocompact.providers.get(&provider).copied())
            .unwrap_or(autocompact.mode);
        let observed = observed_sim_params(now, &model_key);
        let sim = adaptive_brt_sim(&profile, eff_mode, observed);
        (model_name.to_owned(), profile, used_observed, observed, sim)
    }

    #[allow(clippy::too_many_lines)]
    fn render_calibration_preview_modal(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        now: &Preferences,
        modal_state: &CalibrationPreviewState,
    ) {
        let modal_w = (area.width.saturating_mul(9) / 10)
            .max(area.width.min(72))
            .min(area.width);
        let modal_h = (area.height.saturating_mul(9) / 10)
            .max(area.height.min(20))
            .min(area.height);
        let modal = Rect::new(
            area.x + area.width.saturating_sub(modal_w) / 2,
            area.y + area.height.saturating_sub(modal_h) / 2,
            modal_w,
            modal_h,
        );
        frame.render_widget(Clear, modal);
        let block = panel(
            " Calibration Preview (unsaved) ".to_owned(),
            true,
            self.theme,
        )
        .border_style(self.theme.line());
        let inner = block.inner(modal);
        frame.render_widget(block, modal);
        if inner.height < 8 || inner.width < 30 {
            return;
        }
        let pad = Rect::new(
            inner.x + 1,
            inner.y,
            inner.width.saturating_sub(2),
            inner.height,
        );
        let consequences = now.preview_calibration();
        let outcome = consequences.outcome;
        let header_lines = vec![
            Line::from(vec![
                Span::styled(
                    format!("Preset: {}  ", outcome.preset),
                    self.theme.heading(),
                ),
                Span::raw(format!(
                    "{} calibrated, {} native, {} stale cleared, {} manual kept",
                    outcome.adaptive_models_applied,
                    outcome.native_models_kept,
                    outcome.stale_overrides_cleared,
                    outcome.manual_overrides_preserved,
                )),
            ]),
            Line::styled(
                "High -> adaptive; medium/low -> observe. Manual overrides stay unchanged.",
                self.theme.muted(),
            ),
        ];

        let mut body_lines = Vec::new();
        if consequences.rows.is_empty() {
            body_lines.push(Line::styled(
                "No local session logs found to calibrate yet.",
                self.theme.ink(),
            ));
            body_lines.push(Line::styled(
                "Saving now will only record the preset and calibration timestamp; run a few turns first for per-model triggers.",
                self.theme.muted(),
            ));
        } else {
            for row in &consequences.rows {
                let style = if row.preserved_manual {
                    self.theme.muted()
                } else {
                    self.theme.ink()
                };
                body_lines.push(Line::from(vec![
                    Span::styled(row.model_key.clone(), self.theme.heading()),
                    Span::styled(format!("  [{}]", row.impact), self.theme.muted()),
                ]));
                body_lines.push(Line::styled(format!("  {}", row.summary), style));
            }
        }

        let [hdr_area, _, list_area, action_area, footer_area] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(2),
            Constraint::Length(2),
        ])
        .areas(pad);

        frame.render_widget(
            Paragraph::new(header_lines).wrap(Wrap { trim: true }),
            hdr_area,
        );
        let total_rows = wrapped_line_count(&body_lines, list_area.width);
        let list_paragraph = Paragraph::new(body_lines).wrap(Wrap { trim: false });
        let max_scroll = total_rows.saturating_sub(usize::from(list_area.height));
        self.state.calibration_max_scroll.set(Some(max_scroll));
        let scroll = u16::try_from(modal_state.scroll.min(max_scroll)).unwrap_or(u16::MAX);
        frame.render_widget(list_paragraph.scroll((scroll, 0)), list_area);

        let cancel_span = if modal_state.confirm {
            Span::styled("  Cancel  ", self.theme.muted())
        } else {
            Span::styled(" > Cancel ", self.theme.selected())
        };
        let apply_span = if modal_state.confirm {
            Span::styled(" > Save calibration ", self.theme.selected())
        } else {
            Span::styled("  Save calibration  ", self.theme.muted())
        };
        let scroll_note = if max_scroll > 0 {
            format!("  (rows {}/{})", scroll + 1, max_scroll + 1)
        } else {
            String::new()
        };
        let actions = vec![
            Line::styled(
                format!("Nothing has been written to config.toml yet.{scroll_note}"),
                self.theme.muted(),
            ),
            Line::from(vec![cancel_span, Span::raw("   "), apply_span]),
        ];
        frame.render_widget(Paragraph::new(actions), action_area);
        render_footer(
            frame,
            footer_area,
            &[
                ("j/k", "scroll"),
                ("tab/←→", "choose"),
                ("enter", "confirm"),
                ("esc", "cancel"),
            ],
            self.theme,
        );
    }

    fn render_preview_modal(&self, frame: &mut Frame<'_>, area: Rect, now: &Preferences) {
        let modal_w = (area.width.saturating_mul(9) / 10)
            .max(area.width.min(72))
            .min(area.width);
        let modal_h = (area.height.saturating_mul(9) / 10)
            .max(area.height.min(20))
            .min(area.height);
        let modal = Rect::new(
            area.x + area.width.saturating_sub(modal_w) / 2,
            area.y + area.height.saturating_sub(modal_h) / 2,
            modal_w,
            modal_h,
        );
        frame.render_widget(Clear, modal);
        let block =
            panel(" Token Economy ".to_owned(), true, self.theme).border_style(self.theme.line());
        let inner = block.inner(modal);
        frame.render_widget(block, modal);
        if inner.height < 8 || inner.width < 30 {
            return;
        }
        let pad = Rect::new(
            inner.x + 1,
            inner.y,
            inner.width.saturating_sub(2),
            inner.height,
        );
        let (model_name, profile, used_observed, observed_sim_params, sim) =
            self.resolve_autocompact_sim(now);
        let header_lines = preview_header_lines(
            &model_name,
            &profile,
            used_observed,
            observed_sim_params,
            &sim,
            self.theme,
        );
        let legend = Line::from(vec![
            Span::styled("█ context  ", self.theme.accent()),
            Span::styled("█ compact  ", self.theme.warn()),
            Span::styled("╌ no compact  ", self.theme.muted()),
            Span::styled("│  ", self.theme.line()),
            Span::styled("█ net savings (+)  ", self.theme.leaf()),
            Span::styled("▀ cost (-)", self.theme.danger()),
        ]);
        let [hdr_area, legend_area, body_area, footer_area] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Min(9),
            Constraint::Length(2),
        ])
        .areas(pad);
        frame.render_widget(
            Paragraph::new(header_lines).wrap(Wrap { trim: true }),
            hdr_area,
        );
        frame.render_widget(Paragraph::new(legend), legend_area);
        let [ctx_area, sep_area, savings_area] = Layout::vertical([
            Constraint::Percentage(52),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(body_area);
        self.render_sawtooth_chart(frame, ctx_area, &sim);
        render_chart_divider(frame.buffer_mut(), sep_area, self.theme);
        self.render_diverging_savings_chart(frame, savings_area, &sim);
        render_footer(
            frame,
            footer_area,
            &[("←→", "model"), ("esc / enter", "close")],
            self.theme,
        );
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn render_diverging_savings_chart(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        sim: &BrtSimulation,
    ) {
        if sim.compaction_count == 0 {
            let top = area.y + area.height / 2;
            let msg_area = Rect::new(area.x, top, area.width, 1);
            frame.render_widget(
                Paragraph::new(Line::styled(
                    format!(
                        "No compaction in {} turns — context stays below threshold.",
                        sim.turns.len()
                    ),
                    self.theme.muted(),
                ))
                .centered(),
                msg_area,
            );
            return;
        }
        if area.height < 5 || area.width <= Y_AXIS_WIDTH + 4 || sim.turns.is_empty() {
            return;
        }
        let plot_h = area.height.saturating_sub(1);
        let plot_w = area.width.saturating_sub(Y_AXIS_WIDTH);
        let plot = Rect::new(area.x + Y_AXIS_WIDTH, area.y, plot_w, plot_h);

        let deltas: Vec<f64> = sim
            .turns
            .iter()
            .map(|pt| pt.base_cum_k_eq - pt.compact_cum_k_eq)
            .collect();
        let max_pos = deltas.iter().copied().fold(1.0_f64, f64::max).ceil();
        let max_neg = deltas
            .iter()
            .map(|d| (-d).max(0.0))
            .fold(0.0_f64, f64::max)
            .ceil();
        let has_neg = max_neg > 0.0;
        let neg_scale = if has_neg {
            max_neg.max((max_pos * MIN_NEG_SCALE_RATIO).ceil())
        } else {
            1.0
        };

        let zero_row = if !has_neg || plot.height < 4 {
            plot.y + plot.height.saturating_sub(1)
        } else {
            let usable = plot.height.saturating_sub(1);
            let min_down = 2.min(usable / 2);
            let max_down = usable.saturating_sub(2).max(min_down);
            let raw_down = ((neg_scale / (max_pos + neg_scale)) * f64::from(usable)).round() as u16;
            let down = raw_down.clamp(min_down, max_down);
            plot.y + usable - down
        };
        let bot_row = plot.y + plot.height.saturating_sub(1);

        let buf = frame.buffer_mut();
        let tick_rows: &[u16] = if has_neg && zero_row < bot_row {
            &[plot.y, zero_row, bot_row]
        } else {
            &[plot.y, zero_row]
        };
        draw_y_axis_spine(buf, area.x, plot.y, plot.height, tick_rows, self.theme);
        draw_y_axis_label(buf, area.x, plot.y, &format!("+{max_pos:.0}k"), self.theme);
        draw_y_axis_label(buf, area.x, zero_row, "0", self.theme);
        if has_neg && zero_row < bot_row {
            draw_y_axis_label(
                buf,
                area.x,
                bot_row,
                &format!("-{neg_scale:.0}k"),
                self.theme,
            );
        }

        let up_rows = usize::from(zero_row.saturating_sub(plot.y));
        let down_rows = usize::from((plot.y + plot.height).saturating_sub(zero_row + 1));
        for col in 0..plot.width {
            buf.set_stringn(plot.x + col, zero_row, "─", 1, self.theme.line());
        }
        for (col, idx) in turn_column_slots(plot.width, deltas.len()) {
            let val = deltas[idx];
            let x = plot.x + col;
            if val > 0.0 && up_rows > 0 {
                draw_up_eighths(
                    buf,
                    x,
                    zero_row - 1,
                    up_rows,
                    val / max_pos,
                    self.theme.leaf(),
                );
            } else if val < 0.0 && down_rows > 0 {
                draw_down_blocks(
                    buf,
                    x,
                    zero_row + 1,
                    down_rows,
                    (-val) / neg_scale,
                    self.theme.danger(),
                );
            }
        }
        render_turn_x_axis(buf, plot, area.y + plot_h, sim.turns.len(), self.theme);
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn render_sawtooth_chart(&self, frame: &mut Frame<'_>, area: Rect, sim: &BrtSimulation) {
        if area.height < 4 || area.width <= Y_AXIS_WIDTH + 4 || sim.turns.is_empty() {
            return;
        }
        let plot_w = area.width.saturating_sub(Y_AXIS_WIDTH);
        let plot = Rect::new(area.x + Y_AXIS_WIDTH, area.y, plot_w, area.height);

        let mut max_y = sim
            .turns
            .iter()
            .map(|pt| pt.base_ctx_k.max(pt.compact_ctx_k))
            .fold(40.0_f64, f64::max);
        let cliff_k = sim.cliff_k.filter(|&c| c <= max_y * 1.4);
        if let Some(c) = cliff_k {
            max_y = max_y.max(c * 1.05);
        }
        let top_y = (max_y * 1.08).ceil();
        let mid_y = top_y / 2.0;
        let mid_row = plot.y + plot.height / 2;
        let bot_row = plot.y + plot.height.saturating_sub(1);

        let buf = frame.buffer_mut();
        draw_y_axis_spine(
            buf,
            area.x,
            plot.y,
            plot.height,
            &[plot.y, mid_row, bot_row],
            self.theme,
        );
        draw_y_axis_label(buf, area.x, plot.y, &format!("{top_y:.0}k"), self.theme);
        draw_y_axis_label(buf, area.x, mid_row, &format!("{mid_y:.0}k"), self.theme);
        draw_y_axis_label(buf, area.x, bot_row, "0k", self.theme);

        let rows = usize::from(plot.height);
        let cliff_row = cliff_k.map(|c| {
            let from_bottom = ((c / top_y) * (rows as f64 - 1.0)).round() as u16;
            plot.y + plot.height.saturating_sub(1 + from_bottom)
        });
        if let Some(cy) = cliff_row {
            for col in 0..plot.width {
                buf.set_stringn(plot.x + col, cy, "┈", 1, self.theme.warn());
            }
        }
        if sim.compaction_count > 0 {
            for col in 0..plot.width {
                let idx = (usize::from(col) * sim.turns.len()) / usize::from(plot.width.max(1));
                let pt = &sim.turns[idx.min(sim.turns.len() - 1)];
                let base_from_bottom =
                    ((pt.base_ctx_k / top_y) * (rows as f64 - 1.0)).round() as u16;
                let base_y = plot.y + plot.height.saturating_sub(1 + base_from_bottom);
                buf.set_stringn(plot.x + col, base_y, "╌", 1, self.theme.muted());
            }
        }
        for (col, idx) in turn_column_slots(plot.width, sim.turns.len()) {
            let pt = &sim.turns[idx];
            let style = if pt.compacted {
                self.theme.warn()
            } else {
                self.theme.accent()
            };
            draw_up_eighths(
                buf,
                plot.x + col,
                bot_row,
                rows,
                pt.compact_ctx_k / top_y,
                style,
            );
        }
        if let (Some(cy), Some(ck)) = (cliff_row, cliff_k)
            && plot.width >= 20
        {
            let tag = format!(" cliff {ck:.0}k");
            let tag_w = tag.len() as u16;
            buf.set_stringn(
                plot.x + plot.width.saturating_sub(tag_w),
                cy,
                tag,
                usize::from(tag_w),
                self.theme.warn(),
            );
        }
    }
}

fn turn_column_slots(plot_width: u16, turns: usize) -> Vec<(u16, usize)> {
    let w = usize::from(plot_width);
    if w == 0 || turns == 0 {
        return Vec::new();
    }
    if w >= turns * 2 {
        (0..turns)
            .map(|idx| (u16::try_from((idx * w) / turns).unwrap_or(plot_width), idx))
            .collect()
    } else {
        (0..w)
            .map(|col| {
                (
                    u16::try_from(col).unwrap_or(plot_width),
                    ((col * turns) / w).min(turns - 1),
                )
            })
            .collect()
    }
}

fn draw_y_axis_spine(
    buf: &mut ratatui::buffer::Buffer,
    label_x: u16,
    top_y: u16,
    height: u16,
    tick_rows: &[u16],
    theme: &Theme,
) {
    let spine_x = label_x + Y_AXIS_WIDTH.saturating_sub(1);
    for dy in 0..height {
        let y = top_y + dy;
        let glyph = if tick_rows.contains(&y) { "┤" } else { "│" };
        buf.set_stringn(spine_x, y, glyph, 1, theme.line());
    }
}

fn draw_y_axis_label(
    buf: &mut ratatui::buffer::Buffer,
    label_x: u16,
    y: u16,
    text: &str,
    theme: &Theme,
) {
    let max_w = usize::from(Y_AXIS_WIDTH.saturating_sub(1));
    let padded = format!("{text:>max_w$}");
    buf.set_stringn(label_x, y, padded, max_w, theme.muted());
}

fn render_chart_divider(buf: &mut ratatui::buffer::Buffer, area: Rect, theme: &Theme) {
    if area.height == 0 || area.width <= Y_AXIS_WIDTH {
        return;
    }
    let spine_x = area.x + Y_AXIS_WIDTH.saturating_sub(1);
    buf.set_stringn(spine_x, area.y, "│", 1, theme.line());
    let rule_w = usize::from(area.width.saturating_sub(Y_AXIS_WIDTH));
    buf.set_stringn(
        area.x + Y_AXIS_WIDTH,
        area.y,
        "╌".repeat(rule_w),
        rule_w,
        theme.line(),
    );
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn draw_up_eighths(
    buf: &mut ratatui::buffer::Buffer,
    x: u16,
    bottom_y: u16,
    max_rows: usize,
    ratio: f64,
    style: ratatui::style::Style,
) {
    if max_rows == 0 || ratio <= 0.0 {
        return;
    }
    let total_eighths = ((ratio.clamp(0.0, 1.0)) * (max_rows as f64 * 8.0)).round() as usize;
    if total_eighths == 0 {
        return;
    }
    let full = total_eighths / 8;
    let rem = total_eighths % 8;
    for r in 0..full.min(max_rows) {
        buf.set_stringn(x, bottom_y - r as u16, "█", 1, style);
    }
    if rem > 0 && full < max_rows {
        buf.set_stringn(x, bottom_y - full as u16, UP_EIGHTHS[rem - 1], 1, style);
    }
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn draw_down_blocks(
    buf: &mut ratatui::buffer::Buffer,
    x: u16,
    top_y: u16,
    max_rows: usize,
    ratio: f64,
    style: ratatui::style::Style,
) {
    if max_rows == 0 || ratio <= 0.0 {
        return;
    }
    let total_eighths = ((ratio.clamp(0.0, 1.0)) * (max_rows as f64 * 8.0))
        .round()
        .max(1.0) as usize;
    let full = total_eighths / 8;
    let rem = total_eighths % 8;
    for r in 0..full.min(max_rows) {
        buf.set_stringn(x, top_y + r as u16, "█", 1, style);
    }
    if rem > 0 && full < max_rows {
        let glyph = if rem <= 2 { "▔" } else { "▀" };
        buf.set_stringn(x, top_y + full as u16, glyph, 1, style);
    }
}

fn adaptive_brt_sim(
    profile: &ModelTelemetryProfile,
    mode: toly_core::AutocompactMode,
    observed: Option<(u64, u64)>,
) -> BrtSimulation {
    let run = |turns: usize| match observed {
        Some((floor, growth)) => profile.simulate_brt_with(turns, mode, floor, growth),
        None => profile.simulate_brt(turns, mode),
    };
    let probe = run(MAX_SIM_TURNS);
    if probe.cliff_k.is_none() {
        return run(MIN_SIM_TURNS);
    }
    if probe.compaction_count == 0 {
        return probe;
    }
    let mut compacted = false;
    let gain_turn = probe
        .turns
        .iter()
        .enumerate()
        .find_map(|(idx, pt)| {
            if pt.compacted {
                compacted = true;
            }
            (compacted && pt.base_cum_k_eq > pt.compact_cum_k_eq).then_some(idx + 1)
        })
        .unwrap_or(MAX_SIM_TURNS);
    let target = (gain_turn * GAIN_TAIL_NUM / GAIN_TAIL_DEN)
        .max(gain_turn + MIN_GAIN_TAIL_TURNS)
        .div_ceil(SIM_TURN_STEP)
        * SIM_TURN_STEP;
    let turns = target.clamp(MIN_SIM_TURNS, MAX_SIM_TURNS);
    if turns == MAX_SIM_TURNS {
        probe
    } else {
        run(turns)
    }
}

fn render_turn_x_axis(
    buf: &mut ratatui::buffer::Buffer,
    plot: Rect,
    y: u16,
    total_turns: usize,
    theme: &Theme,
) {
    buf.set_stringn(plot.x, y, "t=1", 4, theme.muted());
    if plot.width >= 16 {
        let mid_label = format!("t={}", total_turns / 2);
        let mid_x = plot.x + plot.width / 2;
        buf.set_stringn(
            mid_x.saturating_sub(2),
            y,
            &mid_label,
            mid_label.len(),
            theme.muted(),
        );
    }
    if plot.width >= 8 {
        let end_label = format!("t={total_turns}");
        let end_w = u16::try_from(end_label.len()).unwrap_or(5);
        let end_x = plot.x + plot.width.saturating_sub(end_w);
        buf.set_stringn(end_x, y, &end_label, end_label.len(), theme.muted());
    }
}

fn compact_model_label(key: &str, max_chars: usize) -> String {
    let short = key.replace("claude-", "").replace("gemini-", "gem-");
    let count = short.chars().count();
    if count <= max_chars {
        return short;
    }
    let keep = max_chars.saturating_sub(2);
    let prefix: String = short.chars().take(keep).collect();
    format!("{prefix}..")
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn observed_sim_params(now: &Preferences, model_key: &str) -> Option<(u64, u64)> {
    let report = now
        .calibration_reports
        .iter()
        .find(|report| report.model_key == model_key)?;
    let growth = report.metrics.growth_per_turn_median.round();
    if growth < 1.0 {
        return None;
    }
    let floor = report
        .metrics
        .l_post_median_tokens
        .unwrap_or(report.metrics.effective_floor_tokens);
    Some((floor, growth as u64))
}

#[allow(clippy::cast_precision_loss)]
fn preview_header_lines(
    model_name: &str,
    profile: &ModelTelemetryProfile,
    used_observed: bool,
    observed_sim_params: Option<(u64, u64)>,
    sim: &BrtSimulation,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let source = if observed_sim_params.is_some() || used_observed {
        "from logs"
    } else {
        "simulated"
    };
    let line1 = Line::from(vec![
        Span::styled(model_name.to_owned(), theme.heading()),
        Span::styled(
            format!(
                "  ·  {}k window  ·  {source}  ·  {}",
                profile.context_window / 1_000,
                sim.mode,
            ),
            theme.muted(),
        ),
    ]);
    let line2 = if sim.compaction_count == 0 {
        Line::styled(
            "No compaction in 40 turns (est. save +0%). Use ←/→ to switch model.",
            theme.muted(),
        )
    } else {
        let usd = sim.savings_usd_at_end.map_or_else(String::new, |u| {
            if u >= 0.0 {
                format!(" (-${u:.2})")
            } else {
                format!(" (+${:.2})", u.abs())
            }
        });
        let crossover = sim
            .crossover_turn
            .map_or_else(|| "none".to_owned(), |t| format!("turn {t:.0}"));
        Line::from(vec![
            Span::styled(
                format!("Compacts {}x/40t  ·  Est. savings ", sim.compaction_count),
                theme.muted(),
            ),
            Span::styled(
                format!("{:+.0}%{usd}", sim.savings_pct_at_end),
                if sim.savings_pct_at_end > 0.0 {
                    theme.leaf()
                } else {
                    theme.danger()
                },
            ),
            Span::styled(format!("  ·  Break-even {crossover}"), theme.muted()),
        ])
    };
    vec![line1, line2]
}

/// Estimates how many visual rows `line` occupies when word-wrapped at `width`.
fn wrapped_rows(line: &Line<'_>, width: usize) -> usize {
    if width == 0 {
        return 1;
    }
    let text: String = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    if text.is_empty() {
        return 1;
    }
    let mut rows = 1;
    let mut col = 0;
    for chunk in text.split_inclusive(char::is_whitespace) {
        let len = chunk.chars().count();
        if col > 0 && col + len > width {
            rows += 1;
            col = len;
        } else {
            col += len;
        }
        while col > width {
            rows += 1;
            col -= width;
        }
    }
    rows
}

/// Returns the sub-slice of pre-measured `rendered` lines that fits `visible_rows` around `cursor`,
/// adding `↑ N above` / `↓ N more` indicators when rows are scrolled off-screen.
fn visible_window(
    rendered: Vec<(Line<'static>, usize)>,
    cursor: usize,
    visible_rows: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let total_items = rendered.len();
    if total_items == 0 {
        return Vec::new();
    }
    let total_rows: usize = rendered.iter().map(|(_, r)| *r).sum();
    if total_rows <= visible_rows {
        return rendered.into_iter().map(|(line, _)| line).collect();
    }
    let selected = cursor.min(total_items - 1);
    let mut start = selected;
    let mut used = rendered[selected].1;
    let budget = visible_rows.saturating_sub(1);
    while start > 0 && used + rendered[start - 1].1 + usize::from(start - 1 > 0) <= budget {
        start -= 1;
        used += rendered[start].1;
    }
    let has_top = start > 0;
    let avail = visible_rows.saturating_sub(usize::from(has_top));
    let mut end = start;
    let mut acc = 0usize;
    while end < total_items {
        let rows = rendered[end].1;
        let need_bottom = usize::from(end + 1 < total_items);
        if end > start && acc + rows + need_bottom > avail {
            break;
        }
        acc += rows;
        end += 1;
    }
    let mut out = Vec::new();
    if has_top {
        out.push(Line::styled(format!("  ↑ {start} above"), theme.muted()));
    }
    for (line, _) in rendered.into_iter().skip(start).take(end - start) {
        out.push(line);
    }
    if end < total_items {
        out.push(Line::styled(
            format!("  ↓ {} more", total_items - end),
            theme.muted(),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::settings::{Preferences, SettingsState, Tab};

    #[test]
    fn statusline_settings_keep_gap_between_long_names_and_values() {
        let state = SettingsState {
            tab: Tab::Statusline,
            statusline_advanced: true,
            ..SettingsState::default()
        };
        let theme = Theme::default();
        let frame = SettingsFrame {
            state: &state,
            theme: &theme,
        };
        let prefs = Preferences::of(&toly_store::AppConfig::default());
        let lines = frame.setting_lines(&prefs, 40, 80);
        let rendered: Vec<String> = lines
            .iter()
            .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        let metric_line = rendered
            .iter()
            .find(|line| line.contains("compaction advice style"))
            .expect("compaction advice style line");
        assert!(
            metric_line.contains("compaction advice style "),
            "expected gap after long setting name, got `{metric_line}`"
        );
    }
}

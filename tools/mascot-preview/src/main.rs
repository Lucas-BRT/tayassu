//! Developer preview of the quadrant armadillo. Not shipped to users.

mod scene;
mod still;

use crate::scene::{MAX_ROW, SCENE_COLUMNS, Scene, Stage};
use anyhow::{Context, Result, ensure};
use clap::Parser;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};
use tayassu_mascot::{Appearance, ColorMode, Mascot, Motion};

/// Instant shown by `--still`: the trot has its legs apart and the roll-in is
/// halfway.
const STILL_INSTANT: Duration = Duration::from_millis(700);
/// Key help under the scene.
const KEY_HELP: &str = "r replay roll-in   q quit";

/// Preview the quadrant armadillo.
#[derive(Debug, Parser)]
struct Cli {
    /// Screen to show.
    #[arg(long, value_enum, default_value_t = Scene::Gallery)]
    scene: Scene,
    /// Armadillos in the idle scene.
    #[arg(long, default_value_t = MAX_ROW, value_parser = clap::value_parser!(u8).range(1..=i64::from(MAX_ROW)))]
    count: u8,
    /// Animation level: full, reduced, or off [default: reduced over SSH,
    /// otherwise full].
    #[arg(long)]
    motion: Option<Motion>,
    /// Color mode: truecolor, 256, or none [default: from `NO_COLOR`,
    /// `COLORTERM`, and `TERM`].
    #[arg(long)]
    color: Option<ColorMode>,
    /// Show states in words, without the mascot.
    #[arg(long)]
    text_only: bool,
    /// Print the scene once and exit.
    #[arg(long)]
    still: bool,
    /// Quit by itself after this many seconds.
    #[arg(long, value_name = "SECONDS")]
    exit_after: Option<u64>,
    /// Panic after this many seconds, to check that the terminal is restored.
    #[arg(long, value_name = "SECONDS", hide = true)]
    panic_after: Option<u64>,
}

impl Cli {
    fn mascot(&self) -> Mascot {
        let env = |name: &str| std::env::var_os(name);
        let color = self.color.unwrap_or_else(|| ColorMode::detect(env));
        let appearance = if self.text_only {
            Appearance::TextOnly
        } else {
            Appearance::Armadillo
        };
        Mascot {
            appearance,
            ..Mascot::new(Motion::resolve(self.motion, env), color)
        }
    }
}

fn title(mascot: Mascot) -> String {
    let color = match mascot.color {
        ColorMode::TrueColor => "truecolor",
        ColorMode::Ansi256 => "256",
        ColorMode::Monochrome => "none",
    };
    format!(
        "armadillo preview   motion {}   color {color}",
        mascot.motion
    )
}

/// How a live run ended.
struct Report {
    frames: u64,
    ran: Duration,
}

/// Runs the scene until a quit key or a deadline, drawing only when a key, a
/// resize, or an armadillo changes the picture, and sleeping in between.
fn run(
    terminal: &mut DefaultTerminal,
    stage: &mut Stage,
    title: &str,
    cli: &Cli,
) -> Result<Report> {
    let epoch = Instant::now();
    let exit_at = cli.exit_after.map(Duration::from_secs);
    let panic_at = cli.panic_after.map(Duration::from_secs);
    let mut replayed_at = Duration::ZERO;
    let mut drawn = None;
    let mut frames = 0;
    loop {
        let mut now = epoch.elapsed();
        if exit_at.is_some_and(|at| now >= at) {
            return Ok(Report { frames, ran: now });
        }
        assert!(
            panic_at.is_none_or(|at| now < at),
            "panic requested by --panic-after"
        );
        if stage.next_replay(replayed_at).is_some_and(|at| now >= at) {
            replayed_at = now;
            stage.replay(now);
        }

        let moments = stage.moments(now);
        if drawn.as_ref() != Some(&moments) {
            terminal
                .draw(|frame| {
                    let area = frame.area();
                    stage.render(title, now, frame.buffer_mut());
                    if let Some(bottom) = area.height.checked_sub(1) {
                        frame.buffer_mut().set_stringn(
                            0,
                            bottom,
                            KEY_HELP,
                            usize::from(area.width),
                            Style::new(),
                        );
                    }
                })
                .context("failed to draw the preview")?;
            drawn = Some(moments);
            frames += 1;
        }

        let wake_at = [
            stage.next_change(now).map(|wait| now + wait),
            stage.next_replay(replayed_at),
            exit_at,
            panic_at,
        ]
        .into_iter()
        .flatten()
        .min();
        now = epoch.elapsed();
        let pending = match wake_at {
            Some(at) => event::poll(at.saturating_sub(now)).context("failed to wait for input")?,
            // Nothing will move: block until the user does something.
            None => true,
        };
        if !pending {
            continue;
        }
        match event::read().context("failed to read input")? {
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Char('r') => {
                    replayed_at = epoch.elapsed();
                    stage.replay(replayed_at);
                    drawn = None;
                }
                _ => {}
            },
            Event::Resize(..) => drawn = None,
            _ => {}
        }
    }
    Ok(Report {
        frames,
        ran: epoch.elapsed(),
    })
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let mascot = cli.mascot();
    if cli
        .color
        .is_some_and(|color| color != ColorMode::Monochrome)
    {
        // An explicit flag outranks NO_COLOR, which the backend also obeys.
        crossterm::style::force_color_output(true);
    }
    let mut stage = Stage::new(cli.scene, cli.count, mascot);
    let title = title(mascot);

    if cli.still {
        let mut buffer = Buffer::empty(Rect::new(0, 0, SCENE_COLUMNS, stage.rows()));
        stage.render(&title, STILL_INSTANT, &mut buffer);
        return still::write(&buffer, &mut io::stdout().lock());
    }

    ensure!(
        io::stdout().is_terminal(),
        "the preview needs a terminal; use --still to print the scene once"
    );
    // Also installs a panic hook that restores the terminal.
    let mut terminal = ratatui::try_init()
        .inspect_err(|_| {
            // Setup may have stopped halfway; the setup error is the one to report.
            let _ = ratatui::try_restore();
        })
        .context("failed to set up the terminal")?;
    let outcome = run(&mut terminal, &mut stage, &title, &cli);
    drop(terminal);
    let restored = ratatui::try_restore().context("failed to restore the terminal");
    let report = outcome?;
    restored?;
    writeln!(
        io::stderr(),
        "drew {} frames in {:.1} s",
        report.frames,
        report.ran.as_secs_f64()
    )?;
    Ok(())
}

//! Lending the terminal to a run and taking it back.

use super::view::{FailoverFrame, HandoffFrame};
use super::{FAILOVER_DELAY, Limit, SessionEnd, SessionRecord, seconds_left, stops_failover};
use crate::run::decision::Selection;
use crate::run::handover::HandoverQuestion;
use crate::run::observer::{NoFailover, RunObserver};
use crate::run::paid_usage::PaidQuestion;
use crate::run::routing::RunRequest;
use crate::run::session::INTERRUPTS;
use crate::tui::run::Host;
use crate::tui::terminal::TerminalGuard;
use crate::tui::theme::Theme;
use crate::tui::view::render_backdrop;
use anyhow::{Context, Result};
use chrono::Utc;
use crossterm::event::{self, Event, KeyEventKind};
use ratatui::Frame;
use std::time::{Duration, Instant};
use toly_core::{AccountId, CooldownEntry};
use toly_mascot::Mascot;
use toly_store::RuntimeState;

/// How long the handoff to an agent is shown.
pub(super) const HANDOFF: Duration = Duration::from_millis(400);
/// Time between two frames of an animation that runs its course.
const FRAME: Duration = Duration::from_millis(40);

/// How the screens of a run look.
#[derive(Debug, Clone, Copy)]
pub(in crate::tui) struct Look {
    pub(in crate::tui) theme: Theme,
    pub(in crate::tui) mascot: Mascot,
}

/// A run about to start.
#[derive(Debug, Clone)]
pub(in crate::tui) struct Handoff {
    pub(in crate::tui) asked: String,
    /// The account routing is expected to pick, if one is known.
    pub(in crate::tui) account: Option<AccountId>,
    pub(in crate::tui) request: RunRequest,
}

impl Handoff {
    /// The handoff of `request`, naming the account routing is expected to pick. A run
    /// that measures quota first may choose another one, so none is named for it.
    pub(in crate::tui) fn planned(
        host: &impl Host,
        state: &RuntimeState,
        asked: String,
        request: RunRequest,
    ) -> Self {
        let plan = (!request.require_quota)
            .then(|| {
                let dry_run = RunRequest {
                    dry_run: true,
                    ..request.clone()
                };
                host.plan(&dry_run, state).ok()
            })
            .flatten();
        Self {
            asked,
            account: plan.map(|plan| plan.decision.selection.account.id),
            request,
        }
    }
}

fn draw(
    guard: &mut TerminalGuard,
    theme: &Theme,
    render: impl FnOnce(&mut Frame<'_>),
) -> Result<()> {
    guard
        .terminal
        .draw(|frame| {
            if render_backdrop(frame, theme) {
                render(frame);
            }
        })
        .context("failed to draw TUI frame")?;
    Ok(())
}

/// Forgets what was typed while nothing was there to read it, so that it cannot act.
fn discard_typed_ahead() -> Result<()> {
    while event::poll(Duration::ZERO).context("failed to poll terminal events")? {
        event::read().context("failed to read terminal event")?;
    }
    Ok(())
}

/// Takes the terminal back from a command that had it. `Ctrl-C` is a key again from here
/// on, so a pending signal was meant for that command, not for the interface.
pub(in crate::tui) fn take_back(guard: &mut TerminalGuard) -> Result<()> {
    guard.reclaim()?;
    INTERRUPTS.clear();
    discard_typed_ahead()
}

/// Follows a run, taking the terminal for the time of a failover countdown.
struct Following<'a> {
    guard: &'a mut TerminalGuard,
    look: Look,
    record: SessionRecord,
}

impl Following<'_> {
    /// Waits out the failover delay; `false` if the user stopped it.
    fn countdown(&mut self, next: &Selection) -> Result<bool> {
        let Some(limit) = self.record.limits.last().cloned() else {
            return Ok(true);
        };
        let started = Instant::now();
        while let Some(seconds) = seconds_left(started.elapsed()) {
            let view = FailoverFrame {
                theme: &self.look.theme,
                mascot: self.look.mascot,
                from: &limit,
                to: &next.account,
                now: Utc::now(),
                elapsed: started.elapsed(),
                seconds,
            };
            draw(self.guard, &self.look.theme, |frame| view.render(frame))?;
            let left = FAILOVER_DELAY.saturating_sub(started.elapsed());
            if !event::poll(left.min(FRAME)).context("failed to poll terminal events")? {
                continue;
            }
            if let Event::Key(key) = event::read().context("failed to read terminal event")?
                && key.kind == KeyEventKind::Press
                && stops_failover(key.code, key.modifiers)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl RunObserver for Following<'_> {
    fn launching(&mut self, selection: &Selection) {
        self.record.launched(selection);
    }

    fn rate_limited(&mut self, account: &AccountId, cooldown: &CooldownEntry) {
        self.record.limits.push(Limit {
            account: account.clone(),
            resets_at: cooldown.resets_at,
        });
    }

    fn confirm_failover(&mut self, next: &Selection) -> Result<bool> {
        take_back(self.guard)?;
        let go = self.countdown(next)?;
        if go {
            self.guard.release();
        } else {
            self.record.stopped = true;
        }
        Ok(go)
    }

    /// Nothing is counted down: leaving the questions at no keeps the run where it is.
    fn confirm_handover(&mut self, question: &HandoverQuestion) -> Result<bool> {
        take_back(self.guard)?;
        self.guard.release();
        question.ask()
    }

    /// The question is asked on the shell screen, which the run has anyway.
    fn confirm_paid_usage(&mut self, question: &PaidQuestion) -> Result<bool> {
        take_back(self.guard)?;
        self.guard.release();
        question.ask()
    }

    fn no_failover(&mut self, reason: NoFailover) {
        self.record.no_failover = Some(reason);
    }
}

/// Shows the handoff for a moment. Without animation there is nothing to wait for.
fn hand_off(guard: &mut TerminalGuard, look: Look, handoff: &Handoff) -> Result<()> {
    let Some(account) = &handoff.account else {
        return Ok(());
    };
    if !look.mascot.motion.animates() {
        return Ok(());
    }
    let started = Instant::now();
    while started.elapsed() < HANDOFF {
        let view = HandoffFrame {
            theme: &look.theme,
            mascot: look.mascot,
            asked: &handoff.asked,
            account,
            elapsed: started.elapsed(),
        };
        draw(guard, &look.theme, |frame| view.render(frame))?;
        std::thread::sleep(FRAME);
    }
    Ok(())
}

/// Runs the agent on the shell screen and returns to the interface when it ends.
///
/// # Errors
///
/// Fails only if the terminal cannot be used; a run that fails is reported in the result.
pub(in crate::tui) fn run_session(
    guard: &mut TerminalGuard,
    look: Look,
    host: &mut impl Host,
    handoff: Handoff,
) -> Result<SessionEnd> {
    hand_off(guard, look, &handoff)?;
    guard.release();
    let started = Instant::now();
    let mut following = Following {
        guard: &mut *guard,
        look,
        record: SessionRecord::default(),
    };
    let result = host
        .run_agent(&handoff.request, &mut following)
        .map_err(|error| format!("{error:#}"));
    let record = following.record;
    let took = started.elapsed();
    take_back(guard)?;
    Ok(SessionEnd {
        asked: handoff.asked,
        record,
        result,
        took,
    })
}

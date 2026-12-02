//! Running agents, signing in and following a probe.

use crate::tui::EVENT_POLL_MS;
use crate::tui::accounts::Addition;
use crate::tui::launch::SummaryState;
use crate::tui::launch::flow::{Handoff, Look, run_session, take_back};
use crate::tui::probe::PendingProbe;
use crate::tui::run::Interface;
use crate::tui::run::appearance::SPINNER;
use crate::tui::run::feed::Feed;
use crate::tui::run::host::Host;
use crate::tui::run::screen::{Ended, Screen};
use crate::tui::terminal::TerminalGuard;
use anyhow::Result;
use chrono::{DateTime, Utc};
use toly_core::AccountId;
use toly_store::RuntimeState;

impl Interface {
    /// Shows the progress of a running probe, with a spinner that follows the clock.
    pub(in crate::tui::run) fn show_probe(&mut self, probe: &PendingProbe, now: DateTime<Utc>) {
        let tick =
            usize::try_from(now.timestamp_millis().unsigned_abs() / EVENT_POLL_MS).unwrap_or(0);
        self.status = probe.status_line(SPINNER[tick % SPINNER.len()]);
    }

    /// Runs an agent and shows what became of it, reading its quota again behind that.
    pub(in crate::tui::run) fn launch(
        &mut self,
        guard: &mut TerminalGuard,
        host: &mut impl Host,
        feed: &mut Feed<'_>,
        state: &mut RuntimeState,
        handoff: Handoff,
    ) -> Result<()> {
        let look = Look {
            theme: self.theme,
            mascot: self.mascot,
        };
        let request = handoff.request.clone();
        let end = run_session(guard, look, host, handoff)?;
        feed.reload(state);
        if let Some(account) = end.record.last_account() {
            feed.probe(host, Some(account), state);
        }
        self.status.clear();
        self.ended = Some(Ended {
            end,
            request,
            choice: SummaryState::default(),
        });
        self.screen = Screen::Summary;
        Ok(())
    }

    /// Logs an account in on the shell screen and comes back to the open screen.
    pub(in crate::tui::run) fn sign_in(
        &mut self,
        guard: &mut TerminalGuard,
        host: &mut impl Host,
        feed: &mut Feed<'_>,
        state: &mut RuntimeState,
        account: &AccountId,
    ) -> Result<()> {
        guard.release();
        let result = host.login(account);
        take_back(guard)?;
        feed.reload(state);
        self.after_login(account, &result);
        Ok(())
    }

    /// Adds an account and, if asked, signs it in right away.
    pub(in crate::tui::run) fn add(
        &mut self,
        guard: &mut TerminalGuard,
        host: &mut impl Host,
        feed: &mut Feed<'_>,
        state: &mut RuntimeState,
        addition: Addition,
    ) -> Result<()> {
        let log_in = addition.log_in;
        match host.add_account(addition.account) {
            Ok(account) => {
                self.accounts.added(account.clone());
                if log_in {
                    return self.sign_in(guard, host, feed, state, &account);
                }
                self.accounts
                    .set_notice(format!("Added '{account}'. Press l to log in."));
            }
            Err(error) => self
                .accounts
                .set_notice(format!("Could not add: {error:#}")),
        }
        Ok(())
    }

    fn after_login(&mut self, account: &AccountId, result: &Result<()>) {
        let notice = match result {
            Ok(()) => format!("Logged in '{account}'"),
            Err(error) => format!("Login of '{account}' failed: {error:#}"),
        };
        match self.screen {
            Screen::Accounts => self.accounts.set_notice(notice),
            Screen::Home
            | Screen::Options
            | Screen::DryRun
            | Screen::Summary
            | Screen::Routing
            | Screen::Settings
            | Screen::Doctor
            | Screen::Maintenance
            | Screen::Sessions
            | Screen::Telemetry
            | Screen::Welcome => {
                self.home.set_notice(notice);
            }
        }
    }
}

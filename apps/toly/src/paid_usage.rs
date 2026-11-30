//! Asking before a run goes on at the user's cost.

use anyhow::{Context, Result};
use chrono::Utc;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use std::io::{self, IsTerminal, Write};
use std::time::Duration;
use toly_core::{AccountId, MetricReading, PaidUsageOffer, format_countdown};

/// Longest answer kept; anything longer is not a yes anyway.
const MAX_ANSWER: usize = 8;

/// The paid usage of one account, about to be asked about.
#[derive(Debug, Clone)]
pub(crate) struct PaidQuestion {
    pub(crate) account: AccountId,
    pub(crate) offer: PaidUsageOffer,
}

impl PaidQuestion {
    fn text(&self) -> String {
        let reset = self.offer.resets_at.map_or_else(String::new, |reset| {
            format!(" (back in {})", format_countdown(reset - Utc::now()))
        });
        format!(
            "toly: the plan limit of '{}' is used up{reset}.\n\
             toly: it can go on with paid usage, which costs money. At the last probe, \
             {}. toly cannot cap what the session spends.\n\
             toly: use paid usage? Type y and press Enter [y/N] ",
            self.account,
            reserve_summary(&self.offer.reading)
        )
    }

    /// Asks on the terminal. Without one the answer is no.
    ///
    /// # Errors
    ///
    /// Returns an error if the terminal cannot be read or written.
    pub(crate) fn ask(&self) -> Result<bool> {
        if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
            return Ok(false);
        }
        let mut out = io::stderr();
        write!(out, "{}", self.text())?;
        out.flush()?;
        enable_raw_mode().context("failed to read the answer")?;
        let answer = read_answer(&mut out);
        disable_raw_mode().context("failed to restore the terminal")?;
        writeln!(out)?;
        answer
    }
}

/// What the reserve read, as the middle of a sentence.
fn reserve_summary(reading: &MetricReading) -> String {
    match reading {
        MetricReading::Spend { used, limit } => {
            let limit = limit
                .as_ref()
                .map_or_else(String::new, |limit| format!(" of {limit}"));
            format!("{used}{limit} was spent this month")
        }
        MetricReading::Credits {
            unlimited: true, ..
        } => "its credits had no limit".to_owned(),
        MetricReading::Credits {
            balance: Some(balance),
            ..
        } => format!("its balance was {balance} credits"),
        MetricReading::Credits { balance: None, .. } => "it had credits".to_owned(),
        MetricReading::Allowance { used, limit, .. } => format!("{used} of {limit} was used"),
    }
}

/// Reads keys until Enter. `Ctrl-C` is a key here, so it can answer no.
fn read_answer(out: &mut impl Write) -> Result<bool> {
    // What was typed before the question was asked must not answer it.
    while event::poll(Duration::ZERO)? {
        event::read()?;
    }
    let mut answer = Answer::default();
    loop {
        if let Event::Key(key) = event::read()? {
            if let Some(yes) = answer.press(key) {
                return Ok(yes);
            }
            write!(out, "\r\x1b[K[y/N] {}", answer.typed)?;
            out.flush()?;
        }
    }
}

/// The answer as it is typed.
#[derive(Debug, Default)]
struct Answer {
    typed: String,
}

impl Answer {
    /// The decision, once `key` makes one.
    fn press(&mut self, key: KeyEvent) -> Option<bool> {
        if key.kind != KeyEventKind::Press {
            return None;
        }
        match key.code {
            KeyCode::Enter => Some(matches!(
                self.typed.to_ascii_lowercase().as_str(),
                "y" | "yes"
            )),
            KeyCode::Esc => Some(false),
            KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                Some(false)
            }
            KeyCode::Char(typed) if self.typed.len() < MAX_ANSWER => {
                self.typed.push(typed);
                None
            }
            KeyCode::Backspace => {
                self.typed.pop();
                None
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(keys: &[(KeyCode, KeyModifiers)]) -> Option<bool> {
        let mut answer = Answer::default();
        keys.iter()
            .find_map(|(code, modifiers)| answer.press(KeyEvent::new(*code, *modifiers)))
    }

    #[test]
    fn credits_are_described_without_a_currency() {
        let credits = |balance: Option<&str>, unlimited| MetricReading::Credits {
            balance: balance.map(str::to_owned),
            unlimited,
        };

        assert_eq!(
            reserve_summary(&credits(Some("12.5"), false)),
            "its balance was 12.5 credits"
        );
        assert_eq!(reserve_summary(&credits(None, false)), "it had credits");
        assert_eq!(
            reserve_summary(&credits(Some("0"), true)),
            "its credits had no limit"
        );
    }

    #[test]
    fn only_a_typed_yes_followed_by_enter_is_a_yes() {
        let plain = |code| (code, KeyModifiers::NONE);
        let yes = plain(KeyCode::Char('y'));
        let enter = plain(KeyCode::Enter);

        assert_eq!(answer(&[yes]), None);
        assert_eq!(answer(&[yes, enter]), Some(true));
        assert_eq!(answer(&[enter]), Some(false));
        assert_eq!(
            answer(&[yes, plain(KeyCode::Backspace), enter]),
            Some(false)
        );
        assert_eq!(
            answer(&[yes, plain(KeyCode::Char('n')), enter]),
            Some(false)
        );
        assert_eq!(answer(&[yes, plain(KeyCode::Esc)]), Some(false));
        assert_eq!(
            answer(&[yes, (KeyCode::Char('c'), KeyModifiers::CONTROL)]),
            Some(false)
        );
    }
}

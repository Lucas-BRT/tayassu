//! A question whose answer is no unless the user types otherwise.

use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use std::io::{self, IsTerminal, Write};
use std::time::Duration;

/// Longest answer kept; anything longer is not a yes anyway.
const MAX_ANSWER: usize = 8;

/// Writes `text`, which ends in `[y/N] `, and reads the answer. Without a terminal the
/// answer is no.
///
/// # Errors
///
/// Returns an error if the terminal cannot be read or written.
pub(crate) fn ask(text: &str) -> Result<bool> {
    if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        return Ok(false);
    }
    let mut out = io::stderr();
    write!(out, "{text}")?;
    out.flush()?;
    enable_raw_mode().context("failed to read the answer")?;
    let answer = read_answer(&mut out);
    disable_raw_mode().context("failed to restore the terminal")?;
    writeln!(out)?;
    answer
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

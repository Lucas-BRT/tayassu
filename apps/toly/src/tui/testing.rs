//! Drawing a screen to text, for the tests of the screens.

use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

/// The smallest terminal the interface draws in.
const COLUMNS: u16 = 80;
const ROWS: u16 = 24;

/// The rows of a screen of that size after `draw`, with every cell.
pub(super) fn rows_drawn(draw: impl FnOnce(&mut Frame<'_>)) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(COLUMNS, ROWS)).expect("test terminal");
    terminal.draw(draw).expect("draw");
    terminal
        .backend()
        .buffer()
        .content()
        .chunks(usize::from(COLUMNS))
        .map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
        .collect()
}

/// `rows` as one text, each run of spaces as one, so that a test does not depend on how
/// a line is laid out.
pub(super) fn with_single_spaces(rows: &[String]) -> String {
    rows.iter()
        .map(|row| row.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

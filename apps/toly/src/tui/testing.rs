//! Drawing a screen to text, for the tests of the screens.

use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

/// The smallest terminal the interface draws in.
const COLUMNS: u16 = 80;
const ROWS: u16 = 24;

/// Standard terminal viewports exercising stacked (`80x24`) and split-pane (`128x38`) layouts.
pub(super) const VIEWPORTS: [(u16, u16); 2] = [(COLUMNS, ROWS), (128, 38)];

/// The rows of a screen of size `columns`x`rows` after `draw`, with every cell.
pub(super) fn rows_drawn_at(
    columns: u16,
    rows: u16,
    draw: impl FnOnce(&mut Frame<'_>),
) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(columns, rows)).expect("test terminal");
    terminal.draw(draw).expect("draw");
    terminal
        .backend()
        .buffer()
        .content()
        .chunks(usize::from(columns))
        .map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
        .collect()
}

/// The rows of a screen of the minimum `80x24` size after `draw`, with every cell.
pub(super) fn rows_drawn(draw: impl FnOnce(&mut Frame<'_>)) -> Vec<String> {
    rows_drawn_at(COLUMNS, ROWS, draw)
}

/// `rows` as one text, each run of spaces as one, so that a test does not depend on how
/// a line is laid out.
pub(super) fn with_single_spaces(rows: &[String]) -> String {
    rows.iter()
        .map(|row| row.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Asserts panel border integrity and presence of `required` fragments completely in RAM.
pub(super) fn assert_frame_invariants(
    columns: u16,
    rows: u16,
    required: &[&str],
    draw: impl FnOnce(&mut Frame<'_>),
) -> String {
    let raw_rows = rows_drawn_at(columns, rows, draw);
    assert_eq!(raw_rows.len(), usize::from(rows), "unexpected row count");
    assert!(
        raw_rows
            .first()
            .is_some_and(|r| r.starts_with('╭') && r.ends_with('╮')),
        "top panel border broken at {columns}x{rows}:\n{}",
        raw_rows.join("\n")
    );
    assert!(
        raw_rows
            .last()
            .is_some_and(|r| r.starts_with('╰') && r.ends_with('╯')),
        "bottom panel border broken at {columns}x{rows}:\n{}",
        raw_rows.join("\n")
    );
    for (idx, row) in raw_rows.iter().enumerate() {
        assert_eq!(
            row.chars().count(),
            usize::from(columns),
            "row {idx} width mismatch at {columns}x{rows}: {row}"
        );
        if idx > 0 && idx + 1 < raw_rows.len() {
            assert!(
                row.starts_with('│') && row.ends_with('│'),
                "side border overwritten on row {idx} at {columns}x{rows}: {row}"
            );
        }
    }
    let text = with_single_spaces(&raw_rows);
    for needle in required {
        assert!(
            text.contains(needle),
            "missing `{needle}` at {columns}x{rows} in:\n{text}"
        );
    }
    text
}

/// Counts non-blank Unicode Braille cells rendered inside an in-memory frame buffer.
pub(super) fn count_braille_cells(rows: &[String]) -> usize {
    rows.iter()
        .flat_map(|row| row.chars())
        .filter(|&ch| ('\u{2801}'..='\u{28FF}').contains(&ch))
        .count()
}

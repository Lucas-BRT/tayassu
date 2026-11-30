//! Printing a drawn buffer once, without taking over the terminal.

use anyhow::Result;
use crossterm::queue;
use crossterm::style::{
    Attribute, Color as AnsiColor, Print, SetAttribute, SetBackgroundColor, SetForegroundColor,
};
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::Color;
use std::io::Write;

/// Writes `buffer` line by line, with escape sequences only around cells that
/// have a color.
pub(crate) fn write(buffer: &Buffer, out: &mut impl Write) -> Result<()> {
    for row in buffer.content.chunks(usize::from(buffer.area.width.max(1))) {
        // Trailing blanks would only wrap on narrower terminals.
        let used = row
            .iter()
            .rposition(|cell| !is_blank(cell))
            .map_or(0, |last| last + 1);
        for cell in &row[..used] {
            write_cell(cell, out)?;
        }
        queue!(out, Print('\n'))?;
    }
    out.flush()?;
    Ok(())
}

fn is_blank(cell: &Cell) -> bool {
    cell.symbol() == " " && cell.bg == Color::Reset
}

fn write_cell(cell: &Cell, out: &mut impl Write) -> Result<()> {
    let foreground = ansi(cell.fg);
    let background = ansi(cell.bg);
    if let Some(color) = foreground {
        queue!(out, SetForegroundColor(color))?;
    }
    if let Some(color) = background {
        queue!(out, SetBackgroundColor(color))?;
    }
    queue!(out, Print(cell.symbol()))?;
    if foreground.is_some() || background.is_some() {
        queue!(out, SetAttribute(Attribute::Reset))?;
    }
    Ok(())
}

/// The mascot paints only 24-bit and palette colors; anything else is the
/// terminal's own.
const fn ansi(color: Color) -> Option<AnsiColor> {
    match color {
        Color::Rgb(r, g, b) => Some(AnsiColor::Rgb { r, g, b }),
        Color::Indexed(index) => Some(AnsiColor::AnsiValue(index)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    #[test]
    fn plain_cells_are_printed_without_escapes_or_trailing_blanks() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 2));
        buffer.set_string(1, 0, "▟▙", Style::new());
        let mut out = Vec::new();
        write(&buffer, &mut out).expect("writing to memory");
        assert_eq!(String::from_utf8(out).expect("utf-8"), " ▟▙\n\n");
    }
}

//! Pieces every screen draws with.

use super::theme::Theme;
use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use toly_core::SelectionPolicy;
use toly_mascot::{Appearance, Mascot};

/// Smallest terminal the interface is drawn in.
pub(super) const MIN_COLUMNS: u16 = 80;
/// Smallest terminal height the interface is drawn in.
pub(super) const MIN_ROWS: u16 = 24;

/// Width of the help window.
const HELP_WIDTH: u16 = 62;
/// Width of the key column in the help window.
const HELP_KEY_WIDTH: usize = 17;
/// Rows inside a framed screen at the minimum size, above its keys.
pub(super) const FRAMED_ROWS: u16 = MIN_ROWS - 4;
/// Rows taken by a panel's top and bottom borders.
const PANEL_BORDERS: u16 = 2;
/// Left inset inside padded panel regions.
const PANEL_PAD_LEFT: u16 = 2;
/// Combined horizontal inset inside padded panel regions.
const PANEL_PAD_HORIZONTAL: u16 = 3;
/// Ellipsis used when trimming text to fit a column budget.
const ELLIPSIS: &str = "...";
/// Routing policies in the canonical order shown across screens.
pub(super) const SELECTION_POLICIES: [SelectionPolicy; 3] = [
    SelectionPolicy::MostQuota,
    SelectionPolicy::Priority,
    SelectionPolicy::SoonestReset,
];

/// Plain-language explanation of how a routing [`SelectionPolicy`] ranks accounts.
pub(super) const fn policy_description(policy: SelectionPolicy) -> &'static str {
    match policy {
        SelectionPolicy::MostQuota => "highest remaining quota first",
        SelectionPolicy::Priority => "lowest priority number first",
        SelectionPolicy::SoonestReset => "soonest quota reset first",
    }
}

/// Whether the key event is `Ctrl+C`.
pub(super) const fn is_ctrl_c(code: KeyCode, modifiers: KeyModifiers) -> bool {
    matches!(code, KeyCode::Char('c')) && modifiers.contains(KeyModifiers::CONTROL)
}

/// The index one step from `at` among `count` items, wrapping around.
pub(super) const fn stepped(at: usize, count: usize, forward: bool) -> usize {
    if count == 0 {
        return 0;
    }
    let current = at % count;
    if forward {
        (current + 1) % count
    } else {
        (current + count - 1) % count
    }
}

/// The element one step from `current` in `choices`, wrapping around.
pub(super) fn cycled<T: Clone + PartialEq>(choices: &[T], current: &T, forward: bool) -> T {
    if choices.is_empty() {
        return current.clone();
    }
    let next = choices
        .iter()
        .position(|choice| choice == current)
        .map_or(0, |at| stepped(at, choices.len(), forward));
    choices.get(next).unwrap_or(current).clone()
}

/// First visible list row so `cursor` stays within a viewport of `visible_rows`.
pub(super) const fn scroll_offset(cursor: usize, visible_rows: usize) -> usize {
    let rows = if visible_rows == 0 { 1 } else { visible_rows };
    cursor.saturating_sub(rows - 1)
}

/// Applies the standard horizontal padding inside a panel's inner rect.
pub(super) const fn padded(area: Rect) -> Rect {
    Rect::new(
        area.x.saturating_add(PANEL_PAD_LEFT),
        area.y,
        area.width.saturating_sub(PANEL_PAD_HORIZONTAL),
        area.height,
    )
}

/// Trims the end of `text` to at most `max_chars`, appending `...` when truncated.
pub(super) fn truncate_end(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > ELLIPSIS.len() {
        let shorter: String = head.chars().take(max_chars - ELLIPSIS.len()).collect();
        format!("{shorter}{ELLIPSIS}")
    } else {
        head
    }
}

/// Trims the start of `text` to at most `max_chars`, prefixing `...` when truncated.
pub(super) fn truncate_start(text: &str, max_chars: usize) -> String {
    let length = text.chars().count();
    if length <= max_chars {
        return text.to_owned();
    }
    if max_chars <= ELLIPSIS.len() {
        return text
            .chars()
            .skip(length.saturating_sub(max_chars))
            .collect();
    }
    let kept = max_chars - ELLIPSIS.len();
    let tail: String = text.chars().skip(length - kept).collect();
    format!("{ELLIPSIS}{tail}")
}

/// Outcome of feeding a key event to a [`TextInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextKeyOutcome {
    /// Key was not handled as text editing.
    Ignored,
    /// Cursor position moved without modifying text.
    Moved,
    /// Text content changed.
    Changed,
}

/// Single-line UTF-8 text field with cursor navigation and common editing shortcuts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TextInput {
    text: String,
    /// Cursor position in Unicode scalar values (`0..=self.len_chars()`).
    cursor: usize,
}

impl TextInput {
    /// Creates an input prefilled with `text`, placing the cursor at the end.
    pub(super) fn from_text(text: String) -> Self {
        let cursor = text.chars().count();
        Self { text, cursor }
    }

    pub(super) fn as_str(&self) -> &str {
        &self.text
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub(super) fn len_chars(&self) -> usize {
        self.text.chars().count()
    }

    #[cfg(test)]
    pub(super) const fn cursor(&self) -> usize {
        self.cursor
    }

    fn byte_index(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map_or(self.text.len(), |(idx, _)| idx)
    }

    pub(super) fn insert(&mut self, ch: char) {
        let byte_idx = self.byte_index(self.cursor);
        self.text.insert(byte_idx, ch);
        self.cursor += 1;
    }

    pub(super) fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let end = self.byte_index(self.cursor);
        let start = self.byte_index(self.cursor - 1);
        self.text.drain(start..end);
        self.cursor -= 1;
        true
    }

    pub(super) fn delete(&mut self) -> bool {
        let len = self.len_chars();
        if self.cursor >= len {
            return false;
        }
        let start = self.byte_index(self.cursor);
        let end = self.byte_index(self.cursor + 1);
        self.text.drain(start..end);
        true
    }

    pub(super) const fn move_left(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        true
    }

    pub(super) fn move_right(&mut self) -> bool {
        let len = self.len_chars();
        if self.cursor >= len {
            return false;
        }
        self.cursor += 1;
        true
    }

    pub(super) const fn move_home(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor = 0;
        true
    }

    pub(super) fn move_end(&mut self) -> bool {
        let len = self.len_chars();
        if self.cursor == len {
            return false;
        }
        self.cursor = len;
        true
    }

    pub(super) fn clear(&mut self) -> bool {
        if self.text.is_empty() {
            self.cursor = 0;
            return false;
        }
        self.text.clear();
        self.cursor = 0;
        true
    }

    /// Deletes the previous whitespace-delimited word before the cursor (`Ctrl+W`).
    pub(super) fn delete_word_back(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let chars: Vec<char> = self.text.chars().collect();
        let mut target = self.cursor;
        while target > 0 && chars[target - 1].is_whitespace() {
            target -= 1;
        }
        while target > 0 && !chars[target - 1].is_whitespace() {
            target -= 1;
        }
        let start = self.byte_index(target);
        let end = self.byte_index(self.cursor);
        self.text.drain(start..end);
        self.cursor = target;
        true
    }

    /// Handles cursor movement, deletion, and character entry keys.
    pub(super) fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> TextKeyOutcome {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return match code {
                KeyCode::Char('u') => {
                    if self.clear() {
                        TextKeyOutcome::Changed
                    } else {
                        TextKeyOutcome::Moved
                    }
                }
                KeyCode::Char('w') => {
                    if self.delete_word_back() {
                        TextKeyOutcome::Changed
                    } else {
                        TextKeyOutcome::Moved
                    }
                }
                KeyCode::Char('a') => {
                    self.move_home();
                    TextKeyOutcome::Moved
                }
                KeyCode::Char('e') => {
                    self.move_end();
                    TextKeyOutcome::Moved
                }
                _ => TextKeyOutcome::Ignored,
            };
        }
        if modifiers.contains(KeyModifiers::ALT) {
            return TextKeyOutcome::Ignored;
        }
        match code {
            KeyCode::Left => {
                self.move_left();
                TextKeyOutcome::Moved
            }
            KeyCode::Right => {
                self.move_right();
                TextKeyOutcome::Moved
            }
            KeyCode::Home => {
                self.move_home();
                TextKeyOutcome::Moved
            }
            KeyCode::End => {
                self.move_end();
                TextKeyOutcome::Moved
            }
            KeyCode::Backspace => {
                if self.backspace() {
                    TextKeyOutcome::Changed
                } else {
                    TextKeyOutcome::Moved
                }
            }
            KeyCode::Delete => {
                if self.delete() {
                    TextKeyOutcome::Changed
                } else {
                    TextKeyOutcome::Moved
                }
            }
            KeyCode::Char(ch) => {
                self.insert(ch);
                TextKeyOutcome::Changed
            }
            _ => TextKeyOutcome::Ignored,
        }
    }

    /// Renders a slice of at most `width` chars keeping the caret in view when focused.
    pub(super) fn visible_window(&self, width: usize, focused: bool) -> String {
        if width == 0 {
            return String::new();
        }
        if !focused {
            return truncate_end(&self.text, width);
        }
        let len = self.len_chars();
        let caret = if self.cursor == len { '_' } else { '|' };
        let mut chars: Vec<char> = Vec::with_capacity(len + 1);
        for (idx, ch) in self.text.chars().enumerate() {
            if idx == self.cursor {
                chars.push(caret);
            }
            chars.push(ch);
        }
        if self.cursor == len {
            chars.push(caret);
        }
        let caret_idx = self.cursor;
        let start = if chars.len() <= width {
            0
        } else {
            caret_idx
                .saturating_add(1)
                .saturating_sub(width)
                .min(chars.len() - width)
        };
        chars.into_iter().skip(start).take(width).collect()
    }
}

/// Paints the background and, in a terminal too small for the interface, the notice that
/// replaces it. Returns whether a screen may be drawn.
pub(super) fn render_backdrop(frame: &mut Frame<'_>, theme: &Theme) -> bool {
    let area = frame.area();
    frame.render_widget(Block::default().style(theme.base()), area);
    if fits_minimum(area) {
        return true;
    }
    let lines = vec![
        Line::styled("Terminal too small", theme.heading()),
        Line::raw(format!("need {MIN_COLUMNS}x{MIN_ROWS}")),
        Line::raw(format!("now {}x{}", area.width, area.height)),
        Line::styled("resize to continue", theme.muted()),
        Line::styled("q or ctrl+c quits", theme.muted()),
    ];
    let rows = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .min(area.height);
    let top = area.y + area.height.saturating_sub(rows) / 2;
    let notice = Rect::new(area.x, top, area.width, rows);
    frame.render_widget(Paragraph::new(lines).centered(), notice);
    false
}

/// Columns inside the frame of a screen at the minimum size.
const STAGE_COLUMNS: u16 = MIN_COLUMNS - 2;

/// The middle of `area` where a screen laid out in `rows` rows of the minimum size is
/// drawn. At the minimum size it is `area` itself.
pub(super) fn stage(area: Rect, rows: u16) -> Rect {
    area.centered(Constraint::Length(STAGE_COLUMNS), Constraint::Length(rows))
}

/// Frames a screen, with its keys in the last row, and returns the area inside.
pub(super) fn framed(
    frame: &mut Frame<'_>,
    title: &str,
    keys: &[(&str, &str)],
    theme: &Theme,
) -> Rect {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.line())
        .title(Span::styled(format!(" {title} "), theme.heading()));
    let inner = block.inner(frame.area());
    frame.render_widget(block, frame.area());
    let body = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(2),
    );
    let bottom = Rect::new(
        inner.x,
        inner.bottom().saturating_sub(2),
        inner.width,
        inner.height.min(2),
    );
    render_footer(frame, bottom, keys, theme);
    body
}

/// Writes `line` `row` rows below the top of `area`, if that row is inside it.
pub(super) fn put_line(frame: &mut Frame<'_>, area: Rect, row: u16, line: Line<'_>) {
    let at = Rect::new(area.x, area.y.saturating_add(row), area.width, 1).intersection(area);
    frame.render_widget(Paragraph::new(line), at);
}

/// Draws the help window listing `keys` over a screen.
pub(super) fn render_keys(frame: &mut Frame<'_>, area: Rect, keys: &[(&str, &str)], theme: &Theme) {
    let lines: Vec<Line<'_>> = keys
        .iter()
        .map(|(key, action)| {
            Line::from(vec![
                Span::styled(format!(" {key:<HELP_KEY_WIDTH$}"), theme.heading()),
                Span::raw((*action).to_owned()),
            ])
        })
        .collect();
    let rows = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let popup = area.centered(
        Constraint::Length(HELP_WIDTH),
        Constraint::Length(rows.saturating_add(PANEL_BORDERS)),
    );
    frame.render_widget(Clear, popup);
    let block = panel(" Keys ".to_owned(), true, theme).style(theme.base());
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// Whether `area` is large enough for the interface.
pub(super) const fn fits_minimum(area: Rect) -> bool {
    area.width >= MIN_COLUMNS && area.height >= MIN_ROWS
}

pub(super) fn panel(title: String, active: bool, theme: &Theme) -> Block<'static> {
    Block::default()
        .title(title)
        .title_style(if active {
            theme.heading()
        } else {
            theme.ink().add_modifier(Modifier::BOLD)
        })
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if active { theme.accent() } else { theme.line() })
}

/// A line of a list, marked and styled when it is the selected one.
pub(super) fn choice_line(theme: &Theme, selected: bool, text: &str) -> Line<'static> {
    let marker = if selected { "> " } else { "  " };
    let line = Line::raw(format!("{marker}{text}"));
    if selected {
        line.style(theme.selected())
    } else {
        line
    }
}

/// A rule and, under it, the keys of the screen with what they do.
pub(super) fn render_footer(
    frame: &mut Frame<'_>,
    area: Rect,
    keys: &[(&str, &str)],
    theme: &Theme,
) {
    let [rule, footer] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(theme.line()),
        rule,
    );
    let spans: Vec<_> = keys
        .iter()
        .flat_map(|(key, action)| {
            [
                Span::styled(format!(" {key} "), theme.heading()),
                Span::raw(format!("{action} ")),
            ]
        })
        .collect();
    frame.render_widget(Paragraph::new(Line::from(spans)), footer);
}

/// Counts how many terminal rows `lines` occupy when word-wrapped at `width` (`Wrap { trim: false }`),
/// accounting for embedded newline characters inside spans.
pub(super) fn wrapped_line_count(lines: &[Line<'_>], width: u16) -> usize {
    let wrap_w = usize::from(width.max(1));
    lines
        .iter()
        .map(|line| {
            let text: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            if text.is_empty() {
                return 1;
            }
            text.split('\n')
                .map(|segment| {
                    if segment.is_empty() {
                        return 1;
                    }
                    let mut rows = 1usize;
                    let mut col = 0usize;
                    for chunk in segment.split_inclusive(char::is_whitespace) {
                        let len = chunk.chars().count();
                        if col > 0 && col + len > wrap_w {
                            rows += 1;
                            col = len;
                        } else {
                            col += len;
                        }
                        while col > wrap_w {
                            rows += 1;
                            col -= wrap_w;
                        }
                    }
                    rows
                })
                .sum::<usize>()
        })
        .sum()
}

/// Whether armadillos are drawn. As text only, the screens say each state themselves,
/// next to where the drawing would be: the mascot's own word names its posture, which
/// several states share.
pub(super) fn draws_armadillos(mascot: Mascot) -> bool {
    mascot.appearance == Appearance::Armadillo
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum EditOp {
        Insert(char),
        Backspace,
        Delete,
        Left,
        Right,
        Home,
        End,
        Clear,
        DeleteWord,
    }

    fn edit_op_strategy() -> impl Strategy<Value = EditOp> {
        prop_oneof![
            prop_oneof![Just('a'), Just(' '), Just('-'), Just('é'), Just('中')]
                .prop_map(EditOp::Insert),
            Just(EditOp::Backspace),
            Just(EditOp::Delete),
            Just(EditOp::Left),
            Just(EditOp::Right),
            Just(EditOp::Home),
            Just(EditOp::End),
            Just(EditOp::Clear),
            Just(EditOp::DeleteWord),
        ]
    }

    fn apply_op(input: &mut TextInput, op: &EditOp) {
        match *op {
            EditOp::Insert(ch) => {
                input.handle_key(KeyCode::Char(ch), KeyModifiers::NONE);
            }
            EditOp::Backspace => {
                input.handle_key(KeyCode::Backspace, KeyModifiers::NONE);
            }
            EditOp::Delete => {
                input.handle_key(KeyCode::Delete, KeyModifiers::NONE);
            }
            EditOp::Left => {
                input.handle_key(KeyCode::Left, KeyModifiers::NONE);
            }
            EditOp::Right => {
                input.handle_key(KeyCode::Right, KeyModifiers::NONE);
            }
            EditOp::Home => {
                input.handle_key(KeyCode::Home, KeyModifiers::NONE);
            }
            EditOp::End => {
                input.handle_key(KeyCode::End, KeyModifiers::NONE);
            }
            EditOp::Clear => {
                input.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
            }
            EditOp::DeleteWord => {
                input.handle_key(KeyCode::Char('w'), KeyModifiers::CONTROL);
            }
        }
    }

    proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(64))]

        #[test]
        fn text_input_cursor_and_window_invariants_hold(
            ops in prop::collection::vec(edit_op_strategy(), 0..48),
            width in 0usize..32,
        ) {
            let mut input = TextInput::default();
            for op in &ops {
                apply_op(&mut input, op);
                prop_assert!(input.cursor() <= input.len_chars());
            }
            let focused = input.visible_window(width, true);
            let unfocused = input.visible_window(width, false);
            prop_assert!(focused.chars().count() <= width);
            prop_assert!(unfocused.chars().count() <= width);
            if width >= 1 {
                let expected_caret = if input.cursor() == input.len_chars() { '_' } else { '|' };
                prop_assert!(focused.contains(expected_caret));
            }
            let snapshot_text = input.as_str().to_owned();
            let snapshot_cursor = input.cursor();
            input.insert('x');
            prop_assert!(input.backspace());
            prop_assert_eq!(input.as_str(), snapshot_text.as_str());
            prop_assert_eq!(input.cursor(), snapshot_cursor);
        }

        #[test]
        fn stepped_and_scroll_offset_invariants_hold(
            at in 0usize..200,
            count in 0usize..200,
            rows in 0usize..40,
        ) {
            let next = stepped(at, count, true);
            let prev = stepped(at, count, false);
            if count == 0 {
                prop_assert_eq!(next, 0);
                prop_assert_eq!(prev, 0);
            } else {
                prop_assert!(next < count);
                prop_assert!(prev < count);
                prop_assert_eq!(stepped(next, count, false), at % count);
                prop_assert_eq!(stepped(prev, count, true), at % count);
                let cursor = at % count;
                let offset = scroll_offset(cursor, rows);
                let visible = rows.max(1);
                prop_assert!(offset <= cursor);
                prop_assert!(cursor < offset + visible);
            }
        }

        #[test]
        fn truncation_never_exceeds_budget(
            text in "[a-zA-Z0-9/_ -]{0,80}",
            budget in 0usize..40,
        ) {
            prop_assert!(truncate_end(&text, budget).chars().count() <= budget);
            prop_assert!(truncate_start(&text, budget).chars().count() <= budget);
        }
    }
}

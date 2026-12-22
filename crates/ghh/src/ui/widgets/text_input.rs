//! Reusable single-line text input: windowed value that follows the cursor,
//! clickable "..." pagers on overflow, optional [ OR ] / [ clear ] buttons,
//! placeholder text, select-all highlight and colored " OR " separators.
//! Geometry comes from `layout_field_line`, the same function hit-testing
//! uses, so clicks and pixels cannot drift apart.

use crate::app::layout::{CLEAR_MARK_WIDTH, OR_BUTTON_WIDTH, layout_field_line};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

/// What one text field shows in this frame. Built by the caller for each
/// draw; holds no state of its own.
pub struct TextInput<'a> {
    pub value: &'a str,
    /// Shown (White) when the value is empty and the field is NOT focused.
    pub placeholder: &'a str,
    /// The field has the focus: it shows the cursor, never the placeholder.
    pub active: bool,
    /// Cursor position in characters; one past the last is the end.
    pub cursor: usize,
    /// The whole value is selected (drawn black on yellow). Only shown
    /// while the field is active.
    pub select_all: bool,
    /// Where a selection of a part starts; it ends at the cursor. Drawn as
    /// the whole value selected is.
    pub anchor: Option<usize>,
    /// Color " OR " separators cyan (multi-value fields).
    pub color_or_separators: bool,
    /// Leave room for and draw the `[ OR ]` button.
    pub show_or_button: bool,
    /// Leave room for and draw the `[ clear ]` button.
    pub show_clear_button: bool,
    /// The place of `[ OR ]` shows a row of underscores instead: the
    /// value ends with a joiner, and the next alternative is typed there.
    pub or_slot_is_input: bool,
    /// `[ OR ]` has the focus: drawn as the focused button.
    pub or_focused: bool,
    /// `[ clear ]` has the focus.
    pub clear_focused: bool,
    /// Cells the caller's label occupies before the text area.
    pub label_width: u16,
}

/// A button after the text: in its own colour, or black on yellow when
/// it has the focus.
pub fn field_button_style(colour: Color, focused: bool) -> Style {
    match focused {
        true => Style::default().fg(Color::Black).bg(Color::Yellow),
        false => Style::default().fg(colour),
    }
    .add_modifier(Modifier::BOLD)
}

/// Render into `area` (one row; x is the line start, label included in
/// `label_width` — the label itself is drawn by the caller).
pub fn render_text_input(frame: &mut Frame, area: Rect, input: &TextInput) {
    let chars: Vec<char> = input.value.chars().collect();
    let y = area.y;

    // An empty field without focus shows only its placeholder: no
    // cursor, no buttons.
    if chars.is_empty() && !input.active && !input.placeholder.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                input.placeholder.to_string(),
                Style::default().fg(Color::White),
            )),
            Rect {
                x: area.x + input.label_width,
                y,
                width: area.width.saturating_sub(input.label_width),
                height: 1,
            },
        );
        return;
    }

    let layout = layout_field_line(
        area.width,
        chars.len(),
        input.active.then(|| input.cursor.min(chars.len())),
        input.show_or_button,
        input.show_clear_button,
        input.label_width,
    );

    // " OR " separator chars get their own color.
    let sep_char = if input.color_or_separators {
        crate::app::features::search::or_separator_flags(&chars)
    } else {
        vec![false; chars.len()]
    };
    let all_selected = input.active && input.select_all && !chars.is_empty();
    let part = (input.active.then_some(input.anchor).flatten())
        .and_then(|anchor| crate::app::editor::line::selection(input.value, input.cursor, Some(anchor)));
    let cursor = input.active.then(|| input.cursor.min(chars.len()));

    // ── The visible window of the value, with the cursor bar before
    // the character it stands on ──
    let mut spans: Vec<Span> = Vec::new();
    for i in layout.window_start..layout.window_start + layout.window_len {
        if cursor == Some(i) {
            spans.push(Span::styled("│", Style::default().fg(Color::Yellow)));
        }
        let selected = all_selected || part.is_some_and(|(from, to)| (from..to).contains(&i));
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else if sep_char[i] && chars[i] != ' ' {
            // Chip look: bg makes the joiner read as a button.
            // Black on the gray: cyan on it could hardly be read.
            Style::default()
                .fg(Color::Black)
                .bg(crate::ui::helpers::MUTED)
                .add_modifier(Modifier::BOLD)
        } else if sep_char[i] && crate::ui::helpers::ascii_symbols() {
            // No half blocks with --ascii: the whole space is the chip's.
            Style::default().bg(crate::ui::helpers::MUTED)
        } else if sep_char[i] {
            // The half of the joiner's space that is on the side of the
            // letters, in the gray of the chip (below).
            Style::default().fg(crate::ui::helpers::MUTED)
        } else {
            Style::default().fg(Color::White)
        };
        // A space of the joiner is drawn as a half block: the chip is half
        // a cell wider on each side, and half a cell stays empty between
        // it and the text. One cell, as the space it stands for.
        let half_blocks = sep_char[i] && !selected && !crate::ui::helpers::ascii_symbols();
        let shown = match (half_blocks, chars[i], chars.get(i + 1)) {
            (true, ' ', Some('O')) => '\u{2590}',
            (true, ' ', _) => '\u{258c}',
            (_, ch, _) => ch,
        };
        spans.push(Span::styled(shown.to_string(), style));
    }
    let window_end = layout.window_start + layout.window_len;
    // Covers the empty-field case too (0 == 0) — exactly ONE cursor.
    if cursor == Some(window_end) && window_end == chars.len() {
        spans.push(Span::styled("│", Style::default().fg(Color::Yellow)));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect {
            x: area.x + layout.text_x,
            y,
            width: area.width.saturating_sub(layout.text_x),
            height: 1,
        },
    );

    // ── Pagers and buttons, where the layout put them ──
    let more = |frame: &mut Frame, x: u16| {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "...",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
            Rect {
                x: area.x + x,
                y,
                width: 3,
                height: 1,
            },
        );
    };
    if let Some(x) = layout.left_more_x {
        more(frame, x);
    }
    if let Some(x) = layout.right_more_x {
        more(frame, x);
    }
    if let Some(x) = layout.or_x.filter(|_| input.or_slot_is_input) {
        // Everything fits: the mark starts right after the cursor, over
        // the gap before the place of the button. With the buttons pinned
        // at the right edge that gap is text.
        let fits = layout.left_more_x.is_none() && layout.right_more_x.is_none();
        let (x, width) = match fits {
            true => (x.saturating_sub(2), OR_BUTTON_WIDTH + 2),
            false => (x, OR_BUTTON_WIDTH),
        };
        frame.render_widget(
            Paragraph::new(Span::styled(
                "_".repeat(usize::from(width)),
                Style::default().fg(crate::ui::helpers::MUTED),
            )),
            Rect {
                x: area.x + x,
                y,
                width,
                height: 1,
            },
        );
    } else if let Some(x) = layout.or_x {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "[ OR ]",
                field_button_style(Color::Cyan, input.or_focused),
            )),
            Rect {
                x: area.x + x,
                y,
                width: OR_BUTTON_WIDTH,
                height: 1,
            },
        );
    }
    if let Some(x) = layout.clear_x {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "[ clear ]",
                field_button_style(Color::LightRed, input.clear_focused),
            )),
            Rect {
                x: area.x + x,
                y,
                width: CLEAR_MARK_WIDTH,
                height: 1,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{TextInput, render_text_input};
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    /// How many cursor bars a focused field with this value and cursor
    /// position draws (60 cells wide, label 16, clear button shown).
    fn cursor_count(value: &str, cursor: usize) -> usize {
        let backend = TestBackend::new(60, 3);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                render_text_input(
                    frame,
                    Rect::new(0, 0, 60, 1),
                    &TextInput {
                        value,
                        placeholder: "",
                        active: true,
                        cursor,
                        select_all: false,
                        anchor: None,
                        color_or_separators: false,
                        show_or_button: false,
                        show_clear_button: true,
                        or_slot_is_input: false,
                        or_focused: false,
                        clear_focused: false,
                        label_width: 16,
                    },
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let row: String = (0..60)
            .map(|x| buffer.cell((x, 0)).unwrap().symbol().to_string())
            .collect();
        row.matches('\u{2502}').count()
    }

    /// Exactly ONE cursor at every position (double `││` regression on empty
    /// fields; guards mid-value and end-of-value too, short and windowed).
    #[test]
    fn active_field_always_has_single_cursor() {
        assert_eq!(cursor_count("", 0), 1, "empty field");
        assert_eq!(cursor_count("hello", 0), 1, "start of value");
        assert_eq!(cursor_count("hello", 3), 1, "mid value");
        assert_eq!(cursor_count("hello", 5), 1, "end of value");
        let long = "x".repeat(120);
        assert_eq!(cursor_count(&long, 0), 1, "long value, cursor at start");
        assert_eq!(cursor_count(&long, 60), 1, "long value, cursor mid-window");
        assert_eq!(cursor_count(&long, 120), 1, "long value, cursor at end");
    }
}

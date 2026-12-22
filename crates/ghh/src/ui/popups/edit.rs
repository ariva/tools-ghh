//! Edit Commit popup: a preview of the message (edited in its own editor)
//! and the one-line fields author name, author email and date.

use crate::app::EditField;
use crate::app::features::edit::EditState;
use crate::ui::helpers::truncate;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Draws the popup: border with the keys in its title, the message
/// preview on top, the one-line fields under it. The active field is the
/// one with the yellow label and the `>` mark.
pub fn render_edit_popup(frame: &mut Frame, edit: &EditState, area: Rect, anchor: Option<usize>) {
    let popup = crate::app::layout::edit_popup_rect_in(area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .title(
            " Edit Commit  (↑↓/Tab: field  │  Message: Enter edit  │  Other fields: Enter save  │  Esc: cancel) ",
        )
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));
    frame.render_widget(block, popup);

    let inner = Rect {
        x: popup.x + 1,
        y: popup.y + 1,
        width: popup.width.saturating_sub(2),
        height: popup.height.saturating_sub(2),
    };

    // Field, its value, and the row inside the popup where its label
    // stands (the value is on the row under it). The message block takes
    // the rows above.
    let fields: &[(EditField, &str, u16)] = &[
        (EditField::AuthorName, edit.author_name.as_str(), 6),
        (EditField::AuthorEmail, edit.author_email.as_str(), 9),
        (EditField::Date, edit.date.as_str(), 12),
    ];

    render_message_block(frame, edit, inner);
    render_single_fields(frame, edit, fields, inner, anchor);
}

/// Message preview: label, first two lines, hidden count, editor hint.
fn render_message_block(frame: &mut Frame, edit: &EditState, inner: Rect) {
    let message_active = edit.field == EditField::Message;
    let message_label_style = if message_active {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(crate::ui::helpers::MUTED)
    };
    frame.render_widget(
        Paragraph::new("Message").style(message_label_style),
        Rect {
            x: inner.x,
            y: inner.y,
            width: inner.width,
            height: 1,
        },
    );

    // An empty message still gets its one (empty) row, so the `>` mark
    // has a place.
    let message_lines: Vec<&str> = if edit.message.is_empty() {
        vec![""]
    } else {
        edit.message.lines().collect()
    };
    let message_width = inner.width.saturating_sub(2) as usize;
    let hidden = message_lines.len().saturating_sub(2);
    for (idx, line) in message_lines.iter().take(2).enumerate() {
        let prefix = if idx == 0 && message_active {
            "> "
        } else {
            "  "
        };
        let style = if message_active {
            Style::default().fg(Color::White)
        } else {
            Style::default().fg(Color::Gray)
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    prefix,
                    if message_active && idx == 0 {
                        Style::default().fg(Color::Yellow)
                    } else {
                        Style::default().fg(crate::ui::helpers::MUTED)
                    },
                ),
                Span::styled(truncate(line, message_width), style),
            ])),
            Rect {
                x: inner.x,
                y: inner.y + 1 + idx as u16,
                width: inner.width,
                height: 1,
            },
        );
    }
    if hidden > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::raw("  "),
                // More of the message than the two lines above: said so
                // that it is seen.
                Span::styled(
                    format!(
                        "... {hidden} more line{} hidden",
                        if hidden == 1 { "" } else { "s" }
                    ),
                    Style::default().fg(Color::Yellow),
                ),
            ])),
            Rect {
                x: inner.x,
                y: inner.y + 3,
                width: inner.width,
                height: 1,
            },
        );
    }
    if message_active {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    "Enter or Alt+Enter: open editor",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::ITALIC),
                ),
            ])),
            Rect {
                x: inner.x,
                y: inner.y + 4,
                width: inner.width,
                height: 1,
            },
        );
    }
}

/// One-line fields (author name/email, date): label + value with a cursor
/// split on the active field.
fn render_single_fields(
    frame: &mut Frame,
    edit: &EditState,
    fields: &[(EditField, &str, u16)],
    inner: Rect,
    anchor: Option<usize>,
) {
    for (field, value, row_offset) in fields {
        let is_active = *field == edit.field;
        // The date label says the format and the UTC offset the date is
        // read in.
        let label = if *field == EditField::Date {
            let off = edit.offset_minutes;
            let sign = if off < 0 { '-' } else { '+' };
            format!(
                "Date (YYYY-MM-DD HH:MM, UTC{sign}{:02}:{:02})",
                off.abs() / 60,
                off.abs() % 60
            )
        } else {
            field.label().to_string()
        };

        let label_style = if is_active {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(crate::ui::helpers::MUTED)
        };

        let label_area = Rect {
            x: inner.x,
            y: inner.y + row_offset,
            width: inner.width,
            height: 1,
        };
        frame.render_widget(Paragraph::new(label).style(label_style), label_area);

        let input_area = Rect {
            x: inner.x,
            y: inner.y + row_offset + 1,
            width: inner.width,
            height: 1,
        };

        // The active field: a cursor bar between the characters before
        // and after the cursor (a cursor past the end stands at the end).
        let input_line = if is_active {
            let cursor = edit.cursor.min(value.chars().count());
            // What is selected, on either side of the bar.
            let selected = crate::app::editor::line::selection(value, cursor, anchor).unwrap_or((cursor, cursor));
            let part = |from: usize, to: usize, style: Style| {
                Span::styled(value.chars().skip(from).take(to.saturating_sub(from)).collect::<String>(), style)
            };
            let (white, marked) = (Style::default().fg(Color::White), crate::ui::helpers::selected_style());
            let end = value.chars().count();
            Line::from(vec![
                Span::styled("> ", Style::default().fg(Color::Yellow)),
                part(0, selected.0.min(cursor), white),
                part(selected.0.min(cursor), cursor, marked),
                Span::styled(
                    "\u{2502}",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                part(cursor, selected.1.max(cursor), marked),
                part(selected.1.max(cursor), end, white),
            ])
        } else {
            Line::from(vec![
                Span::raw("  "),
                Span::styled(value.to_string(), Style::default().fg(Color::Gray)),
            ])
        };

        frame.render_widget(Paragraph::new(input_line), input_area);
    }
}

#[cfg(test)]
mod tests {
    use super::render_edit_popup;
    use crate::app::EditField;
    use crate::app::features::edit::EditState;
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    /// The rows of a 100x30 screen with the popup drawn on it.
    fn render_text(edit: &EditState) -> Vec<String> {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_edit_popup(frame, edit, Rect::new(0, 0, 100, 30), None))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..30)
            .map(|y| {
                (0..100)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect()
    }

    /// What is not shown of a long message is said in a colour that is
    /// seen; one line is "line"; nothing on the popup is in the terminal's
    /// dark gray.
    #[test]
    fn hidden_lines_are_said_readably() {
        use ratatui::style::Color;
        let edit = |message: &str| EditState {
            field: EditField::AuthorEmail,
            message: message.into(),
            author_name: "Alice".into(),
            author_email: "a@example.com".into(),
            date: "2020-12-25 18:31".into(),
            offset_minutes: 0,
            cursor: 0,
        };
        let draw = |state: &EditState| {
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal
                .draw(|frame| render_edit_popup(frame, state, frame.area(), None))
                .unwrap();
            terminal.backend().buffer().clone()
        };
        let yellow_text = |buffer: &ratatui::buffer::Buffer| -> String {
            (buffer.content().iter())
                .filter(|cell| cell.fg == Color::Yellow && cell.symbol() != " ")
                .map(|cell| cell.symbol())
                .collect()
        };
        let many = draw(&edit("subject\n\nline 3\nline 4"));
        assert!(yellow_text(&many).contains("...2morelineshidden"), "{}", yellow_text(&many));
        let one = draw(&edit("subject\n\nline 3"));
        assert!(yellow_text(&one).contains("...1morelinehidden"), "{}", yellow_text(&one));
        let none = draw(&edit("subject\n\n"));
        assert!(!yellow_text(&none).contains("hidden"));
        // The labels of the fields are in the quiet colour, not darker.
        let muted: String = (none.content().iter())
            .filter(|cell| cell.fg == crate::ui::helpers::MUTED && cell.symbol() != " ")
            .map(|cell| cell.symbol())
            .collect();
        for label in ["Message", "AuthorName", "Date"] {
            assert!(muted.contains(label), "{label} not in the quiet colour: {muted}");
        }
    }

    /// Only what is selected is drawn as selected: with nothing selected
    /// no character of the field is, on either side of the cursor, in the
    /// author, the email and the date.
    #[test]
    fn only_the_selection_is_drawn_selected() {
        let marked = |field: EditField, cursor: usize, anchor: Option<usize>| -> String {
            let edit = EditState {
                field,
                message: "fix".into(),
                author_name: "Alice Wonder".into(),
                author_email: "alice@example.com".into(),
                date: "2020-12-25 18:31".into(),
                offset_minutes: 0,
                cursor,
            };
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal.draw(|frame| render_edit_popup(frame, &edit, frame.area(), anchor)).unwrap();
            let selected = crate::ui::helpers::selected_style();
            (terminal.backend().buffer().content().iter())
                .filter(|cell| Some(cell.bg) == selected.bg)
                .map(|cell| cell.symbol())
                .collect()
        };
        for field in [EditField::AuthorName, EditField::AuthorEmail, EditField::Date] {
            for cursor in [0, 5, 99] {
                assert_eq!(marked(field, cursor, None), "", "{field:?}, cursor {cursor}");
            }
        }
        // Forwards and backwards: the same characters.
        assert_eq!(marked(EditField::AuthorName, 5, Some(0)), "Alice");
        assert_eq!(marked(EditField::AuthorName, 0, Some(5)), "Alice");
        assert_eq!(marked(EditField::Date, 16, Some(11)), "18:31");
    }

    /// All fields and their values are drawn, the date label with its UTC
    /// offset, and the active field shows the cursor bar where the cursor
    /// is.
    #[test]
    fn fields_values_and_active_label_drawn() {
        let edit = EditState {
            field: EditField::AuthorEmail,
            message: "fix: subject line\n\nbody text".into(),
            author_name: "Alice Wonder".into(),
            author_email: "alice@example.com".into(),
            date: "2020-12-25 18:31".into(),
            offset_minutes: 180,
            cursor: 3,
        };
        let all = render_text(&edit).join("\n");
        for needle in [
            "Message",
            "fix: subject line",
            "Author Name",
            "Alice Wonder",
            "Author Email",
            "Date (YYYY-MM-DD HH:MM, UTC+03:00)",
            "2020-12-25 18:31",
            "Edit Commit",
        ] {
            assert!(all.contains(needle), "{needle:?} missing:\n{all}");
        }
        // Active field draws a cursor split (before|after) — the email line
        // must contain the cursor cell.
        let email_row = render_text(&edit)
            .into_iter()
            .find(|row| row.contains("ali") && row.contains("ce@example.com"))
            .expect("email row with cursor");
        assert!(
            email_row.contains('\u{2502}'),
            "cursor bar in {email_row:?}"
        );
    }
}

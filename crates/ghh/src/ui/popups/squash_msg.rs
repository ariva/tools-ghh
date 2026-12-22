//! The message editor popup shared by the staging commit message, the Edit
//! Commit message and the squash message: text, a row of suggestions from
//! the history of messages, a key hint line, and the Save / Cancel buttons.

use crate::app::editor::MultilineEditor;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Draws the editor. The title carries `* CHANGED` when `changed` and the
/// mode (INSERT / VIEW ONLY); the border and the cursor take the colour of
/// the mode. `save_selected` says which button is filled.
///
/// Rows inside the border, from the bottom: buttons, blank, key hints,
/// blank, suggestions, blank — the text has everything above them.
pub fn render_multiline_editor_popup(
    frame: &mut Frame,
    editor: &MultilineEditor,
    title: &str,
    area: Rect,
    save_selected: bool,
    changed: bool,
    // What the history offers: the subjects Tab completes to, or where a
    // walk through earlier messages is (`App::editor_offer`).
    offer: &crate::app::features::input_history::Offer,
) {
    let popup = crate::app::layout::multiline_editor_popup_rect_in(editor.lines.len(), offer.code, area);
    frame.render_widget(Clear, popup);

    let selected = editor.selected_text();
    let mode_label = match (editor.insert_mode, editor.anchor.is_some()) {
        (true, _) => "INSERT",
        (false, true) => "VIEW ONLY \u{2014} SELECT",
        (false, false) => "VIEW ONLY",
    };
    let mode_color = if editor.insert_mode {
        Color::Green
    } else {
        Color::Yellow
    };
    let changed_label = if changed { "  * CHANGED" } else { "" };
    let block = Block::default()
        .title(format!(" {title}{changed_label}  [{mode_label}] "))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(mode_color).add_modifier(Modifier::BOLD));

    let inner = Rect {
        x: popup.x + 1,
        y: popup.y + 1,
        width: popup.width.saturating_sub(2),
        height: popup.height.saturating_sub(2),
    };
    frame.render_widget(block, popup);

    // ── Key hints ──
    let hint_y = inner.y + inner.height.saturating_sub(3);
    // Names the button the key would execute, so the line is true whichever
    // one Tab left selected.
    let button = if save_selected { "Save" } else { "Cancel" };
    let key = |name: &'static str, does: &'static str| {
        [Span::styled(name, Style::default().fg(Color::Cyan)), Span::raw(does)]
    };
    let hint = if selected.is_some() && editor.insert_mode {
        // What the keys do to the selection, while there is one.
        let keys = [
            key(" Ctrl+C", ":copy  "),
            key("Ctrl+X", ":cut  "),
            key("type", ":replace  "),
            key("Esc", ":drop selection  "),
            key("F1", ":keys"),
        ];
        Paragraph::new(Line::from(keys.concat()))
    } else if selected.is_some() {
        let keys = [
            key(" y", ":copy  "),
            key("d", ":cut  "),
            key("h j k l / arrows", ":grow  "),
            key("Esc", ":drop selection  "),
            key("?", ":keys"),
        ];
        Paragraph::new(Line::from(keys.concat()))
    } else if editor.insert_mode {
        Paragraph::new(Line::from(vec![
            Span::styled(" Enter", Style::default().fg(Color::Green)),
            Span::raw(":new line  "),
            Span::styled("Ctrl+Shift+Enter", Style::default().fg(Color::Green)),
            Span::raw(format!(" or Ctrl+S:{button}  ")),
            Span::styled(if offer.code { "Shift+Tab" } else { "Tab" }, Style::default().fg(Color::Cyan)),
            Span::raw(":Save/Cancel  "),
            Span::styled("Esc", Style::default().fg(Color::Yellow)),
            Span::raw(":view only  "),
            Span::styled("F1", Style::default().fg(Color::Cyan)),
            Span::raw(":keys"),
        ]))
    } else {
        // What ends the editor comes first: it must be on screen at any
        // width. Then the way to all keys (?), then the ones used most.
        Paragraph::new(Line::from(vec![
            Span::styled(" Enter", Style::default().fg(Color::Green)),
            Span::raw(format!(":{button}  ")),
            Span::styled("Tab", Style::default().fg(Color::Cyan)),
            Span::raw(":Save/Cancel  "),
            Span::styled("Esc", Style::default().fg(crate::ui::helpers::MUTED)),
            Span::raw(":cancel  "),
            Span::styled("?", Style::default().fg(Color::Yellow)),
            Span::raw(":keys  "),
            Span::styled("i", Style::default().fg(Color::Cyan)),
            Span::raw(":ins  "),
            Span::styled("cc", Style::default().fg(Color::Red)),
            Span::raw(":cut  "),
            Span::styled("p/P", Style::default().fg(Color::Cyan)),
            Span::raw(":paste  "),
            Span::styled("Alt+\u{2191}\u{2193}", Style::default().fg(Color::Cyan)),
            Span::raw(":move"),
        ]))
    };
    frame.render_widget(
        hint,
        Rect {
            x: inner.x,
            y: hint_y,
            width: inner.width,
            height: 1,
        },
    );

    // Under the text, set apart by an empty row above and under it: the
    // suggestions, as under the fields of the search popup.
    // With a selection the row says how much of the text it is.
    let under = match &selected {
        Some(text) => {
            let count = text.chars().count();
            let lines = text.split('\n').count();
            let said = match (lines, count) {
                (1, 1) => "  1 character selected".to_string(),
                (1, _) => format!("  {count} characters selected"),
                _ => format!("  {lines} lines, {count} characters selected"),
            };
            Line::styled(said, Style::default().fg(Color::Gray))
        }
        None => crate::ui::helpers::offer_line(offer, usize::from(inner.width)),
    };
    frame.render_widget(
        Paragraph::new(under),
        Rect {
            x: inner.x,
            y: hint_y.saturating_sub(2),
            width: inner.width,
            height: 1,
        },
    );

    // ── The text ──
    // The six rows under it are taken (see above). Which lines are shown
    // is said by `editor_first_line`, which the mouse reads too.
    let content_height = inner.height.saturating_sub(6) as usize;
    let content_width = inner.width as usize;
    let visible_start =
        crate::app::layout::editor_first_line(editor.lines.len(), editor.cursor_line, content_height);
    let visible_end = (visible_start + content_height).min(editor.lines.len());
    let selection = editor.selection();
    // Selected text is drawn as a selection in a pane is.
    let selected_style = crate::ui::helpers::selected_style();

    for (screen_row, line_idx) in (visible_start..visible_end).enumerate() {
        let y = inner.y + screen_row as u16;
        // Not into the rows of the suggestions.
        if y + 3 >= hint_y {
            break;
        }

        // A tab is one character: one cell, and one that can be seen.
        let raw = &editor.lines[line_idx].replace('\t', "\u{2192}");
        let chars: Vec<char> = raw.chars().collect();
        let is_current = line_idx == editor.cursor_line;
        // The cursor line scrolls sideways to keep the cursor in sight;
        // every other line shows its start. Lines that start with `#` are
        // drawn as comments.
        let cursor_col = editor.cursor_col.min(chars.len());
        let view_start = match is_current {
            true => crate::app::layout::editor_first_column(cursor_col, content_width),
            false => 0,
        };
        let text_style = if !offer.code && raw.starts_with('#') {
            Style::default()
                .fg(crate::ui::helpers::MUTED)
                .add_modifier(Modifier::ITALIC)
        } else {
            Style::default().fg(Color::White)
        };
        // The columns of this line that are selected; a line break inside
        // the selection shows as one cell after the line's end.
        let (from, to) = match selection {
            Some(((first, from), (last, to))) if (first..=last).contains(&line_idx) => (
                if line_idx == first { from } else { 0 },
                if line_idx == last { to } else { chars.len() + 1 },
            ),
            _ => (0, 0),
        };
        // One cell after the end: for the cursor, or the line break.
        let cells = (chars.len() + 1).min(view_start + content_width.max(1));
        let spans: Vec<Span> = (view_start..cells)
            .map(|col| {
                let style = if is_current && col == cursor_col {
                    Style::default().fg(Color::Black).bg(mode_color)
                } else if (from..to).contains(&col) {
                    selected_style
                } else {
                    text_style
                };
                Span::styled(chars.get(col).copied().unwrap_or(' ').to_string(), style)
            })
            .collect();
        frame.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            },
        );
    }

    // ── Buttons: the selected one filled ──
    let button_y = inner.y + inner.height.saturating_sub(1);
    let save_style = if save_selected {
        Style::default().fg(Color::Black).bg(Color::Green)
    } else {
        Style::default().fg(Color::Green)
    };
    let cancel_style = if save_selected {
        Style::default().fg(Color::Red)
    } else {
        Style::default().fg(Color::Black).bg(Color::Red)
    };
    frame.render_widget(
        Paragraph::new(" [ SAVE ] ").style(save_style),
        Rect {
            x: inner.x,
            y: button_y,
            width: 12,
            height: 1,
        },
    );
    frame.render_widget(
        Paragraph::new(" [ CANCEL ] ").style(cancel_style),
        Rect {
            x: inner.x + 14,
            y: button_y,
            width: 12,
            height: 1,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::render_multiline_editor_popup;
    use crate::app::editor::MultilineEditor;
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    /// The text of a 120x24 screen with the editor drawn on it, unchanged
    /// and with nothing offered.
    fn draw(editor: &MultilineEditor, save_selected: bool) -> String {
        let area = Rect::new(0, 0, 120, 24);
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        terminal
            .draw(|frame| {
                render_multiline_editor_popup(
                    frame,
                    editor,
                    "Edit",
                    area,
                    save_selected,
                    false,
                    &Default::default(),
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..24u16)
            .map(|y| {
                (0..120)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// Edit mode says how to add a line, execute the button and switch it;
    /// the button named is the selected one.
    #[test]
    fn edit_mode_hint_names_the_keys() {
        let mut editor = MultilineEditor::new("text");
        editor.insert_mode = true;
        let screen = draw(&editor, true);
        for part in [
            "[INSERT]",
            "Enter:new line",
            "Ctrl+Shift+Enter or Ctrl+S:Save",
            "Tab:Save/Cancel",
            "Esc:view only",
            "F1:keys",
            "[ SAVE ]",
            "[ CANCEL ]",
        ] {
            assert!(screen.contains(part), "{part:?} missing in\n{screen}");
        }
        assert!(draw(&editor, false).contains("Ctrl+Shift+Enter or Ctrl+S:Cancel"));
    }

    /// View mode: Enter runs the selected button, and the keys used most
    /// are named on the hint line.
    #[test]
    fn view_mode_hint_keeps_enter_for_the_button() {
        let editor = MultilineEditor::new("text");
        let screen = draw(&editor, true);
        for part in [
            "[VIEW ONLY]",
            "Enter:Save",
            "Tab:Save/Cancel",
            "Esc:cancel",
            "?:keys",
            "cc:cut",
            "p/P:paste",
            ":move",
        ] {
            assert!(screen.contains(part), "{part:?} missing in\n{screen}");
        }
    }
}

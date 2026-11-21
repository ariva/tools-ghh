//! Choice popup: a question with several answers, one of them possibly
//! DANGER, and a one-line input for the answers that need a name.

use crate::app::features::ref_actions::RefChoice;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

pub fn render_choice_popup(
    frame: &mut Frame,
    choice: &RefChoice,
    area: Rect,
    refs: &crate::ui::helpers::RefKinds,
) {
    let popup = crate::app::layout::choice_popup_rect_in(choice, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(format!(" {} ", choice.title))
        .borders(Borders::ALL)
        .border_style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        );

    let mut lines: Vec<Line<'static>> = vec![Line::raw("")];
    for text in &choice.lines {
        let mut spans = vec![Span::raw("  ")];
        spans.extend(crate::ui::helpers::highlight_question(
            text,
            refs,
            Style::default().fg(Color::White),
        ));
        lines.push(Line::from(spans));
    }
    if !choice.lines.is_empty() {
        lines.push(Line::raw(""));
    }
    if let Some((label, text)) = &choice.input {
        let label = format!("  {label}: ");
        // Inside the borders, after the label; a long name scrolls there.
        let room = usize::from(popup.width).saturating_sub(2 + label.chars().count() + 1);
        let mut spans = vec![Span::styled(label, Style::default().fg(Color::Yellow))];
        spans.extend(crate::ui::helpers::cursor_spans(
            text,
            choice.cursor,
            room,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ));
        lines.push(Line::from(spans));
        // Always a row, so the popup does not jump when a reason shows.
        lines.push(Line::styled(
            format!("  {}", choice.error.as_deref().unwrap_or("")),
            Style::default().fg(Color::Red),
        ));
    }
    for (index, option) in choice.options.iter().enumerate() {
        let selected = index == choice.selected;
        let color = if option.danger {
            Color::Red
        } else {
            Color::White
        };
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(if option.danger {
                    Color::Red
                } else {
                    Color::Green
                })
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(color)
        };
        lines.push(Line::from(vec![
            Span::raw(if selected { "  > " } else { "    " }),
            Span::styled(option.label.clone(), style),
        ]));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        if choice.input.is_some() {
            "  \u{2191}\u{2193} choose   type the name   Enter accept   Esc cancel"
        } else {
            "  \u{2191}\u{2193} choose   Enter accept   Esc cancel"
        },
        Style::default().fg(crate::ui::helpers::MUTED),
    ));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

#[cfg(test)]
mod tests {
    use super::render_choice_popup;
    use crate::app::features::ref_actions::{ChoiceAction, ChoiceOption, RefChoice};
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    #[test]
    fn popup_shows_question_input_error_and_options() {
        let option = |label: &str, danger: bool| ChoiceOption {
            label: label.into(),
            danger,
            action: ChoiceAction::Cancel,
        };
        let choice = RefChoice {
            title: "Switch to topic".into(),
            lines: vec!["You have uncommitted changes: 2 unstaged.".into()],
            input: Some(("Name".into(), "feature/x".into())),
            cursor: 9,
            error: Some("A branch named feature/x exists already.".into()),
            options: vec![
                option("Stash them, switch", false),
                option("Discard them and switch   DANGER", true),
                option("Cancel", false),
            ],
            selected: 1,
        };
        let area = Rect::new(0, 0, 100, 30);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| render_choice_popup(frame, &choice, area, &Default::default()))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let screen: String = (0..30u16)
            .map(|y| {
                (0..100)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        // The cursor: a yellow cell after the name; inside it, the
        // character under it.
        let cursor_cell = |buffer: &ratatui::buffer::Buffer| -> String {
            (buffer.content().iter())
                .filter(|cell| cell.bg == ratatui::style::Color::Yellow)
                .map(|cell| cell.symbol())
                .collect()
        };
        assert_eq!(cursor_cell(&buffer), " ");
        let inside = RefChoice {
            cursor: 3,
            ..choice.clone()
        };
        terminal
            .draw(|frame| render_choice_popup(frame, &inside, area, &Default::default()))
            .unwrap();
        assert_eq!(cursor_cell(terminal.backend().buffer()), "t");
        // Names in the question lines are coloured as in the confirm popup.
        let named = RefChoice {
            lines: vec!["Leave main for topic at 7c1d2aa?".into()],
            ..choice.clone()
        };
        let refs: crate::ui::helpers::RefKinds = [("topic".to_string(), crate::git::RefKind::Branch)].into();
        terminal
            .draw(|frame| render_choice_popup(frame, &named, area, &refs))
            .unwrap();
        let blue: String = (terminal.backend().buffer().content().iter())
            .filter(|cell| cell.fg == ratatui::style::Color::Indexed(75))
            .map(|cell| cell.symbol())
            .collect();
        assert_eq!(blue, "topic", "main is not a known name here");
        for part in [
            "Switch to topic",
            "You have uncommitted changes: 2 unstaged.",
            "Name: feature/x",
            "exists already",
            "    Stash them, switch",
            "  > Discard them and switch   DANGER",
            "    Cancel",
            "Enter accept",
        ] {
            assert!(screen.contains(part), "{part:?} missing in\n{screen}");
        }
    }
}

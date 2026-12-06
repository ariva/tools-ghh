//! "Repository switched" popup: shown after the Repositories view opened
//! another repository, with where one was and where one is now. Enter,
//! Esc or a click on Close closes it.

use crate::app::features::repos::SwitchedNotice;
use crate::ui::helpers::{MUTED, fit_path, short_path};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Draws the popup over `area`. Its rectangle and the place of the
/// button come from `app::layout::switched_popup_rects_in`, the same the
/// mouse asks; the rows here (blank, From and its path, To and its path,
/// branch, blank, how to close, blank, button) must stay in step with it.
pub fn render_switched_popup(frame: &mut Frame, notice: &SwitchedNotice, to_name: &str, area: Rect) {
    let (popup, button) = crate::app::layout::switched_popup_rects_in(area);
    frame.render_widget(Clear, popup);
    let quiet = Style::default().fg(MUTED);
    // Inside the border, after the label column ("  From  ").
    let room = (popup.width as usize).saturating_sub(11);
    let path = |path: &str| Line::styled(format!("        {}", fit_path(&short_path(path), room)), quiet);
    let lines = vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled("  From  ", quiet),
            Span::styled(notice.from_name.clone(), Style::default().fg(Color::White)),
        ]),
        path(&notice.from_path),
        Line::from(vec![
            Span::styled("  To    ", quiet),
            Span::styled(
                to_name.to_string(),
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            ),
        ]),
        path(&notice.to_path),
        Line::styled(
            (notice.branch.as_ref()).map_or(String::new(), |branch| format!("        on {branch}")),
            quiet,
        ),
        Line::raw(""),
        Line::styled("  Press Enter to close popup", quiet),
        Line::raw(""),
        Line::from(vec![
            // Up to the button's hit zone, less the border.
            Span::raw(" ".repeat((button.x.saturating_sub(popup.x + 1)) as usize)),
            Span::styled(
                "  Close  ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
    ];
    let block = Block::default()
        .title(" Repository switched ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    /// Both repositories are named with their paths, the button is drawn
    /// where the mouse looks for it, and a tiny terminal does not panic.
    #[test]
    fn the_popup_names_both_repositories_and_has_its_button_on_the_hit_zone() {
        let notice = SwitchedNotice {
            from_name: "one".into(),
            from_path: "/work/one".into(),
            to_path: "/work/two".into(),
            branch: Some("feature".into()),
        };
        let area = Rect::new(0, 0, 100, 30);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| render_switched_popup(frame, &notice, "two", area)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y: u16| (0..100).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        let screen: Vec<String> = (0..30).map(row).collect();
        let (popup, button) = crate::app::layout::switched_popup_rects_in(area);
        let inside: Vec<&str> = (screen[popup.y as usize..popup.bottom() as usize].iter())
            .map(|row| row.trim().trim_matches('│').trim_end())
            .collect();
        assert_eq!(
            inside[1..],
            [
                "",
                "  From  one",
                "        /work/one",
                "  To    two",
                "        /work/two",
                "        on feature",
                "",
                "  Press Enter to close popup",
                "",
                "                            Close",
                inside[11],
            ]
        );
        assert!(inside[0].contains(" Repository switched "));
        let drawn: String = (button.x..button.right()).map(|x| buffer[(x, button.y)].symbol()).collect();
        assert_eq!(drawn, "  Close  ");
        assert_eq!(buffer[(button.x, button.y)].bg, Color::Green);
        let (left, right) = (button.x - popup.x, popup.right() - button.right());
        assert!(left.abs_diff(right) <= 1, "centred: {left} left, {right} right");

        let mut tiny = Terminal::new(TestBackend::new(8, 3)).unwrap();
        tiny.draw(|frame| render_switched_popup(frame, &notice, "two", Rect::new(0, 0, 8, 3))).unwrap();
    }
}

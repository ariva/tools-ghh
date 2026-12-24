//! The popup of the shell (`!`, `app/features/shell.rs`): what the shell
//! has drawn, inside a border that names the repository and the keys
//! that stay ghh's.

use crate::app::features::shell::{PopupSize, Shell};
use crate::ui::helpers::MUTED;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph},
};
use tui_term::widget::PseudoTerminal;

/// Draws the popup at `popup` (`app::layout::shell_popup_rect_in`, the
/// same the mouse asks and the shell is sized by).
pub fn render_shell_popup(
    frame: &mut Frame,
    shell: &Shell,
    repo_name: &str,
    size: PopupSize,
    popup: Rect,
) {
    frame.render_widget(Clear, popup);
    let title = match shell.scrolled() {
        0 => format!(" Shell: {repo_name} "),
        rows => format!(" Shell: {repo_name} [{rows} lines back] "),
    };
    let yellow = Style::default().fg(Color::Yellow);
    let below = Line::styled(" Ctrl+\\: hide  exit: end the shell  Shift+PgUp/PgDn, wheel: scroll ", Style::default().fg(MUTED));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(yellow)
        .title(Line::styled(title, yellow.add_modifier(Modifier::BOLD)))
        .title_bottom(below.right_aligned());
    frame.render_widget(PseudoTerminal::new(shell.screen()).block(block), popup);
    // The buttons the mouse presses (`app::layout::shell_buttons_in`).
    if let Some(buttons) = crate::app::layout::shell_buttons_in(popup) {
        // The middle one says which size the popup has: a click gives
        // the next (normal, whole screen, lower half).
        let sized = match size {
            PopupSize::Normal => "[+]",
            PopupSize::Whole => "[=]",
            PopupSize::Lower => "[o]",
        };
        for (button, text) in buttons.into_iter().zip(["[-]", sized, "[x]"]) {
            frame.render_widget(Paragraph::new(text).style(yellow.add_modifier(Modifier::BOLD)), button);
        }
    }
}

// The one test runs `sh` in the popup.
#[cfg(all(test, unix))]
mod tests {
    use crate::app::features::commit_list::testing::{app_with, linear};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    #[cfg(unix)]
    #[test]
    fn the_popup_shows_what_the_shell_printed() {
        let mut app = app_with(linear(3), "shell-popup");
        app.repo_path = std::env::temp_dir();
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 100, 30))));
        for letter in "!echo drawn-$((2 + 3))".chars() {
            app.process_key(KeyEvent::new(KeyCode::Char(letter), KeyModifiers::NONE));
        }
        app.process_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        let started = std::time::Instant::now();
        let text = loop {
            app.poll_shell();
            terminal.draw(|frame| crate::ui::render(frame, &mut app)).unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = (0..30)
                .map(|row| (0..100).map(|column| buffer[(column, row)].symbol()).collect::<String>() + "\n")
                .collect();
            if text.contains("drawn-5") || started.elapsed().as_secs() > 10 {
                break text;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(text.contains("drawn-5"), "{text}");
        assert!(text.contains("Shell: "), "{text}");
        assert!(text.contains("Ctrl+\\: hide"), "{text}");
        assert!(text.contains("[-]─[+]─[x]"), "{text}");
        // Hidden: the mark on the status row.
        app.process_key(KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::CONTROL));
        terminal.draw(|frame| crate::ui::render(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let last: String = (0..100).map(|column| buffer[(column, 29)].symbol()).collect();
        assert!(last.ends_with(crate::app::layout::SHELL_MARK), "{last}");
    }
}

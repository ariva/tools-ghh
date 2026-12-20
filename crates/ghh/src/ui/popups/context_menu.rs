//! Context menu: the list of actions for what was right-clicked, each
//! with its shortcut, in sections named on the line above each.

use crate::app::{ContextMenuAction, ContextMenuState};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

/// Draws the menu into `area` (from `App::context_menu_rect`): one row an
/// action as `- <shortcut> [<label>]`, and a separator row with the name of
/// the section under it. The selected row is filled; a destructive action is red; paste
/// is greyed out when there is no clipboard, opening a repository while
/// `switch_blocked` (`App::switch_blocked`, asked at every draw: the
/// entry comes back the moment the push is over).
pub fn render_context_menu(frame: &mut Frame, area: Rect, menu: &ContextMenuState, switch_blocked: bool) {
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(" Menu ")
        .borders(Borders::ALL)
        .border_style(
            Style::default()
                .fg(Color::LightBlue)
                .add_modifier(Modifier::BOLD),
        );

    let mut lines: Vec<Line> = Vec::with_capacity(menu.content_line_count());
    for (index, action) in menu.actions.iter().enumerate() {
        let disabled = match action {
            ContextMenuAction::PasteClipboard => !menu.clipboard_available,
            ContextMenuAction::RepoOpen => switch_blocked,
            _ => false,
        };
        let mut style = if disabled {
            Style::default().fg(crate::ui::helpers::MUTED)
        } else if action.is_destructive() {
            Style::default().fg(Color::LightRed)
        } else {
            Style::default().fg(Color::Yellow)
        };
        if index == menu.selected {
            style = style.bg(crate::ui::helpers::MUTED).add_modifier(Modifier::BOLD);
        }
        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                format!(
                    "- {} [{}]",
                    menu.shortcut_for(index),
                    action.label(menu.clipboard_available)
                ),
                style,
            ),
            Span::raw(" "),
        ]));
        if menu.has_separator_after(index) {
            // "── name ───": the name of the section under the line, cut
            // when the menu is narrower than it.
            let width = usize::from(area.width.saturating_sub(2));
            let line: String = match menu.separator_label(index) {
                "" => "─".repeat(width),
                label => format!("── {label} {}", "─".repeat(width)).chars().take(width).collect(),
            };
            lines.push(Line::from(Span::styled(
                line,
                Style::default().fg(crate::ui::helpers::MUTED),
            )));
        }
    }

    // Taller than the screen: the part around the cursor, and that there
    // is more above or below.
    let height = usize::from(area.height.saturating_sub(2));
    let first = menu.first_row(height);
    let more = |sign: char| Line::from(format!(" {} more ", crate::ui::helpers::display_glyph(sign))).right_aligned();
    let mut block = block;
    if first > 0 {
        block = block.title_top(more('\u{2191}'));
    }
    if first + height < menu.content_line_count() {
        block = block.title_bottom(more('\u{2193}'));
    }
    frame.render_widget(Paragraph::new(lines).scroll((first as u16, 0)).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::render_context_menu;
    use crate::app::{ContextMenuAction, ContextMenuState};
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    /// Render into a test buffer: the danger fence must carry its label and
    /// the destructive entries must sit below it.
    #[test]
    fn danger_fence_renders_with_label() {
        let menu = ContextMenuState {
            x: 0,
            y: 0,
            actions: vec![
                ContextMenuAction::CopyHash,
                ContextMenuAction::EditCommit,
                ContextMenuAction::SquashFromHere,
            ],
            selected: 0,
            clipboard_available: false,
        };
        let backend = TestBackend::new(40, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| render_context_menu(frame, Rect::new(0, 0, 36, 7), &menu, false))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let rows: Vec<String> = (0..7)
            .map(|y| {
                (0..36)
                    .map(|x| buffer.cell((x, y)).unwrap().symbol().to_string())
                    .collect::<String>()
            })
            .collect();
        let all = rows.join("\n");
        assert!(all.contains("Copy hash"), "menu content missing:\n{all}");
        assert!(all.contains("── rewrites history ─"), "fence label missing:\n{all}");
        assert!(
            all.contains("Edit commit"),
            "destructive entry missing:\n{all}"
        );
        assert!(all.contains("Squash from here"), "entry missing:\n{all}");
        let fence_row = rows.iter().position(|r| r.contains("rewrites history")).unwrap();
        let edit_row = rows.iter().position(|r| r.contains("Edit commit")).unwrap();
        let copy_row = rows.iter().position(|r| r.contains("Copy hash")).unwrap();
        assert!(
            copy_row < fence_row && fence_row < edit_row,
            "fence order wrong:\n{all}"
        );
    }
}

#[cfg(test)]
mod style_tests {
    use super::render_context_menu;
    use crate::app::{ContextMenuAction, ContextMenuState};
    use ratatui::style::{Color, Modifier};
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    const MUTED: Color = crate::ui::helpers::MUTED;

    /// The menu drawn on a 60x12 screen.
    fn draw(menu: &ContextMenuState) -> ratatui::buffer::Buffer {
        draw_with(menu, false)
    }

    /// The same, with the switch to another repository blocked or not.
    fn draw_with(menu: &ContextMenuState, switch_blocked: bool) -> ratatui::buffer::Buffer {
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        terminal
            .draw(|frame| render_context_menu(frame, Rect::new(0, 0, 60, 12), menu, switch_blocked))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    /// The text of each row of that screen.
    fn rows(buffer: &ratatui::buffer::Buffer) -> Vec<String> {
        (0..12u16)
            .map(|y| (0..60).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    /// An item is "- <number> [<label>]"; the selected one is highlighted,
    /// a rewriting one is red.
    #[test]
    fn items_show_their_number_and_the_selected_one_is_highlighted() {
        let menu = ContextMenuState {
            x: 0,
            y: 0,
            actions: vec![
                ContextMenuAction::CopyHash,
                ContextMenuAction::CopyAuthor,
                ContextMenuAction::EditCommit,
            ],
            selected: 1,
            clipboard_available: false,
        };
        let buffer = draw(&menu);
        let rows = rows(&buffer);
        assert!(rows[0].starts_with("┌ Menu ─"), "{:?}", rows[0]);
        assert!(rows[1].starts_with("│ - 1 [Copy hash] "));
        assert!(rows[2].starts_with("│ - 2 [Copy author] "));
        assert!(rows[4].starts_with("│ - 3 [Edit commit…  e] "), "{:?}", rows[4]);
        let cell = |row: u16| &buffer[(4, row)];
        assert_eq!(cell(1).fg, Color::Yellow);
        assert_ne!(cell(1).bg, MUTED);
        assert_eq!(cell(2).bg, MUTED, "the selected item");
        assert!(cell(2).modifier.contains(Modifier::BOLD));
        assert_eq!(cell(4).fg, Color::LightRed, "rewrites history");
        assert_eq!(buffer[(0, 0)].fg, Color::LightBlue, "the border");
    }

    /// Nothing on the clipboard: the paste item says so and is greyed out.
    #[test]
    fn paste_item_is_muted_without_a_clipboard() {
        let mut menu = ContextMenuState {
            x: 0,
            y: 0,
            actions: vec![ContextMenuAction::PasteClipboard],
            selected: 0,
            clipboard_available: false,
        };
        let buffer = draw(&menu);
        assert!(rows(&buffer)[1].starts_with("│ - 0 [No clipboard] "));
        assert_eq!(buffer[(4, 1)].fg, MUTED);
        menu.clipboard_available = true;
        let buffer = draw(&menu);
        assert!(rows(&buffer)[1].starts_with("│ - 0 [Paste from clipboard] "));
        assert_eq!(buffer[(4, 1)].fg, Color::Yellow);
    }

    /// While the switch is blocked (a push runs or asks) the entry that
    /// opens a repository is greyed out; the other entries are not.
    #[test]
    fn open_repository_is_muted_while_the_switch_is_blocked() {
        let menu = ContextMenuState {
            x: 0,
            y: 0,
            actions: vec![ContextMenuAction::RepoCopyName, ContextMenuAction::RepoOpen],
            selected: 0,
            clipboard_available: false,
        };
        // The colour of each entry (the separator row between is skipped).
        let entries = |buffer: &ratatui::buffer::Buffer| -> Vec<Color> {
            (1..12u16)
                .filter(|y| buffer[(2, *y)].symbol() == "-")
                .map(|y| buffer[(4, y)].fg)
                .collect()
        };
        let buffer = draw_with(&menu, true);
        assert!(rows(&buffer).iter().any(|row| row.contains("[Open this repository  Enter]")));
        assert_eq!(entries(&buffer), [Color::Yellow, MUTED]);
        assert_eq!(entries(&draw_with(&menu, false)), [Color::Yellow, Color::Yellow]);
    }
}

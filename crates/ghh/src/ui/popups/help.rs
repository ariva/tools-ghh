//! Help popup: the key list of the active screen, scrollable when it is
//! longer than the popup, with close controls.

use crate::app::App;
use crate::app::features::help_search::{HelpSearch, ResultRow};
use crate::ui::helpers::{MUTED, cursor_spans, highlight_spans};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState},
};

/// Narrowest popup that holds `[ OK ]` and `[X]` inside its borders.
const HELP_MIN_WIDTH: u16 = 10;

/// Lowest one: both borders and the row of `[ OK ]`.
const HELP_MIN_HEIGHT: u16 = 3;

/// What stands in the popup beside its title.
struct Content<'a> {
    title: String,
    /// Rows of text, as many as there are.
    lines: Vec<Line<'a>>,
    /// The first of them shown; one past the end is brought back.
    scroll: usize,
    /// What the keys do, in the title: when there is more than fits, and
    /// always.
    hints: (&'a str, &'a str),
    /// The search, on the lower border.
    find: Option<Line<'a>>,
}

/// Draws the help popup: the help of the mode, a page a search led to, or
/// what the search found.
pub fn render_help(frame: &mut Frame, app: &App, area: Rect) {
    let Some(popup) = app.help_popup_rect().map(|popup| popup.intersection(area)) else {
        return;
    };
    let search = app.help_search.as_ref();
    let find = search.map(|search| find_line(search, popup.width));
    let width = usize::from(popup.width.saturating_sub(4));
    let content = if let Some(search) = app.help_results() {
        let rows = search.rows(width);
        let height = usize::from(crate::app::layout::help_text_pane(popup).height.saturating_sub(2));
        let count = search.count().unwrap_or(0);
        Content {
            title: match count {
                0 => format!("{}: nothing found", app.help_title()),
                _ => format!("{}: {count} found", app.help_title()),
            },
            scroll: search.first_row(rows.len(), height),
            lines: match count {
                0 => nothing_found(&search.text),
                _ => rows.into_iter().map(result_line).collect(),
            },
            hints: if search.typing { ("", "") } else { ("j/k", "Enter: show in the help") },
            find,
        }
    } else {
        let marked = app.help_page().map(|(.., lines)| lines).unwrap_or_default();
        // A question is the heading of its answer.
        let mark = if app.help_page_is_answer() { heading() } else { Style::default().fg(Color::Yellow) };
        Content {
            title: app.help_title(),
            lines: (app.help_lines().into_iter().enumerate())
                .map(|(at, line)| help_line(&line, marked.contains(&at).then_some(mark)))
                .collect(),
            scroll: app.help_scroll,
            hints: ("j/k, PgUp/PgDn: scroll", if marked.is_empty() && search.is_none() { "/: find" } else { "Esc: back" }),
            find,
        }
    };
    draw_popup(frame, popup, content);
}

/// Section dividers, and the question over an answer.
fn heading() -> Style {
    Style::default().fg(Color::LightCyan).add_modifier(Modifier::BOLD)
}

/// A line of a help text. Section dividers (see app/features/help.rs)
/// stand out from the keys, and so does what a search led to: `mark`.
fn help_line(text: &str, mark: Option<Style>) -> Line<'static> {
    let style = if text.starts_with('─') { heading() } else { mark.unwrap_or_default() };
    Line::from(vec![Span::raw("  "), Span::styled(text.to_string(), style)])
}

/// A row of the results: the selected one bold, the words found marked.
fn result_line(row: ResultRow) -> Line<'static> {
    let base = match (row.result, row.selected) {
        (None, _) => heading(),
        (_, true) => Style::default().add_modifier(Modifier::BOLD),
        _ => Style::default(),
    };
    Line::from(highlight_spans(&row.text, base, base.fg(Color::Yellow), &row.marks))
}

/// What is said when there is no result.
fn nothing_found(text: &str) -> Vec<Line<'static>> {
    vec![
        Line::from(format!("  Nothing about \"{}\" in the help, the menu", text.trim())),
        Line::from("  or the FAQ."),
        Line::from("  A key: key:D, key:space, key:ctrl+f.  Esc clears the search."),
    ]
}

/// The search on the lower border, like the find bar of a diff.
fn find_line(search: &HelpSearch, width: u16) -> Line<'static> {
    const LABEL: &str = " find: ";
    const HINT: &str = " Enter: keep  Esc: back ";
    let said = Style::default().fg(if search.count() == Some(0) { Color::Red } else { Color::Yellow });
    let mut spans = vec![Span::styled(LABEL, said)];
    if search.typing {
        let room = usize::from(width).saturating_sub(2 + LABEL.len() + HINT.len()).max(4);
        spans.extend(cursor_spans(&search.text, search.cursor, room, Style::default()));
        spans.push(Span::styled(HINT, Style::default().fg(MUTED)));
    } else {
        spans.push(Span::raw(format!("{} ", search.text)));
    }
    Line::from(spans)
}

/// Draws `content` into `popup`. The zones of `[X]` and `[ OK ]` come from
/// the layout helpers the mouse is tested against.
fn draw_popup(frame: &mut Frame, popup: Rect, content: Content) {
    // Too small for [ OK ] and [X]: they would be drawn outside the buffer
    // and panic, so nothing is drawn.
    if popup.width < HELP_MIN_WIDTH || popup.height < HELP_MIN_HEIGHT {
        return;
    }
    frame.render_widget(Clear, popup);

    // Clamped here too: the terminal may have grown since the last key.
    let max_scroll = crate::app::layout::help_max_scroll(content.lines.len(), popup);
    let scroll = content.scroll.min(max_scroll);
    let hints: Vec<&str> = [(max_scroll > 0, content.hints.0), (true, content.hints.1)]
        .into_iter()
        .filter(|(shown, hint)| *shown && !hint.is_empty())
        .map(|(_, hint)| hint)
        .collect();
    let title = match hints.is_empty() {
        true => format!(" {} ", content.title),
        false => format!(" {} ({}) ", content.title, hints.join(", ")),
    };

    let mut block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(
            Style::default()
                .fg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),
        );
    if let Some(find) = content.find {
        block = block.title_bottom(find);
    }

    frame.render_widget(block, popup);
    // The text keeps clear of the blank row and the [ OK ] row below it.
    let pane = crate::app::layout::help_text_pane(popup);
    let text = Rect::new(
        pane.x + 1,
        pane.y + 1,
        pane.width.saturating_sub(2),
        pane.height.saturating_sub(2),
    );
    frame.render_widget(
        Paragraph::new(content.lines).scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0)),
        text,
    );
    if max_scroll > 0 {
        // On the right border, beside the text rows only.
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight),
            Rect::new(popup.x, text.y, popup.width, text.height),
            &mut ScrollbarState::new(max_scroll + 1).position(scroll),
        );
    }

    // Clickable close controls: [X] on the border's top-right, [ OK ] on the
    // bottom row (zones shared with mouse hit-testing via layout helpers).
    frame.render_widget(
        Paragraph::new(Span::styled(
            "[X]",
            Style::default()
                .fg(Color::LightRed)
                .add_modifier(Modifier::BOLD),
        )),
        crate::app::layout::help_close_rect(popup),
    );
    // Selected by default: Enter accepts it (the only button here).
    frame.render_widget(
        Paragraph::new(Span::styled(
            "[ OK ]",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        crate::app::layout::help_ok_rect(popup),
    );
}

#[cfg(test)]
mod tests {
    use super::{Content, draw_popup, help_line};
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    /// The popup with these lines, as `render_help` draws them.
    fn draw_lines(frame: &mut ratatui::Frame, title: &str, items: &[String], scroll: usize, area: Rect) {
        let content = Content {
            title: title.to_string(),
            lines: items.iter().map(|line| help_line(line, None)).collect(),
            scroll,
            hints: ("j/k, PgUp/PgDn: scroll", ""),
            find: None,
        };
        draw_popup(frame, crate::app::layout::help_popup_rect_in(items.len(), area), content);
    }

    /// [X] and [ OK ] draw exactly on the zones the mouse hit-test uses
    /// (drift catcher, same idea as the search popup's).
    #[test]
    fn close_controls_drawn_at_hit_zones() {
        let area = Rect::new(0, 0, 80, 24);
        let items: Vec<String> = (0..5).map(|i| format!("line {i}")).collect();
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| draw_lines(frame, "Search Help", &items, 0, area))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let find = |needle: &str| -> (u16, u16) {
            let n: Vec<String> = needle.chars().map(|c| c.to_string()).collect();
            for y in 0..24u16 {
                for x in 0..80u16.saturating_sub(n.len() as u16) {
                    if (0..n.len()).all(|i| buffer[(x + i as u16, y)].symbol() == n[i]) {
                        return (x, y);
                    }
                }
            }
            panic!("{needle:?} not drawn");
        };
        let popup = crate::app::layout::help_popup_rect_in(items.len(), area);
        let close = crate::app::layout::help_close_rect(popup);
        let ok = crate::app::layout::help_ok_rect(popup);
        assert_eq!(find("[X]"), (close.x, close.y), "[X] on its hit zone");
        assert_eq!(find("[ OK ]"), (ok.x, ok.y), "[ OK ] on its hit zone");
        assert_eq!(ok.x, popup.x + 2, "buttons left-aligned like other popups");
        // The Enter/Esc hint line is gone — the selected [ OK ] says it all.
        for y in 0..24u16 {
            let row: String = (0..80)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect();
            assert!(!row.contains("Enter"), "stale Enter/Esc hint drawn");
        }
    }

    /// Rows of an 80x24 frame with `items` drawn at `scroll`.
    fn rows(items: &[String], scroll: usize) -> Vec<String> {
        let area = Rect::new(0, 0, 80, 24);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| draw_lines(frame, "Help", items, scroll, area))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..24u16)
            .map(|y| {
                (0..80)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect()
    }

    /// Help longer than the terminal: the end is reachable by scrolling and
    /// the text never runs under [ OK ].
    #[test]
    fn long_help_scrolls_to_its_last_line() {
        let items: Vec<String> = (0..50).map(|i| format!("line-{i:02}")).collect();
        let top = rows(&items, 0).join("\n");
        assert!(top.contains("line-00") && !top.contains("line-49"));
        assert!(top.contains("scroll"), "title says the text scrolls");

        // Past the end on purpose: the renderer clamps.
        let end = rows(&items, 999);
        let joined = end.join("\n");
        assert!(joined.contains("line-49") && !joined.contains("line-00"));
        let ok_row = end.iter().position(|r| r.contains("[ OK ]")).unwrap();
        let last = end.iter().position(|r| r.contains("line-49")).unwrap();
        assert_eq!(last + 2, ok_row, "blank row between text and [ OK ]");
    }

    /// A help that fits is not said to scroll.
    #[test]
    fn short_help_has_no_scroll_hint() {
        let items: Vec<String> = (0..5).map(|i| format!("line-{i:02}")).collect();
        assert!(!rows(&items, 0).join("\n").contains("scroll"));
    }
}

#[cfg(test)]
mod screen_tests {
    use crate::app::App;
    use crate::app::features::commit_list::testing::{app_with, draw, linear, press, rows_of, screen};
    use crate::app::models::{ConfirmAction, Mode};
    use crossterm::event::KeyCode;
    use ratatui::style::{Color, Modifier};

    /// The row and column `needle` is drawn at.
    fn find(rows: &[String], needle: &str) -> Option<(usize, usize)> {
        rows.iter().enumerate().find_map(|(y, row)| {
            row.find(needle)
                .map(|byte| (y, row[..byte].chars().count()))
        })
    }

    /// An app on a small test repository with the help of the commit
    /// list open.
    fn list_help(name: &str) -> App {
        let mut app = app_with(linear(4), name);
        app.list_state.select(Some(0));
        press(&mut app, KeyCode::Char('h'));
        app
    }

    /// Title with the scroll hint, the first lines, the close controls —
    /// and the commit list still behind the popup.
    #[test]
    fn commit_list_help_is_drawn_over_the_list() {
        let mut app = list_help("help-draw-list");
        let rows = screen(&mut app, 120, 30);
        let text = rows.join("\n");
        assert!(text.contains(" Commit List Help (j/k, PgUp/PgDn: scroll, /: find) "));
        assert!(text.contains("── Move around ──"));
        assert!(text.contains("j/k, ↑/↓   navigate commits"));
        assert!(text.contains("[X]") && text.contains("[ OK ]"));
        assert!(!text.contains("q          quit"), "the last line is below");
        assert!(rows[1].contains(" Commits "), "the list is behind: {:?}", rows[1]);
    }

    /// The popup is drawn where the mouse code expects it.
    #[test]
    fn popup_is_drawn_on_the_rect_of_the_hit_test() {
        let mut app = list_help("help-draw-rect");
        let rows = screen(&mut app, 120, 30);
        let popup = app.help_popup_rect().unwrap();
        let (y, x) = find(&rows, "┌ Commit List Help").expect("top border");
        assert_eq!((x as u16, y as u16), (popup.x, popup.y));
        let (y, _) = find(&rows, "[ OK ]").unwrap();
        assert_eq!(y as u16, popup.bottom() - 2);
        assert!(rows[usize::from(popup.bottom()) - 1].contains('└'));
    }

    /// Scrolled to the end: the last line is shown, the first is not.
    #[test]
    fn scrolled_help_shows_its_last_line() {
        let mut app = list_help("help-draw-end");
        screen(&mut app, 120, 30);
        press(&mut app, KeyCode::Char('G'));
        let text = screen(&mut app, 120, 30).join("\n");
        assert!(text.contains("that were selected when the shell was started"));
        assert!(!text.contains("── Move around ──"));
    }

    /// Section names stand out; key lines are plain.
    #[test]
    fn section_names_are_drawn_in_the_colour_of_the_border() {
        let mut app = list_help("help-draw-sections");
        let buffer = draw(&mut app, 120, 30);
        let rows = rows_of(&buffer);
        let (y, x) = find(&rows, "── Move around ──").unwrap();
        let cell = &buffer[(x as u16, y as u16)];
        assert_eq!(cell.fg, Color::LightCyan);
        assert!(cell.modifier.contains(Modifier::BOLD));
        let (y, x) = find(&rows, "j/k, ↑/↓").unwrap();
        let cell = &buffer[(x as u16, y as u16)];
        assert_ne!(cell.fg, Color::LightCyan);
        // The button that Enter presses is the highlighted one.
        let (y, x) = find(&rows, "[ OK ]").unwrap();
        assert_eq!(buffer[(x as u16, y as u16)].bg, Color::Yellow);
    }

    /// What is behind the popup is dimmed, the popup is not.
    #[test]
    fn screen_behind_the_help_is_dimmed() {
        let mut app = list_help("help-draw-dim");
        let buffer = draw(&mut app, 120, 30);
        assert_eq!(buffer[(0, 0)].bg, Color::Indexed(233));
        let popup = app.help_popup_rect().unwrap();
        assert_ne!(buffer[(popup.x + 3, popup.y + 1)].bg, Color::Indexed(233));
    }

    /// Opens the help and scrolls it on a terminal of this size.
    fn draw_help_at(width: u16, height: u16) {
        let mut app = list_help("help-draw-tiny");
        screen(&mut app, width, height);
        press(&mut app, KeyCode::PageDown);
        press(&mut app, KeyCode::Char('G'));
        screen(&mut app, width, height);
    }

    /// A terminal too small for a help line still gets a popup, and no panic.
    #[test]
    fn help_is_drawn_on_small_terminals() {
        for (width, height) in [(40, 10), (20, 6), (10, 3), (10, 1)] {
            draw_help_at(width, height);
        }
    }

    /// On 80 columns no line of the help is cut.
    #[test]
    fn help_is_whole_on_a_terminal_of_80_columns() {
        let mut app = list_help("help-draw-80");
        for (at, line) in app.help_lines().into_iter().enumerate() {
            app.help_scroll = at;
            let text = screen(&mut app, 80, 24).join("\n");
            assert!(text.contains(&line), "{line:?}");
        }
    }

    /// As the search popup does (`popup_survives_tiny_terminals`): on a
    /// terminal too narrow for its buttons the help is not drawn, and
    /// nothing panics.
    #[test]
    fn help_is_not_drawn_on_terminals_narrower_than_its_buttons() {
        for (width, height) in [(9, 5), (3, 3), (1, 1)] {
            draw_help_at(width, height);
            let mut app = list_help("help-draw-narrow");
            let text = screen(&mut app, width, height).join("\n");
            assert!(!text.contains("[X]") && !text.contains("OK"), "{width}x{height}");
        }
    }

    /// In the modes of the commit list the popup carries the title of the
    /// mode and the first line of its help.
    #[test]
    fn help_of_squash_move_and_confirm_is_drawn_with_its_title() {
        for (mode, title) in [
            (Mode::Squash, "Squash Help"),
            (Mode::Move, "Move Commit Help"),
            (Mode::Confirm(ConfirmAction::Quit, true), "Confirm Help"),
        ] {
            let mut app = app_with(linear(4), "help-draw-modes");
            app.list_state.select(Some(0));
            match mode {
                Mode::Squash => {
                    press(&mut app, KeyCode::Char('C'));
                }
                Mode::Move => {
                    app.move_state = Some(crate::app::models::MoveState {
                        chain: vec![0, 1, 2, 3],
                        from: 0,
                        pos: 0,
                    });
                    app.nav.push(Mode::Move);
                }
                other => app.nav.push(other),
            }
            press(&mut app, KeyCode::Char('?'));
            let text = screen(&mut app, 120, 30).join("\n");
            assert!(text.contains(&format!(" {title} ")), "{title}");
            assert!(text.contains(&app.help_lines()[0]), "{title}: first line");
            assert!(!text.contains("Quit ghh?"), "the popup behind is not drawn");
        }
    }

    /// `h` in the debugger opens its help (the keys go to the help from
    /// then on), so the help must be on the screen.
    #[test]
    fn help_of_the_debugger_is_drawn() {
        let mut app = app_with(linear(3), "help-draw-debugger");
        app.process_key(crate::app::input::dispatch::DEBUGGER_KEY);
        press(&mut app, KeyCode::Char('h'));
        assert!(app.show_help, "h opens the help in the debugger");
        let text = screen(&mut app, 120, 30).join("\n");
        assert!(text.contains(" Debug Log Help "), "the popup is not drawn");
        assert!(text.contains("c          clear the log"));
    }
}

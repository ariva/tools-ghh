//! Undo view (0): every change of a branch or tag ghh recorded, newest
//! first, with whether it can be taken back right now.

use super::diff::{render_diff_window, scroll_label};
use crate::app::App;
use crate::ui::helpers::truncate;
use ratatui::{
    Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

pub fn render_undo(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let chunks = crate::app::layout::main_chunks(area, app.splits.details_height);
    // Geometry comes from app::layout so mouse hit-testing always agrees.
    let show_changes = app
        .undo_view
        .as_ref()
        .is_some_and(|view| !view.hide_changes);
    let (list_rect, changes_rect, details_rect) =
        crate::app::layout::undo_regions_in(area, app.splits, show_changes);
    let title = Paragraph::new(crate::ui::helpers::view_title(
        &app.title_layout(chunks[0].width),
        7,
    ));
    frame.render_widget(title, chunks[0]);
    super::details::render_view_status(frame, app, chunks[3]);

    let keep = app.undo.keep();
    let Some(view) = app.undo_view.as_mut() else {
        return;
    };
    let border = |focused: bool| {
        Style::default().fg(if focused {
            Color::Yellow
        } else {
            crate::ui::helpers::MUTED
        })
    };
    let width = usize::from(list_rect.width).saturating_sub(4);
    let what_width = (width * 2 / 5).clamp(20, 48);
    let state_width = width.saturating_sub(11 + what_width + 2);
    let items: Vec<ListItem<'static>> = view
        .rows
        .iter()
        .map(|row| {
            let (state, color) = match &row.blocked {
                None => (
                    format!("can undo: {}", row.entry.action.effect()),
                    Color::Green,
                ),
                Some(reason) => (format!("blocked: {reason}"), Color::Yellow),
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{:<10} ", row.entry.age()),
                    Style::default().fg(Color::Cyan),
                ),
                Span::raw(format!(
                    "{:<what_width$}  ",
                    truncate(&row.entry.action.title(), what_width)
                )),
                Span::styled(truncate(&state, state_width), Style::default().fg(color)),
            ]))
        })
        .collect();
    let block = Block::default()
        .title(format!(
            " Undo ({} of at most {keep} kept) ",
            view.rows.len()
        ))
        .borders(Borders::ALL)
        .border_style(border(!view.changes_focused));
    if items.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Nothing recorded yet. Switching, creating, renaming or deleting a branch or tag adds a line here.",
                Style::default().fg(crate::ui::helpers::MUTED),
            ))
            .block(block),
            list_rect,
        );
    } else {
        let list = List::new(items)
            .block(block)
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD))
            .highlight_symbol("> ");
        frame.render_stateful_widget(list, list_rect, &mut view.list_state);
    }

    if changes_rect.width > 0 {
        let reading = [String::from("Reading…")];
        let shown = view.selected().map(|row| &row.entry.id) == view.changes_for.as_ref();
        let (text, scroll) = match (shown, view.rows.is_empty()) {
            (true, _) => (view.changes.as_slice(), view.changes_scroll),
            (false, true) => (&[][..], 0),
            (false, false) => (&reading[..], 0),
        };
        let meta = scroll_label(scroll, text.len(), changes_rect.height);
        frame.render_widget(
            Paragraph::new(render_diff_window(text, scroll, changes_rect.height)).block(
                Block::default()
                    .title(format!(" Changes [{meta}] "))
                    .borders(Borders::ALL)
                    .border_style(border(view.changes_focused)),
            ),
            changes_rect,
        );
        super::diff::overlay_pictures(frame, text, scroll, changes_rect);
    }

    let quiet = Style::default().fg(crate::ui::helpers::MUTED);
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(row) = view.selected() {
        let action = &row.entry.action;
        lines.push(Line::from(vec![
            Span::styled(
                action.title(),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("    {} ({})", row.entry.when(), row.entry.age()),
                Style::default().fg(Color::Cyan),
            ),
        ]));
        lines.push(Line::raw(format!("{}.", row.was)));
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Undo will:",
            Style::default().add_modifier(Modifier::BOLD),
        ));
        let steps = action.steps();
        let does_width = steps
            .iter()
            .map(|(does, _)| does.chars().count())
            .max()
            .unwrap_or(0);
        for (number, (does, command)) in steps.iter().enumerate() {
            lines.push(Line::from(vec![
                Span::raw(format!("  {}. {does:<does_width$}    ", number + 1)),
                Span::styled(command.clone(), quiet),
            ]));
        }
        if let Some(limit) = action.not_restored() {
            lines.push(Line::from(vec![
                Span::styled("Not restored: ", quiet),
                Span::raw(format!("{limit}.")),
            ]));
        }
        lines.push(match &row.blocked {
            None => Line::styled(
                "Can be undone now: Enter (asks first).",
                Style::default().fg(Color::Green),
            ),
            Some(reason) => Line::styled(
                format!("Cannot be undone now: {reason}. r checks again."),
                Style::default().fg(Color::Yellow),
            ),
        });
    }
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .title(" Details: what undo will do ")
                .borders(Borders::ALL)
                .border_style(quiet),
        ),
        details_rect,
    );
}

#[cfg(test)]
mod tests {
    use crate::app::features::undo::{UndoAction, UndoEntry, UndoRow, UndoViewState};
    use crate::app::models::Mode;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn undo_view_lists_changes_with_their_state() {
        let dir = std::env::temp_dir().join(format!("ghh-undo-ui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::app::App::new(dir, true);
        let row = |action, blocked: Option<&str>| UndoRow {
            entry: UndoEntry {
                id: "1".into(),
                at: 0,
                action,
            },
            blocked: blocked.map(String::from),
            was: "done is called finished now".into(),
        };
        let mut view = UndoViewState {
            rows: vec![
                row(
                    UndoAction::BranchDeleted {
                        name: "feature/search".into(),
                        hash: "7c1d2aa0".repeat(5),
                        upstream: None,
                    },
                    None,
                ),
                row(
                    UndoAction::BranchRenamed {
                        old: "done".into(),
                        new: "finished".into(),
                    },
                    Some("a branch named done exists again"),
                ),
            ],
            ..Default::default()
        };
        view.list_state.select(Some(1));
        view.changes = vec!["diff --git a/x b/x".into(), "+added line".into()];
        view.changes_for = Some("1".into());
        app.undo_view = Some(view);
        app.nav.push(Mode::UndoList);
        let draw = |app: &mut crate::app::App, width: u16| -> String {
            let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
            terminal
                .draw(|frame| super::render_undo(frame, app))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..20)
                .map(|y| {
                    (0..width)
                        .map(|x| buffer[(x, y)].symbol().to_string())
                        .collect::<String>()
                        + "\n"
                })
                .collect()
        };
        // The Changes pane: beside the list, gone when hidden with v and
        // when the terminal is too narrow for both.
        let wide = draw(&mut app, 200);
        assert!(wide.contains(" Changes [") && wide.contains("+added line"), "{wide}");
        assert!(!draw(&mut app, 90).contains(" Changes ["));
        app.undo_view.as_mut().unwrap().hide_changes = true;
        let screen = draw(&mut app, 140);
        assert!(!screen.contains(" Changes ["));
        for part in [
            "0 Undo",
            "Undo (2 of at most 20 kept)",
            "Deleted branch feature/search",
            "can undo: Recreates feature/search at 7c1d2aa.",
            "Renamed done to finished",
            "blocked: a branch named done exists again",
            "Cannot be undone now: a branch named done exists again",
            "Details: what undo will do",
            "done is called finished now.",
            "Undo will:",
            "1. rename finished back to done",
            "git branch -m finished done",
            "Enter: undo the selected change",
        ] {
            assert!(screen.contains(part), "{part:?} missing in\n{screen}");
        }
    }
}

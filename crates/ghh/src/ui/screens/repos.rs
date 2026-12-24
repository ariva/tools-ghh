//! Repositories view (`i`): the repositories ghh was used in; beside the
//! list the last commits of the selected one and the changes of a commit
//! (drawn by the panes of the branches screen), under them its details.

use crate::app::App;
use crate::app::features::repos::{RepoLook, RepoRow};
use crate::ui::helpers::{MUTED, short_path, truncate};
use ratatui::{
    Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph, Wrap},
};

/// Width of the name, the branch and the "opened" column of the list;
/// name and branch get less in a list too narrow for the three.
const NAME_WIDTH: usize = 28;
const HEAD_WIDTH: usize = 20;
const OPENED_WIDTH: usize = 14;
/// The path column is left out when fewer columns than this are free.
const PATH_FROM: usize = 10;

/// How long ago `opened` was, as the list says it; `now` in seconds
/// since the epoch.
fn opened_text(opened: u64, now: u64) -> String {
    match opened {
        0 => "not opened yet".into(),
        _ => crate::app::features::undo::age_text(now.saturating_sub(opened)),
    }
}

/// The Repositories screen: the list, beside it the commits of the
/// selected repository with the changes of one of them (unless hidden
/// or the terminal is too narrow), the Details pane, and the filter line
/// on the status row while it is typed.
pub fn render_repos(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let chunks = crate::app::layout::main_chunks(area, app.splits.repos.details_height);
    // Geometry comes from app::layout so mouse hit-testing always agrees.
    let show_side = app.repos.as_ref().is_some_and(|view| !view.side.side.hidden);
    let (list_rect, commits_rect, changes_rect, about_rect) =
        crate::app::layout::repos_regions_in(area, app.splits, show_side);
    let title = Paragraph::new(crate::ui::helpers::view_title(
        &app.title_layout(chunks[0].width),
        9,
    ));
    frame.render_widget(title, chunks[0]);
    super::details::render_view_status(frame, app, chunks[3]);

    app.refresh_diff_look();
    let files_pct = app.splits.files_pct;
    let look = &mut app.diff_look;
    let shells = &app.shell;
    let Some(view) = app.repos.as_mut() else {
        return;
    };
    if commits_rect.width > 0 {
        super::refs::render_preview(frame, &mut view.side, commits_rect, Default::default());
        super::refs::render_changes(frame, &mut view.side, changes_rect, files_pct, look);
    }
    let list_focused = view.side.side.focus == crate::app::features::refs::RefsFocus::List;
    let now = crate::recent::now();
    // What the borders, the cursor, the mark and the "opened" column
    // leave is shared by name and branch, six parts to four, when it is
    // not enough for both; the path gets what is left after all three.
    let room = usize::from(list_rect.width).saturating_sub(2 + 2 + 3 + OPENED_WIDTH + 1);
    let name_width = NAME_WIDTH.min(room.saturating_sub(2) * 6 / 10);
    let head_width = HEAD_WIDTH.min(room.saturating_sub(name_width + 2));
    let path_width = room.saturating_sub(name_width + 1 + head_width + 1);
    let items: Vec<ListItem<'static>> = (view.rows.iter())
        .map(|row| {
            let row = &view.all[*row];
            let (head, head_style) = match &row.look {
                RepoLook::Repo { head, .. } => (head.as_str(), Style::default().fg(Color::Green)),
                RepoLook::Missing => ("missing", Style::default().fg(Color::Red)),
            };
            ListItem::new(Line::from(vec![
                // `!`: a shell lives for it (`features::shell`). `*`: the open one.
                Span::styled(
                    format!(
                        "{}{} ",
                        if shells.count_for(std::path::Path::new(&row.path), row.current) > 0 { '!' } else { ' ' },
                        if row.current { '*' } else { ' ' },
                    ),
                    Style::default().fg(Color::Yellow),
                ),
                Span::raw(format!("{:<name_width$} ", truncate(&row.name, name_width))),
                Span::styled(format!("{:<head_width$} ", truncate(head, head_width)), head_style),
                Span::styled(
                    format!("{:<OPENED_WIDTH$} ", opened_text(row.opened, now)),
                    Style::default().fg(Color::Cyan),
                ),
                Span::styled(
                    match path_width >= PATH_FROM {
                        true => truncate(&short_path(&row.path), path_width),
                        false => String::new(),
                    },
                    Style::default().fg(MUTED),
                ),
            ]))
        })
        .collect();
    let filtered = match view.filter.is_empty() {
        true => String::new(),
        false => format!(" matching \"{}\"", view.filter),
    };
    let block = Block::default()
        .title(format!(" Repositories ({}){filtered} ", view.rows.len()))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if list_focused { Color::Yellow } else { MUTED }));
    if view.rows.is_empty() {
        let text = match view.all.is_empty() {
            true => "No repositories yet. A adds one by its path.",
            false => "No repository matches. Esc clears the filter.",
        };
        frame.render_widget(
            Paragraph::new(Line::styled(text, Style::default().fg(MUTED))).block(block),
            list_rect,
        );
    } else {
        let list = List::new(items)
            .block(block)
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD))
            .highlight_symbol("> ");
        frame.render_stateful_widget(list, list_rect, &mut view.list_state);
    }

    let about = (view.selected())
        .map(|row| about_lines(row, now, shells.count_for(std::path::Path::new(&row.path), row.current)))
        .unwrap_or_default();
    let name = view.selected().map_or(String::new(), |row| format!("\u{b7} {} ", row.name));
    frame.render_widget(
        Paragraph::new(about).wrap(Wrap { trim: false }).block(
            Block::default()
                .title(format!(" Details {name}"))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(MUTED)),
        ),
        about_rect,
    );
    // The filter line takes the status row while it is typed into: the
    // one of the list, or the one of the commits pane.
    let typed = if view.side.side.commit_filter_input {
        Some(("Filter commits: ", &view.side.side.commit_filter, view.side.side.commit_filter_cursor))
    } else {
        (view.filter_input).then_some(("Filter: ", &view.filter, view.filter_cursor))
    };
    if let Some((label, text, cursor)) = typed {
        const HINT: &str = "   Enter: keep  Esc: clear";
        let room = usize::from(chunks[3].width).saturating_sub(label.len() + HINT.len());
        let mut spans = vec![Span::styled(label, Style::default().fg(Color::Yellow))];
        spans.extend(crate::ui::helpers::cursor_spans(text, cursor, room, Style::default()));
        spans.push(Span::styled(HINT, Style::default().fg(MUTED)));
        frame.render_widget(ratatui::widgets::Clear, chunks[3]);
        frame.render_widget(Paragraph::new(Line::from(spans)), chunks[3]);
    }
}

/// The Details pane: what is known of `row`, and how many `shells` of
/// `!` live for it (the `!` of the list).
fn about_lines(row: &RepoRow, now: u64, shells: usize) -> Vec<Line<'static>> {
    let field = |label: &'static str, value: String| {
        Line::from(vec![Span::styled(format!("{label:<15}"), Style::default().fg(MUTED)), Span::raw(value)])
    };
    let opened = match (row.opened, chrono::DateTime::from_timestamp(row.opened as i64, 0)) {
        (0, _) | (_, None) => opened_text(0, now),
        (_, Some(at)) => format!(
            "{} ({})",
            at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"),
            opened_text(row.opened, now)
        ),
    };
    let mut lines = Vec::new();
    // First: a long path takes two rows and the pane has six.
    if row.current {
        lines.push(Line::styled("This is the currently used repository.", Style::default().fg(Color::Yellow)));
    }
    lines.push(field("Path", row.path.clone()));
    match &row.look {
        RepoLook::Repo { head, origin } => {
            lines.push(field("On", head.clone()));
            lines.push(field("Origin", origin.clone().unwrap_or_else(|| "none".into())));
        }
        RepoLook::Missing => lines.push(Line::styled(
            "The folder is gone. x takes the row off the list.",
            Style::default().fg(Color::Red),
        )),
    }
    // Before the last row: under a long path of the open repository the
    // pane cuts that one, and the list says when it was opened too.
    if shells > 0 {
        lines.push(field("Shells", format!("{shells} open")));
    }
    lines.push(field("Last accessed", opened));
    lines
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::app::features::repos::{RepoLook, RepoRow, ReposState};
    use crate::app::models::Mode;
    use ratatui::{Terminal, backend::TestBackend};

    /// The row names the repository, what is checked out, when it was
    /// opened and, last, its path; a list too narrow for the path keeps
    /// the other three.
    #[test]
    fn the_path_is_the_last_column_where_there_is_room() {
        let dir = std::env::temp_dir().join(format!("ghh-repos-render-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.clone(), true);
        let _ = std::fs::remove_dir(&dir);
        let mut list_state = ratatui::widgets::ListState::default();
        list_state.select(Some(0));
        app.repos = Some(ReposState {
            file: Default::default(),
            all: vec![RepoRow {
                path: "/srv/code/tools-x".into(),
                name: "tools-x".into(),
                opened: 0,
                current: true,
                look: RepoLook::Repo { head: "main".into(), origin: None },
            }],
            rows: vec![0],
            list_state,
            filter: String::new(),
            filter_cursor: 0,
            filter_input: false,
            side: crate::app::features::refs::RefsState::empty(crate::git::RefGroup::Local),
            side_for: None,
            moved_at: std::time::Instant::now(),
        });
        app.nav.push(Mode::Repos);
        let row = |app: &mut App, width: u16| -> String {
            let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
            terminal.draw(|frame| crate::ui::render(frame, app)).unwrap();
            let buffer = terminal.backend().buffer().clone();
            // Row 2: the first row of the list; its pane is 55 % wide.
            (0..width * 55 / 100).map(|x| buffer[(x, 2)].symbol().to_string()).collect()
        };
        let wide = row(&mut app, 180);
        assert!(wide.contains("* tools-x") && wide.contains("main"), "{wide}");
        assert!(wide.contains("not opened yet /srv/code/tools-x"), "{wide}");
        let narrow = row(&mut app, 110);
        assert!(narrow.contains("* tools-x") && narrow.contains("not opened"), "{narrow}");
        assert!(!narrow.contains("/srv"), "{narrow}");
        // Details: the number of shells, only where one lives.
        let row = &app.repos.as_ref().unwrap().all[0];
        let said = |shells| -> Vec<String> {
            super::about_lines(row, 0, shells).iter().map(|line| line.to_string()).collect()
        };
        assert!(said(1).iter().any(|line| line == "Shells         1 open"), "{:?}", said(1));
        assert!(said(1).last().is_some_and(|line| line.starts_with("Last accessed  ")), "{:?}", said(1));
        assert!(!said(0).iter().any(|line| line.contains("Shells")));
        assert_eq!(super::short_path("/srv/x"), "/srv/x");
        if let Some(home) = crate::settings::home_dir().map(|home| home.to_string_lossy().into_owned()) {
            assert_eq!(super::short_path(&format!("{home}/dev/x")), "~/dev/x");
            assert_eq!(super::short_path(&format!("{home}-other/x")), format!("{home}-other/x"));
        }
    }
}

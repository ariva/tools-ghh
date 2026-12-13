//! Stash view (6): the list of stashes, the changes of the selected one,
//! and its details.

use crate::app::App;
use crate::app::features::diff_files::SideFocus;
use crate::ui::helpers::truncate;
use ratatui::{
    Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

/// The whole Stash screen. Without a stash the panes are still drawn and
/// the details pane says how to make one.
pub fn render_stash(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    // Geometry comes from app::layout so mouse hit-testing always agrees.
    let chunks = crate::app::layout::main_chunks(area, app.splits.details_height);
    let (list_rect, changes_rect, details_rect) =
        crate::app::layout::stash_regions_in(area, app.splits);
    let files_pct = app.splits.files_pct;

    let title = Paragraph::new(crate::ui::helpers::view_title(
        &app.title_layout(chunks[0].width),
        6,
    ));
    frame.render_widget(title, chunks[0]);
    super::details::render_view_status(frame, app, chunks[3]);

    app.refresh_diff_look();
    let look = &mut app.diff_look;
    let Some(stash) = app.stash.as_mut() else {
        return;
    };
    let border = |focused: bool| {
        Style::default().fg(if focused {
            Color::Yellow
        } else {
            crate::ui::helpers::MUTED
        })
    };

    // The message gets what the borders, the cursor column, the name and
    // the date leave.
    let message_width = usize::from(list_rect.width).saturating_sub(34);
    let items: Vec<ListItem<'static>> = stash
        .entries
        .iter()
        .map(|e| {
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{:<10} ", e.name),
                    Style::default().fg(Color::Yellow),
                ),
                Span::styled(format!("{} ", e.date), Style::default().fg(Color::Cyan)),
                Span::raw(truncate(&e.message, message_width)),
            ]))
        })
        .collect();
    let list = List::new(items)
        .block(
            Block::default()
                .title(format!(" Stashes ({}) ", stash.entries.len()))
                .borders(Borders::ALL)
                .border_style(border(stash.focus == SideFocus::List)),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD))
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, list_rect, &mut stash.list_state);

    // ── Files column and Changes pane ──
    super::files_column::render_side_changes(
        frame,
        changes_rect,
        files_pct,
        super::files_column::SideChanges {
            lines: &stash.diff_lines,
            scroll: stash.diff_scroll,
            loading: false,
            files_focused: stash.focus == SideFocus::Files,
            patch_focused: stash.focus == SideFocus::Changes,
        },
        &mut stash.files,
        look,
    );

    // ── Details pane ──
    let lines = details_lines(stash);
    let details = Paragraph::new(lines).block(
        Block::default()
            .title(" Stash Details ")
            .borders(Borders::ALL)
            .border_style(border(false)),
    );
    frame.render_widget(details, details_rect);
}

/// The Details pane: the stash under the cursor, its message and what it
/// changes; drawn, and copied as text (`screens::details_text`).
pub(super) fn details_lines(stash: &crate::app::features::stash::StashState) -> Vec<Line<'static>> {
    let label = |text: &'static str| Span::styled(text, Style::default().fg(crate::ui::helpers::MUTED));
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(e) = stash.selected() {
        lines.push(Line::from(vec![
            Span::styled(
                e.name.clone(),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}", &e.hash[..7.min(e.hash.len())]),
                Style::default().fg(Color::Yellow),
            ),
            label("   base: "),
            Span::raw(e.base.clone()),
            label("   date: "),
            Span::styled(e.date.clone(), Style::default().fg(Color::Cyan)),
            label("   author: "),
            Span::styled(e.author.clone(), Style::default().fg(Color::Green)),
        ]));
        lines.push(Line::from(vec![
            label("Message: "),
            Span::raw(e.message.clone()),
        ]));
        lines.extend(stash.stat_lines.iter().map(|l| Line::raw(l.clone())));
    } else {
        lines.push(Line::styled(
            "No stashes — create one with `git stash` (add -u to include untracked files).",
            Style::default().fg(crate::ui::helpers::MUTED),
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use crate::app::features::diff_files::{DiffFiles, SideFocus};
    use crate::app::features::stash::StashState;
    use crate::app::models::{ConfirmAction, Mode};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    /// Landmarks of all three panes, plus the key flow around them: focus
    /// switch, drop asks first (default No) and cancelling changes nothing.
    #[test]
    fn stash_screen_draws_panes_and_guards_drop() {
        let dir = std::env::temp_dir().join(format!("ghh-stash-render-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::app::App::new(dir.clone(), true);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        let entry = |n: usize, message: &str| crate::git::StashEntry {
            name: format!("stash@{{{n}}}"),
            hash: format!("{n:040x}"),
            date: "2026-11-20 14:02".into(),
            author: "Ann".into(),
            base: "9f8e7d6".into(),
            message: message.into(),
        };
        let mut list_state = ratatui::widgets::ListState::default();
        list_state.select(Some(0));
        let patch: Vec<String> = [
            "diff --git a/a.rs b/a.rs",
            "+added line",
            "-removed line",
            "diff --git a/src/b.rs b/src/b.rs",
            "new file mode 100644",
            "+second file",
        ]
        .map(String::from)
        .to_vec();
        let mut files = DiffFiles::default();
        files.set(&patch);
        app.stash = Some(StashState {
            entries: vec![
                entry(0, "On main: fix auth"),
                entry(1, "WIP on main: older"),
            ],
            list_state,
            diff_lines: patch.clone(),
            diff_scroll: 0,
            files,
            stat_lines: vec![
                "1 file changed, 1 insertion(+)".into(),
                "a.rs | 2 +-".into(),
            ],
            focus: SideFocus::List,
        });
        app.nav.push(Mode::Stash);

        let screen = |app: &mut crate::app::App| {
            let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
            terminal
                .draw(|frame| crate::ui::render(frame, app))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            buffer
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        let text = screen(&mut app);
        for needle in [
            "6 Stashes",
            "Stashes (2)",
            "stash@{1}",
            "WIP on main: older",
            "+added line",
            "Files [2]",
            "All files",
            "M a.rs +1 -1",
            "A src/b.rs +1 -0",
            "+second file",
            "Stash Details",
            "base: 9f8e7d6",
            "Message: On main: fix auth",
            "1 file changed",
        ] {
            assert!(text.contains(needle), "{needle:?} missing");
        }

        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        // Tab: the Files column. A file picked there is the only one in
        // the Changes pane, and its title names it.
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.stash.as_ref().unwrap().focus, SideFocus::Files);
        app.handle_key(key(KeyCode::Down));
        let one = screen(&mut app);
        assert!(one.contains("Changes \u{b7} a.rs ["), "the file is named");
        assert!(one.contains("+added line") && !one.contains("+second file"));
        app.handle_key(key(KeyCode::Up)); // All files
        assert!(screen(&mut app).contains("+second file"));
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.stash.as_ref().unwrap().focus, SideFocus::Changes);
        app.handle_key(key(KeyCode::Down)); // scrolls the diff, selection stays
        assert_eq!(app.stash.as_ref().unwrap().diff_scroll, 1);
        assert_eq!(app.stash.as_ref().unwrap().list_state.selected(), Some(0));

        app.handle_key(key(KeyCode::Char('d')));
        assert!(matches!(
            app.mode(),
            Mode::Confirm(ConfirmAction::StashDrop { .. }, false)
        ));
        let popup = screen(&mut app);
        assert!(popup.contains("DANGER") && popup.contains("Drop stash@{0}?"));
        assert!(
            popup.contains("6 Stashes"),
            "stash screen stays under the popup"
        );
        app.handle_key(key(KeyCode::Enter)); // default No
        assert!(matches!(app.mode(), Mode::Stash));
        assert_eq!(app.stash.as_ref().unwrap().entries.len(), 2);

        app.handle_key(key(KeyCode::Esc));
        assert!(app.stash.is_none() && matches!(app.mode(), Mode::Normal));
    }

    /// With no stash the three panes are still there and the bottom one
    /// says how a stash is made.
    #[test]
    fn an_empty_stash_list_says_how_to_make_a_stash() {
        let dir = std::env::temp_dir().join(format!("ghh-stash-render-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::app::App::new(dir.clone(), true);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        app.stash = Some(StashState {
            entries: Vec::new(),
            list_state: ratatui::widgets::ListState::default(),
            diff_lines: Vec::new(),
            diff_scroll: 0,
            files: DiffFiles::default(),
            stat_lines: Vec::new(),
            focus: SideFocus::List,
        });
        app.nav.push(Mode::Stash);
        app.status_message = Some("No stashes.".into());
        let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
        terminal.draw(|frame| crate::ui::render(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        for needle in [
            "6 Stashes",
            "Stashes (0)",
            "Files [0]",
            "Changes [",
            "Stash Details",
            "No stashes — create one with `git stash`",
            "No stashes.",
            "a: apply",
            "p: pop",
            "d: drop",
        ] {
            assert!(text.contains(needle), "{needle:?} missing in\n{text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

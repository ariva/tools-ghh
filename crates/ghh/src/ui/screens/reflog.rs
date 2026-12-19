//! Reflog view (8): the entries of a reflog, the changes of the selected
//! one, and its details.

use crate::app::App;
use crate::app::features::diff_files::SideFocus;
use crate::app::features::reflog::ReflogState;
use crate::git::ReflogEntry;
use crate::ui::helpers::{MUTED, sign_cell, truncate};
use ratatui::{
    Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

/// Width of the kind column: `commit (amend)`, `rebase (finish)`.
const KIND_WIDTH: usize = 16;

/// Colour of an entry's kind: what moved the ref.
fn kind_style(kind: &str) -> Style {
    let word = kind.split(' ').next().unwrap_or("");
    Style::default().fg(match word {
        "commit" => Color::Green,
        "checkout" => Color::Cyan,
        "reset" => Color::Red,
        "rebase" | "pull" | "merge" | "cherry-pick" | "revert" => Color::Magenta,
        _ => MUTED,
    })
}

/// `text` with every full hash cut to its first 7 characters (`reset:
/// moving to <40 hex>`): the row has no room for them.
fn short_hashes(text: &str) -> String {
    let words: Vec<&str> = text
        .split(' ')
        .map(|word| match word.len() == 40 && word.chars().all(|c| c.is_ascii_hexdigit()) {
            true => &word[..7],
            false => word,
        })
        .collect();
    words.join(" ")
}

/// The whole Reflog screen: the list, the changes of the entry under the
/// cursor, the Details pane, and the filter line on the status row while
/// it is typed.
pub fn render_reflog(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    // Geometry comes from app::layout so mouse hit-testing always agrees.
    let chunks = crate::app::layout::main_chunks(area, app.splits.reflog.details_height);
    let show_changes = app.reflog.as_ref().is_some_and(|view| !view.hide_changes);
    let (list_rect, changes_rect, details_rect) =
        crate::app::layout::reflog_regions_in(area, app.splits, show_changes);
    let files_pct = app.splits.files_pct;
    let title = Paragraph::new(crate::ui::helpers::view_title(&app.title_layout(chunks[0].width), 10));
    frame.render_widget(title, chunks[0]);
    super::details::render_view_status(frame, app, chunks[3]);

    app.refresh_diff_look();
    let look = &mut app.diff_look;
    let Some(view) = app.reflog.as_mut() else {
        return;
    };
    let border = |focused: bool| Style::default().fg(if focused { Color::Yellow } else { MUTED });

    // The text gets what the borders, the cursor, the mark, the number,
    // the date and the kind leave.
    let number_width = view.all.len().saturating_sub(1).to_string().len();
    let text_width = usize::from(list_rect.width).saturating_sub(2 + 2 + 2 + number_width + 1 + 16 + 1 + KIND_WIDTH + 1);
    let items: Vec<ListItem<'static>> = (view.rows.iter())
        .map(|row| {
            let entry = &view.all[*row];
            let lost = view.is_lost(entry);
            // What git wrote, and the subject when that says more.
            let said = short_hashes(&entry.text);
            let text = match entry.text == entry.subject || entry.subject.is_empty() {
                true => said,
                false => format!("{said}  {}", entry.subject),
            };
            ListItem::new(Line::from(vec![
                sign_cell(if lost { '*' } else { ' ' }, Color::Yellow),
                Span::raw(" "),
                Span::styled(format!("{row:>number_width$} "), Style::default().fg(MUTED)),
                Span::styled(format!("{:<16} ", entry.date), Style::default().fg(Color::Cyan)),
                Span::styled(format!("{:<KIND_WIDTH$} ", truncate(&entry.kind, KIND_WIDTH)), kind_style(&entry.kind)),
                Span::styled(
                    truncate(&text, text_width),
                    if lost { Style::default().fg(Color::Yellow) } else { Style::default() },
                ),
            ]))
        })
        .collect();
    let mut title = format!(" Reflog: {} ({})", view.ref_label(), view.rows.len());
    if view.all.len() == crate::git::REFLOG_LIMIT {
        title.push_str(" newest");
    }
    match (&view.lost, view.only_lost) {
        (None, _) => title.push_str("  looking for lost commits\u{2026}"),
        (Some(_), true) => title.push_str("  only lost"),
        (Some(_), false) => match view.lost_count() {
            0 => {}
            count => title.push_str(&format!("  {count} only here")),
        },
    }
    if !view.filter.is_empty() {
        title.push_str(&format!("  matching \"{}\"", view.filter));
    }
    title.push(' ');
    let block = Block::default().title(title).borders(Borders::ALL).border_style(border(view.focus == SideFocus::List));
    if view.rows.is_empty() {
        let text = match (view.all.is_empty(), view.only_lost) {
            (true, _) => "No entries: this ref has no reflog. N: another ref",
            (false, true) => "Every commit of this reflog is on a branch, a tag or a stash. O: all entries",
            (false, false) => "No entry matches. Esc clears the filter.",
        };
        frame.render_widget(Paragraph::new(Line::styled(text, Style::default().fg(MUTED))).block(block), list_rect);
    } else {
        let list = List::new(items)
            .block(block)
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD))
            .highlight_symbol("> ");
        frame.render_stateful_widget(list, list_rect, &mut view.list_state);
    }

    // ── Files column and Changes pane ──
    // Hidden with `v`: the list has the whole width.
    if changes_rect.width > 0 {
        super::files_column::render_side_changes(
            frame,
            changes_rect,
            files_pct,
            super::files_column::SideChanges {
                lines: &view.diff_lines,
                scroll: view.diff_scroll,
                loading: !view.changes_ready(),
                files_focused: view.focus == SideFocus::Files,
                patch_focused: view.focus == SideFocus::Changes,
            },
            &mut view.files,
            look,
        );
    }

    // ── Details pane ──
    let lines = match view.selected() {
        Some(entry) => details_lines(view, entry),
        None => Vec::new(),
    };
    let what = if view.entry_diff { "the entry's change" } else { "the entry's commit" };
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .title(format!(" Details \u{b7} changes: {what} (d) "))
                .borders(Borders::ALL)
                .border_style(border(false)),
        ),
        details_rect,
    );

    if view.filter_input {
        const LABEL: &str = "Filter: ";
        const HINT: &str = "   Enter: keep  Esc: clear";
        let room = usize::from(chunks[3].width).saturating_sub(LABEL.len() + HINT.len());
        let mut spans = vec![Span::styled(LABEL, Style::default().fg(Color::Yellow))];
        spans.extend(crate::ui::helpers::cursor_spans(&view.filter, view.filter_cursor, room, Style::default()));
        spans.push(Span::styled(HINT, Style::default().fg(MUTED)));
        frame.render_widget(ratatui::widgets::Clear, chunks[3]);
        frame.render_widget(Paragraph::new(Line::from(spans)), chunks[3]);
    }
}

/// The Details pane: the entry as git names it, the commit the ref was
/// put on and the one it was on before.
pub(super) fn details_lines(view: &ReflogState, entry: &ReflogEntry) -> Vec<Line<'static>> {
    let label = |text: &'static str| Span::styled(text, Style::default().fg(MUTED));
    let said = match entry.kind.is_empty() {
        true => entry.text.clone(),
        false => format!("{}: {}", entry.kind, entry.text),
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled(entry.selector.clone(), Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
            label("   date: "),
            Span::styled(entry.date.clone(), Style::default().fg(Color::Cyan)),
            label("   by: "),
            Span::styled(entry.who.clone(), Style::default().fg(Color::Green)),
        ]),
        Line::from(vec![label("did   "), Span::raw(said)]),
    ];
    let mut now = vec![
        label("now   "),
        Span::styled(format!("{}  ", entry.short_hash()), Style::default().fg(Color::Yellow)),
        Span::raw(entry.subject.clone()),
    ];
    match &view.lost {
        Some(_) if view.is_lost(entry) => now.push(Span::styled(
            "   only this reflog keeps it: B makes a branch here",
            Style::default().fg(Color::Yellow),
        )),
        Some(_) => now.push(label("   on a branch, a tag or a stash")),
        None => {}
    }
    lines.push(Line::from(now));
    let before = match &entry.previous {
        Some(hash) => Span::styled(hash[..7.min(hash.len())].to_string(), Style::default().fg(Color::Yellow)),
        None => label("not known: the oldest entry read"),
    };
    lines.push(Line::from(vec![label("was   "), before]));
    lines
}

#[cfg(test)]
mod tests {
    use crate::app::features::reflog::ReflogState;
    use crate::app::models::Mode;
    use crate::git::ReflogEntry;
    use ratatui::{Terminal, backend::TestBackend};
    use std::collections::HashSet;

    /// The list with its marks, the title, the Details pane and the
    /// strip that names the view.
    #[test]
    fn reflog_screen_draws_entries_marks_and_details() {
        let dir = std::env::temp_dir().join(format!("ghh-reflog-render-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::app::App::new(dir.clone(), true);
        // Nothing is left behind in the temp folder: the app needs it
        // only to start.
        let _ = std::fs::remove_dir(&dir);
        let entry = |n: usize, kind: &str, text: &str, subject: &str| ReflogEntry {
            selector: format!("HEAD@{{{n}}}"),
            date: "2026-12-07 21:54".into(),
            who: "Ann".into(),
            kind: kind.into(),
            text: text.into(),
            hash: format!("{:040x}", n + 10),
            subject: subject.into(),
            previous: Some(format!("{:040x}", n + 11)),
        };
        let entries = vec![
            entry(0, "reset", "moving to HEAD~1", "second"),
            entry(1, "commit (amend)", "third, amended", "third, amended"),
            entry(2, "checkout", "moving from topic to main", "third"),
            entry(3, "reset", &format!("moving to {:040x}", 99), "fourth"),
        ];
        let lost = HashSet::from([entries[1].hash.clone()]);
        let mut view = ReflogState::of("HEAD", entries, lost);
        view.select_row(1);
        app.reflog = Some(view);
        app.nav.push(Mode::Reflog);

        let mut terminal = Terminal::new(TestBackend::new(170, 30)).unwrap();
        terminal.draw(|frame| crate::ui::render(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        for needle in [
            "6 Reflog",
            " Reflog: HEAD (4)  1 only here ",
            "reset            moving to 0000000  fourth",
            "  0 2026-12-07 21:54 reset            moving to HEAD~1  second",
            "* 1 2026-12-07 21:54 commit (amend)   third, amended",
            "HEAD@{1}   date: 2026-12-07 21:54   by: Ann",
            "did   commit (amend): third, amended",
            "only this reflog keeps it",
            "was   000000",
            "Details \u{b7} changes: the entry's commit (d)",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
        }

        // `v`: the list alone, over the whole width.
        assert!(text.contains(" Changes"), "{text}");
        app.reflog.as_mut().unwrap().show_changes(false);
        terminal.draw(|frame| crate::ui::render(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(!text.contains(" Changes") && !text.contains(" Files"), "{text}");
        assert!(text.contains("* 1 2026-12-07 21:54 commit (amend)   third, amended"), "{text}");
    }
}

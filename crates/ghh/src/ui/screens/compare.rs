//! Compare view: the commits only one of the two sides has, the files that
//! differ and the changes (drawn by the panes of the branches screen), and
//! under them in words what is compared.

use super::refs::CommitsPane;
use crate::app::App;
use crate::app::features::compare::{CompareSide, CompareView};
use crate::app::features::refs::RefsFocus;
use crate::ui::helpers::{MUTED, truncate};
use ratatui::{
    Frame,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
};

pub fn render_compare(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let chunks = crate::app::layout::main_chunks(area, app.splits.compare.details_height);
    // Geometry comes from app::layout so mouse hit-testing always agrees.
    let (commits_rect, changes_rect, details_rect) = crate::app::layout::compare_regions_in(area, app.splits);
    let title = Paragraph::new(crate::ui::helpers::view_title(
        &app.title_layout(chunks[0].width),
        app.base_view(),
    ));
    frame.render_widget(title, chunks[0]);
    super::details::render_view_status(frame, app, chunks[3]);

    app.refresh_diff_look();
    let files_pct = app.splits.files_pct;
    let look = &mut app.diff_look;
    let Some(view) = app.compare.as_mut() else {
        return;
    };
    match view.no_commits() {
        Some(why) => frame.render_widget(
            Paragraph::new(Line::styled(why, Style::default().fg(MUTED))).wrap(Wrap { trim: false }).block(
                Block::default()
                    .title(commits_title(view, commits_rect.width))
                    .borders(Borders::ALL)
                    .border_style(super::refs::border(view.side.side.focus == RefsFocus::Commits)),
            ),
            commits_rect,
        ),
        None => {
            let pane = CommitsPane { title: Some(commits_title(view, commits_rect.width)), ..Default::default() };
            super::refs::render_preview(frame, &mut view.side, commits_rect, pane);
        }
    }
    super::refs::render_changes(frame, &mut view.side, changes_rect, files_pct, look);
    frame.render_widget(
        Paragraph::new(details_lines(view)).block(
            Block::default().title(" Compare ").borders(Borders::ALL).border_style(super::refs::border(false)),
        ),
        details_rect,
    );
    super::refs::render_commit_filter(frame, &view.side, chunks[3]);
}

/// Both sides with their counts, the one shown in brackets and bold, the
/// other in the colour of what can be clicked; then the filter.
fn commits_title(view: &CompareView, width: u16) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for (text, shown) in view.title_names(width) {
        let style = match shown {
            true => Style::default().add_modifier(Modifier::BOLD),
            false => Style::default().fg(Color::Cyan),
        };
        spans.extend([Span::styled(text, style), Span::raw(if spans.len() == 1 { "  " } else { " " })]);
    }
    let filter = &view.side.side.commit_filter;
    if !filter.is_empty() {
        let found = match view.side.preview.len() {
            _ if view.side.preview_reading() || *filter != view.side.side.preview_filter => "\u{2026}".to_string(),
            n if n >= view.side.preview_limit() => format!("{n}+"),
            n => n.to_string(),
        };
        spans.push(Span::raw(format!("\u{b7} \"{}\": {found} ", truncate(filter, 12))));
    }
    Line::from(spans)
}

/// The lines under the panes; drawn, and copied as text.
pub(super) fn details_lines(view: &CompareView) -> Vec<Line<'static>> {
    let muted = Style::default().fg(MUTED);
    let many = |count: usize, what: &str| format!("{count} {what}{}", if count == 1 { "" } else { "s" });
    let facts = &view.facts;
    let mut lines = vec![Line::styled(
        view.in_words(),
        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
    )];
    // What is shown comes before how much the whole is.
    let only = (view.only_commit())
        .then(|| view.side.preview.get(view.side.side.selected))
        .flatten()
        .map(|commit| format!("Only {} is shown, Esc: all.  ", commit.short_hash));
    let mut size = vec![Span::styled(only.unwrap_or_default(), Style::default().fg(Color::Yellow))];
    match (facts.size, &facts.parted) {
        (Some((0, ..)), _) => size.push(Span::raw("No file differs.")),
        (Some((files, added, removed)), _) => size.extend([
            Span::raw(format!("{}  ", many(files, "file"))),
            Span::styled(format!("+{added}"), Style::default().fg(Color::Green)),
            Span::raw(" "),
            Span::styled(format!("-{removed}"), Style::default().fg(Color::Red)),
            Span::raw(" lines"),
        ]),
        (None, Some(None)) => size.push(Span::styled(
            "They have no commit in common: compare them as they are now (. menu).",
            Style::default().fg(Color::Yellow),
        )),
        _ if view.facts_reading() => size.push(Span::styled("Counting the files\u{2026}", muted)),
        // Told in the changes pane why.
        _ => size.push(Span::styled("Not counted.", muted)),
    }
    // The Files column has fewer files than the number says.
    let side = &view.side.side;
    if !view.only_commit() && side.changes.last().is_some_and(|line| line.starts_with(crate::git::PATCH_CUT)) {
        size.push(Span::styled(
            format!("  Too large to show: above are the first {}.", many(side.files.files.len(), "file")),
            Style::default().fg(Color::Yellow),
        ));
    }
    lines.push(Line::from(size));
    // The names one under the other, the commits in one column. A commit
    // has no name but the hash its line starts with.
    const PARTED: &str = "Parted at";
    let named = |side: &CompareSide| if side.is_ref || side.rev.is_none() { side.label.clone() } else { "Commit".into() };
    let names = [named(&view.from), named(&view.to), PARTED.to_string()];
    let wide = names.iter().map(|name| name.chars().count()).max().unwrap_or(0).min(24);
    let field = |name: &str, value: String| {
        Line::from(vec![Span::styled(format!("{:<wide$}  ", truncate(name, wide)), muted), Span::raw(value)])
    };
    let summary = |summary: &Option<String>| summary.clone().unwrap_or_else(|| "\u{2026}".into());
    let on_top = if view.to.rev.is_none() { "on top of " } else { "" };
    lines.push(field(&names[0], summary(&facts.sides.0)));
    lines.push(field(&names[1], format!("{on_top}{}", summary(&facts.sides.1))));
    match &facts.parted {
        // One side is where the other started: named already.
        Some(at) if at.is_some() && (*at == facts.sides.0 || *at == facts.sides.1) => {}
        Some(Some(at)) => lines.push(field(PARTED, at.clone())),
        Some(None) if facts.size.is_some() => {
            lines.push(Line::styled("The two have no commit in common.", Style::default().fg(Color::Yellow)))
        }
        _ => {}
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::models::{ContextMenuAction, Mode};
    use crate::git::refs::testing::{repo, run};
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};

    /// The screen once everything is read, a row a string.
    fn drawn(app: &mut App, width: u16) -> Vec<String> {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            app.maybe_poll_compare();
            let view = app.compare.as_ref().unwrap();
            if !view.facts_reading() && view.side.changes_shown() && view.side.preview_for.is_some() {
                break;
            }
            assert!(Instant::now() < until, "not read");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        terminal.draw(|frame| render_compare(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..24).map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>()).collect()
    }

    /// In 80 columns the subject is there, the author and the date give
    /// way; the details name both sides and where they parted, whole.
    #[test]
    fn the_view_says_what_is_compared_in_a_narrow_terminal_too() {
        let dir = repo("cmp-draw");
        let mut app = App::new(dir.clone(), true);
        app.enter_refs(crate::git::RefGroup::Local);
        app.refs.as_mut().unwrap().select_named(Some("refs/heads/topic"));
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        assert!(matches!(app.mode(), Mode::Compare));
        let rows = drawn(&mut app, 80);
        assert!(rows[1].contains("[topic 2]  main 1"), "{}", rows[1]);
        assert!(rows[2].contains("topic two") && !rows[2].contains("Tester"), "{}", rows[2]);
        let text = rows.join("\n");
        assert!(text.contains("main \u{2192} topic: only what topic did since they parted"), "{text}");
        assert!(text.contains("1 file  +1 -0 lines"), "{text}");
        assert!(text.contains("\"topic two\" (Tester)") && text.contains("Parted at  "), "{text}");
        assert!(drawn(&mut app, 150)[2].contains("Tester"), "room for the author");
        // A patch that was cut: the numbers are of all of it, the files not.
        let changes = &mut app.compare.as_mut().unwrap().side.side.changes;
        changes.push(format!("{}8.0 MB are read.", crate::git::PATCH_CUT));
        let text = drawn(&mut app, 80).join("\n");
        assert!(text.contains("1 file  +1 -0 lines  Too large to show: above are the first 1 file."), "{text}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// One commit under two names: in words, not an empty pane.
    #[test]
    fn the_same_commit_is_said_in_the_pane_of_the_commits() {
        let dir = repo("cmp-draw-same");
        run(&dir, &["branch", "twin", "main"]);
        let mut app = App::new(dir.clone(), true);
        app.enter_refs(crate::git::RefGroup::Local);
        app.refs.as_mut().unwrap().select_named(Some("refs/heads/twin"));
        app.run_compare_action(ContextMenuAction::CompareWithCurrent);
        let text = drawn(&mut app, 100).join("\n");
        assert!(text.contains("main and twin are the same"), "{text}");
        assert!(text.contains("No file differs.") && !text.contains("Parted at"), "{text}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

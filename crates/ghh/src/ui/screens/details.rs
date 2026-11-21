use crate::app::{App, VisibleRow};
use crate::git::{CommitInfo, CommitStats};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

/// Bottom pane for the "Uncommitted changes" row: counts, then one file
/// per line as far as the pane is high.
pub fn render_working_tree_details(
    frame: &mut Frame,
    working_tree: &crate::app::features::working_tree::WorkingTreeState,
    focused: bool,
    area: Rect,
) {
    use crate::git::StageState;
    let (staged, unstaged, untracked) = working_tree.counts();
    let mut lines = vec![Line::from(vec![
        Span::styled("Uncommitted: ", Style::default().fg(Color::Yellow)),
        Span::raw(format!(
            "{staged} staged, {unstaged} unstaged, {untracked} untracked"
        )),
        Span::styled(
            "   Enter / s: staging   v: changes   Tab: scroll this list",
            Style::default().fg(crate::ui::helpers::MUTED),
        ),
    ])];
    lines.extend(working_tree.files.iter().map(|file| {
        let (state, color) = match file.stage_state {
            StageState::Staged => ("staged", Color::Green),
            StageState::Unstaged => ("unstaged", Color::Red),
            StageState::Untracked => ("untracked", crate::ui::helpers::MUTED),
        };
        Line::from(vec![
            Span::styled(format!("{} ", file.status_char), Style::default().fg(color)),
            Span::styled(format!("{state:<9} "), Style::default().fg(color)),
            Span::raw(file.path.clone()),
        ])
    }));
    let position = crate::ui::screens::diff::scroll_label(
        working_tree.details_scroll,
        lines.len(),
        area.height,
    );
    let block = Block::default()
        .title(format!(" Details [{position}] "))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if focused {
            Color::Yellow
        } else {
            crate::ui::helpers::MUTED
        }));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .scroll((working_tree.details_scroll as u16, 0)),
        area,
    );
}

pub fn render_details(
    frame: &mut Frame,
    commit: Option<&CommitInfo>,
    stats: Option<&CommitStats>,
    merged_via: Option<&str>,
    search_terms: Option<&crate::app::features::search::ExecutedTerms>,
    area: Rect,
) {
    use crate::app::features::search::match_ranges;
    use crate::ui::helpers::highlight_spans;
    // Marks the parts the executed search hit (yellow) so the user sees WHY
    // this commit matched.
    let hl = Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    let marked = |text: &str, terms: &[&str]| -> Vec<Span<'static>> {
        match search_terms {
            Some(_) => highlight_spans(text, Style::default(), hl, &match_ranges(text, terms)),
            None => vec![Span::raw(text.to_string())],
        }
    };
    let block = Block::default()
        .title(" Details ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(crate::ui::helpers::MUTED));

    let content = match commit {
        None => Paragraph::new("No commit selected").block(block),
        Some(c) => {
            let author_text = if c.author_email.is_empty() {
                c.author_name.clone()
            } else {
                format!("{} <{}>", c.author_name, c.author_email)
            };
            let empty = crate::app::features::search::ExecutedTerms::default();
            let t = search_terms.unwrap_or(&empty);
            let mut hash_line = vec![Span::styled(
                "Hash:    ",
                Style::default().fg(Color::Yellow),
            )];
            hash_line.extend(marked(&c.hash, &t.for_hash()));
            let mut author_line = vec![Span::styled(
                "Author:  ",
                Style::default().fg(Color::Yellow),
            )];
            author_line.extend(marked(&author_text, &t.for_author()));
            let mut message_line = vec![Span::styled(
                "Message: ",
                Style::default().fg(Color::Yellow),
            )];
            message_line.extend(marked(&c.message, &t.for_message()));
            let mut lines = vec![
                Line::from(hash_line),
                Line::from(author_line),
                {
                    let date_text = c.date_display_text().into_owned();
                    let mut date_line = vec![Span::styled(
                        "Date:    ",
                        Style::default().fg(Color::Yellow),
                    )];
                    match search_terms {
                        Some(terms) => date_line.extend(highlight_spans(
                            &date_text,
                            Style::default(),
                            hl,
                            &terms.date_ranges(&date_text),
                        )),
                        None => date_line.push(Span::raw(date_text)),
                    }
                    Line::from(date_line)
                },
                Line::from(message_line),
            ];

            if let Some(text) = merged_via {
                lines.push(Line::from(vec![
                    Span::styled("Merged:  ", Style::default().fg(Color::Yellow)),
                    Span::raw(text.to_string()),
                ]));
            }

            if let Some(s) = stats {
                let total_files = s.files_added + s.files_modified + s.files_deleted;
                lines.push(Line::from(vec![
                    Span::styled("Changes: ", Style::default().fg(Color::Yellow)),
                    Span::styled(
                        format!("+{} ", s.files_added),
                        Style::default().fg(Color::Green),
                    ),
                    Span::styled(
                        format!("~{} ", s.files_modified),
                        Style::default().fg(Color::Yellow),
                    ),
                    Span::styled(
                        format!("-{}  ", s.files_deleted),
                        Style::default().fg(Color::Red),
                    ),
                    Span::styled(
                        format!(
                            "({total_files} file{})",
                            if total_files == 1 { "" } else { "s" }
                        ),
                        Style::default().fg(crate::ui::helpers::MUTED),
                    ),
                    Span::raw("   "),
                    Span::styled(
                        format!("+{}", s.lines_inserted),
                        Style::default().fg(Color::Green),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        format!("-{}", s.lines_deleted),
                        Style::default().fg(Color::Red),
                    ),
                    Span::styled(" lines", Style::default().fg(crate::ui::helpers::MUTED)),
                ]));
            } else {
                lines.push(Line::from(Span::styled(
                    "Changes: loading...",
                    Style::default().fg(crate::ui::helpers::MUTED),
                )));
            }

            Paragraph::new(lines).block(block)
        }
    };

    frame.render_widget(content, area);
}

pub fn render_status(frame: &mut Frame, app: &App, area: Rect) {
    frame.render_widget(Paragraph::new(status_line_content(app)), area);
}

/// Status row of the views that are not the commit list (branches and
/// tags, stashes, undo): the message, a running network command and the
/// notice of an outside change. What belongs to the commit list — the
/// search position with its keys, the hint of a collapsed row, the
/// loading count — is not shown there: none of it acts in those views.
pub fn render_view_status(frame: &mut Frame, app: &App, area: Rect) {
    frame.render_widget(Paragraph::new(status_line(app, false)), area);
}

/// Compute the status bar content for the main commit-list view.
pub fn status_line_content(app: &App) -> Line<'static> {
    status_line(app, true)
}

fn status_line(app: &App, commit_list: bool) -> Line<'static> {
    let mut line = status_line_messages(app, commit_list);
    // First and always there while it is true: every other segment is
    // replaced by the next action, this one must not be.
    // A network command in the background: named for as long as it runs.
    if let Some(job) = &app.net_job {
        if !line.spans.is_empty() {
            line.spans.insert(
                0,
                Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)),
            );
        }
        line.spans.insert(
            0,
            Span::styled(
                format!(
                    "{}\u{2026} ({} s)",
                    job.label,
                    job.started.elapsed().as_secs()
                ),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
        );
    }
    // A pull that stopped on a conflict: said in every view until it is
    // continued or aborted.
    if let Some(pull) = &app.pull_state {
        if !line.spans.is_empty() {
            line.spans.insert(
                0,
                Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)),
            );
        }
        line.spans.insert(
            0,
            Span::styled(
                crate::app::features::pull::unfinished_notice(pull),
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ),
        );
    }
    if let Some(notice) = &app.repo_watch.notice {
        if !line.spans.is_empty() {
            line.spans.insert(
                0,
                Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)),
            );
        }
        line.spans.insert(
            0,
            Span::styled(
                notice.clone(),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
        );
    }
    line
}

fn status_line_messages(app: &App, commit_list: bool) -> Line<'static> {
    let loading_line = || {
        Line::from(vec![
            Span::styled("Loading ", Style::default().fg(Color::Yellow)),
            Span::styled(
                format!("{} commits shown", app.commits.len()),
                Style::default().fg(Color::White),
            ),
            Span::styled(
                "  /  full history still reading...",
                Style::default().fg(crate::ui::helpers::MUTED),
            ),
        ])
    };

    if commit_list
        && let Some(sel) = app.list_state.selected()
        && let Some(VisibleRow::CollapsedBranch { count, .. }) = app.visible.get(sel)
    {
        let count = *count;
        return Line::from(vec![
            Span::styled(
                "\u{25BA} ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{count} commit{} hidden", if count == 1 { "" } else { "s" }),
                Style::default().fg(Color::White),
            ),
            Span::styled(
                "  \u{2014}  Space to expand",
                Style::default().fg(crate::ui::helpers::MUTED),
            ),
        ]);
    }

    // Search segment is DERIVED from live state — it disappears the moment
    // matches are cleared (Reset, F, new empty search), so it can never go
    // stale the way a stored status string did.
    let mut spans: Vec<Span> = Vec::new();
    if commit_list && !app.search.matches.is_empty() {
        spans.push(Span::styled(
            format!(
                "Search {}/{}",
                app.search.match_pos + 1,
                app.search.matches.len()
            ),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ));
        if app.search.filter_active {
            spans.push(Span::styled(
                " [filtered]",
                Style::default().fg(Color::Yellow),
            ));
        }
        spans.push(Span::styled(
            "  n/N: next/prev match  z: only matches  Z: clear search",
            Style::default().fg(crate::ui::helpers::MUTED),
        ));
    }

    if let Some(msg) = &app.status_message {
        let style = if msg.starts_with("Error") || msg.starts_with("Commit error") {
            Style::default().fg(Color::Red)
        } else {
            Style::default().fg(Color::Green)
        };
        if !spans.is_empty() {
            spans.push(Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)));
        }
        spans.push(Span::styled(msg.clone(), style));
        if commit_list && app.history_loading {
            spans.push(Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)));
            spans.push(Span::styled(
                match app.history_total_count {
                    Some(total) => format!(
                        "loading full history... {} / {} commits",
                        app.commits.len(),
                        total
                    ),
                    None => format!("loading full history... {} commits", app.commits.len()),
                },
                Style::default().fg(Color::Yellow),
            ));
        }
        return Line::from(spans);
    }

    if commit_list && spans.is_empty() && app.history_loading {
        return loading_line();
    }

    Line::from(spans)
}

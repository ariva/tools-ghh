//! The Details pane under the commit list (a commit, or the files of the
//! uncommitted changes) and the status row at the bottom of every view.

use crate::app::state::{count_text, grouped};
use crate::app::{App, Mode, VisibleRow};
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
    lines.extend(working_tree.rows().iter().map(|file| {
        let (state, color) = match file.stage_state {
            StageState::Staged => ("staged", Color::Green),
            StageState::Unstaged => ("unstaged", Color::Red),
            StageState::Untracked | StageState::UntrackedDir => ("untracked", crate::ui::helpers::MUTED),
            // Not in the list of row 0 (`WorkingTreeState::files`).
            StageState::NestedRepo => ("git repo", Color::Cyan),
        };
        // A folded folder: how many files the one line stands for.
        let files = match (&file.stage_state, working_tree.files_in(&file.path)) {
            (StageState::UntrackedDir, 1) => " (1 file)".to_string(),
            (StageState::UntrackedDir, files) => format!(" ({files} files)"),
            _ => String::new(),
        };
        Line::from(vec![
            Span::styled(format!("{} ", file.status_char), Style::default().fg(color)),
            Span::styled(format!("{state:<9} "), Style::default().fg(color)),
            Span::raw(file.path.clone()),
            Span::styled(files, Style::default().fg(crate::ui::helpers::MUTED)),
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

/// Bottom pane for a commit: hash, author, date, subject, the merge that
/// brought it in (`merged_via`, when there is one) and the counts of its
/// changes — "loading..." until `stats` is read. With `search_terms` the
/// parts the search hit are marked.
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
            // The e-mail is read later than the name: no empty `<>` until then.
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

/// Status row of the commit list.
pub fn render_status(frame: &mut Frame, app: &App, area: Rect) {
    let line = status_line_content(app);
    let area = render_repo_name(frame, app, area, line.width() == 0);
    frame.render_widget(Paragraph::new(line), area);
}

/// Status row of the views that are not the commit list (branches and
/// tags, stashes, undo): the message, a running network command and the
/// notice of an outside change. What belongs to the commit list — the
/// search position with its keys, the hint of a collapsed row, the
/// loading count — is not shown there: none of it acts in those views.
pub fn render_view_status(frame: &mut Frame, app: &App, area: Rect) {
    let line = status_line(app, false);
    let area = render_repo_name(frame, app, area, line.width() == 0);
    frame.render_widget(Paragraph::new(line), area);
}

/// Columns the repository's name gets at most in the status row.
const REPO_NAME_WIDTH: usize = 24;

/// The repository ghh is in, first in the status row `area` of every
/// view after one space, then `  |  ` unless nothing follows (`alone`). Returns what is
/// left of the row for the messages. Drawn however narrow the row is:
/// where one is comes before what was said.
pub(crate) fn render_repo_name(frame: &mut Frame, app: &App, area: Rect, alone: bool) -> Rect {
    let muted = Style::default().fg(crate::ui::helpers::MUTED);
    // One column in: under the text of the panes above, not their border.
    let mut name = Line::styled(
        format!(" {}", crate::ui::helpers::truncate(&app.repo_name, REPO_NAME_WIDTH)),
        muted,
    );
    // `--no-save`: said beside the name for the whole run.
    if !crate::settings::saving() {
        name.push_span(Span::styled(" [no-save]", Style::default().fg(Color::Yellow)));
    }
    if !alone {
        name.push_span(Span::styled("  |  ", muted));
    }
    let width = (name.width() as u16).min(area.width);
    frame.render_widget(Paragraph::new(name), area);
    Rect::new(area.x + width, area.y, area.width - width, area.height)
}

/// For tests of whole status rows: `text` as the row shows it, after
/// the repository's name.
#[cfg(test)]
pub(crate) fn named(app: &App, text: &str) -> String {
    format!(" {}  |  {text}", crate::ui::helpers::truncate(&app.repo_name, REPO_NAME_WIDTH))
}

/// Compute the status bar content for the main commit-list view.
pub fn status_line_content(app: &App) -> Line<'static> {
    status_line(app, true)
}

/// The status row: the messages, with the notices that stay put in front
/// of them. Each notice is inserted at the start, so the last one handled
/// here comes first on screen: outside change, unfinished pull, network
/// command, file search, then the messages.
fn status_line(app: &App, commit_list: bool) -> Line<'static> {
    let mut line = status_line_messages(app, commit_list);
    // Behind what was said: the mark waits, and the row is short.
    if let Some(mark) = &app.compare_mark
        && app.compare.is_none()
    {
        if !line.spans.is_empty() {
            line.spans.push(Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)));
        }
        line.spans.push(Span::styled(
            format!(
                "{} {} marked to compare",
                crate::ui::helpers::display_glyph(crate::ui::helpers::MARKED),
                crate::ui::helpers::truncate(&mark.label, 30)
            ),
            Style::default().fg(Color::Magenta),
        ));
        line.spans.push(Span::styled(
            format!("  {}", app.compare_key_hint()),
            Style::default().fg(crate::ui::helpers::MUTED),
        ));
    }
    // A file search git is working on: said in every view, with the key
    // that stops it where that key does so.
    if let Some(job) = &app.file_search_job {
        if !line.spans.is_empty() {
            line.spans.insert(
                0,
                Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)),
            );
        }
        let text = match (job.is_done(), commit_list) {
            (true, _) => format!("{} done: the commit list shows it", job.kind()),
            (false, commit_list) => format!(
                "{}\u{2026} {}({} s){}",
                if job.kind() == "Code search" { "Searching code" } else { "Searching files" },
                job.progress().map_or(String::new(), |(looked_at, total)| {
                    format!("{}% ", looked_at * 100 / total.max(1))
                }),
                job.started.elapsed().as_secs(),
                if commit_list { ", Esc stops it" } else { "" },
            ),
        };
        line.spans.insert(
            0,
            Span::styled(
                text,
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
        );
    }
    if let Some(job) = &app.line_origin_job {
        if !line.spans.is_empty() {
            line.spans.insert(0, Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)));
        }
        line.spans.insert(
            0,
            Span::styled(
                format!(
                    "Looking for the origin of {}\u{2026} ({} s){}",
                    job.what,
                    job.started.elapsed().as_secs(),
                    // Only there the key does so.
                    if matches!(app.mode(), Mode::Normal | Mode::Staging) { ", Esc stops it" } else { "" },
                ),
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            ),
        );
    }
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
    // A pull or a cherry-pick that stopped on a conflict: said in every view until it is
    // continued or aborted.
    if let Some(notice) = app.unfinished_notice() {
        if !line.spans.is_empty() {
            line.spans.insert(
                0,
                Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)),
            );
        }
        line.spans.insert(
            0,
            Span::styled(
                notice,
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ),
        );
    }
    // Something changed outside ghh: said until the list is read again.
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

/// The part of the status row the next action replaces: search position,
/// the message of the last action, loading progress. With `commit_list`
/// false only the message is shown. On a "… hidden" row the line is the
/// hint of that row and nothing else.
fn status_line_messages(app: &App, commit_list: bool) -> Line<'static> {
    let loading_line = || {
        Line::from(vec![
            Span::styled("Loading ", Style::default().fg(Color::Yellow)),
            Span::styled(
                format!("{} commits shown", count_text(app.commits.len())),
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
                "Search {}/{}{}",
                app.search.match_pos + 1,
                app.search.matches.len(),
                // More may come, or might have.
                match (app.file_search_runs(), app.search.partial) {
                    (true, _) => "\u{2026}",
                    (false, true) => " (stopped)",
                    (false, false) => "",
                }
            ),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ));
        if app.filter_applies() {
            spans.push(Span::styled(
                " [filtered]",
                Style::default().fg(Color::Yellow),
            ));
        }
        spans.push(Span::styled(
            "  n/N: next/prev match  z: only matches  Z/Esc: clear search",
            Style::default().fg(crate::ui::helpers::MUTED),
        ));
    }

    // A file is being staged beside the UI, and staging was left.
    if let Some(note) = app.staging_job_note() {
        if !spans.is_empty() {
            spans.push(Span::styled("  |  ", Style::default().fg(crate::ui::helpers::MUTED)));
        }
        spans.push(Span::styled(note, Style::default().fg(crate::ui::helpers::MUTED)));
    }

    // Messages carry no kind: an error is known by how its text starts.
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
                        grouped(app.commits.len()),
                        count_text(total)
                    ),
                    None => format!(
                        "loading full history... {} commits",
                        count_text(app.commits.len())
                    ),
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

#[cfg(test)]
mod tests {
    use super::{render_details, render_working_tree_details, status_line_content};
    use crate::app::features::commit_list::testing::{
        app_with, commit, dirty_files, linear, merge_chain,
    };
    use crate::git::CommitStats;
    use ratatui::style::Color;
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};

    const MUTED: Color = crate::ui::helpers::MUTED;

    /// The rows of an 80x8 pane drawn by `draw`.
    fn pane(draw: impl FnOnce(&mut ratatui::Frame, Rect)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(80, 8)).unwrap();
        terminal
            .draw(|frame| draw(frame, Rect::new(0, 0, 80, 8)))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..8u16)
            .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    fn stats(added: usize, modified: usize, deleted: usize) -> CommitStats {
        CommitStats {
            files_added: added,
            files_modified: modified,
            files_deleted: deleted,
            lines_inserted: 40,
            lines_deleted: 5,
        }
    }

    /// One fact a line under fixed labels; the message line is the subject.
    #[test]
    fn details_show_the_facts_of_the_commit() {
        let c = commit(3, vec![]);
        let rows = pane(|frame, area| {
            render_details(frame, Some(&c), Some(&stats(1, 2, 3)), None, None, area)
        });
        assert!(rows[0].starts_with("┌ Details ─"));
        assert!(rows[1].starts_with("│Hash:    hash3 "));
        assert!(rows[2].starts_with("│Author:  Author 3 <a3@example.com> "));
        assert!(rows[3].starts_with("│Date:    2023-11-14 19:13 "));
        assert!(rows[4].starts_with("│Message: subject-3 "), "the subject only");
        assert!(
            rows[5].starts_with("│Changes: +1 ~2 -3  (6 files)   +40 -5 lines "),
            "{:?}",
            rows[5]
        );
        assert!(rows[6].trim_matches(|c| c == '│' || c == ' ').is_empty());
    }

    /// The numbers are read after the row is selected: until then the pane
    /// says so. One file is a file.
    #[test]
    fn changes_line_says_loading_until_the_numbers_are_read() {
        let c = commit(3, vec![]);
        let rows = pane(|frame, area| render_details(frame, Some(&c), None, None, None, area));
        assert!(rows[5].starts_with("│Changes: loading... "), "{:?}", rows[5]);
        let rows = pane(|frame, area| {
            render_details(frame, Some(&c), Some(&stats(0, 1, 0)), None, None, area)
        });
        assert!(rows[5].starts_with("│Changes: +0 ~1 -0  (1 file)   +40 -5 lines "));
    }

    /// A commit that came in through a merge names that merge, above the
    /// numbers.
    #[test]
    fn merged_line_names_the_merge_that_brought_the_commit_in() {
        let c = commit(3, vec![]);
        let rows = pane(|frame, area| {
            render_details(frame, Some(&c), None, Some("hash1 subject-1"), None, area)
        });
        assert!(rows[5].starts_with("│Merged:  hash1 subject-1 "), "{:?}", rows[5]);
        assert!(rows[6].starts_with("│Changes: loading... "));
    }

    /// The e-mail is read later than the name: the name alone, no empty <>.
    #[test]
    fn author_without_an_email_is_the_name_alone() {
        let mut c = commit(3, vec![]);
        c.author_email.clear();
        let rows = pane(|frame, area| render_details(frame, Some(&c), None, None, None, area));
        assert!(rows[2].starts_with("│Author:  Author 3 "), "{:?}", rows[2]);
        assert!(!rows[2].contains('<'));
    }

    #[test]
    fn details_without_a_commit_say_so() {
        let rows = pane(|frame, area| render_details(frame, None, None, None, None, area));
        assert!(rows[0].starts_with("┌ Details ─"));
        assert!(rows[1].starts_with("│No commit selected "));
    }

    /// The merge that brought the selected commit in is looked up when the
    /// screen is drawn: mainline commits have no such line.
    #[test]
    fn screen_shows_the_merged_line_for_commits_of_a_merged_branch() {
        use crate::app::features::commit_list::testing::screen;
        let mut app = app_with(merge_chain(), "details-merged");
        app.select_commit_idx(3);
        assert!(screen(&mut app, 100, 24).join("\n").contains("Merged:  hash1 subject-1"));
        app.select_commit_idx(4);
        assert!(!screen(&mut app, 100, 24).join("\n").contains("Merged:"));
        // Not known while the history loads.
        app.select_commit_idx(3);
        app.history_loading = true;
        assert!(!screen(&mut app, 100, 24).join("\n").contains("Merged:"));
    }

    /// The details of row 0: the counts with the keys, then a file a line
    /// with its state; the title says where in the list the pane is.
    #[test]
    fn working_tree_details_list_a_file_a_line() {
        let mut working_tree = crate::app::features::working_tree::WorkingTreeState {
            files: dirty_files(),
            ..Default::default()
        };
        let rows = pane(|frame, area| render_working_tree_details(frame, &working_tree, false, area));
        assert!(rows[0].starts_with("┌ Details ["), "{:?}", rows[0]);
        assert!(rows[1].starts_with(
            "│Uncommitted: 1 staged, 1 unstaged, 1 untracked   Enter / s: staging   v: "
        ));
        assert!(rows[2].starts_with("│M staged    a.rs "));
        assert!(rows[3].starts_with("│M unstaged  b.rs "));
        assert!(rows[4].starts_with("│? untracked c.rs "));

        // Scrolled: the first lines are above the pane.
        working_tree.details_scroll = 2;
        let rows = pane(|frame, area| render_working_tree_details(frame, &working_tree, true, area));
        assert!(rows[1].starts_with("│M unstaged  b.rs "), "{:?}", rows[1]);
        assert!(rows[2].starts_with("│? untracked c.rs "));
    }

    /// Staged green, unstaged red, untracked muted; the border is yellow
    /// only with the focus.
    #[test]
    fn working_tree_details_colour_files_by_their_state() {
        let working_tree = crate::app::features::working_tree::WorkingTreeState {
            files: dirty_files(),
            ..Default::default()
        };
        for (focused, border) in [(false, MUTED), (true, Color::Yellow)] {
            let mut terminal = Terminal::new(TestBackend::new(80, 8)).unwrap();
            terminal
                .draw(|frame| {
                    render_working_tree_details(
                        frame,
                        &working_tree,
                        focused,
                        Rect::new(0, 0, 80, 8),
                    )
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            assert_eq!(buffer[(0, 0)].fg, border, "focused: {focused}");
            assert_eq!(buffer[(1, 2)].fg, Color::Green, "staged");
            assert_eq!(buffer[(1, 3)].fg, Color::Red, "unstaged");
            assert_eq!(buffer[(1, 4)].fg, MUTED, "untracked");
        }
    }

    /// The status row of the commit list as plain text.
    fn status_text(app: &crate::app::App) -> String {
        status_line_content(app)
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    /// The last line while the history is read: how far it is, alone or
    /// behind the message of the last action.
    #[test]
    fn status_line_says_how_far_the_loading_is() {
        let mut app = app_with(linear(3), "status-loading");
        assert_eq!(status_text(&app), "", "loaded, nothing to say");
        app.history_loading = true;
        assert_eq!(
            status_text(&app),
            "Loading 3 commits shown  /  full history still reading..."
        );
        app.status_message = Some("Loaded 3 commits, loading more...".into());
        assert_eq!(
            status_text(&app),
            "Loaded 3 commits, loading more...  |  loading full history... 3 commits"
        );
        app.history_total_count = Some(500);
        assert!(status_text(&app).ends_with("  |  loading full history... 3 / 500 commits"));
        // Large counts: thousands apart, the total with its short form.
        app.history_total_count = Some(1_509_117);
        assert!(
            status_text(&app).ends_with("loading full history... 3 / 1,509,117 (1.5M) commits")
        );
        app.history_loading = false;
        assert_eq!(status_text(&app), "Loaded 3 commits, loading more...");
    }

    /// An error is red, everything else green.
    #[test]
    fn status_message_is_red_when_it_is_an_error() {
        let mut app = app_with(linear(3), "status-colour");
        for (message, colour) in [
            ("Error loading history: gone", Color::Red),
            ("Commit error: nothing staged", Color::Red),
            ("Branch expanded.", Color::Green),
            ("Move error: dirty", Color::Green),
        ] {
            app.status_message = Some(message.into());
            let line = status_line_content(&app);
            assert_eq!(line.spans.len(), 1);
            assert_eq!(line.spans[0].style.fg, Some(colour), "{message}");
        }
    }

    /// While there are search matches the line starts with the position
    /// among them and the keys; a message follows behind a bar.
    #[test]
    fn status_line_starts_with_the_search_position() {
        let mut app = app_with(linear(6), "status-search");
        app.search.matches = vec![1, 3, 5];
        app.search.match_pos = 1;
        assert_eq!(
            status_text(&app),
            "Search 2/3  n/N: next/prev match  z: only matches  Z/Esc: clear search"
        );
        app.status_message = Some("Branch expanded.".into());
        assert!(status_text(&app).ends_with("Z/Esc: clear search  |  Branch expanded."));
        app.search.filter_active = true;
        assert!(status_text(&app).starts_with("Search 2/3 [filtered]  n/N:"));
    }

    /// The cursor on the "… hidden" row: the line is about that row, and
    /// nothing else.
    #[test]
    fn status_line_of_a_hidden_commits_row_is_its_hint() {
        let mut app = app_with(merge_chain(), "status-hidden-row");
        app.select_commit_idx(1);
        app.toggle_collapse();
        app.list_state.select(Some(2));
        app.search.matches = vec![0];
        assert_eq!(status_text(&app), "► 2 commits hidden  —  Space to expand");
    }

    /// Something changed outside ghh: said first, in yellow, until the
    /// list is read again — the message of the last action stays behind it.
    #[test]
    fn notice_of_an_outside_change_comes_first() {
        let mut app = app_with(linear(3), "status-notice");
        app.repo_watch.notice = Some("HEAD moved outside ghh — r reloads".into());
        let line = status_line_content(&app);
        assert_eq!(line.spans.len(), 1);
        assert_eq!(line.spans[0].style.fg, Some(Color::Yellow));
        app.status_message = Some("Branch expanded.".into());
        assert_eq!(
            status_text(&app),
            "HEAD moved outside ghh — r reloads  |  Branch expanded."
        );
    }
}

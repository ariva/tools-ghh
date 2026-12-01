//! The Files column left of a patch: one row per changed file with its
//! status and line counts, "All files" on top. Drawn the same in the
//! commit list, the Stashes view, the Undo list and Branches / Tags.

use crate::app::CommitDiffFile;
use crate::app::features::diff_files::DiffFiles;
use crate::app::models::DiffLook;
use crate::app::features::search::ExecutedTerms;
use crate::app::features::working_tree::WorkingTreeState;
use crate::ui::helpers::{MUTED, fit_path};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState},
};

/// A green, M yellow, D red, R magenta — same palette as the info pane.
pub(crate) fn file_status_color(status: char) -> Color {
    match status {
        'A' => Color::Green,
        'D' => Color::Red,
        'R' => Color::Magenta,
        _ => Color::Yellow,
    }
}

/// What a Files column shows.
pub struct FilesColumn<'a> {
    /// The files of the patch, in patch order.
    pub files: &'a [CommitDiffFile],
    /// The row picked: 0 is "All files" (or the only file).
    pub row: usize,
    /// With all files shown: the file the patch is scrolled into.
    pub scrolled_into: Option<usize>,
    /// The column has the focus.
    pub focused: bool,
    /// The patch is still being read: the column says so instead of
    /// showing no files.
    pub loading: bool,
    /// Row 0 of the commit list: every file is marked staged, unstaged
    /// or untracked.
    pub working_tree: Option<&'a WorkingTreeState>,
    /// Search terms whose hits are marked in the paths.
    pub terms: Option<&'a ExecutedTerms>,
}

/// Draws the column into `rect`, a bordered pane. `state` keeps the scroll
/// position of the rows between frames.
pub fn render_files_column(
    frame: &mut Frame,
    rect: Rect,
    column: FilesColumn<'_>,
    state: &mut ListState,
) {
    let files = column.files;
    // Room for the path: borders, cursor column, then the row's own
    // status and counts.
    let inner = usize::from(rect.width.saturating_sub(3));
    let all_files = (files.len() > 1).then(|| ListItem::new("All files"));
    let items: Vec<ListItem> = if column.loading {
        vec![ListItem::new(Line::styled(
            // Under the paths: a row starts after the cursor column.
            " Loading...",
            Style::default().fg(MUTED),
        ))]
    } else {
        all_files
            .into_iter()
            .chain(files.iter().enumerate().map(|(index, file)| {
                let counts = format!("+{} -{}", file.additions, file.deletions);
                // Row 0: s(taged) or u(nstaged) after the status, both
                // coloured by that state as in the staging view. An
                // untracked file is "?", as in `git status` and the
                // Details pane; its patch says "new file", but nothing
                // was added to git yet, so not "A".
                let (status, status_color, section) = match column.working_tree {
                    Some(working_tree) => match working_tree.section_of(file.diff_line) {
                        "untracked" => ('?', MUTED, "  "),
                        "unstaged" => (file.status, Color::Red, "u "),
                        _ => (file.status, Color::Green, "s "),
                    },
                    None => (file.status, file_status_color(file.status), ""),
                };
                let room = inner.saturating_sub(counts.len() + section.len() + 3);
                // All files shown: the one the patch is scrolled into.
                let path_style = if column.scrolled_into == Some(index) && files.len() > 1 {
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let path = format!("{} ", fit_path(&file.path, room));
                // Search hits in the path, as in the other panes.
                let path_spans = match column.terms {
                    Some(terms) => crate::ui::helpers::highlight_spans(
                        &path,
                        path_style,
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                        &crate::app::features::search::file_hit_ranges(
                            &path,
                            &file.path,
                            &terms.for_file(),
                        ),
                    ),
                    None => vec![Span::styled(path, path_style)],
                };
                let mut spans = vec![
                    Span::styled(
                        format!("{status} "),
                        Style::default()
                            .fg(status_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(section, Style::default().fg(status_color)),
                ];
                spans.extend(path_spans);
                spans.extend([
                    Span::styled(
                        format!("+{}", file.additions),
                        Style::default().fg(Color::Green),
                    ),
                    Span::styled(
                        format!(" -{}", file.deletions),
                        Style::default().fg(Color::Red),
                    ),
                ]);
                ListItem::new(Line::from(spans))
            }))
            .collect()
    };
    // No count while the patch is read: "0" would say it has no files.
    let title = if column.loading {
        " Files [...] ".to_string()
    } else {
        format!(" Files [{}] ", files.len())
    };
    let list = List::new(items)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if column.focused {
                    Color::Yellow
                } else {
                    MUTED
                })),
        )
        .highlight_symbol(">")
        .highlight_style(Style::default().add_modifier(Modifier::BOLD));
    state.select((!files.is_empty() && !column.loading).then_some(column.row));
    frame.render_widget(Clear, rect);
    frame.render_stateful_widget(list, rect, state);
}

/// A Changes pane beside a list (Stashes, Undo list, Branches / Tags):
/// the Files column and, right of it, the patch or the picked file's
/// part of it.
pub struct SideChanges<'a> {
    /// The whole patch, or one line that stands for it while `loading`.
    pub lines: &'a [String],
    /// First line shown.
    pub scroll: usize,
    /// `lines` is not the patch yet: no files are listed.
    pub loading: bool,
    pub files_focused: bool,
    pub patch_focused: bool,
}

/// Draws `SideChanges` into `pane`, cut at `files_pct` (see
/// `layout::files_split`, which the mouse uses too).
pub fn render_side_changes(
    frame: &mut Frame,
    pane: Rect,
    files_pct: u16,
    side: SideChanges<'_>,
    files: &mut DiffFiles,
    look: &mut DiffLook,
) {
    let (files_rect, patch_rect) = crate::app::layout::files_split(pane, files_pct);
    let border = |focused: bool| Style::default().fg(if focused { Color::Yellow } else { MUTED });
    let listed: &[CommitDiffFile] = if side.loading { &[] } else { &files.files };
    render_files_column(
        frame,
        files_rect,
        FilesColumn {
            files: listed,
            row: files.row(),
            scrolled_into: files.scrolled_into(side.scroll),
            focused: side.files_focused,
            loading: side.loading,
            working_tree: None,
            terms: None,
        },
        &mut files.list_state,
    );
    let shown = if side.loading { side.lines } else { files.shown(side.lines) };
    let meta = super::diff::diff_label(shown, side.scroll, patch_rect, look);
    // One file picked: the title names it.
    let picked = files.only().and_then(|only| listed.get(only));
    let title = match picked {
        Some(file) => format!(" Changes \u{b7} {} [{meta}] ", fit_path(&file.path, 30)),
        None => format!(" Changes [{meta}] "),
    };
    super::diff::render_diff_pane(
        frame,
        patch_rect,
        Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(border(side.patch_focused)),
        shown,
        side.scroll,
        look,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn drawn(files: &[CommitDiffFile], row: usize, loading: bool) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(30, 6)).unwrap();
        let mut state = ListState::default();
        terminal
            .draw(|frame| {
                render_files_column(
                    frame,
                    frame.area(),
                    FilesColumn {
                        files,
                        row,
                        scrolled_into: None,
                        focused: false,
                        loading,
                        working_tree: None,
                        terms: None,
                    },
                    &mut state,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..6)
            .map(|y| (0..30).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    fn file(path: &str, status: char) -> CommitDiffFile {
        CommitDiffFile {
            path: path.into(),
            diff_line: 0,
            additions: 3,
            deletions: 1,
            status,
        }
    }

    #[test]
    fn files_are_listed_under_all_files_with_the_pick_marked() {
        let rows = drawn(&[file("src/a.rs", 'M'), file("b.rs", 'A')], 2, false);
        assert!(rows[0].starts_with("┌ Files [2] "), "{rows:?}");
        assert!(rows[1].starts_with("│ All files"), "{rows:?}");
        assert!(rows[2].starts_with("│ M src/a.rs +3 -1"), "{rows:?}");
        assert!(rows[3].starts_with("│>A b.rs +3 -1"), "{rows:?}");
        // One file: no "All files" row.
        let rows = drawn(&[file("b.rs", 'D')], 0, false);
        assert!(rows[1].starts_with("│>D b.rs +3 -1"), "{rows:?}");
    }

    /// While the patch is read the column does not claim "0 files".
    #[test]
    fn a_patch_being_read_says_loading_not_zero_files() {
        let rows = drawn(&[], 0, true);
        assert!(rows[0].starts_with("┌ Files [...] "), "{rows:?}");
        assert!(rows[1].starts_with("│ Loading..."), "{rows:?}");
        // Read, and nothing in it: that is a real zero.
        let rows = drawn(&[], 0, false);
        assert!(rows[0].starts_with("┌ Files [0] "), "{rows:?}");
        assert!(!rows.join("").contains("Loading"), "{rows:?}");
    }
}

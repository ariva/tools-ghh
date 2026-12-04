//! The Files column left of a patch: one row per changed file with its
//! status and line counts, "All files" on top. Drawn the same in the
//! commit list, the Stashes view, the Undo list and Branches / Tags.

use crate::app::CommitDiffFile;
use crate::app::features::diff_files::DiffFiles;
use crate::app::features::file_find::{FileFind, path_ranges};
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
    /// Matches of the search inside the diff, per file
    /// (`DiffFind::per_file`); empty without one.
    pub found: &'a [usize],
    /// The search for a file (`features::file_find`): what it finds is
    /// marked in the paths, with `z` only the files found are listed.
    pub file_find: &'a FileFind,
}

/// How a part of a path found by a search is drawn.
fn hit_style() -> Style {
    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
}

/// A path as a files pane shows it (`shown`: `full` cut to its room),
/// with what the search for a file finds in it marked. The search is
/// over the whole path: when something it found is in the part cut off,
/// the `...` that stands for that part is marked.
pub(crate) fn found_path_spans(shown: String, full: &str, base: Style, find: &FileFind) -> Vec<Span<'static>> {
    let mut ranges = path_ranges(&shown, &find.text);
    if shown.starts_with("...") && path_ranges(full, &find.text).len() > ranges.len() {
        // `.../` before whole folders, `...` before the end of a long name.
        let mark = if shown.starts_with(".../") { 4 } else { 3 };
        ranges.retain(|range| range.0 >= mark);
        ranges.insert(0, (0, mark));
    }
    crate::ui::helpers::highlight_spans(&shown, base, hit_style(), &ranges)
}

/// The search for a file on the lower border of its pane, `width` cells
/// wide: the text (with a cursor while it is typed) and how many of the
/// files have it, in red when none has.
pub(crate) fn file_find_bar<'a>(block: Block<'a>, find: &FileFind, width: usize, found: usize) -> Block<'a> {
    if !find.active() {
        return block;
    }
    const LABEL: &str = " find: ";
    let muted = Style::default().fg(MUTED);
    let none = !find.text.is_empty() && found == 0;
    let said = Style::default().fg(if none { Color::Red } else { Color::Yellow });
    let counter = match find.text.is_empty() {
        true => " ".to_string(),
        false => format!(" \u{b7} {found} "),
    };
    let mut spans = vec![Span::styled(LABEL, said)];
    match &find.input {
        Some(input) => {
            // What the border leaves for the text; a long one scrolls.
            let room = width.saturating_sub(2 + LABEL.len() + counter.chars().count()).max(4);
            spans.extend(crate::ui::helpers::cursor_spans(&find.text, input.cursor, room, Style::default()));
            spans.push(Span::styled(counter, said));
        }
        None => {
            spans.push(Span::raw(find.text.clone()));
            spans.push(Span::styled(counter, said));
            if find.only {
                spans.push(Span::styled("\u{b7} z: all ", muted));
            }
            if let Some(note) = find.note {
                spans.push(Span::styled(format!("({note}) "), muted));
            }
        }
    }
    block.title_bottom(Line::from(spans))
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
    let find = column.file_find;
    let found_files = files.iter().filter(|file| !find.text.is_empty() && find.finds(&file.path)).count();
    // The rows drawn, as rows of the whole column: with `z` of the file
    // search only "All files" and the files found.
    let all_row = usize::from(files.len() > 1);
    let rows_listed: Vec<usize> = (0..all_row)
        .chain(files.iter().enumerate().filter(|(_, file)| find.lists(&file.path)).map(|(index, _)| index + all_row))
        .collect();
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
            .chain(files.iter().enumerate().filter(|(_, file)| find.lists(&file.path)).map(|(index, file)| {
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
                // The search inside the diff found something in this file:
                // how often, on the ground its matches have in the patch.
                let found = match column.found.get(index) {
                    Some(count) if *count > 0 => format!(" {count} "),
                    _ => String::new(),
                };
                let room = inner.saturating_sub(counts.len() + section.len() + 3 + found.chars().count() + usize::from(!found.is_empty()));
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
                    // The search for a file marks what it finds instead.
                    _ if !find.text.is_empty() => found_path_spans(path, &file.path, path_style, find),
                    Some(terms) => crate::ui::helpers::highlight_spans(
                        &path,
                        path_style,
                        hit_style(),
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
                if !found.is_empty() {
                    spans.push(Span::styled(found, Style::default().fg(Color::Black).bg(Color::Yellow)));
                    spans.push(Span::raw(" "));
                }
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
    } else if find.only {
        format!(" Files [{found_files} / {}] ", files.len())
    } else {
        format!(" Files [{}] ", files.len())
    };
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if column.focused { Color::Yellow } else { MUTED }));
    let list = List::new(items)
        .block(file_find_bar(block, find, usize::from(rect.width), found_files))
        .highlight_symbol(">")
        .highlight_style(Style::default().add_modifier(Modifier::BOLD));
    // A pick that `z` does not list has no row.
    let picked = rows_listed.iter().position(|row| *row == column.row);
    state.select(picked.filter(|_| !files.is_empty() && !column.loading));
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
            scrolled_into: files.scrolled_into(look.find.origin_line(side.scroll)),
            focused: side.files_focused,
            loading: side.loading,
            working_tree: None,
            terms: None,
            found: &look.find.per_file(listed, files.only()),
            file_find: &look.file_find,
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
        drawn_with(files, row, loading, &[])
    }

    fn drawn_with(files: &[CommitDiffFile], row: usize, loading: bool, found: &[usize]) -> Vec<String> {
        drawn_found(files, row, loading, found, &FileFind::default())
    }

    fn drawn_found(files: &[CommitDiffFile], row: usize, loading: bool, found: &[usize], find: &FileFind) -> Vec<String> {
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
                        found,
                        file_find: find,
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

    /// A search inside the diff: the files it found something in say
    /// how often, before their counts; the others are as always.
    #[test]
    fn files_with_matches_of_the_diff_search_say_how_many() {
        let rows = drawn_with(&[file("src/a.rs", 'M'), file("b.rs", 'A')], 0, false, &[0, 12]);
        assert!(rows[2].starts_with("│ M src/a.rs +3 -1"), "{rows:?}");
        assert!(rows[3].starts_with("│ A b.rs  12  +3 -1"), "{rows:?}");
    }

    /// The search for a file: the bar on the lower border says how many
    /// files have the text; with `z` only those are listed, the pick on
    /// its row among them.
    #[test]
    fn a_file_search_is_said_on_the_lower_border_and_z_lists_only_what_it_finds() {
        let files = [file("src/a.rs", 'M'), file("b.rs", 'A'), file("src/c.rs", 'M')];
        let mut find = FileFind { text: "src".into(), ..Default::default() };
        let rows = drawn_found(&files, 3, false, &[], &find);
        assert!(rows[0].starts_with("┌ Files [3] "), "{rows:?}");
        assert!(rows[4].starts_with("│>M src/c.rs"), "{rows:?}");
        assert!(rows[5].starts_with("└ find: src · 2 "), "{rows:?}");
        find.only = true;
        let rows = drawn_found(&files, 3, false, &[], &find);
        assert!(rows[0].starts_with("┌ Files [2 / 3] "), "{rows:?}");
        assert!(rows[1].starts_with("│ All files"), "{rows:?}");
        assert!(rows[2].starts_with("│ M src/a.rs"), "{rows:?}");
        assert!(rows[3].starts_with("│>M src/c.rs"), "{rows:?}");
        assert!(rows[5].starts_with("└ find: src · 2 · z: all "), "{rows:?}");
    }

    /// A path cut to the column: what the search found in the part cut
    /// off is said by the marked `.../`, so every file counted shows why.
    #[test]
    fn a_match_in_the_part_of_a_path_cut_off_marks_the_dots() {
        let find = FileFind { text: "feat".into(), ..Default::default() };
        let marked = |shown: &str, full: &str| -> Vec<String> {
            found_path_spans(shown.into(), full, Style::default(), &find)
                .into_iter()
                .filter(|span| span.style == hit_style())
                .map(|span| span.content.into_owned())
                .collect()
        };
        assert_eq!(marked(".../help.rs", "src/app/features/help.rs"), [".../"]);
        assert_eq!(marked(".../features/help.rs", "src/app/features/help.rs"), ["feat"]);
        assert_eq!(marked("src/features/help.rs", "src/features/help.rs"), ["feat"]);
        assert_eq!(marked(".../mouse.rs", "src/app/input/mouse.rs"), Vec::<String>::new());
        // One in sight and one cut off: both are said.
        assert_eq!(marked(".../feat.rs", "features/x/feat.rs"), [".../", "feat"]);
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

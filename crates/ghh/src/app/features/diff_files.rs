//! The Files column beside a patch: which file is picked and which lines
//! of the patch are shown for it. The commit list keeps its pick with its
//! diff caches and uses the functions here; the Stashes view, the Undo
//! list and Branches / Tags each hold a `DiffFiles`.

use crate::app::models::{CommitDiffFile, parse_diff_files};
use ratatui::widgets::ListState;
use std::ops::Range;

/// The pane of a view with a list, a Files column and a patch that takes
/// the movement keys.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SideFocus {
    #[default]
    List,
    Files,
    Changes,
}

impl SideFocus {
    /// The pane `Tab` (or `Shift+Tab`: not `forward`) goes to.
    pub fn next(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::List, true) | (Self::Changes, false) => Self::Files,
            (Self::Files, true) | (Self::List, false) => Self::Changes,
            (Self::Changes, true) | (Self::Files, false) => Self::List,
        }
    }
}

/// Rows of a Files column for `count` files: "All files" comes first when
/// there is more than one file.
pub fn files_rows(count: usize) -> usize {
    if count > 1 { count + 1 } else { count }
}

/// The lines of a patch the pane shows: all of them, or those of the one
/// file picked (`only`, an index into `files`).
pub fn file_range(lines: &[String], files: &[CommitDiffFile], only: Option<usize>) -> Range<usize> {
    let Some(file) = only.and_then(|only| files.get(only)) else {
        return 0..lines.len();
    };
    let start = file.diff_line.min(lines.len());
    let mut end = only
        .and_then(|only| files.get(only + 1))
        .map_or(lines.len(), |next| next.diff_line.min(lines.len()))
        .max(start);
    // Uncommitted changes: the heading of the next section is not part of
    // this file.
    while end > start && lines[end - 1].starts_with('\u{2500}') {
        end -= 1;
    }
    start..end
}

/// With all files shown: the file whose lines are at `scroll`. Before the
/// first file (a commit header) it is the first one.
pub fn file_scrolled_into(files: &[CommitDiffFile], scroll: usize) -> Option<usize> {
    if files.is_empty() {
        return None;
    }
    Some(
        files
            .iter()
            .rposition(|file| file.diff_line <= scroll)
            .unwrap_or(0),
    )
}

/// The files of one patch and the pick among them.
#[derive(Default)]
pub struct DiffFiles {
    /// In patch order; empty until `set`.
    pub files: Vec<CommitDiffFile>,
    /// The file the patch pane is narrowed to; `None` = all files.
    only: Option<usize>,
    /// Scroll position of the column.
    pub list_state: ListState,
}

impl DiffFiles {
    /// The files of a new patch; nothing is picked.
    pub fn set(&mut self, lines: &[String]) {
        self.files = parse_diff_files(lines);
        self.only = None;
        *self.list_state.offset_mut() = 0;
    }

    /// No patch: no files, nothing picked.
    pub fn clear(&mut self) {
        self.set(&[]);
    }

    /// The file picked, if one is.
    pub fn only(&self) -> Option<usize> {
        self.only
    }

    /// Path of the file picked, if one is.
    pub fn picked_path(&self) -> Option<&str> {
        Some(self.files.get(self.only?)?.path.as_str())
    }

    /// Pick the file with this path. A patch without it keeps what it
    /// shows.
    pub fn pick_path(&mut self, path: &str, scroll: &mut usize) {
        if let Some(index) = self.files.iter().position(|file| file.path == path) {
            self.select_row(index + 1, scroll);
        }
    }

    pub fn rows(&self) -> usize {
        files_rows(self.files.len())
    }

    /// The row of the column that is picked.
    pub fn row(&self) -> usize {
        self.only.map_or(0, |index| index + 1)
    }

    /// The lines of `lines` (the patch given to `set`) that are shown.
    pub fn shown<'a>(&self, lines: &'a [String]) -> &'a [String] {
        &lines[file_range(lines, &self.files, self.only)]
    }

    /// With all files shown: the file the patch is scrolled into.
    pub fn scrolled_into(&self, scroll: usize) -> Option<usize> {
        match self.only {
            Some(_) => None,
            None => file_scrolled_into(&self.files, scroll),
        }
    }

    /// Pick a row. A file narrows the patch to its changes and starts it
    /// at the top; "All files" shows everything again, at the file left.
    /// `scroll` is the first patch line shown.
    pub fn select_row(&mut self, row: usize, scroll: &mut usize) {
        if self.files.len() < 2 || row > self.files.len() {
            return;
        }
        if row == 0 {
            if let Some(was) = self.only.take() {
                *scroll = self.files[was].diff_line;
            }
        } else if self.only != Some(row - 1) {
            self.only = Some(row - 1);
            *scroll = 0;
        }
    }

    /// Move the pick by `delta` rows, stopping at the first and the last.
    pub fn move_row(&mut self, delta: isize, scroll: &mut usize) {
        let last = self.rows().saturating_sub(1);
        self.select_row(self.row().saturating_add_signed(delta).min(last), scroll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two lines of commit header, then three files of 3, 4 and 2 lines.
    fn patch() -> Vec<String> {
        [
            "commit abc",
            "",
            "diff --git a/a.rs b/a.rs",
            "+one",
            "-two",
            "diff --git a/b.rs b/b.rs",
            "new file mode 100644",
            "+three",
            "+four",
            "diff --git a/c.rs b/c.rs",
            "-five",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn a_picked_file_narrows_the_patch_and_all_files_returns_to_it() {
        let lines = patch();
        let mut files = DiffFiles::default();
        files.set(&lines);
        assert_eq!(files.files.len(), 3);
        assert_eq!((files.rows(), files.row(), files.only()), (4, 0, None));
        assert_eq!(files.shown(&lines).len(), lines.len());
        // The header belongs to the first file; then the file at the top.
        assert_eq!(files.scrolled_into(0), Some(0));
        assert_eq!(files.scrolled_into(5), Some(1));
        assert_eq!(files.scrolled_into(10), Some(2));

        let mut scroll = 7;
        files.select_row(2, &mut scroll);
        assert_eq!((files.only(), files.row(), scroll), (Some(1), 2, 0));
        assert_eq!(files.shown(&lines), &lines[5..9]);
        assert_eq!(files.scrolled_into(0), None, "one file shown: none marked");
        files.select_row(3, &mut scroll);
        assert_eq!(files.shown(&lines), &lines[9..], "the last file ends with the patch");

        // All files: the patch stands at the file that was shown alone.
        files.select_row(0, &mut scroll);
        assert_eq!((files.only(), scroll), (None, 9));
        scroll = 4;
        files.select_row(0, &mut scroll);
        assert_eq!(scroll, 4, "already on All files: the patch stays");

        files.move_row(isize::MAX, &mut scroll);
        assert_eq!(files.row(), 3, "stops at the last file");
        files.move_row(-1, &mut scroll);
        assert_eq!(files.row(), 2);
        files.move_row(isize::MIN, &mut scroll);
        assert_eq!(files.row(), 0);
        files.select_row(9, &mut scroll);
        assert_eq!(files.row(), 0, "no such row");

        // By path, as a session names the file.
        files.pick_path("c.rs", &mut scroll);
        assert_eq!((files.only(), files.picked_path(), scroll), (Some(2), Some("c.rs"), 0));
        files.pick_path("gone.rs", &mut scroll);
        assert_eq!(files.only(), Some(2), "no such file: nothing changes");

        // Another patch: the pick does not carry over.
        files.select_row(1, &mut scroll);
        files.set(&lines);
        assert_eq!(files.only(), None);
    }

    #[test]
    fn one_file_or_none_has_nothing_to_pick() {
        let lines: Vec<String> = patch()[..5].to_vec();
        let mut files = DiffFiles::default();
        files.set(&lines);
        assert_eq!(files.rows(), 1, "one file: no All files row");
        let mut scroll = 3;
        files.select_row(1, &mut scroll);
        assert_eq!((files.only(), scroll), (None, 3));
        files.pick_path("a.rs", &mut scroll);
        assert_eq!((files.only(), files.picked_path()), (None, None));

        files.set(&["No file changes.".to_string()]);
        assert_eq!((files.rows(), files.scrolled_into(0)), (0, None));
        assert_eq!(files.shown(&["No file changes.".to_string()]).len(), 1);
        files.clear();
        assert!(files.files.is_empty());
    }

    /// Row 0 of the commit list puts a heading line between its sections;
    /// the heading of the next section is not shown with the file before it.
    #[test]
    fn a_section_heading_does_not_belong_to_the_file_before_it() {
        let mut lines = patch();
        lines.insert(5, "\u{2500}\u{2500} Unstaged \u{2500}\u{2500}".into());
        let files = parse_diff_files(&lines);
        assert_eq!(file_range(&lines, &files, Some(0)), 2..5);
        assert_eq!(file_range(&lines, &files, None), 0..lines.len());
        assert_eq!(file_range(&lines, &files, Some(7)), 0..lines.len(), "no such file");
    }

    #[test]
    fn tab_goes_round_the_three_panes_both_ways() {
        let mut focus = SideFocus::List;
        for expected in [SideFocus::Files, SideFocus::Changes, SideFocus::List] {
            focus = focus.next(true);
            assert_eq!(focus, expected);
        }
        for expected in [SideFocus::Changes, SideFocus::Files, SideFocus::List] {
            focus = focus.next(false);
            assert_eq!(focus, expected);
        }
    }
}

//! Plain data the `git` layer hands to the app: a commit row, a ref label,
//! change counters, an uncommitted file.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// One row of the commit list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommitInfo {
    /// Full 40-character hash.
    pub hash: String,
    /// First line / subject, used in lists.
    pub message: String,
    /// Full commit message, loaded lazily only when edit flow needs it.
    pub full_message: Option<String>,
    pub author_name: String,
    /// Empty in a freshly loaded list: the loaders skip it, and it is read
    /// for one commit when something needs it.
    pub author_email: String,
    /// Author date, seconds since the Unix epoch.
    pub timestamp: i64,
    /// The author's timezone, minutes east of UTC. Dates are shown and
    /// edited in it.
    pub offset_minutes: i32,
    /// Positions of the parents in the loaded list, first parent first.
    /// `None` = not resolved yet. A parent that is not in the list is left
    /// out.
    pub parent_indices: Option<Vec<usize>>,
    /// More than one parent.
    pub is_merge: bool,
    /// The graph cells drawn left of the subject, written by the active
    /// graph engine; empty until that row is computed. Cut to
    /// `MAX_GRAPH_PREFIX_CHARS`.
    pub graph_prefix: String,
    /// Colour index per character in `graph_prefix` (the lane number in the
    /// `Graph` view, the colour of the branch line in the `Focused` view);
    /// 255 = separator/no-lane
    pub graph_prefix_lanes: Vec<u8>,
}

impl CommitInfo {
    /// Empty slot for preallocated buffers that parallel loaders fill in place.
    pub(crate) fn placeholder() -> Self {
        Self {
            hash: String::new(),
            message: String::new(),
            full_message: None,
            author_name: String::new(),
            author_email: String::new(),
            timestamp: 0,
            offset_minutes: 0,
            parent_indices: None,
            is_merge: false,
            graph_prefix: String::new(),
            graph_prefix_lanes: Vec::new(),
        }
    }

    /// First 7 hex chars of the hash, gitk-style.
    pub fn short_hash(&self) -> &str {
        &self.hash[..7.min(self.hash.len())]
    }

    /// Author date to the minute, in the author's timezone — the form
    /// shown in the list.
    pub fn date_display_text(&self) -> Cow<'_, str> {
        self.date_text("%Y-%m-%d %H:%M")
    }

    /// Full precision for the edit popup: what is shown is exactly what a
    /// save round-trips (seconds included).
    pub fn date_edit_text(&self) -> Cow<'_, str> {
        self.date_text("%Y-%m-%d %H:%M:%S")
    }

    /// The author date in the author's timezone. A timestamp chrono cannot
    /// turn into a date is shown as the raw number.
    fn date_text(&self, fmt: &str) -> Cow<'_, str> {
        let offset_secs = self.offset_minutes * 60;
        // An offset git would not write (a day or more) falls back to UTC.
        let fixed = chrono::FixedOffset::east_opt(offset_secs)
            .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
        match chrono::TimeZone::timestamp_opt(&fixed, self.timestamp, 0) {
            chrono::LocalResult::Single(dt) => Cow::Owned(dt.format(fmt).to_string()),
            _ => Cow::Owned(format!("{}", self.timestamp)),
        }
    }
}

/// The order of the variants is the order the labels of one commit are
/// sorted in: branches, then remote branches, then tags (the checked-out
/// branch before all of them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RefKind {
    Branch,
    RemoteBranch,
    Tag,
}

/// A branch/tag decoration shown next to a commit, gitk-style.
#[derive(Debug, Clone, PartialEq)]
pub struct RefLabel {
    /// Short name: `main`, `origin/main`, `v1.0`.
    pub name: String,
    pub kind: RefKind,
    /// True for the currently checked-out branch.
    pub is_head: bool,
}

/// Size of a change: files by what happened to them, and lines. Of a
/// commit, or of the staged / not staged part of the working tree.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CommitStats {
    /// New files; a copied or an untracked file counts here too.
    pub files_added: usize,
    /// Everything that is neither added nor deleted.
    pub files_modified: usize,
    pub files_deleted: usize,
    pub lines_inserted: usize,
    pub lines_deleted: usize,
}

/// What the panes show about a commit and the list does not carry.
#[derive(Debug, Clone, PartialEq)]
pub struct CommitDetails {
    pub stats: CommitStats,
    /// Empty when the commit has none.
    pub author_email: String,
    /// Subject and body.
    pub full_message: String,
    /// The patch as the diff pane shows it. `None`: longer than the
    /// caller wanted to keep, and not read.
    pub diff: Option<String>,
    /// The patch has binary files that are not described yet: it still
    /// has git's "Binary files … differ" lines, no sizes and no pictures.
    pub binaries_pending: bool,
}

/// Which group of uncommitted files an entry belongs to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StageState {
    /// Changed in the index against `HEAD`.
    Staged,
    /// Changed in the working tree against the index. A file in conflict
    /// is listed here too.
    Unstaged,
    /// A new file git was not told about.
    Untracked,
    /// A folder git knows no file of: everything below it is untracked.
    /// One row for all of it where a list folds (`fold_untracked`); the
    /// status itself names every file. Its path ends in `/`.
    UntrackedDir,
    /// A folder with a `.git` of its own that is not a submodule: not a
    /// file and not a change. Only the staging screen lists it
    /// (`load_status_with_nested_repos`); it is never staged as a file.
    NestedRepo,
}

/// One uncommitted change of one file. A file changed both in the index
/// and in the working tree has two entries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileStatus {
    /// Path from the root of the repository.
    pub path: String,
    pub stage_state: StageState,
    /// `A` added, `M` modified, `D` deleted, `U` in conflict, `?` untracked,
    /// `R` a nested repository (its path ends in `/`). An untracked folder
    /// has `?` too.
    pub status_char: char,
}

impl FileStatus {
    /// A merge, rebase or pick stopped on this file.
    pub fn in_conflict(&self) -> bool {
        self.status_char == 'U' && self.stage_state == StageState::Unstaged
    }
}

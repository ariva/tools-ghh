//! Staging screen: stage/unstage files, review the diff, then Enter opens
//! the message editor and its Save creates the commit (`Mode::Staging` + `Mode::EditCommitMessage`).
//! `m` puts what is staged into the last commit instead, without a
//! message; `c` always makes a new commit; which of the two Enter does
//! is the `commit_mode` setting. `W` stashes what a plain `git stash`
//! takes, or only what is staged.
//!
//! With the focus in the diff one hunk is marked (`J` / `K`), and `Space`
//! stages or unstages that hunk alone. `Shift+↓` / `Shift+↑` pick some of
//! its changed lines, for `Space` to take only those.
//!
//! With the setting `staging_untracked: "folders"` (the default) a folder git knows no
//! file of is one row. Enter on it shows only that folder, Esc and
//! Backspace come back up; `a` and `A` then work on that folder alone.

use crate::app::App;
use crate::app::editor::MultilineEditor;
use crate::app::editor::{EditorKeyOutcome, handle_editor_key};
use crate::app::features::ref_actions::{ChoiceAction, ChoiceOption, RefChoice, option};
use crate::app::models::{ConfirmAction, Mode, StashWhat};
use crate::events::EventTime;
use crate::events::{ActionKind, AppEvent};
use crate::git;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;

/// The pane of the staging screen the movement keys drive (Tab changes it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StagingFocus {
    FileList,
    Diff,
}

/// Shown when Enter asks for a commit and no file is staged.
const NOTHING_STAGED: &str = "Nothing staged: Space stages the file, a stages all.";

/// Shown when `W` asks for a stash and nothing is uncommitted.
const NOTHING_TO_STASH: &str = "Nothing to stash: no uncommitted changes.";

/// Shown when `W` is pressed outside staging in a bare repository.
const NO_TREE_TO_STASH: &str = "Nothing to stash: this repository has no working tree (it is bare).";

/// Shown when `x` / `X` find no unstaged change of a tracked file.
const NOTHING_TO_DISCARD: &str = "Nothing to discard: no unstaged changes of tracked files.";

/// Shown when `D` finds no untracked file, or git took none.
const NOTHING_TO_DELETE: &str = "Nothing to delete: no untracked files.";

/// Shown when only the staged changes were to be stashed and none are
/// staged any more.
const NOTHING_STAGED_TO_STASH: &str = "Nothing stashed: no staged changes.";

/// The staging screen: the files with uncommitted changes and the diff
/// of the selected one.
pub struct StagingState {
    /// The rows of the list, in its order (`git::status_rank`). A path
    /// with staged and with unstaged changes is listed twice. After the
    /// files the nested repositories (`StageState::NestedRepo`): rows to
    /// look at, not changes.
    ///
    /// Made from `all_files`: the same list, or, with `fold`, the one
    /// with each untracked folder as one row
    /// (`StageState::UntrackedDir`) and only what is below `inside`.
    pub files: Vec<git::FileStatus>,
    /// Every uncommitted file as the status names it, and the nested
    /// repositories: the whole working tree, whatever the list shows.
    /// What is asked of the tree (is anything staged?) is asked here.
    pub all_files: Vec<git::FileStatus>,
    /// Folders git knows no file of, as the last reading found them
    /// (`git::untracked_folders`).
    pub untracked_folders: std::collections::HashSet<String>,
    /// The setting `staging_untracked` is "folders".
    pub fold: bool,
    /// The folders gone into, the last one is where the list stands
    /// (paths with their `/`). Empty: the top level.
    pub inside: Vec<String>,
    /// Untracked files below each folder row of `files`, by its path.
    pub files_in: std::collections::HashMap<String, usize>,
    pub list_state: ListState,
    /// The diff of the selected file, or one line with the error.
    pub diff_lines: Vec<String>,
    /// First diff line shown. May point past the end: drawing stops it.
    pub diff_scroll: usize,
    /// The hunks of `diff_lines` that can be staged alone, each from its
    /// header to the line after its last. All lines of a new file are one,
    /// with the line above them for a header. Empty where the file goes
    /// only as a whole: binary, in conflict.
    pub hunks: Vec<(usize, usize)>,
    /// The marked one of `hunks`: what `Space` in the diff acts on.
    pub hunk: usize,
    /// Changed lines of the marked hunk that are picked: `Space` takes
    /// only them. Lines of `diff_lines`: where the pick was started and
    /// where it goes to, which may be above.
    pub pick: Option<(usize, usize)>,
    /// Message of a commit that was not confirmed; the editor starts with it.
    pub commit_msg: String,
    pub focus: StagingFocus,
    /// What the screen says under its panes: a refusal, an error of git.
    pub status_msg: Option<String>,
    /// Why `Space` on the row did nothing (a nested repository that is
    /// not made a submodule): shown in place of the status line, in the
    /// warning colour, until the next key or click.
    pub refusal: Option<String>,
    /// Files by kind and lines of what is staged / of what is not.
    pub staged_stats: git::CommitStats,
    pub unstaged_stats: git::CommitStats,
    /// The counters above were read; until then they are not shown.
    pub stats_known: bool,
    /// A background reading of the working tree is under way: the list
    /// is the last known one and may be a few seconds old.
    pub refreshing: bool,
    /// Staged paths that are submodules added and not committed yet, as
    /// the last reading found them: only for how the rows are labelled.
    pub added_submodules: Vec<String>,
}

/// What a [`StagingJob`] does to the index.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StagingWork {
    /// `Space`: `file` is staged, or unstaged when it is staged.
    /// `below`: the row under it when the key was pressed; the cursor
    /// goes there when the file has moved to its other group.
    Toggle { file: git::FileStatus, below: Option<git::FileStatus> },
    /// `Space` in the diff: one hunk of `file`, the `number`th of its
    /// diff, or the picked lines of it are staged, or unstaged when the
    /// entry is a staged one.
    Hunk {
        file: git::FileStatus,
        /// Its lines as the diff pane has them, the header first.
        lines: Vec<String>,
        number: usize,
        /// The picked part of `lines`.
        picked: Option<std::ops::Range<usize>>,
        /// As in `Toggle`, for when this was the last hunk of the file.
        below: Option<git::FileStatus>,
    },
    /// `a`. With a folder (its path, with `/`): only what is below it.
    StageAll(Option<String>),
    /// `a`, answered "the changed files": what git knows, no untracked
    /// file. The folder as in `StageAll`.
    StageTracked(Option<String>),
    /// `A`. With a folder: only what is staged below it.
    UnstageAll(Option<String>),
    /// `d` / `D`, answered Yes: the untracked rows `paths` are deleted.
    DeleteUntracked {
        paths: Vec<String>,
        /// Kept for the undo; else deleted for good.
        keep: bool,
        /// The commit that keeps the files, set by the job (`keep`).
        /// Empty after it: git found nothing to delete.
        snapshot: std::sync::Arc<std::sync::OnceLock<String>>,
    },
    /// `U` on a delete: its files are written again from `snapshot`.
    RestoreUntracked {
        /// The undo entry, removed when the files are back.
        id: String,
        snapshot: String,
        /// The rows that were deleted, for what is said.
        paths: Vec<String>,
    },
}

impl StagingWork {
    /// `Staging big.bin`, for the lines about a job that runs.
    fn doing(&self) -> String {
        match self {
            // The one hunk of a new file is the file.
            Self::Hunk { file, picked: None, .. } if file.stage_state == git::StageState::Untracked => {
                format!("Staging {}", file.path)
            }
            Self::Toggle { file, .. } if file.stage_state == git::StageState::Staged => {
                format!("Unstaging {}", file.path)
            }
            Self::Toggle { file, .. } => format!("Staging {}", file.path),
            Self::Hunk { file, number, lines, picked, .. } => {
                let part = part_words(*number, lines, picked.as_ref());
                match file.stage_state {
                    git::StageState::Staged => format!("Unstaging {part} of {}", file.path),
                    _ => format!("Staging {part} of {}", file.path),
                }
            }
            Self::StageAll(None) => "Staging all".into(),
            Self::StageAll(Some(folder)) => format!("Staging all in {folder}"),
            Self::StageTracked(None) => "Staging the changed files".into(),
            Self::StageTracked(Some(folder)) => format!("Staging the changed files in {folder}"),
            Self::UnstageAll(None) => "Unstaging all".into(),
            Self::UnstageAll(Some(folder)) => format!("Unstaging all in {folder}"),
            Self::DeleteUntracked { paths, .. } => {
                format!("Deleting {}", crate::app::features::undo::new_files_words(paths))
            }
            Self::RestoreUntracked { paths, .. } => {
                format!("Restoring {}", crate::app::features::undo::new_files_words(paths))
            }
        }
    }

    /// `Staged big.bin`, for a job that ended with staging closed.
    fn done(&self) -> String {
        match self {
            Self::Hunk { file, picked: None, .. } if file.stage_state == git::StageState::Untracked => {
                format!("Staged {}", file.path)
            }
            Self::Toggle { file, .. } if file.stage_state == git::StageState::Staged => {
                format!("Unstaged {}", file.path)
            }
            Self::Toggle { file, .. } => format!("Staged {}", file.path),
            Self::Hunk { file, number, lines, picked, .. } => {
                let part = part_words(*number, lines, picked.as_ref());
                match file.stage_state {
                    git::StageState::Staged => format!("Unstaged {part} of {}", file.path),
                    _ => format!("Staged {part} of {}", file.path),
                }
            }
            Self::StageAll(None) => "Staged all files".into(),
            Self::StageAll(Some(folder)) => format!("Staged all in {folder}"),
            Self::StageTracked(None) => "Staged the changed files".into(),
            Self::StageTracked(Some(folder)) => format!("Staged the changed files in {folder}"),
            Self::UnstageAll(None) => "Unstaged everything".into(),
            Self::UnstageAll(Some(folder)) => format!("Unstaged all in {folder}"),
            Self::DeleteUntracked { paths, .. } => {
                format!("Deleted {}", crate::app::features::undo::new_files_words(paths))
            }
            Self::RestoreUntracked { paths, .. } => {
                format!("Restored {}", crate::app::features::undo::new_files_words(paths))
            }
        }
    }
}

/// A change of the index that runs beside the UI (`App::staging_job`):
/// Space, `a` or `A` of the staging view. One at a time; it belongs to
/// the app and not to the view, which may be left while it runs.
pub struct StagingJob {
    work: StagingWork,
    /// When it was started: the status row counts from here.
    started: std::time::Instant,
    /// Paths git has named so far (stage all).
    counted: usize,
    job: git::IndexJob,
    /// `q` was held back once: the next one quits.
    quit_asked: bool,
}

impl StagingJob {
    /// What the job is doing, for a line that says why something waits.
    pub(crate) fn doing(&self) -> String {
        self.work.doing()
    }
}

/// `2 changed files`, `1 untracked file`, `5,012 untracked files`.
fn files_words(count: usize, kind: &str) -> String {
    format!("{} {kind} file{}", crate::app::state::grouped(count), if count == 1 { "" } else { "s" })
}

/// What `a` has to stage: how many changed files git knows, and the
/// untracked files. `files`: the status as git gives it, every untracked
/// file an entry of its own, so a folder that is one row of the list
/// counts all its files. `below`: the folder the list stands in.
fn not_staged<'a>(files: &'a [git::FileStatus], below: Option<&str>) -> (usize, Vec<&'a str>) {
    let folder = below.unwrap_or("");
    let of = |state: git::StageState| {
        (files.iter())
            .filter(move |file| file.stage_state == state && file.path.starts_with(folder))
            .map(|file| file.path.as_str())
    };
    (of(git::StageState::Unstaged).count(), of(git::StageState::Untracked).collect())
}

/// The question of `a` when untracked files would go along: only the
/// changed files, which is the selected answer, or everything. `None`:
/// no untracked file is among them, and there is nothing to ask.
fn stage_all_question(files: &[git::FileStatus], below: Option<&str>) -> Option<RefChoice> {
    let grouped = crate::app::state::grouped;
    let (changed, untracked) = not_staged(files, below);
    let count = untracked.len();
    if count == 0 {
        return None;
    }
    // The folder right below that holds more than half of them is
    // named: a build folder is seen before it is staged.
    let base = below.map_or(0, str::len);
    let mut folders: std::collections::HashMap<&str, usize> = Default::default();
    for path in &untracked {
        if let Some(slash) = path[base..].find('/') {
            *folders.entry(&path[..=base + slash]).or_default() += 1;
        }
    }
    let most = folders.into_iter().find(|(_, files)| count > 1 && files * 2 > count);
    let most = |first: bool| {
        most.map(|(folder, files)| match (files == count, first) {
            (true, true) => format!("All {} are in {folder}.", grouped(count)),
            (true, false) => format!("all {} are in {folder}.", grouped(count)),
            (false, _) => format!("{} of the {} are in {folder}.", grouped(files), grouped(count)),
        })
    };
    let place = below.map(|folder| format!(" in {folder}")).unwrap_or_default();
    let back = match below {
        Some(_) => "Taken back with A (unstage all in the folder).",
        None => "Taken back with A (unstage all).",
    };
    let stage = |untracked: bool| ChoiceAction::StageAll { below: below.map(String::from), untracked };
    let new_files = files_words(count, "untracked");
    let (line, mut options) = if changed == 0 {
        let label = match untracked[..] {
            [one] => format!("Stage {one}"),
            _ => format!("Stage the {new_files}"),
        };
        let line = match below {
            Some(_) => format!("Not staged{place}: {new_files}."),
            None => format!("Not staged: {new_files}. No changed file."),
        };
        let help = most(true).into_iter().chain([back.to_string()]).collect();
        (line, vec![ChoiceOption { help, ..option(label, stage(true)) }])
    } else {
        let changed_files = files_words(changed, "changed");
        let stay = match count {
            1 => "The untracked file stays as it is.".to_string(),
            _ => format!("The {new_files} stay as they are."),
        };
        let along = match (most(false), count) {
            (Some(most), _) => format!("The untracked files go along: {most}"),
            (None, 1) => "The untracked file goes along.".into(),
            (None, _) => "The untracked files go along.".into(),
        };
        let all = format!("Stage everything, {} files", grouped(changed + count));
        (
            format!("Not staged{place}: {changed_files} and {new_files}."),
            vec![
                ChoiceOption { help: vec![stay], ..option(format!("Stage the {changed_files}"), stage(false)) },
                ChoiceOption { help: vec![along, back.into()], ..option(all, stage(true)) },
            ],
        )
    };
    options.push(option("Cancel", ChoiceAction::Cancel));
    Some(RefChoice {
        title: format!("Stage all{place}"),
        lines: vec![line],
        input: None,
        cursor: 0,
        error: None,
        warn_first: false,
        options,
        selected: 0,
    })
}

/// How many untracked files `a` left where they are, for the status
/// line after the changed files were staged. The list may be the one
/// from before the job or the one after it: both have the same
/// untracked files.
fn untracked_left(files: &[git::FileStatus], below: Option<&str>) -> String {
    let left = not_staged(files, below).1.len();
    format!("{} {} not staged.", files_words(left, "untracked"), if left == 1 { "is" } else { "are" })
}

/// The status row says nothing about a job younger than this.
const STAGING_NOTE_AFTER: std::time::Duration = std::time::Duration::from_millis(150);

impl StagingState {
    /// Read from the repository now. The app opens the screen with
    /// [`Self::from_files`] instead and reads in the background.
    #[cfg(test)]
    pub fn new(repo_path: &std::path::Path) -> git::Result<Self> {
        let mut state = Self::from_files(repo_path, git::load_status(repo_path)?);
        state.reading_landed(git::change_stats_of(repo_path, &state.files).ok());
        Ok(state)
    }

    /// The screen for a file list that is already known (the last reading
    /// of the repository watch): nothing here walks the working tree, so
    /// it opens at once on a repository of any size.
    pub fn from_files(repo_path: &std::path::Path, files: Vec<git::FileStatus>) -> Self {
        let mut list_state = ListState::default();
        if !files.is_empty() {
            list_state.select(Some(0));
        }
        let mut state = Self {
            all_files: files.clone(),
            files,
            untracked_folders: Default::default(),
            fold: false,
            inside: Vec::new(),
            files_in: Default::default(),
            list_state,
            diff_lines: Vec::new(),
            diff_scroll: 0,
            hunks: Vec::new(),
            hunk: 0,
            pick: None,
            commit_msg: String::new(),
            focus: StagingFocus::FileList,
            status_msg: None,
            staged_stats: Default::default(),
            unstaged_stats: Default::default(),
            stats_known: false,
            refreshing: false,
            added_submodules: Vec::new(),
            refusal: None,
        };
        state.refresh_diff(repo_path);
        state
    }

    /// A background reading is in: its counters, when it has them, and
    /// the list on screen is current again.
    pub(crate) fn reading_landed(&mut self, stats: Option<(git::CommitStats, git::CommitStats)>) {
        if let Some((staged, unstaged)) = stats {
            self.staged_stats = staged;
            self.unstaged_stats = unstaged;
            self.stats_known = true;
        }
        self.refreshing = false;
    }

    /// Space on `file`, at once and without a job: what the tests of the
    /// list after a toggle use.
    #[cfg(test)]
    fn toggle_file(&mut self, repo_path: &std::path::Path, file: &git::FileStatus) -> bool {
        let result = if file.stage_state == git::StageState::Staged {
            git::unstage_file(repo_path, file)
        } else {
            git::stage_file(repo_path, file)
        };
        let done = result.is_ok();
        self.status_msg = result.err().map(|e| format!("Error: {e}"));
        if done {
            self.toggle_landed(repo_path, file);
        }
        done
    }

    /// `file` was staged or unstaged: it moves to its new group in the
    /// list right away — the result of the one file is known, the
    /// background reading confirms it. The selection stays on the file.
    /// A list that no longer has the entry (a reading was faster) is
    /// left as it is.
    fn toggle_landed(&mut self, repo_path: &std::path::Path, file: &git::FileStatus) {
        if self.files.contains(file) {
            // What is staged is tracked: its folder, the ones above it
            // and (for a folder row) the ones in it are folded no longer.
            if file.stage_state != git::StageState::Staged {
                self.untracked_folders
                    .retain(|folder| !file.path.starts_with(folder.as_str()) && !folder.starts_with(&file.path));
            }
            self.set_files(files_after_toggle(&self.all_files, file));
            self.refresh_diff(repo_path);
        }
    }

    /// One hunk of `file` was staged or unstaged, or picked lines of it.
    /// What is left of its diff is read again, and the mark is on the hunk
    /// that followed; after picked lines the next changed line is picked,
    /// so that `Space` once more takes a line again and no hunk. With
    /// nothing left the entry moves as a whole, and the keys stay in the
    /// diff only when the next entry is of the same side: `Space` once
    /// more must not take back what it just did.
    ///
    /// `discarded`: it was thrown away, so nothing is on the other side,
    /// and a file without other changes leaves the list.
    fn hunk_landed(
        &mut self,
        repo_path: &std::path::Path,
        file: &git::FileStatus,
        discarded: bool,
        below: Option<&git::FileStatus>,
        lines_drawn: usize,
    ) {
        // Another file was selected meanwhile: the reading that follows
        // brings the list.
        if self.selected_file() != Some(file) {
            return;
        }
        let (hunk, scroll) = (self.hunk, self.diff_scroll);
        // The changed lines before the picked ones: as many are before the
        // line that followed them, in the new diff.
        let before = self.pick.map(|(from, to)| self.changed_lines().filter(|line| *line < from.min(to)).count());
        // A part of a new file is staged: it is a new file in the index
        // now, and what is left a change of that one.
        if file.stage_state == git::StageState::Untracked {
            let entry = |stage_state, status_char| git::FileStatus { path: file.path.clone(), stage_state, status_char };
            let left = entry(git::StageState::Unstaged, 'M');
            if git::get_file_diff(repo_path, &left).is_ok_and(|diff| diff.starts_with("diff --git ")) {
                self.toggle_landed(repo_path, file);
                let mut files = self.all_files.clone();
                files.push(left.clone());
                sort_as_listed(&mut files);
                self.set_files(files);
                self.select_file(repo_path, Some(&left));
                if let Some(before) = before {
                    let next = self.changed_lines().take(before + 1).last();
                    self.pick_line(next, false, lines_drawn);
                }
                return;
            }
        }
        self.refresh_diff(repo_path);
        // Without hunks a changed file mode may be left.
        if self.diff_lines.first().is_some_and(|line| line.starts_with("diff --git ")) {
            self.diff_scroll = scroll;
            if !discarded {
                self.list_other_side(file);
            }
            match before {
                Some(before) => {
                    let next = self.changed_lines().take(before + 1).last();
                    self.pick_line(next, false, lines_drawn);
                }
                None => self.mark_hunk(hunk, lines_drawn),
            }
            return;
        }
        if discarded {
            let left = self.all_files.iter().filter(|other| *other != file).cloned().collect();
            self.set_files(left);
            self.refresh_diff(repo_path);
            self.focus = StagingFocus::FileList;
            return;
        }
        self.toggle_landed(repo_path, file);
        self.select_file(repo_path, below);
        let same_side = (self.selected_file()).is_some_and(|next| next.stage_state == file.stage_state);
        if !same_side || self.hunks.is_empty() {
            self.focus = StagingFocus::FileList;
        } else if before.is_some() {
            let first = self.changed_lines().next();
            self.pick_line(first, false, lines_drawn);
        }
    }

    /// The added and removed lines of all hunks, as lines of the diff.
    fn changed_lines(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        (self.hunks.iter())
            .flat_map(|&(start, end)| start + 1..end)
            .filter(|line| self.diff_lines[*line].starts_with(['+', '-']))
    }

    /// The picked lines, from the first to after the last.
    pub fn picked(&self) -> Option<(usize, usize)> {
        self.pick.map(|(from, to)| (from.min(to), from.max(to) + 1))
    }

    /// How many changed lines are picked.
    pub fn picked_count(&self) -> usize {
        self.picked().map_or(0, |(from, to)| self.changed_lines().filter(|line| (from..to).contains(line)).count())
    }

    /// Pick the changed line `line` of the diff and mark its hunk; `None`
    /// leaves everything as it is. `more`: the lines from where the pick
    /// was started up to it. The pane scrolls to it.
    fn pick_line(&mut self, line: Option<usize>, more: bool, lines_drawn: usize) {
        let Some(line) = line else {
            return;
        };
        let from = self.pick.filter(|_| more).map_or(line, |(from, _)| from);
        self.pick = Some((from, line));
        if let Some(hunk) = self.hunks.iter().position(|(start, end)| (*start..*end).contains(&line)) {
            self.hunk = hunk;
        }
        if line < self.diff_scroll || line >= self.diff_scroll.saturating_add(lines_drawn) {
            // ponytail: to the top, also going down: right with wrapped
            // lines too. Scroll by single lines if the jump disturbs.
            self.diff_scroll = line;
        }
    }

    /// `Shift+↓` / `Shift+↑` (`more`): pick the first / the last changed
    /// line of the marked hunk, then make the pick longer or shorter,
    /// inside that hunk. `↓` / `↑` while lines are picked: the next / the
    /// previous changed line alone, in any hunk.
    fn move_pick(&mut self, down: bool, more: bool, lines_drawn: usize) {
        let (start, end) = match self.hunks.get(self.hunk) {
            Some(hunk) if more || self.pick.is_none() => *hunk,
            _ => (0, self.diff_lines.len()),
        };
        let mut lines = self.changed_lines().filter(|line| (start..end).contains(line));
        let to = match (self.pick, down) {
            (None, true) => lines.next(),
            (None, false) => lines.next_back(),
            (Some((_, at)), true) => lines.find(|line| *line > at),
            (Some((_, at)), false) => lines.rfind(|line| *line < at),
        };
        drop(lines);
        // At the end the pick still shrinks to its one line.
        let to = to.or(self.pick.map(|(_, at)| at));
        self.pick_line(to, more, lines_drawn);
    }

    /// A part of `file` is on the other side now: its path is listed
    /// there too.
    fn list_other_side(&mut self, file: &git::FileStatus) {
        let stage_state = match file.stage_state {
            git::StageState::Staged => git::StageState::Unstaged,
            _ => git::StageState::Staged,
        };
        if self.all_files.iter().any(|other| other.path == file.path && other.stage_state == stage_state) {
            return;
        }
        let mut files = self.all_files.clone();
        files.push(git::FileStatus { path: file.path.clone(), stage_state, status_char: 'M' });
        sort_as_listed(&mut files);
        self.set_files(files);
    }

    /// Mark the hunk `to`, or the last one there is, and scroll to its
    /// header when it is not whole on screen (`lines_drawn`: the lines
    /// the pane showed last).
    fn mark_hunk(&mut self, to: usize, lines_drawn: usize) {
        self.pick = None;
        self.hunk = to.min(self.hunks.len().saturating_sub(1));
        if let Some(&(start, end)) = self.hunks.get(self.hunk)
            && (start < self.diff_scroll || end > self.diff_scroll.saturating_add(lines_drawn))
        {
            self.diff_scroll = start;
        }
    }

    /// A click on the line `line` of the diff marks its hunk. Lines that are
    /// picked stay so when the click is on them and `keep` is set (the
    /// menu is then about them).
    pub(crate) fn mark_at(&mut self, line: usize, keep: bool) {
        if keep && self.picked().is_some_and(|(from, to)| (from..to).contains(&line)) {
            return;
        }
        self.pick = None;
        if let Some(hunk) = self.hunks.iter().position(|(start, end)| (*start..*end).contains(&line)) {
            self.hunk = hunk;
        }
    }

    /// The pane shows the lines `first..first + shown`: the mark goes
    /// along when its hunk was scrolled out of sight, so that `Space` acts
    /// on something that is seen.
    pub(crate) fn keep_mark_in_sight(&mut self, first: usize, shown: usize) {
        let last = first.saturating_add(shown);
        // Picked lines that cannot be seen: the first changed one that can.
        if let Some((from, to)) = self.picked()
            && shown > 0
            && (from >= last || to <= first)
        {
            let seen = self.changed_lines().find(|line| (first..last).contains(line));
            self.pick = None;
            self.pick_line(seen, false, shown);
        }
        let seen = |&(start, end): &(usize, usize)| start < last && end > first;
        if self.hunks.get(self.hunk).is_some_and(seen) {
            return;
        }
        // One that is whole on screen before one that is cut.
        let whole = self.hunks.iter().position(|&(start, end)| start >= first && end <= last);
        if let Some(hunk) = whole.or_else(|| self.hunks.iter().position(seen)) {
            self.hunk = hunk;
        }
    }

    /// Load the diff of the selected file, from its top; empty when no
    /// file is selected. A folder row: how many files, and their names.
    pub fn refresh_diff(&mut self, repo_path: &std::path::Path) {
        self.diff_scroll = 0;
        let diff = match self.selected_file() {
            Some(file) if file.stage_state == git::StageState::UntrackedDir => {
                Ok(git::untracked_folder_note(&file.path, &self.all_files))
            }
            Some(file) => git::get_file_diff(repo_path, file),
            None => Ok(String::new()),
        };
        self.diff_lines = match diff {
            Ok(diff) => diff.lines().map(String::from).collect(),
            Err(e) => vec![format!("Error loading diff: {e}")],
        };
        self.hunk = 0;
        self.pick = None;
        self.hunks = match self.selected_file() {
            Some(file) if file.stage_state == git::StageState::Untracked => lines_of_new(&self.diff_lines),
            Some(file)
                if matches!(file.stage_state, git::StageState::Staged | git::StageState::Unstaged)
                    && file.status_char != 'U' =>
            {
                hunks_of(&self.diff_lines)
            }
            _ => Vec::new(),
        };
    }

    /// Replace the files of the working tree; the rows follow
    /// ([`Self::show_rows`]).
    fn set_files(&mut self, files: Vec<git::FileStatus>) {
        self.all_files = files;
        self.show_rows();
    }

    /// Make the rows of the list from `all_files`. The selection goes
    /// with the file, not with the row: staging a file moves it to
    /// another group, folding puts it into the row of its folder. A file
    /// that is gone leaves the selection on its row.
    ///
    /// A folder the list stands in with nothing left below it (staged
    /// and committed, or deleted) is left for the one above.
    fn show_rows(&mut self) {
        let prev = self.list_state.selected();
        let was = self.selected_file().cloned();
        if !self.fold {
            self.inside.clear();
        }
        let folded = loop {
            if !self.fold {
                break git::FoldedStatus { rows: self.all_files.clone(), files_in: Default::default() };
            }
            let inside = self.inside.last().map(String::as_str);
            let folded = git::fold_untracked(&self.all_files, &self.untracked_folders, inside);
            if !folded.rows.is_empty() || self.inside.pop().is_none() {
                break folded;
            }
        };
        self.files = folded.rows;
        self.files_in = folded.files_in;
        let files = &self.files;
        let folder = git::StageState::UntrackedDir;
        let same_file = was.and_then(|was| {
            // The file in the group it was in; else in the other one.
            let at = |same_state: bool| {
                files.iter().position(|file| {
                    file.path == was.path && (file.stage_state == was.stage_state) == same_state
                })
            };
            at(true)
                .or_else(|| at(false))
                // Folded: the row of the folder it is in now.
                .or_else(|| {
                    files.iter().position(|file| file.stage_state == folder && was.path.starts_with(&file.path))
                })
                // A folder row that is no row any more: its first file.
                .or_else(|| {
                    (was.stage_state == folder)
                        .then(|| files.iter().position(|file| file.path.starts_with(&was.path)))
                        .flatten()
                })
        });
        let new_sel = if self.files.is_empty() {
            None
        } else {
            Some(same_file.unwrap_or(prev.unwrap_or(0).min(self.files.len() - 1)))
        };
        self.list_state.select(new_sel);
    }

    /// The setting, and the folders of the last reading, as the view
    /// opens: the rows are made again, and the diff when another row is
    /// under the cursor now.
    pub(crate) fn fold_untracked(
        &mut self,
        repo_path: &std::path::Path,
        fold: bool,
        folders: std::collections::HashSet<String>,
    ) {
        let was = self.selected_file().cloned();
        self.fold = fold;
        self.untracked_folders = folders;
        self.show_rows();
        if self.selected_file() != was.as_ref() {
            self.refresh_diff(repo_path);
        }
    }

    /// Enter on the row of a folder: the list shows what is in it.
    /// `false`: the row under the cursor is no folder.
    pub(crate) fn enter_folder(&mut self, repo_path: &std::path::Path) -> bool {
        let Some(folder) = (self.selected_file())
            .filter(|file| file.stage_state == git::StageState::UntrackedDir)
            .map(|file| file.path.clone())
        else {
            return false;
        };
        self.inside.push(folder);
        // No row of the folder is the one that was selected: the first.
        self.list_state.select(None);
        self.show_rows();
        self.refresh_diff(repo_path);
        true
    }

    /// Esc / Backspace inside a folder: back to where it was entered
    /// from, with the cursor on its row (on its first file when the
    /// folder is no row any more: something of it was staged). `false`:
    /// the list is at the top level.
    pub(crate) fn leave_folder(&mut self, repo_path: &std::path::Path) -> bool {
        let Some(left) = self.inside.pop() else {
            return false;
        };
        self.list_state.select(None);
        self.show_rows();
        let row = (self.files.iter()).position(|file| file.path.starts_with(&left)).unwrap_or(0);
        self.list_state.select((!self.files.is_empty()).then_some(row));
        self.refresh_diff(repo_path);
        true
    }

    /// The folder the list stands in, with its `/`; `None` at the top.
    pub fn folder(&self) -> Option<&str> {
        self.inside.last().map(String::as_str)
    }

    /// A background reading (`repo_watch.rs`) found the working tree
    /// changed outside the app: take the new list and load the diff again.
    /// Nothing moves when nothing changed; the diff keeps its scroll while
    /// the same file stays selected.
    pub(crate) fn apply_outside_change(
        &mut self,
        repo_path: &std::path::Path,
        files: Vec<git::FileStatus>,
        folders: std::collections::HashSet<String>,
        content_changed: bool,
    ) {
        let files_changed = files != self.all_files || folders != self.untracked_folders;
        if !files_changed && !content_changed {
            return;
        }
        let was = self.selected_file().cloned();
        let scroll = self.diff_scroll;
        let hunk = self.hunk;
        // The pick, counted from the header of its hunk.
        let pick = (self.pick.zip(self.hunks.get(hunk))).map(|((from, to), (start, _))| (from - start, to - start));
        // Without the header: its numbers move with every line above.
        let body_of = |staging: &Self, (start, end): (usize, usize)| staging.diff_lines[start + 1..end].to_vec();
        let marked = self.hunks.get(hunk).map(|range| body_of(self, *range));
        if files_changed {
            self.untracked_folders = folders;
            self.set_files(files);
        }
        self.refresh_diff(repo_path);
        // Not its letter: a part of a new file taken back makes it a changed one.
        let entry = |file: &git::FileStatus| (file.path.clone(), file.stage_state.clone());
        if self.selected_file().map(entry) == was.as_ref().map(entry) {
            // Drawing stops the scroll at the end of a diff that got shorter.
            self.diff_scroll = scroll;
            // The mark stays on its hunk, also when there are others
            // before it now.
            let same = (0..self.hunks.len())
                .filter(|index| Some(body_of(self, self.hunks[*index])) == marked)
                .min_by_key(|index| index.abs_diff(hunk));
            self.hunk = same.unwrap_or(hunk).min(self.hunks.len().saturating_sub(1));
            // Other lines in the hunk: the picked ones are not known any more.
            self.pick = (same.zip(pick)).map(|(hunk, (from, to))| (self.hunks[hunk].0 + from, self.hunks[hunk].0 + to));
        }
    }

    /// The file was changed outside, the list may be right: its diff is
    /// read again, the place in it and the mark stay.
    fn read_diff_again(&mut self, repo_path: &std::path::Path) {
        let (files, folders) = (self.all_files.clone(), self.untracked_folders.clone());
        self.apply_outside_change(repo_path, files, folders, true);
    }

    /// The file under the cursor; `None` when the list is empty.
    pub fn selected_file(&self) -> Option<&git::FileStatus> {
        self.list_state.selected().and_then(|i| self.files.get(i))
    }

    /// The uncommitted changes of the whole working tree: all but the
    /// nested repositories.
    pub fn changes(&self) -> impl Iterator<Item = &git::FileStatus> {
        (self.all_files.iter()).filter(|file| file.stage_state != git::StageState::NestedRepo)
    }

    /// After `a`: the nested repositories it left out, for the status
    /// line; `None` when there is none and all of the tree was staged.
    /// `below`: the folder `a` was for, which the line then names.
    fn left_out_by_stage_all(&self, below: Option<&str>) -> Option<String> {
        let nested: Vec<&str> = (self.all_files.iter())
            .filter(|file| file.stage_state == git::StageState::NestedRepo)
            .filter(|file| file.path.starts_with(below.unwrap_or("")))
            .map(|file| file.path.as_str())
            .collect();
        let staged = match below {
            Some(folder) => format!("Staged all in {folder}"),
            None => "Staged all files".into(),
        };
        match nested[..] {
            [] => below.map(|_| format!("{staged}.")),
            [one] => Some(format!("{staged}. Left out, a git repository of its own: {one}")),
            _ => Some(format!(
                "{staged}. Left out, git repositories of their own: {}",
                nested.join(", ")
            )),
        }
    }

    /// Something is staged, anywhere in the working tree, by the last
    /// reading. It may be a reading old: `execute_commit` asks the index
    /// itself.
    pub fn has_staged(&self) -> bool {
        self.all_files
            .iter()
            .any(|f| f.stage_state == git::StageState::Staged)
    }

    /// Move the file selection by `delta` rows, stopping at the first and
    /// last file, and refresh the diff pane.
    pub fn select_by(&mut self, repo_path: &std::path::Path, delta: isize) {
        let Some(last) = self.files.len().checked_sub(1) else {
            return;
        };
        let from = self.list_state.selected();
        let to = from.unwrap_or(0).saturating_add_signed(delta).min(last);
        if from != Some(to) {
            self.list_state.select(Some(to));
            self.refresh_diff(repo_path);
        }
    }

    /// Select `file` (same path and state); the last row when there is
    /// none, which is where a file toggled on the last row leaves a gap.
    fn select_file(&mut self, repo_path: &std::path::Path, file: Option<&git::FileStatus>) {
        let Some(last) = self.files.len().checked_sub(1) else {
            return;
        };
        let row = file
            .and_then(|file| {
                self.files
                    .iter()
                    .position(|f| f.path == file.path && f.stage_state == file.stage_state)
            })
            .unwrap_or(last);
        if self.list_state.selected() != Some(row) {
            self.list_state.select(Some(row));
            self.refresh_diff(repo_path);
        }
    }

}

/// Where the hunks of a diff are: from the header of each to the line
/// after its last.
fn hunks_of(lines: &[String]) -> Vec<(usize, usize)> {
    // Every line of a hunk has its sign; the empty one stands before
    // "\ No newline at end of file".
    let inside = |line: &String| matches!(line.as_bytes().first(), None | Some(b' ' | b'+' | b'-' | b'\\'));
    (lines.iter().enumerate())
        .filter(|(_, line)| line.starts_with("@@ -"))
        .map(|(start, _)| {
            let body = lines[start + 1..].iter().take_while(|line| inside(line)).count();
            (start, start + 1 + body)
        })
        .collect()
}

/// The text of a new file as the one hunk of its "diff" (`get_file_diff`:
/// a line naming it, its size, then every line with a `+`). None for an
/// empty or a binary one.
fn lines_of_new(lines: &[String]) -> Vec<(usize, usize)> {
    if !lines.first().is_some_and(|line| line.starts_with("+++ new file: ")) {
        return Vec::new();
    }
    let header = usize::from(lines.get(1).is_some_and(|line| line.starts_with(git::binary::SIZE_LINE)));
    match lines.len() > header + 1 {
        true => vec![(header, lines.len())],
        false => Vec::new(),
    }
}

/// `hunk 2`, or `3 lines` for the changed lines `picked` of `lines`.
fn part_words(number: usize, lines: &[String], picked: Option<&std::ops::Range<usize>>) -> String {
    match picked {
        Some(picked) => {
            lines_words(lines[picked.clone()].iter().filter(|line| line.starts_with(['+', '-'])).count())
        }
        None => format!("hunk {number}"),
    }
}

/// `1 line`, `3 lines`.
pub(crate) fn lines_words(count: usize) -> String {
    format!("{count} line{}", if count == 1 { "" } else { "s" })
}

/// The order `git::load_status` gives, so the reading that follows a
/// change made here moves nothing.
fn sort_as_listed(files: &mut [git::FileStatus]) {
    files.sort_by(|a, b| (git::status_rank(a), &a.path).cmp(&(git::status_rank(b), &b.path)));
}

/// The list after `file` was staged or unstaged, without asking git: the
/// file leaves its group for the other one. Where the same path is in
/// both groups the two entries become one.
fn files_after_toggle(files: &[git::FileStatus], file: &git::FileStatus) -> Vec<git::FileStatus> {
    use git::StageState::{NestedRepo, Staged, Unstaged, Untracked, UntrackedDir};
    let same_path = |other: &&git::FileStatus| other.path == file.path;
    // Everything but the toggled entry; the arms below add what it
    // becomes in the other group.
    let mut out: Vec<git::FileStatus> = files.iter().filter(|f| *f != file).cloned().collect();
    let entry = |stage_state, status_char| git::FileStatus {
        path: file.path.clone(),
        stage_state,
        status_char,
    };
    match (&file.stage_state, file.status_char) {
        // A new file that is unstaged again is untracked, whatever was
        // changed in it since.
        (Staged, 'A') => {
            // Deleted since it was staged: nothing is left to list.
            let deleted = files.iter().filter(same_path).any(|f| f.status_char == 'D');
            out.retain(|other| other.path != file.path);
            if !deleted {
                out.push(entry(Untracked, '?'));
            }
        }
        // Unstaged: back among the unstaged, unless the path is listed
        // there already (changed again since it was staged).
        (Staged, status) => {
            if !out.iter().any(|f| f.path == file.path) {
                out.push(entry(Unstaged, status));
            }
        }
        // A conflict marked resolved: the file is staged as changed.
        (Unstaged, 'U') => out.push(entry(Staged, 'M')),
        (Untracked, _) => out.push(entry(Staged, 'A')),
        // The row of a folder: every untracked file below it is staged.
        (UntrackedDir, _) => {
            for other in out.iter_mut().filter(|f| f.stage_state == Untracked && f.path.starts_with(&file.path)) {
                other.stage_state = Staged;
                other.status_char = 'A';
            }
        }
        // Never toggled (`toggle_file` refuses): the row stays.
        (NestedRepo, _) => out.push(file.clone()),
        (Unstaged, status) => match files.iter().filter(same_path).find(|f| f.stage_state == Staged) {
            // Staged as new, deleted since: nothing is left of it.
            Some(staged) if staged.status_char == 'A' && status == 'D' => {
                out.retain(|other| other.path != file.path)
            }
            // Already staged: that entry now holds this change too.
            Some(_) => {
                if status == 'D'
                    && let Some(staged) = out.iter_mut().find(|f| f.path == file.path)
                {
                    staged.status_char = 'D';
                }
            }
            None => out.push(entry(Staged, status)),
        },
    }
    sort_as_listed(&mut out);
    out
}

/// Why no hunk of the diff of `file` can be taken alone, and what does
/// act on the `whole` file.
fn no_hunks_reason(file: &git::FileStatus, diff: &[String], whole: &str) -> String {
    use git::StageState::{NestedRepo, Untracked, UntrackedDir};
    let path = &file.path;
    let why = match file.stage_state {
        Untracked | UntrackedDir => "is new, and empty, binary or a folder",
        NestedRepo => "is a git repository, not a file",
        _ if file.status_char == 'U' => "is in conflict",
        _ if diff.iter().any(|line| line.starts_with("new mode ")) => "has only its file mode changed",
        _ => "has no hunks (a binary file?)",
    };
    format!("{path} {why}: {whole} as a whole.")
}

/// Why git refused a stash, in plain words, for the refusals that are
/// known; empty for any other, which git's own message has to explain.
fn stash_refusal_reason(said: &str) -> &'static [&'static str] {
    // A git before 2.35: "error: unknown option `staged'", then the usage.
    if said.contains("unknown option") && said.contains("staged") {
        &["This git cannot stash only staged changes (needs 2.35)."]
    } else if said.contains("patch does not apply") || said.contains("Cannot remove worktree changes") {
        &[
            "A file has staged and unstaged changes in the same lines:",
            "git cannot take them apart.",
        ]
    } else {
        &[]
    }
}

/// The name of a stash made with `W` when none is typed.
fn default_stash_name(repo_path: &std::path::Path) -> String {
    let branch = git::current_branch(repo_path).unwrap_or_else(|| "detached HEAD".into());
    format!("ghh: stash of {branch}")
}

// ── App impl: staging mode ────────────────────────────────────────────────────

impl App {
    /// Open the staging view (`4`, `s`). Opens at once with the last known
    /// list of files; a fresh reading follows in the background.
    pub(crate) fn enter_staging(&mut self) {
        // The last reading of the repository watch is shown at once; a
        // new one corrects it in the background (`Refreshing…`).
        let mut files = self.working_tree.files.clone();
        files.extend(self.working_tree.nested_repos.iter().cloned());
        let mut staging = StagingState::from_files(&self.repo_path, files);
        staging.fold_untracked(
            &self.repo_path,
            self.folds_untracked(),
            self.working_tree.untracked_folders.clone(),
        );
        // A message typed and not committed, also in the session before.
        staging.commit_msg = std::mem::take(&mut self.commit_draft_memo);
        self.staging = Some(staging);
        self.nav.push(Mode::Staging);
        self.status_message = None;
        self.adopt_interrupted_deletes();
        self.refresh_staging();
    }

    /// A delete (`d` / `D`) that ghh did not see the end of: it was
    /// killed after the files were kept and before the undo entry was
    /// written. The delete is finished and gets its undo entry, as if
    /// ghh had lived. Looked for when staging opens.
    fn adopt_interrupted_deletes(&mut self) {
        use crate::app::features::undo::{UndoAction, new_files_words};
        // A delete of this ghh that still runs is not an interrupted one.
        if self.staging_job.is_some() {
            return;
        }
        let repo = self.repo_path.clone();
        for snapshot in git::interrupted_deletes(&repo) {
            let files = match git::finish_interrupted_delete(&repo, &snapshot) {
                Ok(files) => files,
                Err(e) => {
                    self.say_in_staging(format!("A delete that was interrupted could not be finished: {e}"));
                    continue;
                }
            };
            // The rows it had, as far as the files tell: a file at the
            // top, else the folder at the top.
            let mut paths: Vec<String> = (files.iter())
                .map(|file| file.split_inclusive('/').next().unwrap_or(file).to_string())
                .collect();
            paths.dedup();
            let what = new_files_words(&paths);
            // The undo entry first: it keeps the commit the ref lets go.
            self.undo.record(&repo, UndoAction::DeletedUntracked { snapshot: snapshot.clone(), paths });
            git::forget_interrupted_delete(&repo, &snapshot);
            self.say_in_staging(format!("A delete that was interrupted is finished: {what}. U: undo"));
        }
    }

    /// Tests: let the background reading of the staging screen land.
    #[cfg(test)]
    pub(crate) fn finish_staging_reading(&mut self) {
        for _ in 0..1000 {
            if !self.staging.as_ref().is_some_and(|staging| staging.refreshing) {
                return;
            }
            self.maybe_poll_repo();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the staging reading never landed");
    }

    /// Staging is left with a message typed and not committed: it is
    /// there again the next time staging opens, also after a restart.
    pub(crate) fn keep_commit_draft(&mut self) {
        if let Some(staging) = self.staging.as_ref() {
            self.commit_draft_memo = staging.commit_msg.clone();
        }
    }

    /// Read the working tree again in the background; the staging screen
    /// says so until the reading is in.
    pub(crate) fn refresh_staging(&mut self) {
        // No working tree, nothing to read: say so, not `Refreshing…`
        // for a reading that can never come in.
        if crate::git::is_bare(&self.repo_path) {
            self.status_message =
                Some("Nothing to stage: this repository has no working tree (it is bare).".into());
            return;
        }
        if let Some(staging) = self.staging.as_mut() {
            staging.refreshing = true;
        }
        self.refresh_working_tree();
    }

    /// Keys of the staging screen. `true`: quit ghh.
    pub(crate) fn handle_staging(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Esc && self.stop_line_origin() {
            return false;
        }
        let repo_path = self.repo_path.clone();
        // One page = the rows a pane shows; 10 when the size is unknown.
        let (files_page, diff_page) =
            self.staging_regions().map_or((10, 10), |(files, diff, _)| {
                (
                    crate::app::layout::pane_page_step(files) as isize,
                    crate::app::layout::pane_page_step(diff),
                )
            });
        // A refusal is about the row and the key before: any other key
        // (another row above all) takes it away.
        if let Some(staging) = self.staging.as_mut() {
            staging.refusal = None;
        }
        if self.handle_view_key(key) {
            return false;
        }
        // These keys change or re-read the status themselves: a background
        // reading started before them must not land after them and put the
        // old list back under the cursor.
        if matches!(key.code, KeyCode::Char(' ' | 'a' | 'A' | 'r' | 'W')) {
            self.repo_watch.discard_pending();
        }
        // m: into the last commit. c: a new commit. Enter: the one the
        // settings name (`commit_mode`).
        // Not with Ctrl: Ctrl+C quits, below.
        let plain = !key.modifiers.contains(KeyModifiers::CONTROL);
        // A file is being staged beside the UI. Esc stops it; what
        // changes the index, or needs it settled (a commit, a stash),
        // waits for it. Moving and reading stay free.
        if key.code == KeyCode::Esc && self.stop_staging_job() {
            return false;
        }
        // Enter on the row of a folder goes into it; everywhere else it
        // is the commit.
        let on_folder = self.staging.as_ref().is_some_and(|staging| {
            staging.focus == StagingFocus::FileList
                && staging.selected_file().is_some_and(|file| file.stage_state == git::StageState::UntrackedDir)
        });
        // On the row of a file in conflict it opens its conflicts.
        if key.code == KeyCode::Enter
            && !self.diff_pane_focused()
            && let Some(path) = self.selected_conflict_file()
        {
            self.open_conflict(&path);
            return false;
        }
        let writes = match key.code {
            KeyCode::Char(' ' | 'a' | 'A' | 'c' | 'm' | 'W' | 'x' | 'X' | 'd' | 'D') => plain,
            KeyCode::Enter => !on_folder,
            _ => false,
        };
        if writes && self.index_busy() {
            return false;
        }
        let fixup_mode = self.settings.resolved.commit_mode.as_deref() == Some("fixup");
        match key.code {
            // In the diff: the hunks of the file. Before `x` of the files.
            KeyCode::Char('J' | 'K' | ' ' | 'x') if plain && self.diff_pane_focused() => {
                self.hunk_key(key);
                return false;
            }
            KeyCode::Enter if on_folder => {
                if let Some(staging) = self.staging.as_mut() {
                    staging.status_msg = None;
                    staging.enter_folder(&repo_path);
                }
                return false;
            }
            KeyCode::Char('\\') if plain => {
                self.toggle_untracked_folders();
                return false;
            }
            KeyCode::Char('m') if plain => {
                self.request_fixup();
                return false;
            }
            // Without a commit there is none to put the changes into:
            // Enter goes on to the message of the first one.
            KeyCode::Enter if fixup_mode && git::head_commit_hash(&repo_path).is_some() => {
                self.request_fixup();
                return false;
            }
            KeyCode::Char('c') if plain => {
                match self.staging.as_mut() {
                    Some(staging) if !staging.has_staged() => {
                        staging.status_msg = Some(NOTHING_STAGED.into())
                    }
                    Some(_) => self.enter_commit_message_editor(),
                    None => {}
                }
                return false;
            }
            KeyCode::Char('W') if plain => {
                self.request_stash(false);
                return false;
            }
            KeyCode::Char(key @ ('x' | 'X')) if plain => {
                self.request_discard(key == 'X');
                return false;
            }
            KeyCode::Char(key @ ('d' | 'D')) if plain => {
                self.request_delete_untracked(key == 'D');
                return false;
            }
            KeyCode::Down | KeyCode::Up if key.modifiers.contains(KeyModifiers::SHIFT) && self.diff_pane_focused() => {
                self.hunk_key(key);
                return false;
            }
            // While lines are picked these are about the pick.
            KeyCode::Down | KeyCode::Up | KeyCode::Char('j' | 'k') | KeyCode::Esc | KeyCode::Backspace
                if plain
                    && self.diff_pane_focused()
                    && self.staging.as_ref().is_some_and(|staging| staging.pick.is_some()) =>
            {
                self.hunk_key(key);
                return false;
            }
            // A nested repository, or a submodule that is not committed
            // yet: these rows are not toggled like files (`submodule.rs`).
            KeyCode::Char(' ') if self.space_on_submodule_row() => return false,
            KeyCode::Char(' ') if self.space_on_conflict_row() => return false,
            KeyCode::Char('A') if plain && self.unstage_all_asks_about_submodules() => return false,
            KeyCode::Char('a') if plain && self.stage_all_asks() => return false,
            _ => {}
        }
        let Some(staging) = self.staging.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        // Set by the keys that change or re-read the status.
        let mut refresh = false;

        match staging.focus {
            StagingFocus::FileList => match key.code {
                KeyCode::Char('q') => return true,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
                KeyCode::Enter => {
                    if staging.has_staged() {
                        self.enter_commit_message_editor();
                    } else {
                        staging.status_msg = Some(NOTHING_STAGED.into());
                    }
                }
                // Out of the folder the list stands in; from the top
                // level out of the view.
                KeyCode::Esc | KeyCode::Backspace => {
                    if staging.leave_folder(&repo_path) {
                        staging.status_msg = None;
                    } else {
                        self.keep_commit_draft();
                        self.staging = None;
                        self.nav.pop();
                        self.refresh_working_tree();
                        self.resume_compare();
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => staging.select_by(&repo_path, 1),
                KeyCode::Up | KeyCode::Char('k') => staging.select_by(&repo_path, -1),
                // p / P page like PgDn / PgUp, as in the commit list.
                KeyCode::PageDown | KeyCode::Char('p') => staging.select_by(&repo_path, files_page),
                KeyCode::PageUp | KeyCode::Char('P') => staging.select_by(&repo_path, -files_page),
                KeyCode::Home | KeyCode::Char('g') => staging.select_by(&repo_path, isize::MIN),
                KeyCode::End | KeyCode::Char('G') => staging.select_by(&repo_path, isize::MAX),
                KeyCode::Char(' ') => {
                    if let Some(file) = staging.selected_file().cloned() {
                        // The file moves to another group; the selection
                        // goes to the one that was under it, so Space
                        // again takes the next file.
                        let row = staging.list_state.selected().unwrap_or(0);
                        let below = staging.files.get(row + 1).cloned();
                        self.start_staging_job(StagingWork::Toggle { file, below });
                    }
                }
                // Inside a folder both are for that folder alone. With
                // untracked files `a` has asked above (`stage_all_asks`).
                KeyCode::Char('a') => {
                    let below = staging.folder().map(String::from);
                    self.start_staging_job(StagingWork::StageAll(below))
                }
                // u goes to the Undo view from every view; unstage all is
                // the capital of stage all.
                KeyCode::Char('A') => {
                    let below = staging.folder().map(String::from);
                    self.start_staging_job(StagingWork::UnstageAll(below))
                }
                KeyCode::Char('r') => {
                    staging.status_msg = None;
                    refresh = true;
                }
                KeyCode::Tab | KeyCode::BackTab => staging.focus = StagingFocus::Diff,
                _ => {}
            },
            StagingFocus::Diff => match key.code {
                KeyCode::Char('q') => return true,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
                KeyCode::Enter => {
                    if staging.has_staged() {
                        self.enter_commit_message_editor();
                    } else {
                        staging.status_msg = Some(NOTHING_STAGED.into());
                    }
                }
                KeyCode::Esc | KeyCode::Backspace | KeyCode::Tab | KeyCode::BackTab => {
                    staging.focus = StagingFocus::FileList
                }
                // Drawing stops the scroll at the end of the diff.
                KeyCode::Down | KeyCode::Char('j') => {
                    staging.diff_scroll = staging.diff_scroll.saturating_add(1);
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    staging.diff_scroll = staging.diff_scroll.saturating_sub(1);
                }
                KeyCode::PageDown | KeyCode::Char('p') => {
                    staging.diff_scroll = staging.diff_scroll.saturating_add(diff_page);
                }
                KeyCode::PageUp | KeyCode::Char('P') => {
                    staging.diff_scroll = staging.diff_scroll.saturating_sub(diff_page);
                }
                KeyCode::Home | KeyCode::Char('g') => staging.diff_scroll = 0,
                KeyCode::End | KeyCode::Char('G') => staging.diff_scroll = usize::MAX,
                _ => {}
            },
        }
        if refresh {
            self.refresh_staging();
        }
        false
    }

    /// A click into the diff pane, on the screen row `row`: the keys go
    /// there and the hunk under it is marked ([`StagingState::mark_at`]).
    pub(crate) fn click_in_staging_diff(&mut self, row: u16, keep: bool) {
        let Some(pane) = self.diff_pane_rect() else {
            return;
        };
        let look = &self.diff_look;
        let Some(staging) = self.staging.as_mut() else {
            return;
        };
        staging.focus = StagingFocus::Diff;
        // Folded to the matches of a search its lines are others.
        if look.find.folded(&staging.diff_lines).is_some() {
            return;
        }
        crate::ui::screens::staging::settle_diff(staging, pane, look);
        // The borders are no line.
        let line = (row.checked_sub(pane.y + 1).filter(|_| row + 1 < pane.bottom()))
            .and_then(|row| crate::ui::screens::diff::line_at(&staging.diff_lines, staging.diff_scroll, pane, look, row));
        if let Some(line) = line {
            staging.mark_at(line, keep);
        }
    }

    /// What the menu of the diff pane offers for the marked hunk or the
    /// picked lines: their keys.
    pub(crate) fn hunk_menu_entries(&self) -> Vec<crate::app::models::ContextMenuAction> {
        use crate::app::models::ContextMenuAction as Entry;
        use git::StageState::{Staged, Untracked};
        if !matches!(self.mode(), Mode::Staging) || !self.diff_pane_focused() {
            return Vec::new();
        }
        let Some(staging) = self.staging.as_ref().filter(|staging| !staging.hunks.is_empty()) else {
            return Vec::new();
        };
        let Some(file) = staging.selected_file().filter(|_| self.diff_look.find.folded(&staging.diff_lines).is_none())
        else {
            return Vec::new();
        };
        let lines = staging.pick.is_some();
        let space = match (&file.stage_state, lines) {
            (Staged, false) => "Unstage this hunk  Space",
            (Staged, true) => "Unstage the picked lines  Space",
            (Untracked, false) => "Stage this new file  Space",
            (_, false) => "Stage this hunk  Space",
            (_, true) => "Stage the picked lines  Space",
        };
        let mut entries = vec![Entry::key(space, KeyCode::Char(' '), "hunk")];
        if !matches!(file.stage_state, Staged | Untracked) {
            let discard = if lines { "Discard the picked lines\u{2026}  x" } else { "Discard this hunk\u{2026}  x" };
            entries.push(Entry::key(discard, KeyCode::Char('x'), "hunk"));
        }
        entries
    }

    /// Keys of the diff about its hunks: `J` / `K` mark the next one / the
    /// one before, `Shift+↓` / `Shift+↑` pick changed lines of it
    /// ([`StagingState::move_pick`]), `Space` stages or unstages the
    /// picked lines, else the marked hunk, `x` asks to discard them. Only while lines are picked:
    /// `↓` / `↑` / `j` / `k` move the pick, `Esc` drops it. A diff without
    /// hunks says why.
    fn hunk_key(&mut self, key: KeyEvent) {
        let pane = self.diff_pane_rect();
        let look = &self.diff_look;
        let Some(staging) = self.staging.as_mut() else {
            return;
        };
        // Keys may have scrolled since the last frame.
        if let Some(pane) = pane {
            crate::ui::screens::staging::settle_diff(staging, pane, look);
        }
        if look.find.folded(&staging.diff_lines).is_some() {
            staging.refusal = Some("Only the lines with a match are shown: z shows the whole hunks.".into());
            return;
        }
        let Some(&(start, end)) = staging.hunks.get(staging.hunk) else {
            let whole = if key.code == KeyCode::Char('x') { "the keys of the files (Esc) take it" } else { "Space in the files takes it" };
            staging.refusal = staging.selected_file().map(|file| no_hunks_reason(file, &staging.diff_lines, whole));
            return;
        };
        let drawn = look.lines_drawn;
        match key.code {
            KeyCode::Char('J') => staging.mark_hunk(staging.hunk + 1, drawn),
            KeyCode::Char('K') => staging.mark_hunk(staging.hunk.saturating_sub(1), drawn),
            KeyCode::Down | KeyCode::Char('j') => {
                staging.move_pick(true, key.modifiers.contains(KeyModifiers::SHIFT), drawn)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                staging.move_pick(false, key.modifiers.contains(KeyModifiers::SHIFT), drawn)
            }
            KeyCode::Esc | KeyCode::Backspace => staging.pick = None,
            KeyCode::Char('x') => self.request_discard_part((start, end)),
            _ => {
                let Some(file) = staging.selected_file().cloned() else {
                    return;
                };
                let row = staging.list_state.selected().unwrap_or(0);
                let work = StagingWork::Hunk {
                    file,
                    lines: staging.diff_lines[start..end].to_vec(),
                    number: staging.hunk + 1,
                    picked: staging.picked().map(|(from, to)| from - start..to - start),
                    below: staging.files.get(row + 1).cloned(),
                };
                self.start_staging_job(work);
            }
        }
    }

    /// `a` with untracked files among what it would stage: the question
    /// is open. `false`: nothing to ask, `a` stages at once.
    fn stage_all_asks(&mut self) -> bool {
        let Some(staging) = self.staging.as_ref().filter(|staging| staging.focus == StagingFocus::FileList) else {
            return false;
        };
        let Some(question) = stage_all_question(&staging.all_files, staging.folder()) else {
            return false;
        };
        self.open_choice(question);
        true
    }

    /// Start `work` on the index beside the UI. The list follows when it
    /// is done ([`Self::maybe_finish_staging_job`]); the status row says
    /// meanwhile what runs.
    pub(crate) fn start_staging_job(&mut self, work: StagingWork) {
        use git::StageState::{NestedRepo, Staged};
        let repo = self.repo_path.clone();
        let job = match &work {
            // Space on such a row never comes here (`space_on_submodule_row`).
            StagingWork::Toggle { file, .. } if file.stage_state == NestedRepo => {
                return self.say_in_staging(format!("{} is a git repository, not a file: not staged.", file.path));
            }
            StagingWork::Toggle { file, .. } if file.stage_state == Staged => {
                Ok(git::IndexJob::unstage_file(&repo, file))
            }
            StagingWork::Toggle { file, .. } => git::IndexJob::stage_file(&repo, file),
            StagingWork::Hunk { file, picked: None, .. } if file.stage_state == git::StageState::Untracked => {
                git::IndexJob::stage_file(&repo, file)
            }
            StagingWork::Hunk { file, lines, picked, .. } => {
                Ok(git::IndexJob::toggle_hunk(&repo, file, lines.clone(), picked.clone()))
            }
            StagingWork::StageAll(below) => Ok(git::IndexJob::stage_all(&repo, below.as_deref())),
            StagingWork::StageTracked(below) => Ok(git::IndexJob::stage_tracked(&repo, below.as_deref())),
            StagingWork::UnstageAll(below) => Ok(git::IndexJob::unstage_all(&repo, below.as_deref())),
            StagingWork::DeleteUntracked { paths, keep, snapshot } => {
                Ok(git::IndexJob::delete_untracked(&repo, paths.clone(), *keep, snapshot.clone()))
            }
            StagingWork::RestoreUntracked { snapshot, .. } => {
                Ok(git::IndexJob::restore_untracked(&repo, snapshot.clone()))
            }
        };
        let job = match job {
            Ok(job) => job,
            Err(e) => return self.say_in_staging(format!("Error: {e}")),
        };
        // A reading started before the job must not land after it and
        // put the old list back.
        self.repo_watch.discard_pending();
        if let Some(staging) = self.staging.as_mut() {
            staging.status_msg = None;
        }
        self.staging_job = Some(StagingJob {
            work,
            started: std::time::Instant::now(),
            counted: 0,
            job,
            quit_asked: false,
        });
        // Tests press a key and look at the list: the job is waited for,
        // through the same function the main loop calls. A test of the
        // time while it runs holds one open (`hold_staging_job`).
        #[cfg(test)]
        self.finish_staging_job();
    }

    /// Tests: wait until the staging job has landed.
    #[cfg(test)]
    pub(crate) fn finish_staging_job(&mut self) {
        for _ in 0..4000 {
            self.maybe_finish_staging_job();
            if self.staging_job.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the staging job never landed");
    }

    /// Tests: a job for `work` that does not end by itself, started
    /// `ago`.
    #[cfg(test)]
    pub(crate) fn hold_staging_job(&mut self, work: StagingWork, ago: std::time::Duration) {
        self.staging_job = Some(StagingJob {
            work,
            started: std::time::Instant::now() - ago,
            counted: 0,
            job: git::IndexJob::waiting(&self.repo_path),
            quit_asked: false,
        });
    }

    /// Main loop: take in how far the staging job is and, when it has
    /// ended, its result.
    pub(crate) fn maybe_finish_staging_job(&mut self) {
        let Some(mut job) = self.staging_job.take() else {
            return;
        };
        let (counted, ended) = job.job.take();
        job.counted = counted.unwrap_or(job.counted);
        match ended {
            None => self.staging_job = Some(job),
            Some(result) => self.staging_job_ended(&job.work, result),
        }
    }

    /// The job is over: the list shows what is known of the result, the
    /// status row says an error, and the working tree is read again.
    /// With the staging view closed meanwhile the result is said where
    /// the user is.
    fn staging_job_ended(&mut self, work: &StagingWork, result: git::Result<()>) {
        let repo = self.repo_path.clone();
        // "…: wait for it." is over, and would stand in front of the result.
        if let Some(staging) = self.staging.as_mut() {
            staging.refusal = None;
        }
        if let StagingWork::DeleteUntracked { paths, keep, snapshot } = work {
            let said = self.delete_untracked_ended(paths, *keep, snapshot.get().cloned(), result);
            self.say_in_staging(said);
            self.repo_watch.discard_pending();
            return self.refresh_staging();
        }
        if let StagingWork::RestoreUntracked { id, .. } = work {
            match result {
                // The entry goes only now: a restore that failed can be tried again.
                Ok(()) => {
                    self.undo.remove(&repo, id);
                    let more = match self.undo.len() {
                        0 => "",
                        _ => "  U: undo the newest change left",
                    };
                    self.after_ref_change(format!("Undone: {}, not staged (s).{more}", work.done()));
                }
                // git may have written some of the files before it failed.
                Err(e) => self.status_message = Some(format!("Undo failed: {e}")),
            }
            self.repo_watch.discard_pending();
            return self.refresh_staging();
        }
        let done = result.is_ok();
        // The diff on screen was an old one: the reading below shows the new.
        let outdated = matches!(result, Err(git::Error::HunkGone(_)));
        let error = result.err().map(|e| format!("Error: {e}"));
        let lines_drawn = self.diff_look.lines_drawn;
        match self.staging.as_mut() {
            Some(staging) => {
                staging.status_msg = match work {
                    _ if !done => error,
                    StagingWork::StageAll(below) => staging.left_out_by_stage_all(below.as_deref()),
                    StagingWork::StageTracked(below) => {
                        Some(format!("{}. {}", work.done(), untracked_left(&staging.all_files, below.as_deref())))
                    }
                    StagingWork::UnstageAll(Some(folder)) => Some(format!("Unstaged all in {folder}.")),
                    StagingWork::Hunk { .. } => Some(format!("{}.", work.done())),
                    _ => None,
                };
                if let (StagingWork::Toggle { file, below }, true) = (work, done) {
                    // The cursor follows only when it was left on the file.
                    let on_it = staging.selected_file() == Some(file);
                    staging.toggle_landed(&repo, file);
                    if on_it {
                        staging.select_file(&repo, below.as_ref());
                    }
                }
                if let (StagingWork::Hunk { file, below, .. }, true) = (work, done) {
                    staging.hunk_landed(&repo, file, false, below.as_ref(), lines_drawn);
                }
                if outdated {
                    staging.read_diff_again(&repo);
                }
            }
            None => self.status_message = Some(error.unwrap_or_else(|| format!("{}.", work.done()))),
        }
        self.repo_watch.discard_pending();
        self.refresh_staging();
    }

    /// What the status row says while a job runs: what it does, how many
    /// files git has named (stage all), for how long, and that `Esc`
    /// stops it (in staging; elsewhere `Esc` has other work, and the
    /// line says where to go). Nothing for the first moment: a stage
    /// that is done at once does not flicker a line.
    pub(crate) fn staging_job_note(&self) -> Option<String> {
        let job = self.staging_job.as_ref()?;
        let ran = job.started.elapsed();
        if ran < STAGING_NOTE_AFTER {
            return None;
        }
        let files = match job.counted {
            0 => String::new(),
            counted => format!(" {counted} files,"),
        };
        let stop = match (job.job.can_stop(), self.mode()) {
            (false, _) => "",
            (true, Mode::Staging) => "  Esc: stop",
            (true, _) => "  (4: staging, Esc there stops it)",
        };
        Some(format!("{}\u{2026}{files} {} s{stop}", job.work.doing(), ran.as_secs()))
    }

    /// The file a running job stages or unstages, for the mark on its row.
    pub(crate) fn file_in_staging_job(&self) -> Option<&git::FileStatus> {
        match &self.staging_job.as_ref()?.work {
            StagingWork::Toggle { file, .. } => Some(file),
            _ => None,
        }
    }

    /// A staging job runs, so nothing else may write the index now:
    /// `true`, and the reason is said (in staging in the warning colour,
    /// gone with the next key).
    pub(crate) fn index_busy(&mut self) -> bool {
        let Some(job) = self.staging_job.as_ref() else {
            return false;
        };
        let how = match (job.job.can_stop(), self.mode()) {
            (true, Mode::Staging) => "wait, or Esc to stop.",
            _ => "wait for it.",
        };
        let said = format!("{}: {how}", job.work.doing());
        self.warn_in_staging(said);
        true
    }

    /// A line about the row or the key before, not an error: in staging
    /// in the warning colour until the next key, elsewhere the status.
    fn warn_in_staging(&mut self, said: String) {
        match self.staging.as_mut().filter(|_| matches!(self.nav.mode(), Mode::Staging)) {
            Some(staging) => staging.refusal = Some(said),
            None => self.status_message = Some(said),
        }
    }

    /// `Esc` in staging: stop the job when it can be stopped (a `git
    /// add`). `true`: there was one, and the key is used up.
    pub(crate) fn stop_staging_job(&mut self) -> bool {
        if !self.staging_job.as_ref().is_some_and(|job| job.job.can_stop()) {
            return false;
        }
        let Some(job) = self.staging_job.take() else {
            return false;
        };
        let said = match (job.job.stop(), &job.work) {
            // git was done before the stop reached it.
            (Ok(true), _) => return {
                self.staging_job_ended(&job.work, Ok(()));
                true
            },
            // git writes the index last: stopped before, nothing of
            // the job is in it.
            (Ok(false), StagingWork::Toggle { file, .. }) => format!("Staging stopped: {} is not staged.", file.path),
            (Ok(false), StagingWork::StageAll(_) | StagingWork::StageTracked(_)) => {
                "Staging stopped: nothing was staged.".into()
            }
            (Ok(false), StagingWork::UnstageAll(_)) => "Unstaging stopped: everything is still staged.".into(),
            // Stopped while git read the files: none was removed yet.
            (Ok(false), StagingWork::DeleteUntracked { .. }) => "Delete stopped: nothing was deleted.".into(),
            // Not stopped by `Esc` (`can_stop`); the held job of the tests is.
            (Ok(false), StagingWork::RestoreUntracked { .. }) => "Restore stopped.".into(),
            (Ok(false), StagingWork::Hunk { .. }) => "Stopped.".into(),
            (Err(e), _) => format!("Error: {e}"),
        };
        self.say_in_staging(said);
        self.repo_watch.discard_pending();
        self.refresh_staging();
        true
    }

    /// `q` (or `Ctrl+C`) while a job runs. The first one is held back
    /// and says what quitting would mean; the second stops the job (one
    /// that cannot be stopped is waited for: an unstage is short) and
    /// lets ghh quit. `true`: do not quit now.
    pub(crate) fn staging_job_holds_quit(&mut self) -> bool {
        let Some(job) = self.staging_job.as_mut() else {
            return false;
        };
        if !job.quit_asked {
            job.quit_asked = true;
            let then = match (&job.work, job.job.can_stop()) {
                (_, false) => "q again waits for it and quits.",
                (StagingWork::DeleteUntracked { .. }, true) => {
                    "q again to quit: nothing is deleted, unless the files are being removed already."
                }
                (StagingWork::RestoreUntracked { .. } | StagingWork::Hunk { .. }, true) => "q again waits for it and quits.",
                (StagingWork::Toggle { .. }, true) => "q again to quit, the file stays unstaged.",
                (StagingWork::StageAll(_) | StagingWork::StageTracked(_), true) => {
                    "q again to quit, nothing is staged then."
                }
                (StagingWork::UnstageAll(_), true) => "q again to quit, everything stays staged.",
            };
            let said = format!("{}: {then}", job.work.doing());
            self.warn_in_staging(said);
            return true;
        }
        if let Some(job) = self.staging_job.take() {
            let ended = job.job.stop();
            // The undo entry of a delete is written before ghh is gone:
            // without it nothing would name the commit that keeps the files.
            if matches!(job.work, StagingWork::DeleteUntracked { .. }) {
                self.staging_job_ended(&job.work, ended.map(drop));
            }
        }
        false
    }

    /// `x`: ask to throw away the unstaged changes of the file under the
    /// cursor. `X` (`all`): of every file, inside a folder of those below
    /// it. A row that has none to throw away says why. What is staged
    /// and new files are never part of it.
    fn request_discard(&mut self, all: bool) {
        use git::StageState::{NestedRepo, Staged, Unstaged, Untracked, UntrackedDir};
        let repo = self.repo_path.clone();
        let Some(staging) = self.staging.as_mut() else {
            return;
        };
        // A file of a merge under way is not to be judged alone.
        if let Some(operation) = git::operation_in_progress(&repo) {
            staging.status_msg =
                Some(format!("A {operation} is in progress: no discard from here. Finish or abort it first."));
            return;
        }
        // A file in conflict has no version in the index to go back to.
        let has_changes = |file: &git::FileStatus| file.stage_state == Unstaged && file.status_char != 'U';
        let folder = staging.folder().map(String::from);
        let paths: Vec<String> = match (all, staging.selected_file()) {
            (true, _) => (staging.all_files.iter())
                .filter(|file| has_changes(file) && file.path.starts_with(folder.as_deref().unwrap_or("")))
                .map(|file| file.path.clone())
                .collect(),
            (false, Some(file)) if has_changes(file) => vec![file.path.clone()],
            (false, Some(file)) => {
                let path = &file.path;
                staging.refusal = Some(match file.stage_state {
                    Staged => format!("{path} is staged: x discards only what is not. Space unstages it first."),
                    Untracked | UntrackedDir => {
                        format!("{path} is new, git has no copy of it: x does not delete it, d does.")
                    }
                    NestedRepo => format!("{path} is a git repository, not a file: nothing to discard."),
                    Unstaged => format!("{path} is in conflict: resolve it first, nothing to discard."),
                });
                return;
            }
            (false, None) => Vec::new(),
        };
        if paths.is_empty() {
            staging.status_msg = Some(NOTHING_TO_DISCARD.into());
            return;
        }
        let fit = |text: String| crate::ui::helpers::truncate(&text, 60);
        let lines = match (&paths[..], folder) {
            ([one], _) if !all => vec![
                "Discard the changes that are not staged?".into(),
                fit(format!("  {one}")),
                "The file goes back to what is staged, or to the last".into(),
                "commit. U brings the changes back.".into(),
            ],
            (_, folder) => vec![
                format!(
                    "Discard all changes that are not staged ({})?",
                    match paths.len() {
                        1 => "1 file".to_string(),
                        files => format!("{files} files"),
                    }
                ),
                fit(match folder {
                    Some(folder) => format!("  in {folder}"),
                    None => format!("  {}", paths.join(", ")),
                }),
                "The files go back to what is staged, or to the last".into(),
                "commit. New files stay. U brings the changes back.".into(),
            ],
        };
        // DANGER, and `-y` never answers it.
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: crate::app::features::ref_actions::RefOp::Discard { paths },
                lines,
                danger: true,
            },
            false,
        ));
    }

    /// `x` in the diff: ask to throw away the marked hunk (the lines
    /// `hunk` of the diff), or the picked lines of it.
    fn request_discard_part(&mut self, (start, end): (usize, usize)) {
        let operation = git::operation_in_progress(&self.repo_path);
        let Some(staging) = self.staging.as_mut() else {
            return;
        };
        let Some(file) = staging.selected_file().cloned() else {
            return;
        };
        if let Some(operation) = operation {
            staging.status_msg =
                Some(format!("A {operation} is in progress: no discard from here. Finish or abort it first."));
            return;
        }
        if file.stage_state == git::StageState::Staged {
            staging.refusal =
                Some(format!("{} is staged: x discards only what is not. Space unstages it first.", file.path));
            return;
        }
        if file.stage_state == git::StageState::Untracked {
            staging.refusal = Some(format!(
                "{} is new, git has no copy of it: x discards nothing of it, d in the files deletes it.",
                file.path
            ));
            return;
        }
        let lines = staging.diff_lines[start..end].to_vec();
        let picked = staging.picked().map(|(from, to)| from - start..to - start);
        let number = staging.hunk + 1;
        let fit = |text: String| crate::ui::helpers::truncate(&text, 60);
        // What is lost is shown, as far as a popup has the room.
        const SHOWN: usize = 8;
        let range = picked.clone().unwrap_or(0..lines.len());
        let lost: Vec<&String> = lines[range].iter().filter(|line| line.starts_with(['+', '-'])).collect();
        let mut text = vec![
            format!("Discard {} (not staged)?", part_words(number, &lines, picked.as_ref())),
            fit(format!("  {}", file.path)),
            String::new(),
        ];
        text.extend(lost.iter().take(SHOWN).map(|line| fit(format!("  {}", crate::ui::screens::diff::sanitize_diff_line(line)))));
        if lost.len() > SHOWN {
            text.push(format!("  \u{2026} and {} more", lines_words(lost.len() - SHOWN)));
        }
        text.extend([String::new(), "The place goes back to what is staged, or to the".into(), "last commit; the rest of the file stays.".into(), "U brings it back.".into()]);
        // DANGER, and `-y` never answers it.
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: crate::app::features::ref_actions::RefOp::DiscardPart { file, lines, number, picked },
                lines: text,
                danger: true,
            },
            false,
        ));
    }

    /// The question of [`Self::request_discard_part`] was answered Yes.
    /// The changes are kept in a snapshot first, and the file as it is
    /// afterwards in another: the undo writes the first one back only
    /// while the file is still as in the second.
    pub(crate) fn execute_discard_part(
        &mut self,
        file: git::FileStatus,
        lines: Vec<String>,
        number: usize,
        picked: Option<std::ops::Range<usize>>,
    ) {
        use crate::app::features::undo::{DiscardedPart, UndoAction};
        // Asked before the question too; a job may have started since.
        if self.index_busy() {
            return;
        }
        let repo = self.repo_path.clone();
        let what = part_words(number, &lines, picked.as_ref());
        let lines_drawn = self.diff_look.lines_drawn;
        let mut outdated = false;
        let said = match git::snapshot_changes(&repo) {
            Err(e) => format!("Nothing discarded, the changes could not be kept for an undo: {e}"),
            Ok(None) => NOTHING_TO_DISCARD.into(),
            Ok(Some(snapshot)) => match git::discard_hunk(&repo, &file, &lines, picked) {
                Ok(()) => {
                    // No change left at all: the tree is as HEAD has it.
                    let after = (git::snapshot_changes(&repo).ok())
                        .and_then(|after| after.or_else(|| git::head_commit_hash(&repo)));
                    if let Some(staging) = self.staging.as_mut() {
                        staging.hunk_landed(&repo, &file, true, None, lines_drawn);
                    }
                    match after {
                        Some(after) => {
                            let said = format!("Discarded {what} of {}. U: undo", file.path);
                            let (paths, part) = (vec![file.path], Some(DiscardedPart { what, after }));
                            self.undo.record(&repo, UndoAction::Discarded { snapshot, paths, part });
                            said
                        }
                        None => format!(
                            "Discarded {what} of {}, without an undo entry. As it was: git stash apply {snapshot}",
                            file.path
                        ),
                    }
                }
                Err(e) => {
                    outdated = matches!(e, git::Error::HunkGone(_));
                    format!("Error: {e}")
                }
            },
        };
        if let Some(staging) = self.staging.as_mut().filter(|_| outdated) {
            staging.read_diff_again(&repo);
        }
        self.say_in_staging(said);
        // A reading started before the discard would put the old list back.
        self.repo_watch.discard_pending();
        self.refresh_staging();
    }

    /// The discard question was answered Yes. The changes are kept in a
    /// snapshot first, for `U`: without one nothing is thrown away.
    pub(crate) fn execute_discard(&mut self, paths: Vec<String>) {
        let repo = self.repo_path.clone();
        let what = crate::app::features::undo::files_words(&paths);
        let said = match git::snapshot_changes(&repo) {
            Err(e) => format!("Nothing discarded, the changes could not be kept for an undo: {e}"),
            Ok(None) => NOTHING_TO_DISCARD.into(),
            Ok(Some(snapshot)) => match git::restore_worktree(&repo, None, &paths) {
                Ok(()) => {
                    self.undo.record(&repo, crate::app::features::undo::UndoAction::Discarded { snapshot, paths, part: None });
                    format!("Discarded the changes of {what} that were not staged. U: undo")
                }
                // git checks the paths before it writes; should it have
                // written some all the same, the snapshot has them.
                Err(e) => format!("Error: {e}. The changes as they were: git stash apply {snapshot}"),
            },
        };
        self.say_in_staging(said);
        // A reading started before the discard would put the old list back.
        self.repo_watch.discard_pending();
        self.refresh_staging();
    }

    /// `d`: ask to delete the untracked file or folder under the cursor.
    /// `D` (`all`): every untracked file, inside a folder those below
    /// it. Any other row says why not. Tracked and ignored files are
    /// never part of it.
    fn request_delete_untracked(&mut self, all: bool) {
        use git::StageState::{NestedRepo, Staged, Unstaged, Untracked, UntrackedDir};
        let repo = self.repo_path.clone();
        let resolved = &self.settings.resolved;
        let big_bytes = resolved.delete_untracked_big_mb.unwrap_or(50).saturating_mul(1024 * 1024);
        let big_keeps_undo = resolved.delete_untracked_big.as_deref() != Some("no_undo");
        let Some(staging) = self.staging.as_mut() else {
            return;
        };
        // The delete goes through a stash, which git refuses or mixes up
        // with the files of a merge under way.
        if let Some(operation) = git::operation_in_progress(&repo) {
            staging.status_msg =
                Some(format!("A {operation} is in progress: no delete from here. Finish or abort it first."));
            return;
        }
        let is_new = |file: &git::FileStatus| matches!(file.stage_state, Untracked | UntrackedDir);
        let folder = staging.folder().map(String::from);
        // The rows as the folded list has them, whatever the list shows:
        // a folder is one path, however many files it holds.
        let paths: Vec<String> = match (all, staging.selected_file()) {
            // Inside a folder: the folder, which git knows no file of.
            // Named itself, it does not stay behind empty.
            (true, _) if folder.is_some() => folder.iter().cloned().collect(),
            (true, _) => (git::fold_untracked(&staging.all_files, &staging.untracked_folders, None).rows)
                .into_iter()
                .filter(is_new)
                .map(|file| file.path)
                .collect(),
            (false, Some(file)) if is_new(file) => vec![file.path.clone()],
            (false, Some(file)) => {
                let path = &file.path;
                staging.refusal = Some(match file.stage_state {
                    NestedRepo => format!("{path} is a git repository, not a file: d does not delete it."),
                    Staged if file.status_char == 'A' => {
                        format!("{path} is staged: d deletes only untracked files. Space unstages it first.")
                    }
                    Staged | Unstaged | Untracked | UntrackedDir => {
                        format!("{path} is a file git knows: d deletes only untracked files. x discards changes.")
                    }
                });
                return;
            }
            (false, None) => Vec::new(),
        };
        if paths.is_empty() {
            staging.status_msg = Some(NOTHING_TO_DELETE.into());
            return;
        }
        let deleted = |file: &&git::FileStatus| {
            file.stage_state == Untracked
                && paths.iter().any(|path| file.path == *path || (path.ends_with('/') && file.path.starts_with(path)))
        };
        let files = staging.all_files.iter().filter(deleted).count();
        let bytes = git::size_on_disk(&repo, staging.all_files.iter().filter(deleted).map(|file| file.path.as_str()));
        let big = bytes > big_bytes;
        let keep = big_keeps_undo || !big;
        let size = git::binary::human_size(bytes);
        let fit = |text: String| crate::ui::helpers::truncate(&text, 60);
        let count = match files {
            1 => "1 file".to_string(),
            files => format!("{files} files"),
        };
        let mut lines = match (&paths[..], folder) {
            ([one], _) if !all && one.ends_with('/') => {
                vec![format!("Delete this untracked folder ({count})?"), fit(format!("  {one}"))]
            }
            ([one], _) if !all => vec!["Delete this untracked file?".into(), fit(format!("  {one}"))],
            (_, folder) => vec![
                format!("Delete all untracked files ({count})?"),
                fit(match folder {
                    Some(folder) => format!("  in {folder}"),
                    None => format!("  {}", paths.join(", ")),
                }),
            ],
        };
        lines.extend(match (keep, big) {
            (true, false) => vec!["git has no copy. U brings back what is deleted.".to_string()],
            (true, true) => vec![
                "git has no copy. U brings back what is deleted:".to_string(),
                format!("{size} stay in .git until git collects them."),
            ],
            (false, _) => vec![
                format!("git has no copy, and {size} is too much to keep"),
                "for an undo: this CANNOT be undone.".to_string(),
            ],
        });
        // DANGER, and `-y` never answers it.
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: crate::app::features::ref_actions::RefOp::DeleteUntracked { paths, keep },
                lines,
                danger: true,
            },
            false,
        ));
    }

    /// The delete question was answered Yes. `keep`: the files go into a
    /// commit for `U` first, and without one nothing is deleted. It runs
    /// beside the UI: git reads every file it keeps, which takes seconds
    /// for tens of megabytes.
    pub(crate) fn execute_delete_untracked(&mut self, paths: Vec<String>, keep: bool) {
        // Asked before the question too; a job may have started since.
        if self.index_busy() {
            return;
        }
        self.start_staging_job(StagingWork::DeleteUntracked { paths, keep, snapshot: Default::default() });
    }

    /// The job of a delete is over: the undo entry, and what to say.
    /// `snapshot`: the commit that keeps the files (`keep`).
    fn delete_untracked_ended(
        &mut self,
        paths: &[String],
        keep: bool,
        snapshot: Option<String>,
        result: git::Result<()>,
    ) -> String {
        use crate::app::features::undo::{UndoAction, new_files_words};
        let repo = self.repo_path.clone();
        let what = new_files_words(paths);
        // The files were kept: whatever came after, the undo has them.
        if let Some(snapshot) = &snapshot {
            self.undo.record(&repo, UndoAction::DeletedUntracked { snapshot: snapshot.clone(), paths: paths.to_vec() });
            git::forget_interrupted_delete(&repo, snapshot);
        }
        match (result, keep, snapshot) {
            // git failed while it removed them: some may be gone.
            (Err(e), true, Some(_)) => format!("Error: {e}. What was deleted of {what}: U brings it back"),
            (Err(e), true, None) => format!("Nothing deleted: {e}"),
            (Err(e), false, _) => format!("Error: {e}"),
            (Ok(()), false, _) => format!("Deleted {what} for good: too big to keep for an undo."),
            (Ok(()), true, None) => NOTHING_TO_DELETE.into(),
            (Ok(()), true, Some(_)) => format!("Deleted {what}. U: undo"),
        }
    }

    /// `W`, in staging, the commit list and the stashes view: ask what to
    /// stash and for the name of the stash. The popup is the question
    /// too: its Cancel leaves everything as it is. `this_file`: opened
    /// from the menu of a file, the answer for that file is preselected.
    pub(crate) fn request_stash(&mut self, this_file: bool) {
        use git::StageState::{NestedRepo, Staged, Untracked, UntrackedDir};
        let repo = self.repo_path.clone();
        let in_staging = matches!(self.mode(), Mode::Staging);
        // Staging does not open on a bare repository.
        if !in_staging && git::is_bare(&repo) {
            self.status_message = Some(NO_TREE_TO_STASH.into());
            return;
        }
        // A file is being staged beside the UI: the index is not settled.
        if self.index_busy() {
            return;
        }
        // A stash made now would take the half-done merge or rebase out
        // of the working tree: the operation is finished first.
        if let Some(operation) = git::operation_in_progress(&repo) {
            let how = self.how_to_end_operation();
            self.say_about_stash(format!("A {operation} is in progress: no stash from here. {how}"));
            return;
        }
        // Outside staging the status is read now, as a switch reads it:
        // the repository watch does not run in every view.
        let read = match in_staging {
            true => Vec::new(),
            false => match git::load_status(&repo) {
                Ok(files) => files,
                Err(e) => {
                    self.status_message = Some(format!("Error: not stashed, the changes could not be read: {e}"));
                    return;
                }
            },
        };
        let staging = self.staging.as_ref().filter(|_| in_staging);
        let files: Vec<&git::FileStatus> = match staging {
            Some(staging) => staging.changes().collect(),
            None => read.iter().collect(),
        };
        if files.is_empty() {
            self.say_about_stash(NOTHING_TO_STASH.into());
            return;
        }
        let is_new = |file: &&git::FileStatus| matches!(file.stage_state, Untracked | UntrackedDir);
        let has_new = files.iter().any(is_new);
        // What a plain `git stash` takes: a new file only when staged.
        let has_changes = !files.iter().all(is_new);
        // Only what is staged can be stashed alone, so only then is it asked.
        let has_staged = files.iter().any(|file| file.stage_state == Staged);
        // The row under the cursor: a file, or a folder of new files.
        let path = (staging.and_then(|staging| staging.selected_file()))
            .filter(|file| file.stage_state != NestedRepo)
            .map(|file| file.path.clone());
        // A file with staged and unstaged changes is two rows; git takes
        // the path whole.
        let both_parts = path.as_ref().is_some_and(|path| files.iter().filter(|file| file.path == *path).count() > 1);

        let fit = |text: String| crate::ui::helpers::truncate(&text, 52);
        let mut lines = Vec::new();
        let mut options = Vec::new();
        if has_changes {
            lines.push("All changes: staged and not staged.".to_string());
            if has_new {
                lines.push("New files go along only when staged.".into());
            }
            options.push(option("Stash all changes", ChoiceAction::Stash { what: StashWhat::Changes }));
        }
        if has_new {
            lines.push("And new files: those not staged too.".into());
            options.push(option(
                "Stash all changes and new files",
                ChoiceAction::Stash { what: StashWhat::WithNewFiles },
            ));
        }
        if has_staged {
            lines.push("Staged only: the rest stays where it is.".into());
            options.push(option("Stash staged changes only", ChoiceAction::Stash { what: StashWhat::Staged }));
        }
        let mut selected = 0;
        if let Some(path) = path {
            if both_parts {
                lines.push("Only the file: its staged and not staged changes.".into());
            }
            if this_file {
                selected = options.len();
            }
            options.push(option(
                fit(format!("Stash only {path}")),
                ChoiceAction::Stash { what: StashWhat::Path(path) },
            ));
        }
        lines.extend([
            "S shows the stashes; p there puts it back.".into(),
            String::new(),
            fit(format!("Without a name: {}", default_stash_name(&repo))),
        ]);
        options.push(option("Cancel", ChoiceAction::Cancel));
        self.open_choice(RefChoice {
            title: "Stash changes".into(),
            lines,
            // Not "Message": that label has the history of commit messages.
            input: Some(("Name".into(), String::new())),
            cursor: 0,
            error: None,
            warn_first: false,
            options,
            selected,
        });
    }

    /// A line about a stash: under the panes of staging when it is open
    /// (also behind a popup), on the status line elsewhere.
    fn say_about_stash(&mut self, said: String) {
        match self.staging.as_mut() {
            Some(staging) => staging.status_msg = Some(said),
            None => self.status_message = Some(said),
        }
    }

    /// The stash popup was accepted: stash `what` under `name` (empty:
    /// `default_stash_name`). The view stays open and says what happened.
    pub(crate) fn execute_stash(&mut self, name: &str, what: StashWhat) {
        let repo = self.repo_path.clone();
        let name = match name.is_empty() {
            true => default_stash_name(&repo),
            false => name.to_string(),
        };
        let staged_only = what == StashWhat::Staged;
        let (stashed, done) = match &what {
            StashWhat::Changes => (git::stash_changes(&repo, &name), "Stashed".to_string()),
            StashWhat::WithNewFiles => (git::stash_all(&repo, &name), "Stashed with new files".into()),
            StashWhat::Staged => (git::stash_staged(&repo, &name), "Stashed staged changes".into()),
            StashWhat::Path(path) => (git::stash_path(&repo, &name, path), format!("Stashed {path}")),
        };
        let said = match stashed {
            Ok(Some(hash)) => {
                self.undo.record(
                    &repo,
                    crate::app::features::undo::UndoAction::Stashed {
                        hash,
                        message: name.clone(),
                        staged_only,
                    },
                );
                format!("{done}: {name}. S shows the stashes. U: undo")
            }
            Ok(None) if staged_only => NOTHING_STAGED_TO_STASH.into(),
            Ok(None) => NOTHING_TO_STASH.into(),
            Err(e) => {
                self.show_stash_error(staged_only, &e.to_string());
                "Error: not stashed, nothing changed.".into()
            }
        };
        // The stashes view: the new stash is the first of its list.
        if let Some(stash) = self.stash.as_mut().filter(|_| matches!(self.nav.mode(), Mode::Stash)) {
            let _ = stash.reload(&repo);
            stash.select(&repo, 0);
        }
        self.say_about_stash(said);
        // A reading started before the stash would put the old list back.
        self.repo_watch.discard_pending();
        self.refresh_staging();
    }

    /// git refused the stash: a popup with the reason in plain words,
    /// when it is a known one, and what git said. Its only answer closes it.
    fn show_stash_error(&mut self, staged_only: bool, said: &str) {
        // The popup is 70 columns wide. An option git does not know
        // brings its whole usage text: the first lines say why.
        let mut lines: Vec<String> = stash_refusal_reason(said).iter().map(|line| line.to_string()).collect();
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.extend(["git refused:".to_string(), String::new()]);
        lines.extend(
            (said.lines().filter(|line| !line.trim().is_empty()))
                .take(6)
                .map(|line| crate::ui::helpers::truncate(&format!("  {line}"), 64)),
        );
        lines.extend([String::new(), "Nothing was changed.".into()]);
        self.open_choice(RefChoice {
            title: match staged_only {
                true => "Staged changes not stashed".into(),
                false => "Changes not stashed".into(),
            },
            lines,
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![option("OK", ChoiceAction::Cancel)],
            selected: 0,
        });
    }

    /// While the history is still being read no commit is made: a commit
    /// replaces the commit list, and the loader is still filling it. Says
    /// so in staging and returns true; the caller then does nothing.
    /// Everything else in staging (files, diffs, staging, the message)
    /// needs no history and does not wait.
    fn commit_waits_for_history(&mut self) -> bool {
        if !self.history_loading {
            return false;
        }
        let wait = "History still loading. Wait before committing.".to_string();
        match self.staging.as_mut() {
            Some(staging) => staging.status_msg = Some(wait),
            None => self.status_message = Some(wait),
        }
        true
    }

    /// Validate the message/staged state, then either commit directly (`-y`)
    /// or push a confirmation popup. Refuses while a merge or rebase is in
    /// progress. Always `false`: never quits ghh.
    pub(crate) fn request_commit(&mut self, msg: String, has_staged: bool) -> bool {
        if self.commit_waits_for_history() {
            return false;
        }
        // A commit made now would end a merge as an ordinary commit and
        // break a rebase: the operation is finished where it was started.
        if let Some(operation) = git::operation_in_progress(&self.repo_path) {
            let how = self.how_to_end_operation();
            if let Some(s) = self.staging.as_mut() {
                s.status_msg = Some(format!(
                    "A {operation} is in progress: no commit from here. {how}"
                ));
            }
            return false;
        }
        if msg.is_empty() {
            if let Some(s) = self.staging.as_mut() {
                s.status_msg = Some("Commit message is empty.".into());
            }
            return false;
        }
        if !has_staged {
            if let Some(s) = self.staging.as_mut() {
                s.status_msg = Some("Nothing staged to commit.".into());
            }
            return false;
        }
        if self.yes {
            return self.execute_commit(msg);
        }
        self.nav
            .push(Mode::Confirm(ConfirmAction::Commit { msg }, true));
        false
    }

    /// `m` (or `Enter` with `commit_mode: "fixup"`): put the staged
    /// changes into the last commit. Asks first, naming that commit; a
    /// DANGER question when the commit is already on the remote.
    pub(crate) fn request_fixup(&mut self) {
        if self.commit_waits_for_history() {
            return;
        }
        let repo = self.repo_path.clone();
        let refuse = |app: &mut Self, why: String| {
            if let Some(staging) = app.staging.as_mut() {
                staging.status_msg = Some(why);
            }
        };
        if let Some(operation) = git::operation_in_progress(&repo) {
            return refuse(
                self,
                format!("A {operation} is in progress: no commit from here. Finish or abort it first."),
            );
        }
        if !git::has_staged_changes(&repo) {
            return refuse(self, NOTHING_STAGED.into());
        }
        // A repository without a commit yet.
        let Some(last) = git::last_commit(&repo) else {
            return refuse(
                self,
                "There is no commit to put the changes into: c makes the first one.".into(),
            );
        };
        if last.parents > 1 {
            return refuse(
                self,
                "The last commit is a merge: make a new commit instead (c).".into(),
            );
        }
        let fit = |text: String| crate::ui::helpers::truncate(&text, 52);
        let short = &last.hash[..7.min(last.hash.len())];
        let branch = git::current_branch(&repo);
        // On the remote already? Only a branch that tracks one can tell.
        let upstream = (branch.as_deref())
            .and_then(|branch| git::upstream_of(&repo, branch))
            .filter(|name| git::ref_hash(&repo, &format!("refs/remotes/{name}")).is_some());
        let pushed = (upstream.clone())
            .filter(|name| git::is_ancestor(&repo, &last.hash, &format!("refs/remotes/{name}")));
        let staged = (self.staging.as_ref())
            .map_or(0, |s| s.files.iter().filter(|f| f.stage_state == git::StageState::Staged).count());
        // The commit as the other questions write one — hash, "message"
        // (author) — so the popup colours it. The message is whole: the
        // popup grows to the line (`confirm_popup_rect_in`).
        let mut lines = vec![
            "Put the staged changes into the last commit?".to_string(),
            String::new(),
            format!("  {short} \"{}\" ({})", last.subject, last.author),
            fit(format!(
                "  {}{}",
                last.date,
                if last.mine { "" } else { ", not your commit" }
            )),
            String::new(),
            format!("{staged} file{} staged.", if staged == 1 { "" } else { "s" }),
            "The commit keeps its message, gets a new hash.".into(),
        ];
        // What the user should know before saying Yes: the commit is on
        // the remote already, or nobody can tell whether it is. (A
        // detached HEAD has no upstream to ask about.)
        match (&branch, &upstream, &pushed) {
            (None, ..) => {}
            (_, _, Some(name)) => {
                lines.push(String::new());
                lines.push(fit(format!("It is already on {name}: rewriting it")));
                lines.push("needs a force-push, and who pulled it has to".into());
                lines.push("repair their branch.".into());
            }
            (_, None, _) => {
                lines.push(String::new());
                lines.push("Not known whether it is pushed: no upstream.".into());
            }
            _ => {}
        }
        lines.push(String::new());
        lines.push("U can undo this.".into());
        let danger = pushed.is_some();
        // `-y` answers a plain question, never a DANGER one.
        if self.yes && !danger {
            return self.execute_fixup(last.hash);
        }
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: crate::app::features::ref_actions::RefOp::Fixup { expect: last.hash },
                lines,
                danger,
            },
            !danger,
        ));
    }

    /// The fixup question was answered Yes.
    pub(crate) fn execute_fixup(&mut self, expect: String) {
        // Asked before the question too; a reload may have started since.
        if self.commit_waits_for_history() {
            return;
        }
        let repo = self.repo_path.clone();
        let refuse = |app: &mut Self, why: String| match app.staging.as_mut() {
            Some(staging) => staging.status_msg = Some(why),
            None => app.status_message = Some(why),
        };
        // Asked a moment ago: nothing may have moved in between.
        if git::head_commit_hash(&repo).as_deref() != Some(expect.as_str()) {
            return refuse(self, "The last commit changed since the question. Nothing done.".into());
        }
        let (before, after) = match git::amend_staged(&repo) {
            Ok(hashes) => hashes,
            // Stay in staging and show the error there (a hook, no identity).
            Err(e) => return refuse(self, format!("Nothing changed: {e}")),
        };
        let short = |hash: &str| hash[..7.min(hash.len())].to_string();
        let branch = git::current_branch(&repo);
        use crate::app::features::undo::UndoAction;
        self.undo.record(
            &repo,
            match &branch {
                Some(branch) => UndoAction::Amended {
                    branch: branch.clone(),
                    before: before.clone(),
                    after: after.clone(),
                    into: None,
                },
                None => UndoAction::DetachedMoved {
                    before: before.clone(),
                    after: after.clone(),
                    what: format!("Put staged changes into {}", short(&after)),
                    staged: true,
                },
            },
        );
        // On the remote as it was: the branch and the remote differ now.
        let differs = (branch.as_deref())
            .and_then(|branch| git::upstream_of(&repo, branch))
            .filter(|name| git::is_ancestor(&repo, &before, &format!("refs/remotes/{name}")))
            .map_or(String::new(), |name| format!(" {name} still has the old one: w pushes."));
        self.staging = None;
        self.nav.reset(Mode::Normal);
        let said = format!(
            "Staged changes put into the last commit: {} is {} now.{differs} U: undo",
            short(&before),
            short(&after),
        );
        self.reload_after_rewrite(said, &git::Rewritten::from([(before, after)]), None);
        self.event_bus.emit(AppEvent::Action {
            kind: ActionKind::CommitCreated,
            screen: self.current_screen(),
            at: EventTime::now(),
        });
    }

    /// Create the commit (the confirm was answered Yes, or `-y`). On
    /// success staging closes and the commit list is read again; on failure
    /// staging stays and says why. Always `false`: never quits ghh.
    pub(crate) fn execute_commit(&mut self, msg: String) -> bool {
        // Asked before the question too; a reload may have started since.
        if self.commit_waits_for_history() {
            return false;
        }
        // The list may be a reading old: ask the index itself, so nothing
        // is committed that is not staged and no empty commit is made.
        if !git::has_staged_changes(&self.repo_path) {
            if let Some(s) = self.staging.as_mut() {
                s.status_msg = Some("Nothing staged to commit.".into());
            }
            self.refresh_staging();
            return false;
        }
        let before = git::head_commit_hash(&self.repo_path);
        match git::commit_staged(&self.repo_path, &msg) {
            Ok(()) => {
                // From the newest commit the cursor goes to the new one.
                let on_newest = self.drill_stack.is_empty() && self.selected_commit().map(|c| &c.hash) == before.as_ref();
                let undo = if self.record_commit(before) { " U: undo" } else { "" };
                self.remember_message(&msg);
                self.staging = None;
                self.nav.reset(Mode::Normal);
                let cursor = on_newest.then(|| git::head_commit_hash(&self.repo_path)).flatten();
                self.reload_after_rewrite(format!("Committed successfully.{undo}"), &Default::default(), cursor);
                self.event_bus.emit(AppEvent::Action {
                    kind: ActionKind::CommitCreated,
                    screen: self.current_screen(),
                    at: EventTime::now(),
                });
            }
            Err(e) => {
                // Stay on the staging screen and show the error there.
                if let Some(s) = self.staging.as_mut() {
                    s.status_msg = Some(format!("Commit error: {e}"));
                }
            }
        }
        false
    }
}

// ── App impl: commit message editor (Mode::EditCommitMessage) ─────────────────

impl App {
    /// Open the message editor for a new commit, in edit mode. It starts
    /// with the message of a commit that was not confirmed, when there is
    /// one. Not while a merge, rebase or cherry-pick is open: a commit
    /// would be refused after the message was typed (`request_commit`).
    /// A cherry-pick or a revert of ghh is continued instead: that is the commit
    /// wanted at this point.
    pub(crate) fn enter_commit_message_editor(&mut self) {
        if self.pick_state.is_some() {
            return self.resume_pick();
        }
        if let Some(operation) = git::operation_in_progress(&self.repo_path) {
            let how = self.how_to_end_operation();
            if let Some(staging) = self.staging.as_mut() {
                staging.status_msg = Some(format!(
                    "A {operation} is in progress: no commit from here. {how}"
                ));
            }
            return;
        }
        let current = self
            .staging
            .as_ref()
            .map(|s| s.commit_msg.clone())
            .unwrap_or_default();
        let mut editor = MultilineEditor::new(&current);
        editor.insert_mode = true;
        editor.cursor_col = editor.line_len();
        self.commit_msg_editor = Some(editor);
        self.editor_save_selected = true;
        self.nav.push(Mode::EditCommitMessage);
    }

    /// The text in the editor differs from the message kept in staging:
    /// Esc asks before throwing it away.
    pub(crate) fn commit_message_editor_has_changes(&self) -> bool {
        let editor_text = self
            .commit_msg_editor
            .as_ref()
            .map(|editor| editor.text())
            .unwrap_or_default();
        let current = self
            .staging
            .as_ref()
            .map(|s| s.commit_msg.clone())
            .unwrap_or_default();
        editor_text.trim() != current.trim()
    }

    /// Keys of the commit message editor. `true`: quit ghh.
    pub(crate) fn handle_commit_message_editor(&mut self, key: KeyEvent) -> bool {
        // History of messages, before the editor's own keys: Alt+p /
        // Alt+n, the arrows while the message is empty, Tab on the subject
        // line (`message_history_key`).
        let existing = self.existing_inputs(crate::app::editor::history::InputKind::Message);
        let Some(editor) = self.commit_msg_editor.as_mut() else {
            self.nav.pop();
            return false;
        };
        if crate::app::features::input_history::message_history_key(
            editor,
            &mut self.input_walk,
            &mut self.subject_tab,
            &self.input_history,
            &existing,
            key,
        ) {
            return false;
        }
        match handle_editor_key(editor, key) {
            EditorKeyOutcome::Handled => {}
            EditorKeyOutcome::Quit => return true,
            EditorKeyOutcome::Escape => {
                if self.commit_message_editor_has_changes() {
                    self.nav.push(Mode::Confirm(
                        ConfirmAction::DiscardStagingMessageEditor,
                        false,
                    ));
                } else {
                    self.discard_commit_message_editor();
                }
            }
            EditorKeyOutcome::Submit => return self.activate_multiline_editor_action(),
            EditorKeyOutcome::SwitchButton => {
                self.editor_save_selected = !self.editor_save_selected;
            }
        }
        false
    }

    /// Keep the text of the editor as the message of staging.
    fn apply_commit_editor_text(&mut self, text: &str) {
        if let Some(s) = self.staging.as_mut() {
            // Kept for the next Enter, should the commit not be confirmed.
            s.commit_msg = text.to_string();
        }
    }

    /// Save in the editor: close it and ask to commit with its text. An
    /// empty message is refused. Always `false`: never quits ghh.
    pub(crate) fn commit_editor_confirm(&mut self) -> bool {
        let text = match self.commit_msg_editor.take() {
            Some(e) => e.text(),
            None => return false,
        };
        // The editor is closed either way; return to the staging screen first
        // so a possible Confirm popup opens on top of it.
        self.nav.pop();
        if text.is_empty() {
            if let Some(s) = self.staging.as_mut() {
                s.status_msg = Some("Commit message is empty.".into());
            }
            return false;
        }
        self.apply_commit_editor_text(&text);
        let has_staged = self
            .staging
            .as_ref()
            .map(|s| s.has_staged())
            .unwrap_or(false);
        self.request_commit(text, has_staged)
    }

    /// Close the editor and drop its text; the message kept in staging
    /// stays as it was before the editor opened.
    pub(crate) fn discard_commit_message_editor(&mut self) {
        self.commit_msg_editor = None;
        self.nav.pop();
    }

    /// Pasted text goes in at the cursor; the editor is in edit mode
    /// afterwards.
    pub(crate) fn paste_commit_message_editor(&mut self, text: &str) {
        if let Some(editor) = self.commit_msg_editor.as_mut() {
            editor.insert_mode = true;
            editor.insert_text(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with a remote, on main; staging open on one staged file.
    fn staged_app(name: &str, file: &str) -> (App, std::path::PathBuf) {
        use crate::git::refs::testing::{repo, run};
        let dir = repo(name);
        std::fs::write(dir.join(file), "changed for the fixup\n").unwrap();
        run(&dir, &["add", file]);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        (app, dir)
    }

    fn key(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// The open question: its text, whether it is DANGER, whether Yes is
    /// selected.
    fn question(app: &App) -> (String, bool, bool) {
        match app.mode() {
            Mode::Confirm(action @ ConfirmAction::RefOp { danger, .. }, yes) => {
                (action.prompt_lines().join("\n"), *danger, *yes)
            }
            other => panic!("no question: {other:?} {:?}", app.staging.as_ref().and_then(|s| s.status_msg.clone())),
        }
    }

    /// `m` puts what is staged into the last commit: asked first, the
    /// commit named; its message stays, its hash is new; `U` takes it back
    /// with the changes staged again.
    #[test]
    fn m_puts_staged_changes_into_the_last_commit() {
        use crate::git::refs::testing::{commit, run};
        let (app, dir) = staged_app("fixup-plain", "a.txt");
        drop(app);
        // A commit that is not pushed, then the change to put into it.
        run(&dir, &["reset", "-q"]);
        run(&dir, &["checkout", "-q", "--", "a.txt"]);
        commit(&dir, "n.txt", "local work");
        std::fs::write(dir.join("n.txt"), "more\n").unwrap();
        std::fs::write(dir.join("left.txt"), "not staged\n").unwrap();
        run(&dir, &["add", "n.txt"]);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        let head = || git::head_commit_hash(&dir).unwrap();
        let before = head();

        key(&mut app, KeyCode::Char('m'));
        let (text, danger, yes) = question(&app);
        assert!(!danger && yes, "plain question, Yes preselected");
        assert!(text.contains("\"local work\" (Tester)") && text.contains("1 file staged."), "{text}");
        assert!(!text.contains("not your commit"), "{text}");
        // Written the way the other questions write a commit, so the popup
        // colours it as it colours those: hash yellow, author cyan.
        let line = text.lines().find(|line| line.contains("local work")).unwrap();
        let spans = crate::ui::helpers::highlight_question(
            line,
            &Default::default(),
            ratatui::style::Style::default(),
        );
        let colour_of = |what: &str| {
            (spans.iter())
                .find(|span| span.content.as_ref() == what)
                .and_then(|span| span.style.fg)
        };
        assert_eq!(colour_of(&before[..7]), Some(ratatui::style::Color::Yellow), "{spans:?}");
        assert_eq!(colour_of("Tester"), Some(ratatui::style::Color::Cyan), "{spans:?}");
        // Sections are set apart by empty lines.
        assert!(text.contains("?\n\n  ") && text.contains("\n\n1 file staged."), "{text}");
        key(&mut app, KeyCode::Char('n'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(head(), before, "No changes nothing");

        key(&mut app, KeyCode::Char('m'));
        key(&mut app, KeyCode::Enter);
        let after = head();
        assert_ne!(after, before);
        assert!(app.staging.is_none() && matches!(app.mode(), Mode::Normal));
        assert_eq!(git::last_commit(&dir).unwrap().subject, "local work");
        assert!(!git::has_staged_changes(&dir));
        assert!(dir.join("left.txt").exists(), "what was not staged is untouched");
        assert_eq!(std::fs::read_to_string(dir.join("n.txt")).unwrap(), "more\n");
        let said = app.status_message.clone().unwrap();
        assert!(said.contains(&before[..7]) && said.contains(&after[..7]) && said.ends_with("U: undo"), "{said}");
        // Still one commit ahead of the remote, not two.
        assert_eq!(git::count_commits(&dir, &["origin/main..HEAD"]), 1);

        // Undo: the commit as it was, the changes staged again.
        app.request_undo();
        key(&mut app, KeyCode::Enter);
        assert_eq!(head(), before, "{:?}", app.status_message);
        assert!(git::has_staged_changes(&dir));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A commit that is on the remote: a DANGER question, No preselected,
    /// the remote branch named. A merge commit is refused.
    #[test]
    fn fixup_of_a_pushed_commit_is_a_danger_question() {
        use crate::git::refs::testing::run;
        let (mut app, dir) = staged_app("fixup-pushed", "a.txt");
        let before = git::head_commit_hash(&dir).unwrap();
        key(&mut app, KeyCode::Char('m'));
        let (text, danger, yes) = question(&app);
        assert!(danger && !yes, "DANGER, No preselected");
        assert!(text.contains("already on origin/main") && text.contains("force-push"), "{text}");
        // Enter is No.
        key(&mut app, KeyCode::Enter);
        assert_eq!(git::head_commit_hash(&dir).unwrap(), before);
        // -y does not answer a DANGER question.
        app.yes = true;
        key(&mut app, KeyCode::Char('m'));
        assert!(question(&app).1);
        key(&mut app, KeyCode::Char('y'));
        assert_ne!(git::head_commit_hash(&dir).unwrap(), before);
        let said = app.status_message.clone().unwrap();
        assert!(said.contains("origin/main still has the old one: w pushes."), "{said}");

        // The last commit is a merge now: refused, with the way out.
        run(&dir, &["merge", "-q", "--no-ff", "-m", "merge topic", "topic"]);
        std::fs::write(dir.join("a.txt"), "again\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        let merge = git::head_commit_hash(&dir).unwrap();
        key(&mut app, KeyCode::Char('m'));
        let said = app.staging.as_ref().unwrap().status_msg.clone().unwrap();
        assert!(said.contains("is a merge"), "{said}");
        assert_eq!(git::head_commit_hash(&dir).unwrap(), merge);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// In the commit message editor of staging, opened empty: `↑` brings
    /// the message of the last commit made here, `↓` the empty draft back.
    #[test]
    fn arrows_walk_earlier_messages_in_the_empty_commit_editor() {
        use crate::app::editor::history::InputKind;
        let (mut app, dir) = staged_app("editor-history", "a.txt");
        app.interactive = true;
        app.load_input_history();
        app.input_history.add(InputKind::Message, "first one\nwith a body");
        app.input_history.add(InputKind::Message, "second one");
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::EditCommitMessage));
        let text = |app: &App| app.commit_msg_editor.as_ref().unwrap().text();
        assert_eq!(text(&app), "");
        key(&mut app, KeyCode::Up);
        assert_eq!(text(&app), "second one");
        key(&mut app, KeyCode::Up);
        assert_eq!(text(&app), "first one\nwith a body");
        key(&mut app, KeyCode::Down);
        assert_eq!(text(&app), "second one");
        key(&mut app, KeyCode::Down);
        assert_eq!(text(&app), "");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A click on a file in the files pane selects it and shows its diff;
    /// a click under the last file or on the border changes nothing; a
    /// right click selects nothing; in a list scrolled down the file under
    /// the pointer is the one selected. Nothing is staged by a click.
    /// While the history is still being read staging works — files,
    /// diffs, staging, the message editor — and only the commit waits:
    /// `m` at once, `c` / `Enter` when the message is saved, which is kept.
    #[test]
    fn only_the_commit_waits_for_the_history() {
        use crate::git::refs::testing::repo;
        let dir = repo("staging-loading");
        std::fs::write(dir.join("new.txt"), "one\n").unwrap();
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = true;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        let head = git::head_commit_hash(&dir);
        let said = |app: &App| app.staging.as_ref().unwrap().status_msg.clone().unwrap_or_default();
        const WAIT: &str = "History still loading. Wait before committing.";

        // Staging a file needs no history.
        app.handle_staging(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert!(app.staging.as_ref().unwrap().has_staged());
        // `m`: refused at once, no question.
        app.handle_staging(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), WAIT);
        // `c`: the message can be written; saving it is refused and the
        // text stays for when the history is in.
        app.staging.as_mut().unwrap().status_msg = None;
        app.handle_staging(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(matches!(app.mode(), Mode::EditCommitMessage));
        app.commit_msg_editor.as_mut().unwrap().insert_text("written while loading");
        app.commit_editor_confirm();
        assert!(matches!(app.mode(), Mode::Staging), "{:?}", app.mode());
        assert_eq!(said(&app), WAIT);
        assert_eq!(app.staging.as_ref().unwrap().commit_msg, "written while loading");
        assert_eq!(git::head_commit_hash(&dir), head, "nothing was committed");
        // A question answered after a reload began: refused as well.
        assert!(!app.execute_commit("late".into()));
        assert_eq!(git::head_commit_hash(&dir), head);

        // The history is in: the same save asks to commit.
        app.history_loading = false;
        app.request_commit("written while loading".into(), true);
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::Commit { .. }, _)));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A git repository inside the working tree that is no submodule is
    /// the last row of staging and no change anywhere else: no row 0 for
    /// it, nothing to stash. Space on it never stages it as a file; `a`
    /// stages the files and names what it left.
    #[test]
    fn a_nested_repository_is_a_row_of_staging_and_never_staged() {
        use crate::git::StageState::{NestedRepo, Staged, Untracked};
        use crate::git::refs::testing::{repo, run};
        let dir = repo("staging-nested");
        let inner = dir.join("inner");
        std::fs::create_dir(&inner).unwrap();
        run(&inner, &["init", "-q"]);
        std::fs::write(inner.join("x.txt"), "x\n").unwrap();
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let rows = |app: &App| -> Vec<(String, git::StageState)> {
            let staging = app.staging.as_ref().unwrap();
            (staging.files.iter()).map(|f| (f.path.clone(), f.stage_state.clone())).collect()
        };
        let status = |app: &App| app.staging.as_ref().unwrap().status_msg.clone().unwrap_or_default();

        // Only the nested repository: the tree is clean.
        app.apply_repo_snapshot(git::repo_snapshot(&dir).unwrap());
        assert!(app.working_tree.files.is_empty() && !app.working_tree_row_shown());
        assert_eq!(app.working_tree.nested_repos.len(), 1);
        app.enter_staging();
        assert_eq!(rows(&app), [("inner/".to_string(), NestedRepo)], "known before the reading");
        app.finish_staging_reading();
        assert_eq!(rows(&app), [("inner/".to_string(), NestedRepo)]);
        key(&mut app, KeyCode::Char('W'));
        assert_eq!(status(&app), NOTHING_TO_STASH);
        assert!(app.staging.as_ref().unwrap().diff_lines[0].starts_with("inner/ is a git repository"));

        // Space asks to make it a submodule (`submodule.rs`); this one
        // has no commit and is refused.
        key(&mut app, KeyCode::Char(' '));
        assert_eq!(
            app.staging.as_ref().unwrap().refusal.as_deref(),
            Some("inner/ has no commit yet: commit inside it first.")
        );
        app.finish_staging_reading();
        assert_eq!(rows(&app), [("inner/".to_string(), NestedRepo)]);

        std::fs::write(dir.join("n.txt"), "new\n").unwrap();
        key(&mut app, KeyCode::Char('r'));
        app.finish_staging_reading();
        assert_eq!(rows(&app), [("n.txt".to_string(), Untracked), ("inner/".to_string(), NestedRepo)]);
        // An untracked file: `a` asks first.
        key(&mut app, KeyCode::Char('a'));
        key(&mut app, KeyCode::Enter);
        assert_eq!(status(&app), "Staged all files. Left out, a git repository of its own: inner/");
        app.finish_staging_reading();
        assert_eq!(rows(&app), [("n.txt".to_string(), Staged), ("inner/".to_string(), NestedRepo)]);
        let index = String::from_utf8(
            std::process::Command::new("git").arg("-C").arg(&dir).args(["ls-files", "--stage"]).output().unwrap().stdout,
        )
        .unwrap();
        assert!(index.contains("n.txt") && !index.contains("inner"), "{index}");

        // The cursor stayed on the nested row. Space on the file above
        // still toggles it, the row under it stays.
        key(&mut app, KeyCode::Up);
        key(&mut app, KeyCode::Char(' '));
        assert_eq!(rows(&app), [("n.txt".to_string(), Untracked), ("inner/".to_string(), NestedRepo)]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A bare repository has no files to stage: staging opens empty and
    /// says so, instead of waiting for a reading that never comes.
    #[test]
    fn a_bare_repository_has_nothing_to_stage_and_says_so() {
        let dir = crate::git::refs::testing::repo("staging-bare");
        let bare = dir.parent().unwrap().join("origin.git");
        crate::git::refs::testing::run(&dir, &["push", "-q", "origin", "main"]);
        let mut app = App::new(bare, false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_staging();
        assert!(matches!(app.mode(), Mode::Staging));
        let staging = app.staging.as_ref().unwrap();
        assert!(staging.files.is_empty() && !staging.refreshing);
        assert_eq!(
            app.status_message.as_deref(),
            Some("Nothing to stage: this repository has no working tree (it is bare).")
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The staging view with three new files, `na.txt` under the cursor.
    fn app_with_three_new_files(name: &str) -> (App, std::path::PathBuf) {
        let dir = crate::git::refs::testing::repo(name);
        for file in ["na.txt", "nb.txt", "nc.txt"] {
            std::fs::write(dir.join(file), "new\n").unwrap();
        }
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        (app, dir)
    }

    /// A job that stages `na.txt` and does not end, started `secs` ago.
    fn hold_a_stage(app: &mut App, secs: u64) {
        let files = &app.staging.as_ref().unwrap().files;
        let work = StagingWork::Toggle { file: files[0].clone(), below: files.get(1).cloned() };
        app.hold_staging_job(work, std::time::Duration::from_secs(secs));
    }

    /// While a file is staged beside the UI: the status row and the row
    /// of the file say so, what writes the index is refused with one
    /// line, the cursor and the other views are free.
    #[test]
    fn a_running_stage_holds_the_writers_and_nothing_else() {
        use ratatui::{Terminal, backend::TestBackend};
        let (mut app, dir) = app_with_three_new_files("staging-job-runs");
        let press = |app: &mut App, code| app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
        hold_a_stage(&mut app, 3);
        assert_eq!(app.staging_job_note().as_deref(), Some("Staging na.txt\u{2026} 3 s  Esc: stop"));

        let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();
        terminal.draw(|frame| crate::ui::render(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let screen: String = (0..20)
            .map(|y| (0..120).map(|x| buffer[(x, y)].symbol().to_string()).collect::<String>() + "\n")
            .collect();
        assert!(screen.contains("na.txt staging\u{2026}"), "{screen}");
        assert!(screen.contains("nb.txt untracked"), "{screen}");
        assert!(screen.contains("Staging na.txt\u{2026} 3 s  Esc: stop"), "{screen}");

        for code in [KeyCode::Char(' '), KeyCode::Char('a'), KeyCode::Char('A'), KeyCode::Char('c'), KeyCode::Char('m'), KeyCode::Char('W'), KeyCode::Enter] {
            assert!(!press(&mut app, code));
            let staging = app.staging.as_ref().unwrap();
            assert_eq!(staging.refusal.as_deref(), Some("Staging na.txt: wait, or Esc to stop."), "{code:?}");
            assert!(matches!(app.mode(), Mode::Staging), "{code:?}");
            assert!(app.staging_job.is_some(), "{code:?}");
        }
        assert!(!git::has_staged_changes(&dir));

        // Moving is free, and takes the line about the key before away.
        press(&mut app, KeyCode::Down);
        let staging = app.staging.as_ref().unwrap();
        assert_eq!(staging.selected_file().unwrap().path, "nb.txt");
        assert_eq!(staging.refusal, None);

        // Another view opens; the job goes on. There a popup that ends
        // in a change takes no answer but Esc.
        press(&mut app, KeyCode::Char('1'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(app.staging_job.is_some());
        assert_eq!(
            app.staging_job_note().as_deref(),
            Some("Staging na.txt\u{2026} 3 s  (4: staging, Esc there stops it)")
        );
        app.nav.push(Mode::Confirm(ConfirmAction::Quit, true));
        assert!(!press(&mut app, KeyCode::Enter));
        assert!(matches!(app.mode(), Mode::Confirm(..)));
        assert_eq!(app.status_message.as_deref(), Some("Staging na.txt: wait for it."));
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));

        // q: held back once, with what it would mean; the second quits
        // and takes the job with it.
        assert!(!press(&mut app, KeyCode::Char('q')));
        assert_eq!(
            app.status_message.as_deref(),
            Some("Staging na.txt: q again to quit, the file stays unstaged.")
        );
        assert!(press(&mut app, KeyCode::Char('q')));
        assert!(app.staging_job.is_none());
        assert!(!dir.join(".git/index.lock").exists());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `Esc` stops a stage that runs: the view stays, the file is not
    /// staged, and the next Space stages as ever. A job younger than a
    /// moment says nothing in the status row.
    #[test]
    fn esc_stops_a_running_stage_and_stays_in_the_view() {
        let (mut app, dir) = app_with_three_new_files("staging-job-esc");
        let press = |app: &mut App, code| app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
        hold_a_stage(&mut app, 0);
        assert_eq!(app.staging_job_note(), None);
        press(&mut app, KeyCode::Esc);
        assert!(app.staging_job.is_none());
        assert!(matches!(app.mode(), Mode::Staging));
        let staging = app.staging.as_ref().unwrap();
        assert_eq!(staging.status_msg.as_deref(), Some("Staging stopped: na.txt is not staged."));
        assert!(!git::has_staged_changes(&dir));

        press(&mut app, KeyCode::Char(' '));
        let staging = app.staging.as_ref().unwrap();
        assert_eq!(staging.status_msg, None);
        assert_eq!(staging.selected_file().unwrap().path, "nb.txt", "the row that was under it");
        assert!(staging.files.iter().any(|f| f.path == "na.txt" && f.stage_state == git::StageState::Staged));
        // No job: Esc leaves the view, as it did.
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// How a job lands: the cursor follows the file only when it was
    /// left on it; an error of git is said; with the view closed the
    /// result is said in the view that is open.
    #[test]
    fn a_stage_lands_where_the_user_is_by_then() {
        let (mut app, dir) = app_with_three_new_files("staging-job-lands");
        let files = app.staging.as_ref().unwrap().files.clone();
        let stage = |n: usize| StagingWork::Toggle { file: files[n].clone(), below: files.get(n + 1).cloned() };

        // The cursor was moved to nc.txt while na.txt was staged.
        app.staging.as_mut().unwrap().select_by(&dir, isize::MAX);
        app.staging_job_ended(&stage(0), Ok(()));
        let staging = app.staging.as_ref().unwrap();
        assert_eq!(staging.selected_file().unwrap().path, "nc.txt");
        assert_eq!(staging.files[0].stage_state, git::StageState::Staged);

        // The file is gone when Space is pressed: git says so.
        std::fs::remove_file(dir.join("nb.txt")).unwrap();
        app.start_staging_job(stage(1));
        let said = app.staging.as_ref().unwrap().status_msg.clone().unwrap();
        assert!(said.starts_with("Error:") && said.contains("nb.txt"), "{said}");

        // Staging is left; the job ends in the commit list.
        app.staging = None;
        app.nav.pop();
        app.start_staging_job(stage(2));
        assert_eq!(app.status_message.as_deref(), Some("Staged nc.txt."));
        assert!(git::has_staged_changes(&dir));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The file list: `/` finds a file, `z` lists only those found, and
    /// the menu of a file stages it as `Space` does.
    #[test]
    fn a_file_is_found_in_the_file_list_and_staged_from_its_menu() {
        use crate::app::models::ContextMenuAction;
        use crate::git::refs::testing::repo;
        use ratatui::layout::Rect;
        let dir = repo("staging-file-find");
        for n in 0..30 {
            std::fs::write(dir.join(format!("file{n:02}.txt")), format!("content {n}\n")).unwrap();
        }
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 120, 20))));
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        let press = |app: &mut App, code| app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
        let selected = |app: &App| app.staging.as_ref().unwrap().selected_file().unwrap().path.clone();

        press(&mut app, KeyCode::Char('/'));
        for letter in "file1".chars() {
            press(&mut app, KeyCode::Char(letter));
        }
        assert_eq!(selected(&app), "file10.txt");
        assert!(!app.staging.as_ref().unwrap().has_staged(), "the letters are text, not keys");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('z'));
        press(&mut app, KeyCode::Down);
        assert_eq!(selected(&app), "file11.txt");
        press(&mut app, KeyCode::End);
        assert_eq!(selected(&app), "file19.txt", "the last one listed");
        press(&mut app, KeyCode::Home);
        assert_eq!(selected(&app), "file10.txt");

        press(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_mut().unwrap();
        assert!(!menu.actions.contains(&ContextMenuAction::ShowOnlyFile));
        assert!(menu.actions.contains(&ContextMenuAction::OpenInEditor), "the file is on disk");
        // All the changes, staged and not: asked of git; nothing staged yet.
        assert!(menu.actions.contains(&ContextMenuAction::CopyUnstagedDiff));
        menu.selected = menu.actions.iter().position(|entry| *entry == ContextMenuAction::CopyStagedDiff).unwrap();
        app.execute_context_menu_action();
        assert_eq!(app.status_message.as_deref(), Some("No staged changes to copy."));
        press(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_mut().unwrap();
        menu.selected = menu.actions.iter().position(|entry| *entry == ContextMenuAction::StageFile).unwrap();
        app.execute_context_menu_action();
        assert!(git::changes_patch(&dir, true).unwrap().contains("file10.txt"));
        // The diff of a row the pane does not show: read from git.
        app.open_file_menu(1, 1, Some(3));
        let other = app.menu_file.clone().expect("a file row");
        assert_ne!(other.path, selected(&app));
        assert!(other.staging_row.is_some());
        let menu = app.context_menu.as_mut().unwrap();
        menu.selected = menu.actions.iter().position(|entry| *entry == ContextMenuAction::CopyFileDiff).unwrap();
        app.execute_context_menu_action();
        let said = app.status_message.clone().unwrap_or_default();
        assert!(said.contains(&format!("the diff of {}", other.path)) || said.contains("unavailable"), "{said}");
        let staging = app.staging.as_ref().unwrap();
        let staged: Vec<&str> = (staging.files.iter())
            .filter(|file| file.stage_state == git::StageState::Staged)
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(staged, ["file10.txt"]);
        crate::app::layout::TEST_SCREEN.with(|area| area.set(None));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn a_click_on_a_file_selects_it() {
        use crate::git::refs::testing::repo;
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::layout::Rect;
        let dir = repo("staging-click");
        for n in 0..30 {
            std::fs::write(dir.join(format!("file{n:02}.txt")), format!("content {n}\n")).unwrap();
        }
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 120, 20))));
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        let (files, diff, _) = app.staging_regions().unwrap();
        let mouse = |app: &mut App, kind, column, row| {
            app.handle_mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE });
        };
        let left = MouseEventKind::Down(MouseButton::Left);
        let selected = |app: &App| {
            let staging = app.staging.as_ref().unwrap();
            staging.files[staging.list_state.selected().unwrap()].path.clone()
        };
        let diff_of = |app: &App| app.staging.as_ref().unwrap().diff_lines.join("\n");
        assert_eq!(selected(&app), "file00.txt");

        // The fourth row of the pane (the first one is under the border).
        mouse(&mut app, left, files.x + 5, files.y + 1 + 3);
        assert_eq!(selected(&app), "file03.txt");
        assert!(diff_of(&app).contains("content 3"), "{}", diff_of(&app));
        assert_eq!(app.staging.as_ref().unwrap().focus, StagingFocus::FileList);
        assert!(!app.staging.as_ref().unwrap().has_staged(), "a click stages nothing");

        // The border, and a right click: the selection stays.
        mouse(&mut app, left, files.x + 5, files.y);
        mouse(&mut app, MouseEventKind::Down(MouseButton::Right), files.x + 5, files.y + 1);
        assert_eq!(selected(&app), "file03.txt");
        // The right click opened the menu of the file under it.
        assert_eq!(app.menu_file.as_ref().map(|file| file.path.as_str()), Some("file00.txt"));
        assert!(app.context_menu.take().is_some());
        // A click in the diff pane moves the focus, not the selection.
        mouse(&mut app, left, diff.x + 5, diff.y + 2);
        assert_eq!(app.staging.as_ref().unwrap().focus, StagingFocus::Diff);
        assert_eq!(selected(&app), "file03.txt");

        // A double click on a file stages it, as Space does (Enter would
        // commit); a third click is a first one again.
        mouse(&mut app, left, files.x + 5, files.y + 1 + 3);
        assert!(!app.staging.as_ref().unwrap().has_staged(), "one click stages nothing");
        mouse(&mut app, left, files.x + 5, files.y + 1 + 3);
        assert!(app.staging.as_ref().unwrap().has_staged(), "the double click stages");
        assert!(matches!(app.mode(), Mode::Staging), "no commit is started");
        let staged = |app: &App| -> Vec<String> {
            let files = &app.staging.as_ref().unwrap().files;
            files
                .iter()
                .filter(|file| file.stage_state == crate::git::StageState::Staged)
                .map(|file| file.path.clone())
                .collect()
        };
        assert_eq!(staged(&app), ["file03.txt"]);
        let pointed = selected(&app);
        // The third click lands on whatever row is there now: it selects,
        // and toggles nothing.
        mouse(&mut app, left, files.x + 5, files.y + 1 + 3);
        assert_eq!(staged(&app), ["file03.txt"], "a third click toggles nothing: {pointed}");

        // Scrolled down: the row under the pointer counts from the first
        // one that is drawn.
        *app.staging.as_mut().unwrap().list_state.offset_mut() = 10;
        mouse(&mut app, left, files.x + 5, files.y + 1 + 2);
        assert_eq!(selected(&app), "file12.txt");

        // Fewer files than rows: a click under the last one changes nothing.
        let staging = app.staging.as_mut().unwrap();
        staging.files.truncate(2);
        *staging.list_state.offset_mut() = 0;
        staging.list_state.select(Some(1));
        mouse(&mut app, left, files.x + 5, files.y + 1 + 6);
        assert_eq!(app.staging.as_ref().unwrap().list_state.selected(), Some(1));
        crate::app::layout::TEST_SCREEN.with(|area| area.set(None));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `commit_mode: "fixup"`: Enter asks the fixup question; `c` opens
    /// the message editor for a new commit with either setting.
    #[test]
    fn enter_follows_commit_mode_and_c_makes_a_new_commit() {
        let (mut app, dir) = staged_app("fixup-mode", "a.txt");
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::EditCommitMessage), "new: the editor");
        app.nav.pop();
        app.settings.resolved.commit_mode = Some("fixup".into());
        key(&mut app, KeyCode::Enter);
        assert!(question(&app).0.contains("into the last commit"));
        key(&mut app, KeyCode::Char('n'));
        key(&mut app, KeyCode::Char('c'));
        assert!(matches!(app.mode(), Mode::EditCommitMessage), "c: a new commit");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Space toggles the file and moves to the one that was under it:
    /// three Spaces stage three files; on the last row it stays there.
    #[test]
    fn space_toggles_and_moves_to_the_next_file() {
        let dir = std::env::temp_dir().join(format!("ghh-staging-space-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git2::Repository::init(&dir).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(name), "x\n").unwrap();
        }
        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        let space = |app: &mut App| {
            app.handle_staging(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        };
        let selected = |app: &App| {
            let file = app.staging.as_ref().unwrap().selected_file().unwrap();
            (file.path.clone(), file.stage_state.clone())
        };
        let staged = |app: &App| {
            let files = &app.staging.as_ref().unwrap().files;
            files
                .iter()
                .filter(|f| f.stage_state == git::StageState::Staged)
                .count()
        };

        space(&mut app);
        assert_eq!(selected(&app), ("b.txt".into(), git::StageState::Untracked));
        space(&mut app);
        assert_eq!(selected(&app), ("c.txt".into(), git::StageState::Untracked));
        assert_eq!(staged(&app), 2);
        // Last row: c.txt is staged and moves up; the cursor stays last.
        space(&mut app);
        assert_eq!(staged(&app), 3);
        assert_eq!(selected(&app), ("c.txt".into(), git::StageState::Staged));

        // Unstaging from the top: a.txt drops under the staged ones, the
        // cursor goes to b.txt, which was under it.
        app.staging.as_mut().unwrap().list_state.select(Some(0));
        space(&mut app);
        assert_eq!(selected(&app), ("b.txt".into(), git::StageState::Staged));
        assert_eq!(staged(&app), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The screen opens with the list the app already has, reads nothing
    /// on the way, and the background reading then puts it right.
    #[test]
    fn opens_from_the_last_reading_and_refreshes_in_the_background() {
        let dir = std::env::temp_dir().join(format!("ghh-staging-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git2::Repository::init(&dir).unwrap();
        std::fs::write(dir.join("real.txt"), "1\n2\n").unwrap();
        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        // What the last reading knew: a file that is gone by now.
        let known = git::FileStatus {
            path: "old.txt".into(),
            stage_state: git::StageState::Untracked,
            status_char: '?',
        };
        app.working_tree.files = vec![known.clone()];

        app.enter_staging();
        let staging = app.staging.as_ref().unwrap();
        assert_eq!(staging.files, [known], "the known list, at once");
        assert!(staging.refreshing && !staging.stats_known);

        app.finish_staging_reading();
        let staging = app.staging.as_ref().unwrap();
        assert_eq!(staging.files, git::load_status(&dir).unwrap());
        assert_eq!(staging.selected_file().unwrap().path, "real.txt");
        assert!(!staging.refreshing && staging.stats_known);
        assert_eq!(staging.unstaged_stats.lines_inserted, 2);

        // r reads again; the commit asks the index, not the list: a list
        // that says "staged" while nothing is commits nothing.
        app.handle_staging(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(app.staging.as_ref().unwrap().refreshing);
        app.finish_staging_reading();
        app.staging.as_mut().unwrap().files[0].stage_state = git::StageState::Staged;
        app.execute_commit("message".into());
        let staging = app.staging.as_ref().expect("still on the staging screen");
        assert_eq!(staging.status_msg.as_deref(), Some("Nothing staged to commit."));
        assert!(git2::Repository::open(&dir).unwrap().head().is_err(), "no commit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The list moved without a reading is the list git has, for every
    /// way a file can sit in one group or in both.
    #[test]
    fn a_toggled_file_lands_where_git_puts_it() {
        let dir = std::env::temp_dir().join(format!("ghh-staging-toggle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = git2::Repository::init(&dir).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        let add = |name: &str| {
            let mut index = repo.index().unwrap();
            index.add_path(std::path::Path::new(name)).unwrap();
            index.write().unwrap();
        };
        for name in ["both.txt", "gone.txt", "mod.txt"] {
            write(name, "1\n");
            add(name);
        }
        let sig = git2::Signature::new("t", "t@t", &git2::Time::new(1_000_000, 0)).unwrap();
        let tree = repo
            .find_tree(repo.index().unwrap().write_tree().unwrap())
            .unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "c0", &tree, &[])
            .unwrap();
        // both.txt: staged and edited again; gone.txt: deleted; mod.txt:
        // edited; new.txt: staged as new and edited again; fresh.txt: new;
        // lost.txt: staged as new, then deleted.
        // Every edit changes the size: an edit of the same size within
        // one timestamp tick of the file system (a few milliseconds, only
        // a test is that fast) is one no `git status` can see by stat.
        write("both.txt", "22\n");
        add("both.txt");
        write("both.txt", "333\n");
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        write("mod.txt", "22\n");
        write("new.txt", "1\n");
        add("new.txt");
        write("new.txt", "22\n");
        write("fresh.txt", "1\n");
        write("lost.txt", "1\n");
        add("lost.txt");
        std::fs::remove_file(dir.join("lost.txt")).unwrap();

        let mut staging = StagingState::new(&dir).unwrap();
        // Every entry there is, toggled and toggled back where it can be.
        for round in 0..2 {
            for file in git::load_status(&dir).unwrap() {
                let Some(now) = staging.files.iter().find(|f| **f == file).cloned() else {
                    continue; // merged into another entry by an earlier toggle
                };
                assert!(staging.toggle_file(&dir, &now), "{now:?}");
                assert_eq!(
                    staging.files,
                    git::load_status(&dir).unwrap(),
                    "round {round}, after toggling {now:?}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A staged or unstaged file keeps the selection, wherever its group
    /// put it; the list is moved without a reading and is what git has.
    #[test]
    fn selection_follows_a_file_into_its_new_group() {
        let dir = std::env::temp_dir().join(format!("ghh-staging-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git2::Repository::init(&dir).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(name), "x\n").unwrap();
        }
        let mut staging = StagingState::new(&dir).unwrap();
        staging.list_state.select(Some(2));
        let file = staging.selected_file().cloned().unwrap();
        assert_eq!(file.path, "c.txt");

        assert!(staging.toggle_file(&dir, &file));
        let order: Vec<&str> = staging.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(order, ["c.txt", "a.txt", "b.txt"], "staged group first");
        let selected = staging.selected_file().cloned().unwrap();
        assert_eq!(selected.path, "c.txt");
        assert_eq!(selected.stage_state, git::StageState::Staged);

        assert!(staging.toggle_file(&dir, &selected));
        assert_eq!(staging.files, git::load_status(&dir).unwrap(), "as git has it");
        assert_eq!(staging.selected_file().unwrap().path, "c.txt");
        assert_eq!(staging.list_state.selected(), Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Enter opens the message editor from the file list and the diff when
    /// something is staged; with nothing staged it says so. Tab moves
    /// between the two panes only.
    #[test]
    fn enter_opens_the_message_editor_when_something_is_staged() {
        let dir = std::env::temp_dir().join(format!("ghh-staging-editor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git2::Repository::init(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "x\n").unwrap();
        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        let press = |app: &mut App, code| {
            app.handle_staging(KeyEvent::new(code, KeyModifiers::NONE));
        };
        let focus = |app: &App| app.staging.as_ref().unwrap().focus;

        press(&mut app, KeyCode::Enter);
        assert!(*app.mode() == Mode::Staging, "nothing staged: no editor");
        assert_eq!(
            app.staging.as_ref().unwrap().status_msg.as_deref(),
            Some(NOTHING_STAGED)
        );

        press(&mut app, KeyCode::Char(' '));
        assert!(app.staging.as_ref().unwrap().has_staged());
        press(&mut app, KeyCode::Enter);
        assert!(*app.mode() == Mode::EditCommitMessage, "from the file list");
        app.discard_commit_message_editor();

        press(&mut app, KeyCode::Tab);
        assert!(focus(&app) == StagingFocus::Diff);
        press(&mut app, KeyCode::Enter);
        assert!(*app.mode() == Mode::EditCommitMessage, "from the diff");
        app.discard_commit_message_editor();
        press(&mut app, KeyCode::Tab);
        assert!(focus(&app) == StagingFocus::FileList, "two panes to cycle");

        // The pane and its keys are gone: `c` and letters do nothing.
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Char('x'));
        assert!(focus(&app) == StagingFocus::FileList);
        assert_eq!(app.staging.as_ref().unwrap().commit_msg, "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// PgDn/PgUp (and p/P, g/G) move the file selection by pages and stop
    /// at the ends; in the diff pane they scroll, j/k by one line.
    #[test]
    fn page_keys_work_in_the_file_list_and_the_diff() {
        use ratatui::{Terminal, backend::TestBackend};
        let dir = std::env::temp_dir().join(format!("ghh-staging-pages-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git2::Repository::init(&dir).unwrap();
        for i in 0..40 {
            let body: String = (0..300).map(|line| format!("line {line}\n")).collect();
            std::fs::write(dir.join(format!("f{i:02}.txt")), body).unwrap();
        }
        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        let press = |app: &mut App, code| {
            app.handle_staging(KeyEvent::new(code, KeyModifiers::NONE));
        };
        let row = |app: &App| app.staging.as_ref().unwrap().list_state.selected().unwrap();

        press(&mut app, KeyCode::PageDown);
        let page = row(&app);
        assert!(page > 1, "PgDn moves more than one row: {page}");
        press(&mut app, KeyCode::Char('p'));
        assert_eq!(row(&app), (page * 2).min(39));
        press(&mut app, KeyCode::PageUp);
        press(&mut app, KeyCode::Char('P'));
        press(&mut app, KeyCode::PageUp);
        assert_eq!(row(&app), 0, "stops at the first file");
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(row(&app), 39);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(row(&app), 39, "stops at the last file");
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(row(&app), 0);

        // Diff pane: one line per j, a page per PgDn, and the end stop.
        press(&mut app, KeyCode::Tab);
        let scroll = |app: &App| app.staging.as_ref().unwrap().diff_scroll;
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(scroll(&app), 1);
        press(&mut app, KeyCode::PageDown);
        assert!(scroll(&app) > 2);
        // Backspace is Esc: in the diff back to the file list, in the file
        // list out of the screen.
        press(&mut app, KeyCode::Backspace);
        assert!(app.staging.as_ref().unwrap().focus == StagingFocus::FileList);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('G'));
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal
            .draw(|frame| crate::ui::render(frame, &mut app))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let screen: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(screen.contains("+line 299") && screen.contains("+line 280"));
        assert!(scroll(&app) < 300, "stopped at the end: {}", scroll(&app));

        press(&mut app, KeyCode::BackTab);
        press(&mut app, KeyCode::Backspace);
        assert!(app.staging.is_none() && *app.mode() == Mode::Normal);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An outside change keeps the cursor on the same file, not on the same
    /// row, and the diff scroll while that file stays selected.
    #[test]
    fn outside_change_keeps_the_cursor_on_its_file() {
        let dir = std::env::temp_dir().join(format!("ghh-staging-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git2::Repository::init(&dir).unwrap();
        for name in ["b.txt", "c.txt"] {
            std::fs::write(dir.join(name), "x\n").unwrap();
        }
        let mut staging = StagingState::new(&dir).unwrap();
        staging.select_by(&dir, 1);
        staging.diff_scroll = 4;
        let path = |s: &StagingState| s.selected_file().map(|f| f.path.clone());
        assert_eq!(path(&staging).as_deref(), Some("c.txt"));

        // Nothing changed: nothing moves, the diff is not loaded again.
        let same = staging.files.clone();
        staging.diff_lines = vec!["kept".into()];
        staging.hunks.clear();
        staging.apply_outside_change(&dir, same, Default::default(), false);
        assert_eq!((staging.diff_lines.len(), staging.diff_scroll), (1, 4));

        // A file appears above the cursor: the cursor goes down with c.txt.
        std::fs::write(dir.join("a.txt"), "x\n").unwrap();
        let files = git::load_status(&dir).unwrap();
        staging.apply_outside_change(&dir, files, Default::default(), true);
        assert_eq!(staging.files.len(), 3);
        assert_eq!(path(&staging).as_deref(), Some("c.txt"));
        assert_eq!(staging.diff_scroll, 4, "same file: scroll kept");
        assert_ne!(
            staging.diff_lines,
            vec!["kept".to_string()],
            "diff reloaded"
        );

        // The selected file goes away: the cursor stays on a valid row and
        // the scroll starts over for the other file.
        std::fs::remove_file(dir.join("c.txt")).unwrap();
        let files = git::load_status(&dir).unwrap();
        staging.apply_outside_change(&dir, files, Default::default(), true);
        assert_eq!(path(&staging).as_deref(), Some("b.txt"));
        assert_eq!(staging.diff_scroll, 0);

        // Everything gone: empty list, no selection.
        staging.apply_outside_change(&dir, Vec::new(), Default::default(), true);
        assert!(staging.selected_file().is_none() && staging.diff_lines.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── Keys and guards, on the test repository with its remote ─────────

    use crate::git::refs::testing::{commit, repo, run};
    use std::path::{Path, PathBuf};

    /// Staging opened with the key on a repository the test prepared,
    /// its background reading landed.
    fn open(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        key(&mut app, KeyCode::Char('4'));
        assert!(matches!(app.mode(), Mode::Staging), "{:?}", app.status_message);
        app.finish_staging_reading();
        app
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Ctrl + a letter.
    fn ctrl(app: &mut App, c: char) {
        app.process_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            key(app, KeyCode::Char(c));
        }
    }

    /// What the staging screen says under its panes.
    fn said(app: &App) -> String {
        let staging = app.staging.as_ref().expect("staging is open");
        staging.status_msg.clone().unwrap_or_default()
    }

    /// Path and group of every row of the file list.
    fn states(app: &App) -> Vec<(String, git::StageState)> {
        let files = &app.staging.as_ref().unwrap().files;
        files.iter().map(|f| (f.path.clone(), f.stage_state.clone())).collect()
    }

    /// Hash of the last commit.
    fn head(dir: &Path) -> String {
        git::head_commit_hash(dir).unwrap()
    }

    /// A commit made from staging is recorded: `U` takes it back and
    /// leaves its changes staged. Not while another commit is on top; a
    /// commit that was pushed is taken back here only, and the question
    /// says that the remote keeps it.
    #[test]
    fn u_takes_a_commit_back_and_leaves_its_changes_staged() {
        use crate::app::features::undo::UndoAction;
        let dir = dirty("staging-commit-undo");
        let mut app = open(&dir);
        let before = head(&dir);
        run(&dir, &["add", "a.txt"]);
        app.execute_commit("change a".into());
        let made = head(&dir);
        assert_ne!(made, before, "{:?}", app.status_message);
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(
            entry.action,
            UndoAction::Committed {
                branch: "main".into(),
                before: before.clone(),
                after: made.clone(),
            }
        );
        assert_eq!(entry.action.title(), format!("Committed {} on main", &made[..7]));
        assert_eq!(entry.action.blocked(&dir), None);

        run(&dir, &["commit", "-q", "--allow-empty", "-m", "on top"]);
        let why = entry.action.blocked(&dir).unwrap();
        assert!(why.contains("main has moved since the commit"), "{why}");
        run(&dir, &["reset", "-q", "--soft", "HEAD~1"]);

        run(&dir, &["push", "-q", "-u", "origin", "main"]);
        app.request_undo();
        let (text, danger, yes) = question(&app);
        assert!(!danger && yes);
        assert!(text.contains("origin/main has the commit and keeps it:"), "{text}");
        assert!(text.contains("the changes of the commit are staged"), "{text}");
        key(&mut app, KeyCode::Enter);
        assert_eq!(head(&dir), before, "{:?}", app.status_message);
        assert!(git::has_staged_changes(&dir));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed\n");
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// A stash made from staging is recorded: `U` pops it. One of the
    /// staged changes alone comes back staged. A stash that left the list
    /// meanwhile cannot be popped, and the entry says so.
    #[test]
    fn u_pops_a_stash_made_from_staging() {
        let dir = dirty("staging-stash-undo");
        let mut app = open(&dir);
        let undo = |app: &mut App| {
            app.request_undo();
            key(app, KeyCode::Enter);
        };
        run(&dir, &["add", "a.txt"]);
        app.execute_stash("half", StashWhat::Staged);
        assert!(!git::has_staged_changes(&dir));
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(entry.action.title(), "Stashed staged changes \"half\"");
        undo(&mut app);
        assert!(git::has_staged_changes(&dir), "staged again: {:?}", app.status_message);
        assert_eq!(app.staging.as_ref().unwrap().status_msg, None, "the line of the undo is not hidden");
        assert!(app.status_message.as_deref().is_some_and(|said| said.starts_with("Undone: ")));
        assert!(stashes(&dir).is_empty());
        assert_eq!(app.undo.len(), 0);

        app.execute_stash("all", StashWhat::Changes);
        assert_ne!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed\n");
        assert_eq!(app.undo.last().unwrap().action.title(), "Stashed \"all\"");
        undo(&mut app);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed\n");
        assert!(stashes(&dir).is_empty());

        app.execute_stash("gone", StashWhat::Changes);
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(entry.action.blocked(&dir), None);
        run(&dir, &["stash", "drop", "-q"]);
        let why = entry.action.blocked(&dir).unwrap();
        assert!(why.contains("no longer in the stash list"), "{why}");
        cleanup(&dir);
    }

    /// A repository with one changed file, one deleted and one new.
    fn dirty(name: &str) -> PathBuf {
        let dir = repo(name);
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        std::fs::write(dir.join("n.txt"), "new\n").unwrap();
        dir
    }

    /// `a` with an untracked file asks; "everything" stages every file,
    /// `A` unstages every one; the list on screen follows once the
    /// reading is in, and no file is touched.
    #[test]
    fn a_stages_every_file_and_capital_a_unstages_them() {
        use git::StageState::{Staged, Unstaged, Untracked};
        let dir = dirty("staging-all");
        let mut app = open(&dir);
        let before = [
            ("a.txt".to_string(), Unstaged),
            ("b.txt".to_string(), Unstaged),
            ("n.txt".to_string(), Untracked),
        ];
        assert_eq!(states(&app), before);
        assert!(!app.staging.as_ref().unwrap().has_staged());

        key(&mut app, KeyCode::Char('a'));
        assert!(matches!(app.mode(), Mode::RefChoice) && !git::has_staged_changes(&dir), "asked first");
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Staging));
        assert!(app.staging.as_ref().unwrap().refreshing, "read again in the background");
        app.finish_staging_reading();
        assert!(states(&app).iter().all(|(_, state)| *state == Staged), "{:?}", states(&app));
        assert_eq!(states(&app).len(), 3);
        assert!(git::has_staged_changes(&dir) && app.staging.as_ref().unwrap().has_staged());
        assert_eq!(said(&app), "");
        let staging = app.staging.as_ref().unwrap();
        assert!(staging.stats_known);
        assert_eq!(staging.staged_stats.files_added, 1, "n.txt");
        assert_eq!(staging.staged_stats.files_deleted, 1, "b.txt");

        key(&mut app, KeyCode::Char('A'));
        app.finish_staging_reading();
        assert_eq!(states(&app), before);
        assert!(!git::has_staged_changes(&dir));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed\n");
        assert!(dir.join("n.txt").exists() && !dir.join("b.txt").exists());
        // With nothing staged, Enter and c ask for no message.
        for code in [KeyCode::Enter, KeyCode::Char('c')] {
            app.staging.as_mut().unwrap().status_msg = None;
            key(&mut app, code);
            assert!(matches!(app.mode(), Mode::Staging), "{code:?}");
            assert_eq!(said(&app), NOTHING_STAGED);
        }
        cleanup(&dir);
    }

    /// `a` never stages an untracked file without asking. The first
    /// answer, the selected one, stages only what git knows; with only
    /// untracked files left `a` asks again, and `Esc` stages nothing.
    #[test]
    fn a_asks_before_untracked_files_and_stages_the_changed_ones_alone() {
        use git::StageState::{Staged, Untracked};
        let dir = dirty("staging-ask");
        let mut app = open(&dir);
        key(&mut app, KeyCode::Char('a'));
        let asked = app.ref_choice.clone().expect("asked");
        assert_eq!(asked.title, "Stage all");
        assert_eq!(asked.lines, ["Not staged: 2 changed files and 1 untracked file."]);
        let labels: Vec<&str> = asked.options.iter().map(|option| option.label.as_str()).collect();
        assert_eq!(labels, ["Stage the 2 changed files", "Stage everything, 3 files", "Cancel"]);
        assert_eq!(asked.selected, 0);
        assert_eq!(asked.options[0].help, ["The untracked file stays as it is."]);
        assert!(!git::has_staged_changes(&dir), "nothing before the answer");

        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), "Staged the changed files. 1 untracked file is not staged.");
        app.finish_staging_reading();
        assert_eq!(
            states(&app),
            [("a.txt".to_string(), Staged), ("b.txt".to_string(), Staged), ("n.txt".to_string(), Untracked)]
        );

        // Only the untracked file is left: still a question.
        key(&mut app, KeyCode::Char('a'));
        let asked = app.ref_choice.clone().expect("asked again");
        assert_eq!(asked.lines, ["Not staged: 1 untracked file. No changed file."]);
        assert_eq!(asked.options[0].label, "Stage n.txt");
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Staging));
        app.finish_staging_reading();
        assert_eq!(states(&app)[2], ("n.txt".to_string(), Untracked));

        // With the keys in the diff `a` does nothing, as before.
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Char('a'));
        assert!(matches!(app.mode(), Mode::Staging) && app.ref_choice.is_none());
        cleanup(&dir);
    }

    /// Without untracked files there is nothing to ask: `a` stages at
    /// once.
    #[test]
    fn a_stages_at_once_when_no_file_is_untracked() {
        let dir = repo("staging-no-ask");
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        let mut app = open(&dir);
        key(&mut app, KeyCode::Char('a'));
        assert!(matches!(app.mode(), Mode::Staging) && app.ref_choice.is_none());
        app.finish_staging_reading();
        assert!(states(&app).iter().all(|(_, state)| *state == git::StageState::Staged), "{:?}", states(&app));
        assert_eq!(states(&app).len(), 2);
        cleanup(&dir);
    }

    /// The numbers of the question are files, not rows: a folder that
    /// is one row of the list counts every file in it, and the folder
    /// that holds most of them is named.
    #[test]
    fn the_question_counts_the_files_of_untracked_folders() {
        use git::StageState::{NestedRepo, Staged, Unstaged, Untracked};
        let file = |path: String, stage_state| git::FileStatus { path, stage_state, status_char: '?' };
        let mut files = vec![
            file("src/a.rs".into(), Unstaged),
            file("src/b.rs".into(), Unstaged),
            file("src/c.rs".into(), Staged),
            file("notes.txt".into(), Untracked),
            file("docs/new.md".into(), Untracked),
            file("inner/".into(), NestedRepo),
        ];
        files.extend((0..5000).map(|n| file(format!("build/obj/o{n}.o"), Untracked)));
        let asked = stage_all_question(&files, None).unwrap();
        assert_eq!(asked.lines, ["Not staged: 2 changed files and 5,002 untracked files."]);
        assert_eq!(asked.options[0].help, ["The 5,002 untracked files stay as they are."]);
        assert_eq!(asked.options[1].label, "Stage everything, 5,004 files");
        assert_eq!(
            asked.options[1].help,
            ["The untracked files go along: 5,000 of the 5,002 are in build/.", "Taken back with A (unstage all)."]
        );
        assert_eq!(
            asked.options[1].action,
            ChoiceAction::StageAll { below: None, untracked: true },
            "the first one: {:?}",
            asked.options[0].action
        );
        assert_eq!(asked.options[0].action, ChoiceAction::StageAll { below: None, untracked: false });

        // Inside the folder: its files only, and the folder below it.
        let inside = stage_all_question(&files, Some("build/")).unwrap();
        assert_eq!(inside.lines, ["Not staged in build/: 5,000 untracked files."]);
        assert_eq!(
            inside.options[0].help,
            ["All 5,000 are in build/obj/.", "Taken back with A (unstage all in the folder)."]
        );
        assert_eq!(inside.options.len(), 2, "one answer and Cancel");

        // No folder holds more than half: none is named.
        files.truncate(6);
        let asked = stage_all_question(&files, None).unwrap();
        assert_eq!(asked.options[1].help[0], "The untracked files go along.");
        // No untracked file: no question.
        files.retain(|file| file.stage_state != Untracked);
        assert_eq!(stage_all_question(&files, None), None);
    }

    /// The whole way of a commit with the keys: Space stages, Enter opens
    /// the editor, Ctrl+S asks (Yes preselected, the message shown), No
    /// commits nothing and keeps the message for the next try, Yes makes
    /// the commit of the staged file only and goes back to the list.
    #[test]
    fn a_commit_is_asked_about_and_holds_only_what_is_staged() {
        let dir = dirty("staging-commit");
        let mut app = open(&dir);
        let before = head(&dir);
        key(&mut app, KeyCode::Char(' ')); // a.txt
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::EditCommitMessage));
        type_text(&mut app, "change a");
        ctrl(&mut app, 's');
        let Mode::Confirm(action @ ConfirmAction::Commit { .. }, yes) = app.mode().clone() else {
            panic!("no question: {:?} {}", app.mode(), said(&app));
        };
        assert!(yes && !action.is_dangerous(), "plain question, Yes preselected");
        assert_eq!(action.prompt_lines(), ["Create a new commit?", "Message: \"change a\""]);
        // A message with a body is named by its first line.
        let long = ConfirmAction::Commit { msg: "change a\n\nand why".into() };
        assert_eq!(long.prompt_lines(), ["Create a new commit?", "Message: \"change a\""]);

        key(&mut app, KeyCode::Char('n'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(head(&dir), before, "No commits nothing");
        assert!(git::has_staged_changes(&dir), "and unstages nothing");
        assert_eq!(app.staging.as_ref().unwrap().commit_msg, "change a");

        // The message is there again; a second line is typed under it.
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.commit_msg_editor.as_ref().unwrap().text(), "change a");
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "and why");
        ctrl(&mut app, 's');
        key(&mut app, KeyCode::Enter); // Yes
        assert!(app.staging.is_none() && matches!(app.mode(), Mode::Normal));
        assert_eq!(app.status_message.as_deref(), Some("Committed successfully. U: undo"));
        assert_eq!(git::ref_hash(&dir, "HEAD~1"), Some(before));
        assert_eq!(git::last_commit(&dir).unwrap().subject, "change a");
        let files = git::files_between(&dir, "HEAD~1", "HEAD");
        assert_eq!(files, ["a.txt"], "only what was staged");
        assert_eq!(app.commits.first().map(|c| c.message.as_str()), Some("change a"), "the list has it");
        // The rest is still uncommitted, and no message is left over.
        key(&mut app, KeyCode::Char('4'));
        app.finish_staging_reading();
        assert_eq!(states(&app).len(), 2);
        assert_eq!(app.staging.as_ref().unwrap().commit_msg, "");
        cleanup(&dir);
    }

    /// What stops a commit before any question: no message, nothing
    /// staged, a merge in progress. With `-y` the question is skipped,
    /// the checks are not.
    #[test]
    fn a_commit_is_refused_without_a_message_or_during_a_merge() {
        let dir = dirty("staging-guards");
        run(&dir, &["add", "a.txt"]);
        let mut app = open(&dir);
        let before = head(&dir);

        // An empty message, through the editor.
        key(&mut app, KeyCode::Enter);
        ctrl(&mut app, 's');
        assert!(matches!(app.mode(), Mode::Staging), "the editor is closed, nothing asked");
        assert_eq!(said(&app), "Commit message is empty.");
        assert!(!app.request_commit(String::new(), true));
        assert!(!app.request_commit("message".into(), false));
        assert_eq!(said(&app), "Nothing staged to commit.");
        assert!(matches!(app.mode(), Mode::Staging));

        // `-y`: no question, but still no commit of nothing.
        app.yes = true;
        assert!(!app.request_commit(String::new(), true));
        assert_eq!(said(&app), "Commit message is empty.");
        assert_eq!(head(&dir), before);
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "without asking");
        ctrl(&mut app, 's');
        assert!(matches!(app.mode(), Mode::Normal), "{:?}", app.mode());
        assert_eq!(git::last_commit(&dir).unwrap().subject, "without asking");
        app.yes = false;

        // A merge stopped on a conflict: no commit and no fixup from here.
        run(&dir, &["checkout", "-q", "--", "b.txt"]);
        std::fs::remove_file(dir.join("n.txt")).unwrap();
        commit(&dir, "t.txt", "main writes t");
        let merge = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["merge", "topic"])
            .output()
            .unwrap();
        assert!(!merge.status.success(), "conflict expected");
        std::fs::write(dir.join("a.txt"), "during the merge\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        let during = head(&dir);
        key(&mut app, KeyCode::Char('4'));
        app.finish_staging_reading();
        assert!(!app.request_commit("message".into(), true));
        assert_eq!(said(&app), "A merge is in progress: no commit from here. Finish or abort it first.");
        assert!(matches!(app.mode(), Mode::Staging), "nothing asked");
        app.staging.as_mut().unwrap().status_msg = None;
        key(&mut app, KeyCode::Char('m'));
        assert!(matches!(app.mode(), Mode::Staging), "nothing asked");
        assert_eq!(said(&app), "A merge is in progress: no commit from here. Finish or abort it first.");
        assert_eq!(head(&dir), during);
        assert_eq!(git::operation_in_progress(&dir), Some("merge"), "the merge is still open");
        cleanup(&dir);
    }

    /// Esc in the message editor: a typed message is not thrown away
    /// without a question (No preselected); an untouched one closes at
    /// once. Leaving staging keeps a message that was not committed.
    #[test]
    fn a_typed_message_is_not_lost_without_a_question() {
        let dir = dirty("staging-draft");
        run(&dir, &["add", "a.txt"]);
        let mut app = open(&dir);
        let text = |app: &App| app.commit_msg_editor.as_ref().map(|editor| editor.text());

        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Esc); // out of typing
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Staging), "nothing typed: closed");
        assert_eq!(text(&app), None);

        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "half a thought");
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Esc);
        let Mode::Confirm(action @ ConfirmAction::DiscardStagingMessageEditor, yes) = app.mode().clone()
        else {
            panic!("no question: {:?}", app.mode());
        };
        assert!(!yes, "No preselected");
        assert_eq!(action.prompt_lines()[0], "Discard commit message changes?");
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::EditCommitMessage), "Enter is No");
        assert_eq!(text(&app).as_deref(), Some("half a thought"));
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Char('y'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(text(&app), None);
        assert_eq!(app.staging.as_ref().unwrap().commit_msg, "", "discarded");

        // Submitted but not confirmed, then staging is left: it is kept.
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "kept for later");
        ctrl(&mut app, 's');
        key(&mut app, KeyCode::Char('n'));
        key(&mut app, KeyCode::Esc);
        assert!(app.staging.is_none() && matches!(app.mode(), Mode::Normal));
        assert_eq!(app.commit_draft_memo, "kept for later");
        key(&mut app, KeyCode::Char('s'));
        assert_eq!(app.staging.as_ref().unwrap().commit_msg, "kept for later");
        assert_eq!(app.commit_draft_memo, "", "handed to the screen");
        app.finish_staging_reading();
        key(&mut app, KeyCode::Enter);
        assert_eq!(text(&app).as_deref(), Some("kept for later"));
        assert!(git::has_staged_changes(&dir), "nothing was committed on the way");
        cleanup(&dir);
    }

    /// `m` where there is nothing to do it with: nothing staged, or no
    /// commit yet. Said under the panes, nothing asked.
    #[test]
    fn a_fixup_needs_something_staged_and_a_commit_to_put_it_into() {
        let dir = dirty("fixup-nothing");
        let mut app = open(&dir);
        let before = head(&dir);
        key(&mut app, KeyCode::Char('m'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), NOTHING_STAGED);
        assert_eq!(head(&dir), before);
        cleanup(&dir);

        let empty = std::env::temp_dir().join(format!("ghh-fixup-unborn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&empty);
        std::fs::create_dir_all(&empty).unwrap();
        run(&empty, &["init", "-q", "-b", "main"]);
        std::fs::write(empty.join("a.txt"), "first\n").unwrap();
        run(&empty, &["add", "a.txt"]);
        let mut app = App::new(empty.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.staging = Some(StagingState::new(&empty).unwrap());
        app.nav.push(Mode::Staging);
        key(&mut app, KeyCode::Char('m'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), "There is no commit to put the changes into: c makes the first one.");
        assert!(git::has_staged_changes(&empty));
        let _ = std::fs::remove_dir_all(&empty);
    }

    /// The fixup question says what is known about the commit: on a
    /// branch that tracks nothing it cannot tell whether it is pushed;
    /// somebody else's commit is said so. On a detached HEAD the fixup is
    /// recorded too: `U` puts HEAD back and leaves the changes staged.
    #[test]
    fn the_fixup_question_says_what_is_known_about_the_commit() {
        let dir = repo("fixup-question");
        run(&dir, &["checkout", "-q", "done"]);
        run(&dir, &["commit", "-q", "--allow-empty", "--author=Other <o@o>", "-m", "theirs"]);
        std::fs::write(dir.join("a.txt"), "for the fixup\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        let mut app = open(&dir);
        key(&mut app, KeyCode::Char('m'));
        let (text, danger, yes) = question(&app);
        assert!(!danger && yes, "not known to be pushed: a plain question");
        assert!(text.contains("\"theirs\" (Other)"), "{text}");
        assert!(text.contains(", not your commit"), "{text}");
        assert!(text.contains("Not known whether it is pushed: no upstream."), "{text}");
        assert!(text.contains("The commit keeps its message, gets a new hash."), "{text}");
        assert!(text.contains("U can undo this."), "{text}");
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Staging));

        run(&dir, &["checkout", "-q", "--detach"]);
        let before = head(&dir);
        key(&mut app, KeyCode::Char('m'));
        let (text, danger, _) = question(&app);
        assert!(!danger);
        assert!(!text.contains("no undo"), "{text}");
        assert!(text.contains("U can undo this."), "{text}");
        key(&mut app, KeyCode::Char('y'));
        let after = head(&dir);
        assert_ne!(after, before);
        let status = app.status_message.clone().unwrap();
        assert!(status.starts_with("Staged changes put into the last commit:"), "{status}");
        assert!(status.contains("U: undo"), "{status}");
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(
            entry.action.title(),
            format!("Put staged changes into {} on a detached HEAD", &after[..7])
        );
        // U: HEAD on the commit as it was, still detached, the changes staged.
        app.request_undo();
        key(&mut app, KeyCode::Enter);
        assert_eq!(head(&dir), before, "{:?}", app.status_message);
        assert_eq!(git::current_branch(&dir), None);
        assert!(git::has_staged_changes(&dir));
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// The last commit changed while the fixup question was open: Yes
    /// does nothing and says so; the changes stay staged. With `-y` a
    /// plain fixup is not asked about.
    #[test]
    fn a_fixup_is_not_put_into_another_commit_than_the_one_asked_about() {
        let dir = repo("fixup-moved");
        commit(&dir, "n.txt", "local work");
        std::fs::write(dir.join("n.txt"), "more\n").unwrap();
        run(&dir, &["add", "n.txt"]);
        let mut app = open(&dir);
        key(&mut app, KeyCode::Char('m'));
        assert!(question(&app).0.contains("\"local work\""));
        // The branch is moved in a shell meanwhile (the index is left alone).
        let tip = head(&dir);
        run(&dir, &["update-ref", "refs/heads/main", "HEAD~1"]);
        let moved = head(&dir);
        assert_ne!(moved, tip);
        key(&mut app, KeyCode::Char('y'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), "The last commit changed since the question. Nothing done.");
        assert_eq!(head(&dir), moved);
        assert!(git::has_staged_changes(&dir));
        assert_eq!(app.undo.len(), 0);

        // -y: a plain fixup runs at once, and is recorded for undo.
        run(&dir, &["update-ref", "refs/heads/main", &tip]);
        app.yes = true;
        key(&mut app, KeyCode::Char('m'));
        assert!(matches!(app.mode(), Mode::Normal), "{:?} {:?}", app.mode(), app.status_message);
        assert_ne!(head(&dir), tip);
        assert_eq!(git::last_commit(&dir).unwrap().subject, "local work");
        let entry = app.undo.last().unwrap().clone();
        assert!(
            matches!(&entry.action, crate::app::features::undo::UndoAction::Amended { branch, before, after, .. }
                if branch == "main" && *before == tip && *after == head(&dir)),
            "{:?}",
            entry.action
        );
        cleanup(&dir);
    }

    /// What the stash list says of each stash, newest first.
    fn stashes(dir: &Path) -> Vec<String> {
        let entries = git::list_stashes(dir).unwrap();
        entries.into_iter().map(|entry| entry.message).collect()
    }

    /// The answers of the open stash popup, top to bottom.
    fn stash_answers(app: &App) -> Vec<String> {
        let popup = app.ref_choice.as_ref().expect("the stash popup");
        popup.options.iter().map(|option| option.label.clone()).collect()
    }

    /// The second answer takes the new files that are not staged too,
    /// and `U` brings them back with the rest.
    #[test]
    fn the_new_files_go_into_the_stash_when_asked() {
        let dir = dirty("staging-stash-new");
        let mut app = open(&dir);
        key(&mut app, KeyCode::Char('W'));
        assert_eq!(
            stash_answers(&app),
            ["Stash all changes", "Stash all changes and new files", "Stash only a.txt", "Cancel"]
        );
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        assert_eq!(said(&app), "Stashed with new files: ghh: stash of main. S shows the stashes. U: undo");
        assert!(!dir.join("n.txt").exists() && dir.join("b.txt").exists());
        app.finish_staging_reading();
        assert!(states(&app).is_empty());

        app.request_undo();
        key(&mut app, KeyCode::Enter);
        assert!(dir.join("n.txt").exists() && !dir.join("b.txt").exists(), "{:?}", app.status_message);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed\n");
        assert!(stashes(&dir).is_empty());
        cleanup(&dir);
    }

    /// The answer for the row under the cursor stashes that file alone,
    /// a new one too; what else is staged stays staged. The menu of the
    /// file opens the popup on that answer. A file with a staged and an
    /// unstaged part goes whole, and the popup says so.
    #[test]
    fn one_file_is_stashed_alone() {
        use git::StageState::{Staged, Unstaged, Untracked};
        let dir = dirty("staging-stash-one");
        run(&dir, &["rm", "-q", "--cached", "b.txt"]);
        let mut app = open(&dir);
        assert_eq!(
            states(&app),
            [("b.txt".to_string(), Staged), ("a.txt".to_string(), Unstaged), ("n.txt".to_string(), Untracked)]
        );
        // The menu of a.txt, the second row.
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_mut().expect("the menu of the file");
        menu.selected = menu.actions.iter().position(|entry| *entry == crate::app::models::ContextMenuAction::StashFile).unwrap();
        key(&mut app, KeyCode::Enter);
        let popup = app.ref_choice.clone().expect("the stash popup");
        assert_eq!(popup.options[popup.selected].label, "Stash only a.txt");
        assert!(!popup.lines.iter().any(|line| line.starts_with("Only the file")));
        type_text(&mut app, "one");
        key(&mut app, KeyCode::Enter);
        assert_eq!(said(&app), "Stashed a.txt: one. S shows the stashes. U: undo");
        assert_ne!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed\n");
        app.finish_staging_reading();
        assert_eq!(states(&app), [("b.txt".to_string(), Staged), ("n.txt".to_string(), Untracked)]);

        // The new file, with the key: the answer is there, not preselected.
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Char('W'));
        assert_eq!(app.ref_choice.as_ref().unwrap().selected, 0);
        let only = stash_answers(&app).iter().position(|answer| answer == "Stash only n.txt").unwrap();
        for _ in 0..only {
            key(&mut app, KeyCode::Down);
        }
        key(&mut app, KeyCode::Enter);
        assert!(!dir.join("n.txt").exists(), "{}", said(&app));
        app.finish_staging_reading();
        assert_eq!(states(&app), [("b.txt".to_string(), Staged)]);
        assert_eq!(stashes(&dir).len(), 2);

        // U brings the new file back, U again the changes of a.txt.
        for _ in 0..2 {
            app.request_undo();
            key(&mut app, KeyCode::Enter);
        }
        assert!(dir.join("n.txt").exists() && stashes(&dir).is_empty(), "{:?}", app.status_message);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed\n");

        // Staged and changed again: two rows, one path.
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "changed twice\n").unwrap();
        key(&mut app, KeyCode::Char('r'));
        app.finish_staging_reading();
        key(&mut app, KeyCode::Char('g'));
        key(&mut app, KeyCode::Char('W'));
        let popup = app.ref_choice.clone().unwrap();
        assert!(popup.lines.iter().any(|line| line == "Only the file: its staged and not staged changes."));
        key(&mut app, KeyCode::Esc);
        app.execute_stash("both", StashWhat::Path("a.txt".into()));
        app.finish_staging_reading();
        assert_eq!(states(&app), [("b.txt".to_string(), Staged), ("n.txt".to_string(), Untracked)]);
        cleanup(&dir);
    }

    /// `W` in the commit list and in the stashes view opens the same
    /// popup, without an answer for one file; the line about it is on
    /// the status line, and the stashes view shows the new stash.
    #[test]
    fn capital_w_stashes_from_the_commit_list_and_the_stashes_view() {
        let dir = dirty("stash-outside");
        let mut app = open(&dir);
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
        key(&mut app, KeyCode::Char('W'));
        assert_eq!(stash_answers(&app), ["Stash all changes", "Stash all changes and new files", "Cancel"]);
        type_text(&mut app, "from the list");
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(
            app.status_message.as_deref(),
            Some("Stashed: from the list. S shows the stashes. U: undo")
        );
        assert!(dir.join("n.txt").exists() && dir.join("b.txt").exists());

        // Nothing but the new file is left.
        key(&mut app, KeyCode::Char('S'));
        key(&mut app, KeyCode::Char('W'));
        assert_eq!(stash_answers(&app), ["Stash all changes and new files", "Cancel"]);
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Stash));
        assert!(!dir.join("n.txt").exists());
        let view = app.stash.as_ref().unwrap();
        assert_eq!(view.entries.len(), 2);
        assert_eq!(view.list_state.selected(), Some(0));
        assert!(view.entries[0].message.ends_with("ghh: stash of main"), "{:?}", view.entries[0]);

        key(&mut app, KeyCode::Char('W'));
        assert!(matches!(app.mode(), Mode::Stash));
        assert_eq!(app.status_message.as_deref(), Some(NOTHING_TO_STASH));
        cleanup(&dir);
    }

    /// `W` asks for a name and stashes the staged and unstaged changes, as
    /// `git stash` does: a new file stays unless it is staged. Staging
    /// stays open and says so. Cancel and Esc stash nothing.
    #[test]
    fn capital_w_stashes_everything_under_the_typed_name() {
        let dir = dirty("staging-stash");
        run(&dir, &["add", "a.txt"]);
        let mut app = open(&dir);

        key(&mut app, KeyCode::Char('W'));
        assert!(matches!(app.mode(), Mode::RefChoice), "{:?}", app.mode());
        let popup = app.ref_choice.clone().unwrap();
        assert_eq!(popup.title, "Stash changes");
        assert!(popup.lines.iter().any(|line| line == "Without a name: ghh: stash of main"));
        // A name is not a commit message: no history proposes one.
        assert!(crate::app::features::input_history::kind_of(&popup).is_none());
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Staging));
        key(&mut app, KeyCode::Char('W'));
        // All, with new files, staged only, the file alone, Cancel.
        for _ in 0..4 {
            key(&mut app, KeyCode::Down);
        }
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Staging), "Cancel");
        assert!(stashes(&dir).is_empty() && dir.join("n.txt").exists());

        // From the diff pane too. Letters are the name, W among them.
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Char('W'));
        type_text(&mut app, "Work on the parser");
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), "Stashed: Work on the parser. S shows the stashes. U: undo");
        assert_eq!(stashes(&dir).len(), 1);
        assert!(stashes(&dir)[0].ends_with("Work on the parser"), "{:?}", stashes(&dir));
        assert!(dir.join("n.txt").exists(), "a new file that is not staged stays");
        assert!(dir.join("b.txt").exists(), "the deleted file is back");
        assert!(!git::has_staged_changes(&dir));
        app.finish_staging_reading();
        assert_eq!(states(&app), [("n.txt".to_string(), git::StageState::Untracked)]);

        // Only the new file left: a plain stash has nothing to take,
        // and is not offered.
        key(&mut app, KeyCode::Char('W'));
        assert_eq!(stash_answers(&app), ["Stash all changes and new files", "Stash only n.txt", "Cancel"]);
        key(&mut app, KeyCode::Esc);
        assert_eq!(stashes(&dir).len(), 1);

        // Staged, the new file goes into the stash. (Tab: back to the
        // file list, where Space stages.)
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Char(' '));
        app.finish_staging_reading();
        key(&mut app, KeyCode::Char('W'));
        key(&mut app, KeyCode::Enter);
        assert_eq!(stashes(&dir).len(), 2, "{}", said(&app));
        assert!(!dir.join("n.txt").exists(), "the staged new file is in the stash");
        app.finish_staging_reading();
        assert!(states(&app).is_empty());

        // Nothing left.
        key(&mut app, KeyCode::Char('W'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), NOTHING_TO_STASH);
        assert_eq!(stashes(&dir).len(), 2);
        cleanup(&dir);
    }

    /// No name typed: the stash is named after the branch. While a merge
    /// is open nothing is stashed.
    #[test]
    fn a_stash_without_a_name_is_named_after_the_branch_and_waits_for_a_merge() {
        let dir = dirty("staging-stash-plain");
        let mut app = open(&dir);
        key(&mut app, KeyCode::Char('W'));
        key(&mut app, KeyCode::Enter);
        assert_eq!(said(&app), "Stashed: ghh: stash of main. S shows the stashes. U: undo");
        assert!(stashes(&dir)[0].ends_with("ghh: stash of main"), "{:?}", stashes(&dir));

        // A merge that stops on a conflict.
        commit(&dir, "a.txt", "main side");
        run(&dir, &["checkout", "-q", "-b", "other", "HEAD~1"]);
        commit(&dir, "a.txt", "other side");
        let merged = std::process::Command::new("git")
            .args(["merge", "-q", "main"])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(!merged.status.success(), "the merge has a conflict");
        let mut app = open(&dir);
        key(&mut app, KeyCode::Char('W'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), "A merge is in progress: no stash from here. Finish or abort it first.");
        assert_eq!(stashes(&dir).len(), 1);
        cleanup(&dir);
    }

    /// The second answer of the stash popup takes only what is staged:
    /// the rest of the working tree stays. With nothing staged the answer
    /// is not offered.
    #[test]
    fn only_the_staged_changes_are_stashed_when_asked() {
        use git::StageState::{Unstaged, Untracked};
        let dir = dirty("staging-stash-staged");
        let mut app = open(&dir);
        key(&mut app, KeyCode::Char('W'));
        assert!(!stash_answers(&app).contains(&"Stash staged changes only".to_string()));
        key(&mut app, KeyCode::Esc);

        run(&dir, &["add", "a.txt"]);
        key(&mut app, KeyCode::Char('r'));
        app.finish_staging_reading();
        key(&mut app, KeyCode::Char('W'));
        assert_eq!(
            stash_answers(&app),
            [
                "Stash all changes",
                "Stash all changes and new files",
                "Stash staged changes only",
                "Stash only a.txt",
                "Cancel"
            ]
        );
        assert_eq!(app.ref_choice.as_ref().unwrap().selected, 0, "all is the default");
        type_text(&mut app, "half");
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        assert_eq!(said(&app), "Stashed staged changes: half. S shows the stashes. U: undo");
        assert!(stashes(&dir)[0].ends_with("half"), "{:?}", stashes(&dir));
        assert!(!git::has_staged_changes(&dir));
        assert_ne!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "changed\n", "a.txt is in the stash");
        assert!(dir.join("n.txt").exists() && !dir.join("b.txt").exists(), "the rest is untouched");
        app.finish_staging_reading();
        assert_eq!(
            states(&app),
            [("b.txt".to_string(), Unstaged), ("n.txt".to_string(), Untracked)]
        );
        cleanup(&dir);
    }

    /// A file with staged and unstaged changes in the same lines: git
    /// cannot stash the staged ones alone. A popup shows what git said,
    /// and nothing is changed: no stash is left, the changes stay staged.
    #[test]
    fn a_staged_stash_git_refuses_is_explained_and_leaves_no_stash() {
        let dir = repo("staging-stash-refused");
        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "not staged, same line\n").unwrap();
        let mut app = open(&dir);
        key(&mut app, KeyCode::Char('W'));
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);

        let popup = app.ref_choice.clone().expect("the error popup");
        assert!(matches!(app.mode(), Mode::RefChoice));
        assert_eq!(popup.title, "Staged changes not stashed");
        let text = popup.lines.join("\n");
        assert!(text.starts_with("A file has staged and unstaged changes in the same lines:"), "{text}");
        assert!(text.contains("\n\ngit refused:\n") && text.ends_with("Nothing was changed."), "{text}");
        // A git too old for `--staged` cannot be run here: its words are.
        assert_eq!(
            stash_refusal_reason("error: unknown option `staged'\nusage: git stash list"),
            ["This git cannot stash only staged changes (needs 2.35)."]
        );
        assert!(stash_refusal_reason("fatal: unable to write new index file").is_empty());
        assert!(text.contains("patch does not apply"), "git's own words: {text}");
        assert!(popup.input.is_none() && popup.options.len() == 1 && popup.options[0].label == "OK");
        assert!(stashes(&dir).is_empty(), "the stash git made on the way is gone");
        assert!(git::has_staged_changes(&dir));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "not staged, same line\n");

        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), "Error: not stashed, nothing changed.");
        cleanup(&dir);
    }

    // ── Untracked folders: one row, gone into, left again ───────────────

    /// A repository with new files in a folder git knows nothing of
    /// (`new/`, four files, two levels of folders in it), in a folder
    /// with a tracked file (`lib/`), and one beside them. Staging open,
    /// nothing set: the folders folded, as the default is.
    fn with_folders(name: &str) -> (App, PathBuf) {
        let dir = repo(name);
        std::fs::create_dir_all(dir.join("new/sub/deep")).unwrap();
        std::fs::create_dir_all(dir.join("lib/gen")).unwrap();
        commit(&dir, "lib/t.txt", "tracked in lib");
        for file in ["new/a.txt", "new/b.txt", "new/sub/c.txt", "new/sub/deep/d.txt", "lib/n.txt", "lib/gen/x.txt", "loose.txt"] {
            std::fs::write(dir.join(file), format!("{file}\n")).unwrap();
        }
        let app = open(&dir);
        (app, dir)
    }

    /// The paths of the rows.
    fn paths(app: &App) -> Vec<String> {
        states(app).into_iter().map(|(path, _)| path).collect()
    }

    fn picked(app: &App) -> (String, git::StageState) {
        let file = app.staging.as_ref().unwrap().selected_file().unwrap();
        (file.path.clone(), file.stage_state.clone())
    }

    fn folder(app: &App) -> Option<String> {
        app.staging.as_ref().unwrap().folder().map(String::from)
    }

    /// Put the cursor on the row of `path`.
    fn pick(app: &mut App, path: &str) {
        let row = paths(app).iter().position(|listed| listed == path).unwrap_or_else(|| panic!("no row {path}"));
        let staging = app.staging.as_mut().unwrap();
        let from = staging.list_state.selected().unwrap_or(0);
        let repo_path = app.repo_path.clone();
        staging.select_by(&repo_path, row as isize - from as isize);
    }

    /// Nothing set: the folders git knows no file of are one row each, as
    /// `git status` names them. `\` lists every file, and folds again; it
    /// is the setting. The cursor stays with its file: on the first file
    /// of its folder, then on the row of that folder.
    #[test]
    fn untracked_folders_are_one_row_until_backslash_lists_every_file() {
        use git::StageState::{Untracked, UntrackedDir};
        let (mut app, dir) = with_folders("staging-fold");
        assert_eq!(app.settings.resolved.staging_untracked, None, "the default");
        // `lib/` has a tracked file: its new file is listed alone, the
        // folder in it that has none is one row.
        assert_eq!(paths(&app), ["lib/gen/", "lib/n.txt", "loose.txt", "new/"]);
        pick(&mut app, "new/");
        let staging = app.staging.as_ref().unwrap();
        assert_eq!(staging.files_in.get("new/"), Some(&4));
        let shown = staging.diff_lines.join("\n");
        assert!(shown.starts_with("Untracked folder new/: 4 files"), "{shown}");
        assert!(shown.contains("  sub/deep/d.txt"), "{shown}");
        // The tree is still seven files: only the list folds.
        assert_eq!(staging.changes().count(), 7);

        key(&mut app, KeyCode::Char('\\'));
        assert_eq!(app.settings.resolved.staging_untracked.as_deref(), Some("files"));
        assert_eq!(paths(&app).len(), 7, "every file: {:?}", paths(&app));
        assert_eq!(picked(&app), ("new/a.txt".to_string(), Untracked));
        pick(&mut app, "new/b.txt");

        key(&mut app, KeyCode::Char('\\'));
        assert!(app.folds_untracked());
        assert_eq!(paths(&app), ["lib/gen/", "lib/n.txt", "loose.txt", "new/"]);
        assert_eq!(picked(&app), ("new/".to_string(), UntrackedDir));
        cleanup(&dir);
    }

    /// Enter on the row of a folder shows only that folder; Esc and
    /// Backspace come back one level, with the cursor on the folder
    /// left; from the top level they leave the view.
    #[test]
    fn enter_goes_into_a_folder_and_esc_comes_back_up() {
        use git::StageState::UntrackedDir;
        let (mut app, dir) = with_folders("staging-folder-in");
        pick(&mut app, "new/");
        key(&mut app, KeyCode::Enter);
        assert_eq!(folder(&app).as_deref(), Some("new/"));
        assert_eq!(paths(&app), ["new/a.txt", "new/b.txt", "new/sub/"]);
        assert_eq!(picked(&app).0, "new/a.txt", "the first row");
        assert!(app.staging.as_ref().unwrap().diff_lines.join("\n").contains("new/a.txt"));

        pick(&mut app, "new/sub/");
        key(&mut app, KeyCode::Enter);
        assert_eq!(folder(&app).as_deref(), Some("new/sub/"));
        assert_eq!(paths(&app), ["new/sub/c.txt", "new/sub/deep/"]);

        key(&mut app, KeyCode::Esc);
        assert_eq!(folder(&app).as_deref(), Some("new/"));
        assert_eq!(picked(&app), ("new/sub/".to_string(), UntrackedDir));
        key(&mut app, KeyCode::Backspace);
        assert_eq!(folder(&app), None);
        assert_eq!(picked(&app), ("new/".to_string(), UntrackedDir));
        assert!(matches!(app.mode(), Mode::Staging));
        key(&mut app, KeyCode::Esc);
        assert!(!matches!(app.mode(), Mode::Staging), "from the top level Esc leaves");
        cleanup(&dir);
    }

    /// A file staged inside a folder stays in sight there, staged. Git
    /// then knows a file of the folder: at the top level its other
    /// files are rows of their own, the folders in it still fold. Enter
    /// on a file is the commit, inside a folder too.
    #[test]
    fn a_file_staged_inside_a_folder_stays_listed_there() {
        use git::StageState::{Staged, Untracked, UntrackedDir};
        let (mut app, dir) = with_folders("staging-folder-stage");
        pick(&mut app, "new/");
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Char(' '));
        let inside = [
            ("new/a.txt".to_string(), Staged),
            ("new/b.txt".to_string(), Untracked),
            ("new/sub/".to_string(), UntrackedDir),
        ];
        assert_eq!(states(&app), inside, "known at once");
        app.finish_staging_reading();
        assert_eq!(states(&app), inside, "and by the reading");
        assert_eq!(folder(&app).as_deref(), Some("new/"));

        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::EditCommitMessage), "Enter on a file commits");
        app.discard_commit_message_editor();
        assert!(matches!(app.mode(), Mode::Staging));

        key(&mut app, KeyCode::Esc);
        assert_eq!(folder(&app), None);
        assert_eq!(paths(&app), ["new/a.txt", "lib/gen/", "lib/n.txt", "loose.txt", "new/b.txt", "new/sub/"]);
        assert_eq!(picked(&app).0, "new/a.txt", "the folder is no row: its first file");
        cleanup(&dir);
    }

    /// Space on the row of a folder stages everything in it.
    #[test]
    fn space_on_a_folder_row_stages_the_folder() {
        use git::StageState::Staged;
        let (mut app, dir) = with_folders("staging-folder-space");
        pick(&mut app, "new/");
        key(&mut app, KeyCode::Char(' '));
        let staged = |app: &App| -> Vec<String> {
            (states(app).into_iter()).filter(|(_, state)| *state == Staged).map(|(path, _)| path).collect()
        };
        let all = ["new/a.txt", "new/b.txt", "new/sub/c.txt", "new/sub/deep/d.txt"];
        assert_eq!(staged(&app), all, "known at once");
        app.finish_staging_reading();
        assert_eq!(staged(&app), all);
        assert_eq!(paths(&app)[4..], ["lib/gen/", "lib/n.txt", "loose.txt"], "the rest as it was");
        cleanup(&dir);
    }

    /// Inside a folder `a` and `A` are for that folder alone: what is
    /// outside stays as it is, staged or not.
    #[test]
    fn stage_all_inside_a_folder_is_for_that_folder_only() {
        use git::StageState::{Staged, Untracked};
        let (mut app, dir) = with_folders("staging-folder-all");
        let state_of = |app: &App, path: &str| {
            let staging = app.staging.as_ref().unwrap();
            staging.all_files.iter().find(|file| file.path == path).map(|file| file.stage_state.clone())
        };
        pick(&mut app, "lib/n.txt");
        key(&mut app, KeyCode::Char(' '));
        app.finish_staging_reading();
        pick(&mut app, "new/");
        key(&mut app, KeyCode::Enter);

        key(&mut app, KeyCode::Char('a'));
        let asked = app.ref_choice.clone().expect("untracked files: asked");
        assert_eq!(asked.title, "Stage all in new/");
        assert_eq!(asked.lines, ["Not staged in new/: 4 untracked files."]);
        assert_eq!(asked.options[0].label, "Stage the 4 untracked files");
        assert_eq!(asked.options[0].help, ["Taken back with A (unstage all in the folder)."], "no folder has most");
        key(&mut app, KeyCode::Enter);
        assert_eq!(said(&app), "Staged all in new/.");
        app.finish_staging_reading();
        assert_eq!(folder(&app).as_deref(), Some("new/"), "still in the folder");
        assert!(states(&app).iter().all(|(_, state)| *state == Staged), "{:?}", states(&app));
        assert_eq!(paths(&app).len(), 4);
        assert_eq!(state_of(&app, "loose.txt"), Some(Untracked), "outside: not staged");

        key(&mut app, KeyCode::Char('A'));
        assert_eq!(said(&app), "Unstaged all in new/.");
        app.finish_staging_reading();
        assert_eq!(state_of(&app, "lib/n.txt"), Some(Staged), "outside: still staged");
        assert_eq!(state_of(&app, "new/a.txt"), Some(Untracked));
        assert_eq!(folder(&app).as_deref(), Some("new/"));
        cleanup(&dir);
    }

    /// The folder the list stands in is gone at the next reading: the
    /// list is in the one above. A job that runs is stopped by Esc
    /// before Esc leaves a folder.
    #[test]
    fn a_folder_that_is_gone_is_left_and_esc_stops_a_job_first() {
        let (mut app, dir) = with_folders("staging-folder-gone");
        pick(&mut app, "new/");
        key(&mut app, KeyCode::Enter);
        pick(&mut app, "new/sub/");
        key(&mut app, KeyCode::Enter);

        app.hold_staging_job(StagingWork::StageAll(None), std::time::Duration::from_secs(1));
        key(&mut app, KeyCode::Esc);
        assert!(app.staging_job.is_none(), "stopped");
        assert_eq!(folder(&app).as_deref(), Some("new/sub/"), "and nothing else");
        app.finish_staging_reading();

        std::fs::remove_dir_all(dir.join("new/sub")).unwrap();
        key(&mut app, KeyCode::Char('r'));
        app.finish_staging_reading();
        assert_eq!(folder(&app).as_deref(), Some("new/"));
        assert_eq!(paths(&app), ["new/a.txt", "new/b.txt"]);
        cleanup(&dir);
    }

    /// A double click on the row of a folder goes into it, as Enter
    /// does. The menu of the row has the same two ways and none that
    /// needs a file; inside a folder every menu has the way back up.
    #[test]
    fn a_folder_row_is_opened_by_a_double_click_and_from_its_menu() {
        use crate::app::models::ContextMenuAction::{
            CopyFileName, CopyFilePath, FindFileInHistory, FolderUp, OpenFolder, OpenInEditor, StageFile,
        };
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::layout::Rect;
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 120, 20))));
        let (mut app, dir) = with_folders("staging-folder-click");
        let (files, ..) = app.staging_regions().unwrap();
        let click = |app: &mut App, row: u16| {
            let kind = MouseEventKind::Down(MouseButton::Left);
            app.handle_mouse(MouseEvent { kind, column: files.x + 5, row: files.y + 1 + row, modifiers: KeyModifiers::NONE });
        };
        // `new/` is the fourth row.
        click(&mut app, 3);
        assert_eq!(picked(&app).0, "new/");
        click(&mut app, 3);
        assert_eq!(folder(&app).as_deref(), Some("new/"), "the double click went in");
        assert!(!app.staging.as_ref().unwrap().has_staged(), "and staged nothing");

        pick(&mut app, "new/sub/");
        key(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_mut().unwrap();
        for entry in [CopyFilePath, OpenFolder, StageFile, FolderUp] {
            assert!(menu.actions.contains(&entry), "{entry:?} in {:?}", menu.actions);
        }
        for entry in [CopyFileName, FindFileInHistory, OpenInEditor] {
            assert!(!menu.actions.contains(&entry), "{entry:?}: a folder is no file");
        }
        menu.selected = menu.actions.iter().position(|entry| *entry == OpenFolder).unwrap();
        app.execute_context_menu_action();
        assert_eq!(folder(&app).as_deref(), Some("new/sub/"));

        key(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_mut().unwrap();
        assert!(!menu.actions.contains(&OpenFolder), "a file: nothing to open");
        menu.selected = menu.actions.iter().position(|entry| *entry == FolderUp).unwrap();
        app.execute_context_menu_action();
        assert_eq!(folder(&app).as_deref(), Some("new/"));
        crate::app::layout::TEST_SCREEN.with(|area| area.set(None));
        cleanup(&dir);
    }

    /// `x` throws away the unstaged changes of the file under the cursor,
    /// `X` of every file. Both ask first, as DANGER with No selected;
    /// what is staged and new files stay; `U` brings the changes back.
    #[test]
    fn x_discards_what_is_not_staged_after_a_danger_question_and_u_undoes_it() {
        let dir = dirty("discard-keys");
        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "staged\nnot staged\n").unwrap();
        let mut app = open(&dir);
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
        let refusal = |app: &App| app.staging.as_ref().unwrap().refusal.clone().unwrap_or_default();
        use git::StageState::{Staged, Unstaged, Untracked};
        let all = [
            ("a.txt".to_string(), Staged),
            ("a.txt".to_string(), Unstaged),
            ("b.txt".to_string(), Unstaged),
            ("n.txt".to_string(), Untracked),
        ];
        assert_eq!(states(&app), all);

        // Rows with nothing to discard say why, and ask nothing.
        key(&mut app, KeyCode::Char('x'));
        assert!(refusal(&app).contains("a.txt is staged"), "{}", refusal(&app));
        pick(&mut app, "n.txt");
        key(&mut app, KeyCode::Char('x'));
        assert!(refusal(&app).contains("x does not delete it, d does"), "{}", refusal(&app));
        assert!(matches!(app.mode(), Mode::Staging));

        // The unstaged row of a.txt: asked, and No is an Enter away.
        pick(&mut app, "a.txt");
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Char('x'));
        let (text, danger, yes) = question(&app);
        assert!(text.contains("a.txt") && text.contains("U brings the changes back"), "{text}");
        assert!(danger && !yes);
        key(&mut app, KeyCode::Enter);
        assert_eq!(read("a.txt").as_deref(), Some("staged\nnot staged\n"), "No: nothing happened");

        key(&mut app, KeyCode::Char('x'));
        key(&mut app, KeyCode::Char('y'));
        assert!(said(&app).contains("Discarded the changes of a.txt"), "{}", said(&app));
        assert_eq!(read("a.txt").as_deref(), Some("staged\n"));
        app.finish_staging_reading();
        assert_eq!(states(&app), [all[0].clone(), all[2].clone(), all[3].clone()]);
        // The Undo view shows what was thrown away and no more: not b.txt,
        // which was changed too but left alone, not what a.txt has staged.
        let discarded = app.undo.entries().last().unwrap().action.changes().unwrap();
        let shown = git::changes_text(&dir, &discarded).unwrap();
        assert!(shown.contains("a.txt") && shown.contains("\n+not staged"), "{shown}");
        assert!(!shown.contains("b.txt") && !shown.contains("\n+staged"), "{shown}");

        // Changed again since: the undo would overwrite that, so it is refused.
        std::fs::write(dir.join("a.txt"), "staged\nlater\n").unwrap();
        key(&mut app, KeyCode::Char('U'));
        let refused = app.status_message.clone().unwrap_or_default();
        assert!(refused.contains("the undo would overwrite them"), "{refused}");
        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();

        key(&mut app, KeyCode::Char('U'));
        key(&mut app, KeyCode::Enter);
        assert_eq!(read("a.txt").as_deref(), Some("staged\nnot staged\n"), "{:?}", app.status_message);
        app.finish_staging_reading();
        assert_eq!(states(&app), all);

        // X: every unstaged change; the deleted file is back, the new one stays.
        key(&mut app, KeyCode::Char('X'));
        let (text, danger, yes) = question(&app);
        assert!(text.contains("(2 files)") && text.contains("a.txt, b.txt"), "{text}");
        assert!(danger && !yes);
        key(&mut app, KeyCode::Char('y'));
        assert!(said(&app).contains("Discarded the changes of 2 files"), "{}", said(&app));
        assert_eq!((read("a.txt").as_deref(), read("b.txt").is_some(), read("n.txt").as_deref()), (Some("staged\n"), true, Some("new\n")));
        app.finish_staging_reading();
        assert_eq!(states(&app), [all[0].clone(), all[3].clone()]);

        key(&mut app, KeyCode::Char('X'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), NOTHING_TO_DISCARD);

        key(&mut app, KeyCode::Char('U'));
        key(&mut app, KeyCode::Enter);
        assert_eq!((read("a.txt").as_deref(), read("b.txt")), (Some("staged\nnot staged\n"), None));
        cleanup(&dir);
    }

    /// `d` deletes the untracked file or folder under the cursor after
    /// a DANGER question, `D` every untracked file (inside a folder those
    /// below it); `U` writes them again. Tracked files are refused and
    /// never touched.
    #[test]
    fn d_deletes_untracked_files_after_a_danger_question_and_u_brings_them_back() {
        let (mut app, dir) = with_folders("delete-untracked-keys");
        std::fs::write(dir.join("lib/t.txt"), "changed\n").unwrap();
        key(&mut app, KeyCode::Char('r'));
        app.finish_staging_reading();
        let there = |name: &str| dir.join(name).exists();
        let refusal = |app: &App| app.staging.as_ref().unwrap().refusal.clone().unwrap_or_default();
        let undo = |app: &mut App| {
            key(app, KeyCode::Char('U'));
            key(app, KeyCode::Enter);
            app.finish_staging_reading();
        };
        let all = paths(&app);
        assert_eq!(all, ["lib/t.txt", "lib/gen/", "lib/n.txt", "loose.txt", "new/"]);

        // A file git knows: refused, nothing asked.
        pick(&mut app, "lib/t.txt");
        key(&mut app, KeyCode::Char('d'));
        assert!(refusal(&app).contains("d deletes only untracked files"), "{}", refusal(&app));
        assert!(matches!(app.mode(), Mode::Staging));

        // The menu has the entry on an untracked row only.
        use crate::app::models::ContextMenuAction::DeleteFile;
        key(&mut app, KeyCode::Char('.'));
        assert!(!app.context_menu.as_ref().unwrap().actions.contains(&DeleteFile));
        key(&mut app, KeyCode::Esc);

        // One file: asked from the menu, and No is an Enter away.
        pick(&mut app, "loose.txt");
        key(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_mut().unwrap();
        menu.selected = menu.actions.iter().position(|entry| *entry == DeleteFile).unwrap();
        app.execute_context_menu_action();
        let (text, danger, yes) = question(&app);
        assert!(text.contains("Delete this untracked file?") && text.contains("loose.txt"), "{text}");
        assert!(text.contains("U brings back") && danger && !yes, "{text}");
        key(&mut app, KeyCode::Enter);
        assert!(there("loose.txt"), "No: nothing happened");

        key(&mut app, KeyCode::Char('d'));
        key(&mut app, KeyCode::Char('y'));
        assert_eq!(said(&app), "Deleted new file loose.txt. U: undo");
        assert!(!there("loose.txt"));
        assert!(git::list_stashes(&dir).unwrap().is_empty(), "the stash list is not used");
        app.finish_staging_reading();
        assert!(!paths(&app).contains(&"loose.txt".to_string()));

        // Made anew since: the undo would overwrite it, so it is refused.
        std::fs::write(dir.join("loose.txt"), "another\n").unwrap();
        key(&mut app, KeyCode::Char('U'));
        let refused = app.status_message.clone().unwrap_or_default();
        assert!(refused.contains("loose.txt exists again"), "{refused}");
        std::fs::remove_file(dir.join("loose.txt")).unwrap();
        undo(&mut app);
        assert_eq!(std::fs::read_to_string(dir.join("loose.txt")).unwrap(), "loose.txt\n");
        assert_eq!(paths(&app), all);

        // The row of a folder: all of it.
        pick(&mut app, "new/");
        key(&mut app, KeyCode::Char('d'));
        let (text, ..) = question(&app);
        assert!(text.contains("Delete this untracked folder (4 files)?") && text.contains("new/"), "{text}");
        key(&mut app, KeyCode::Char('y'));
        assert!(!there("new"), "{}", said(&app));
        app.finish_staging_reading();
        undo(&mut app);
        assert!(there("new/sub/deep/d.txt"));
        assert_eq!(paths(&app), all);

        // D inside a folder: what is below it, and the list is one up.
        pick(&mut app, "new/");
        key(&mut app, KeyCode::Enter);
        pick(&mut app, "new/sub/");
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Char('D'));
        let (text, ..) = question(&app);
        assert!(text.contains("(2 files)") && text.contains("in new/sub/"), "{text}");
        key(&mut app, KeyCode::Char('y'));
        app.finish_staging_reading();
        assert!(!there("new/sub") && there("new/a.txt"));
        assert_eq!(folder(&app).as_deref(), Some("new/"));
        key(&mut app, KeyCode::Esc);

        // D: every untracked file; the changed tracked one stays.
        key(&mut app, KeyCode::Char('D'));
        let (text, danger, yes) = question(&app);
        assert!(text.contains("(5 files)") && text.contains("lib/gen/, lib/n.txt, loose.txt, new/"), "{text}");
        assert!(danger && !yes);
        key(&mut app, KeyCode::Char('y'));
        assert_eq!(said(&app), "Deleted 4 new files and folders. U: undo");
        app.finish_staging_reading();
        assert_eq!(paths(&app), ["lib/t.txt"]);
        assert_eq!(std::fs::read_to_string(dir.join("lib/t.txt")).unwrap(), "changed\n");

        key(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(said(&app), NOTHING_TO_DELETE);

        undo(&mut app);
        assert!(there("lib/gen/x.txt") && there("new/b.txt") && !there("new/sub"));
        cleanup(&dir);
    }

    /// A delete over `delete_untracked_big_mb`: kept for the undo all the
    /// same and the question says what stays in `.git`; with
    /// `delete_untracked_big: "no_undo"` deleted for good, no undo entry.
    #[test]
    fn a_big_delete_says_what_it_costs_or_is_not_kept_at_all() {
        let (mut app, dir) = with_folders("delete-untracked-big");
        std::fs::write(dir.join("loose.txt"), vec![b'x'; 2 * 1024 * 1024]).unwrap();
        app.settings.resolved.delete_untracked_big_mb = Some(1);
        pick(&mut app, "loose.txt");

        key(&mut app, KeyCode::Char('d'));
        let (text, ..) = question(&app);
        assert!(text.contains("U brings back") && text.contains("2.0 MB stay in .git"), "{text}");
        key(&mut app, KeyCode::Enter);

        // A small one is kept whatever the setting says.
        app.settings.resolved.delete_untracked_big = Some("no_undo".into());
        pick(&mut app, "lib/n.txt");
        key(&mut app, KeyCode::Char('d'));
        let (text, ..) = question(&app);
        assert!(text.contains("U brings back") && !text.contains(".git"), "{text}");
        key(&mut app, KeyCode::Enter);

        pick(&mut app, "loose.txt");
        key(&mut app, KeyCode::Char('d'));
        let (text, danger, yes) = question(&app);
        assert!(text.contains("2.0 MB is too much") && text.contains("CANNOT be undone"), "{text}");
        assert!(danger && !yes);
        let entries = app.undo.entries().len();
        key(&mut app, KeyCode::Char('y'));
        assert!(said(&app).contains("for good"), "{}", said(&app));
        assert!(!dir.join("loose.txt").exists());
        assert_eq!(app.undo.entries().len(), entries, "nothing to undo");
        assert!(dir.join("lib/n.txt").exists());
        cleanup(&dir);
    }

    /// The delete runs beside the UI: the status row says so, nothing
    /// else changes the files meanwhile, and a quit waits for it and
    /// still writes the undo entry.
    #[test]
    fn a_delete_runs_as_a_job_that_holds_other_changes_and_survives_a_quit() {
        let (mut app, dir) = with_folders("delete-untracked-job");
        let refusal = |app: &App| app.staging.as_ref().unwrap().refusal.clone().unwrap_or_default();
        let work = |snapshot: &std::sync::Arc<std::sync::OnceLock<String>>| StagingWork::DeleteUntracked {
            paths: vec!["new/".into()],
            keep: true,
            snapshot: snapshot.clone(),
        };
        app.hold_staging_job(work(&Default::default()), std::time::Duration::from_secs(3));
        let note = app.staging_job_note().unwrap();
        assert!(note.starts_with("Deleting new folder new/\u{2026} 3 s"), "{note}");

        pick(&mut app, "loose.txt");
        for held in ['d', ' ', 'x', 'c'] {
            key(&mut app, KeyCode::Char(held));
            assert!(refusal(&app).starts_with("Deleting new folder new/: wait"), "{held}: {}", refusal(&app));
            assert!(matches!(app.mode(), Mode::Staging), "{held}");
        }
        assert!(dir.join("loose.txt").exists());
        app.staging_job = None;

        // The real job, and q pressed twice while it runs.
        let snapshot = Default::default();
        app.staging_job = Some(StagingJob {
            work: work(&snapshot),
            started: std::time::Instant::now(),
            counted: 0,
            job: git::IndexJob::delete_untracked(&dir, vec!["new/".into()], true, snapshot.clone()),
            quit_asked: false,
        });
        assert!(app.staging_job_holds_quit(), "the first q is held back");
        assert!(refusal(&app).contains("q again to quit: nothing is deleted"), "{}", refusal(&app));
        assert!(!app.staging_job_holds_quit(), "the second stops it, or waits for the removal, then quits");
        // Stopped while git read the files: all are there, nothing is
        // kept. Or the files were being removed already: all are gone
        // and the undo entry has them. Never something in between.
        let kept = app.undo.entries().last().map(|entry| entry.action.clone());
        match snapshot.get().cloned() {
            None => assert!(dir.join("new/sub/deep/d.txt").exists() && kept.is_none(), "{kept:?}"),
            Some(hash) => {
                assert!(!dir.join("new").exists());
                assert_eq!(git::ref_hash(&dir, &format!("refs/ghh/deleting/{hash}")), None);
                let paths = vec!["new/".to_string()];
                assert_eq!(kept, Some(crate::app::features::undo::UndoAction::DeletedUntracked { snapshot: hash, paths }));
            }
        }
        cleanup(&dir);
    }

    /// The undo of a deleted folder writes its files and nothing else: a
    /// tracked file that came into the folder since stays, with its
    /// changes.
    #[test]
    fn the_undo_of_a_deleted_folder_leaves_what_came_into_it_since() {
        let (mut app, dir) = with_folders("delete-untracked-undo-folder");
        pick(&mut app, "new/");
        key(&mut app, KeyCode::Char('d'));
        key(&mut app, KeyCode::Char('y'));
        app.finish_staging_reading();
        assert!(!dir.join("new").exists());

        std::fs::create_dir_all(dir.join("new")).unwrap();
        commit(&dir, "new/tracked.txt", "came later");
        std::fs::write(dir.join("new/tracked.txt"), "came later, changed\n").unwrap();
        key(&mut app, KeyCode::Char('U'));
        key(&mut app, KeyCode::Enter);
        assert!(dir.join("new/sub/deep/d.txt").exists(), "{:?}", app.status_message);
        assert_eq!(std::fs::read_to_string(dir.join("new/tracked.txt")).unwrap(), "came later, changed\n");
        cleanup(&dir);
    }

    /// ghh was killed after the files were kept and while they were
    /// removed: the commit its hidden ref names becomes the undo entry
    /// when staging opens, and the files that are still there and the
    /// same as their copy are removed. The index and the stash list are
    /// never part of it.
    #[test]
    fn an_interrupted_delete_is_finished_when_staging_opens() {
        let (mut app, dir) = with_folders("delete-untracked-interrupted");
        run(&dir, &["add", "lib/n.txt"]);
        // A whole delete, then the state of a killed one: no undo
        // entry, the hidden ref still there, some files not removed.
        pick(&mut app, "new/");
        key(&mut app, KeyCode::Char('d'));
        key(&mut app, KeyCode::Char('y'));
        app.finish_staging_reading();
        let entry = app.undo.entries().last().unwrap().clone();
        let crate::app::features::undo::UndoAction::DeletedUntracked { snapshot, .. } = entry.action.clone() else {
            panic!("{:?}", entry.action);
        };
        let pending = format!("refs/ghh/deleting/{snapshot}");
        assert_eq!(git::ref_hash(&dir, &pending), None, "the ref goes with the undo entry");
        run(&dir, &["update-ref", &pending, &snapshot]);
        app.forget_undo_entry(&entry.id);
        std::fs::create_dir_all(dir.join("new/sub")).unwrap();
        std::fs::write(dir.join("new/a.txt"), "new/a.txt\n").unwrap();
        std::fs::write(dir.join("new/sub/c.txt"), "written since\n").unwrap();

        key(&mut app, KeyCode::Esc);
        app.enter_staging();
        assert_eq!(said(&app), "A delete that was interrupted is finished: new folder new/. U: undo");
        app.finish_staging_reading();
        assert_eq!(git::ref_hash(&dir, &pending), None);
        assert!(git::list_stashes(&dir).unwrap().is_empty());
        assert!(!dir.join("new/a.txt").exists(), "the same as its copy: deleted");
        assert!(dir.join("new/sub/c.txt").exists(), "different by now: kept");
        let state_of = |app: &App, path: &str| {
            let files = &app.staging.as_ref().unwrap().all_files;
            files.iter().find(|file| file.path == path).map(|file| file.stage_state.clone())
        };
        assert_eq!(state_of(&app, "lib/n.txt"), Some(git::StageState::Staged), "what was staged stays staged");

        // The undo is refused while that file is in its way, then works.
        key(&mut app, KeyCode::Char('U'));
        let refused = app.status_message.clone().unwrap_or_default();
        assert!(refused.contains("new/sub/c.txt exists again"), "{refused}");
        std::fs::remove_file(dir.join("new/sub/c.txt")).unwrap();
        key(&mut app, KeyCode::Char('U'));
        key(&mut app, KeyCode::Enter);
        for file in ["new/a.txt", "new/b.txt", "new/sub/c.txt", "new/sub/deep/d.txt"] {
            assert_eq!(std::fs::read_to_string(dir.join(file)).unwrap(), format!("{file}\n"));
        }
        cleanup(&dir);
    }

    /// The status row counts the files while git reads them, and Esc
    /// stops the delete then: nothing is removed, nothing is kept.
    #[test]
    fn a_delete_counts_its_files_and_esc_stops_it_before_any_is_removed() {
        let (mut app, dir) = with_folders("delete-untracked-stop");
        let work = StagingWork::DeleteUntracked { paths: vec!["new/".into()], keep: true, snapshot: Default::default() };
        app.hold_staging_job(work, std::time::Duration::from_secs(2));
        app.staging_job.as_mut().unwrap().counted = 1200;
        let note = app.staging_job_note().unwrap();
        assert_eq!(note, "Deleting new folder new/\u{2026} 1200 files, 2 s  Esc: stop");
        key(&mut app, KeyCode::Esc);
        assert_eq!(said(&app), "Delete stopped: nothing was deleted.");
        assert!(app.staging_job.is_none() && dir.join("new/a.txt").exists());
        assert!(app.undo.entries().is_empty());

        // The job itself names every file it reads, and keeps the ignored one.
        std::fs::write(dir.join(".git/info/exclude"), "*.log\n").unwrap();
        std::fs::write(dir.join("new/x.log"), "ignored\n").unwrap();
        let snapshot: std::sync::Arc<std::sync::OnceLock<String>> = Default::default();
        let job = git::IndexJob::delete_untracked(&dir, vec!["new/".into()], true, snapshot.clone());
        let mut counted = 0;
        let ended = loop {
            let (files, ended) = job.take();
            counted = files.unwrap_or(counted);
            match ended {
                Some(ended) => break ended,
                None => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        };
        ended.unwrap();
        assert_eq!(counted, 4);
        assert_eq!(git::stash_new_files(&dir, snapshot.get().unwrap()).len(), 4);
        assert!(dir.join("new/x.log").exists() && !dir.join("new/a.txt").exists());
        cleanup(&dir);
    }

    /// `U` on a delete writes the files again beside the UI: the status
    /// row says so, another undo of deleted files waits, the entry goes
    /// when the files are back and stays when git failed.
    #[test]
    fn the_undo_of_a_delete_runs_as_a_job_and_keeps_its_entry_until_it_ends_well() {
        use crate::app::features::undo::UndoAction;
        let (mut app, dir) = with_folders("delete-untracked-undo-job");
        for row in ["new/", "loose.txt"] {
            pick(&mut app, row);
            key(&mut app, KeyCode::Char('d'));
            key(&mut app, KeyCode::Char('y'));
            app.finish_staging_reading();
        }
        let entries = app.undo.entries().to_vec();
        let UndoAction::DeletedUntracked { snapshot, paths } = entries[0].action.clone() else {
            panic!("{:?}", entries[0].action);
        };

        // The restore of new/ runs: U (of loose.txt, the newest) waits.
        let work = |snapshot: String| StagingWork::RestoreUntracked { id: entries[0].id.clone(), snapshot, paths: paths.clone() };
        app.hold_staging_job(work(snapshot.clone()), std::time::Duration::from_secs(4));
        assert_eq!(app.staging_job_note().unwrap(), "Restoring new folder new/\u{2026} 4 s  Esc: stop");
        app.execute_undo(&entries[1].id);
        let waits = app.staging.as_ref().unwrap().refusal.clone().unwrap_or_default();
        assert!(waits.starts_with("Restoring new folder new/: wait"), "{waits}");
        assert!(!dir.join("loose.txt").exists() && app.undo.entries().len() == 2);
        app.staging_job = None;

        // git fails (no such commit): the entry stays for another try.
        app.start_staging_job(work("0000000000000000000000000000000000000000".into()));
        let failed = app.status_message.clone().unwrap_or_default();
        assert!(failed.starts_with("Undo failed: "), "{failed}");
        assert_eq!(app.undo.entries().len(), 2);

        // The real one, by its key: the files are back, the entry is gone.
        app.execute_undo(&entries[0].id);
        assert!(dir.join("new/sub/deep/d.txt").exists(), "{:?}", app.status_message);
        let done = app.status_message.clone().unwrap_or_default();
        assert!(done.starts_with("Undone: Restored new folder new/, not staged (s)."), "{done}");
        assert_eq!(app.undo.entries().iter().map(|entry| entry.id.clone()).collect::<Vec<_>>(), [entries[1].id.clone()]);
        cleanup(&dir);
    }

    // ── A repository without a commit ────────────────────

    /// `git init`, an identity, one staged file; staging is open.
    fn unborn(name: &str) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ghh-{name}-{}", std::process::id())).join("repo");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, &["init", "-q", "-b", "main"]);
        run(&dir, &["config", "user.name", "Tester"]);
        run(&dir, &["config", "user.email", "tester@example.com"]);
        std::fs::write(dir.join("a.txt"), "first\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        (open(&dir), dir)
    }

    /// `commit_mode: "fixup"` without a commit to put the changes into:
    /// Enter makes the first one. From the second on it is the fixup.
    #[test]
    fn enter_makes_the_first_commit_in_fixup_mode_too() {
        let (mut app, dir) = unborn("unborn-fixup-enter");
        app.settings.resolved.commit_mode = Some("fixup".into());
        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::EditCommitMessage), "{}", said(&app));
        type_text(&mut app, "init");
        ctrl(&mut app, 's');
        key(&mut app, KeyCode::Char('y'));
        assert_eq!(git::last_commit(&dir).unwrap().subject, "init");

        std::fs::write(dir.join("a.txt"), "second\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        let mut app = open(&dir);
        app.settings.resolved.commit_mode = Some("fixup".into());
        key(&mut app, KeyCode::Enter);
        assert!(question(&app).0.contains("into the last commit"));
        cleanup(&dir);
    }

    /// No name or no e-mail in git's configuration: the line says what is
    /// missing and how it is set, nothing is committed and the message
    /// is kept.
    #[test]
    fn a_commit_without_an_identity_says_how_to_set_one() {
        let (mut app, dir) = unborn("unborn-identity");
        // Empty here, whatever the machine of the test has globally.
        run(&dir, &["config", "user.name", ""]);
        key(&mut app, KeyCode::Enter);
        type_text(&mut app, "init");
        ctrl(&mut app, 's');
        key(&mut app, KeyCode::Char('y'));
        assert!(matches!(app.mode(), Mode::Staging));
        let line = said(&app);
        assert!(line.starts_with("Commit error: "), "{line}");
        for part in ["user.name", "user.email", "git config --global"] {
            assert!(line.contains(part), "{part}: {line}");
        }
        assert!(!line.contains("class="), "{line}");
        assert_eq!(git::head_commit_hash(&dir), None);
        assert_eq!(app.staging.as_ref().unwrap().commit_msg, "init");
        cleanup(&dir);
    }

    /// Without a commit nothing on the screen offers to put changes into
    /// the last one: not the first line, not the line under the panes.
    #[test]
    fn the_fixup_is_not_offered_without_a_commit() {
        let draw = |app: &mut App| -> String {
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(400, 20)).unwrap();
            terminal.draw(|frame| crate::ui::render(frame, app)).unwrap();
            terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect()
        };
        let (mut app, dir) = unborn("unborn-hints");
        for mode in ["new", "fixup"] {
            app.settings.resolved.commit_mode = Some(mode.into());
            let screen = draw(&mut app);
            assert!(screen.contains("Enter: commit"), "{mode}: {screen}");
            assert!(!screen.contains("into the last commit"), "{mode}: {screen}");
        }
        run(&dir, &["commit", "-q", "-m", "init"]);
        std::fs::write(dir.join("a.txt"), "second\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        let screen = draw(&mut open(&dir));
        assert_eq!(screen.matches("m: into the last commit").count(), 2, "{screen}");
        cleanup(&dir);
    }
}

#[cfg(test)]
mod hunk_tests {
    use super::*;
    use crate::git::StageState::{Staged, Unstaged, Untracked};
    use crate::git::refs::testing::{repo, run};
    use std::path::{Path, PathBuf};

    /// `line 1` … `line 60`, the lines `changed` with a `!`.
    fn text(changed: &[usize]) -> String {
        (1..=60).map(|n| format!("line {n}{}\n", if changed.contains(&n) { "!" } else { "" })).collect()
    }

    /// Staging on two changed files, `a.txt` with hunks at the lines 5,
    /// 30 and 55 and `b.txt` with one, and a new file; the keys are in
    /// the diff of `a.txt`.
    fn three_hunks(name: &str) -> (App, PathBuf) {
        let dir = repo(&format!("staging-hunks-{name}"));
        for file in ["a.txt", "b.txt"] {
            std::fs::write(dir.join(file), text(&[])).unwrap();
        }
        run(&dir, &["add", "."]);
        run(&dir, &["commit", "-qm", "before"]);
        std::fs::write(dir.join("a.txt"), text(&[5, 30, 55])).unwrap();
        std::fs::write(dir.join("b.txt"), text(&[7])).unwrap();
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.staging = Some(StagingState::new(&dir).unwrap());
        app.nav.push(Mode::Staging);
        key(&mut app, KeyCode::Tab);
        (app, dir)
    }

    fn key(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn keys(app: &mut App, keys: &str) {
        keys.chars().for_each(|c| key(app, KeyCode::Char(c)));
    }

    fn staging(app: &App) -> &StagingState {
        app.staging.as_ref().unwrap()
    }

    /// The rows of the list: path and group.
    fn rows(app: &App) -> Vec<(String, git::StageState)> {
        staging(app).files.iter().map(|file| (file.path.clone(), file.stage_state.clone())).collect()
    }

    fn index_of(dir: &Path, path: &str) -> String {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(["show", &format!(":{path}")]).output();
        String::from_utf8(out.unwrap().stdout).unwrap()
    }

    /// The screen, row by row.
    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| crate::ui::screens::staging::render_staging(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height).map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect()).collect()
    }

    /// `J` goes to the second hunk, `Space` stages it alone: the file is
    /// then in both groups, the mark on the hunk that followed, and the
    /// reading of the working tree that comes after moves nothing.
    #[test]
    fn space_in_the_diff_stages_the_marked_hunk() {
        let (mut app, dir) = three_hunks("stage");
        assert_eq!((staging(&app).hunks.len(), staging(&app).hunk), (3, 0));
        keys(&mut app, "J ");
        assert_eq!(index_of(&dir, "a.txt"), text(&[30]));
        let both = [
            ("a.txt".to_string(), Staged),
            ("a.txt".to_string(), Unstaged),
            ("b.txt".to_string(), Unstaged),
            ("new.txt".to_string(), Untracked),
        ];
        for _ in 0..2 {
            assert_eq!(rows(&app), both);
            let staging = staging(&app);
            assert_eq!((staging.list_state.selected(), staging.focus), (Some(1), StagingFocus::Diff));
            assert_eq!((staging.hunks.len(), staging.hunk), (2, 1));
            assert_eq!(staging.status_msg.as_deref(), Some("Staged hunk 2 of a.txt."));
            app.finish_staging_reading();
        }
        // The file on disk is as it was.
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), text(&[5, 30, 55]));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `Space` again and again takes hunk after hunk, then those of the
    /// next changed file, and stops in the file list before the new file:
    /// what was staged is never taken back by the next press.
    #[test]
    fn space_walks_through_the_hunks_and_the_files() {
        let (mut app, dir) = three_hunks("walk");
        keys(&mut app, "   ");
        assert_eq!(index_of(&dir, "a.txt"), text(&[5, 30, 55]));
        assert_eq!(staging(&app).selected_file().map(|file| file.path.as_str()), Some("b.txt"));
        assert_eq!(staging(&app).focus, StagingFocus::Diff);
        keys(&mut app, " ");
        assert_eq!(index_of(&dir, "b.txt"), text(&[7]));
        assert_eq!(staging(&app).focus, StagingFocus::FileList);
        app.finish_staging_reading();
        let all = [("a.txt".to_string(), Staged), ("b.txt".to_string(), Staged), ("new.txt".to_string(), Untracked)];
        assert_eq!(rows(&app), all);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// On the staged row the same key takes a hunk back.
    #[test]
    fn space_on_a_staged_hunk_unstages_it() {
        let (mut app, dir) = three_hunks("back");
        run(&dir, &["add", "a.txt"]);
        app.staging = Some(StagingState::new(&dir).unwrap());
        key(&mut app, KeyCode::Tab);
        let hints = screen(&mut app, 220, 20).remove(0);
        assert!(hints.contains("Space: unstage hunk") && hints.contains("J/K: next / previous hunk"), "{hints}");
        keys(&mut app, "K ");
        assert_eq!(index_of(&dir, "a.txt"), text(&[30, 55]));
        assert_eq!(rows(&app)[..2], [("a.txt".to_string(), Staged), ("a.txt".to_string(), Unstaged)]);
        assert_eq!(staging(&app).status_msg.as_deref(), Some("Unstaged hunk 1 of a.txt."));
        // The last two: the cursor is on another group then, and the keys
        // go back to the files.
        keys(&mut app, "  ");
        assert_eq!(index_of(&dir, "a.txt"), text(&[]));
        assert_eq!(staging(&app).focus, StagingFocus::FileList);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The file was saved in an editor after its diff was read: nothing
    /// is staged, it is said, and the diff is the new one.
    #[test]
    fn an_outdated_hunk_is_not_staged() {
        let (mut app, dir) = three_hunks("outdated");
        std::fs::write(dir.join("a.txt"), text(&[4, 5, 30, 55])).unwrap();
        keys(&mut app, " ");
        assert_eq!(index_of(&dir, "a.txt"), text(&[]));
        let said = staging(&app).status_msg.clone().unwrap();
        assert!(said.starts_with("Error: a.txt is not as this diff shows it any more"), "{said}");
        assert!(staging(&app).diff_lines.iter().any(|line| line == "+line 4!"));
        keys(&mut app, " ");
        assert_eq!(index_of(&dir, "a.txt"), text(&[4, 5]));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A change made outside puts another hunk before the marked one:
    /// the mark stays on its hunk.
    #[test]
    fn the_mark_stays_on_its_hunk_when_the_file_changes() {
        let (mut app, dir) = three_hunks("outside");
        keys(&mut app, "J");
        std::fs::write(dir.join("a.txt"), format!("top\n{}", text(&[5, 18, 30, 55]))).unwrap();
        let files = git::load_status(&dir).unwrap();
        app.staging.as_mut().unwrap().apply_outside_change(&dir, files, Default::default(), true);
        let staging = staging(&app);
        assert_eq!(staging.hunks.len(), 4);
        let (start, end) = staging.hunks[staging.hunk];
        assert!(staging.diff_lines[start..end].iter().any(|line| line == "+line 30!"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// What goes only as a whole says so; nothing is staged.
    #[test]
    fn a_diff_without_hunks_says_why() {
        let (mut app, dir) = three_hunks("whole");
        std::fs::write(dir.join("b.txt"), b"\0\x01\x02").unwrap();
        app.staging = Some(StagingState::new(&dir).unwrap());
        std::fs::write(dir.join("new.txt"), "").unwrap();
        for (row, why) in [(1, "b.txt has no hunks (a binary file?)"), (2, "new.txt is new, and empty")] {
            let staging_now = app.staging.as_mut().unwrap();
            staging_now.focus = StagingFocus::FileList;
            staging_now.list_state.select(Some(row));
            staging_now.refresh_diff(&dir);
            key(&mut app, KeyCode::Tab);
            for pressed in [' ', 'J', 'K'] {
                key(&mut app, KeyCode::Char(pressed));
                let said = staging(&app).refusal.clone().unwrap_or_default();
                assert!(said.starts_with(why) && said.ends_with("Space in the files takes it as a whole."), "{said}");
            }
        }
        assert!(!git::has_staged_changes(&dir));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The mark is drawn before the lines of its hunk while the diff has
    /// the keys; the text stands in the same columns without them. A hunk
    /// scrolled out of sight hands the mark to one that is seen.
    #[test]
    fn the_marked_hunk_is_drawn_and_follows_the_scroll() {
        let (mut app, dir) = three_hunks("drawn");
        let marked = |rows: &[String]| -> Vec<String> {
            rows.iter().filter_map(|row| row.split_once('\u{258c}')).map(|(_, text)| text.trim_end().into()).collect()
        };
        keys(&mut app, "J");
        let rows = screen(&mut app, 120, 20);
        assert!(rows.iter().any(|row| row.contains("hunk 2 of 3")), "{rows:#?}");
        let lines = marked(&rows);
        assert!(lines.len() == 9 && lines[0].contains("@@ -27,7 +27,7 @@"), "{rows:#?}");
        // Without the keys: no mark, the same columns.
        let column = |rows: &[String]| rows.iter().find_map(|row| row.find("+line 30!").map(|at| row[..at].chars().count()));
        let with = column(&rows);
        key(&mut app, KeyCode::Esc);
        let rows = screen(&mut app, 120, 20);
        assert!(marked(&rows).is_empty() && column(&rows) == with && with.is_some(), "{rows:#?}");
        // To the end: the first hunk cannot be seen there, nor staged.
        key(&mut app, KeyCode::Tab);
        keys(&mut app, "KKG");
        screen(&mut app, 120, 16);
        assert_eq!(staging(&app).hunk, 2);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn shift(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::SHIFT));
    }

    /// The picked lines of the diff.
    fn picked(app: &App) -> Vec<&str> {
        let staging = staging(app);
        staging.picked().map_or(Vec::new(), |(from, to)| staging.diff_lines[from..to].iter().map(String::as_str).collect())
    }

    /// `Shift+↓` picks the first changed line and makes the pick longer,
    /// `Shift+↑` shorter, both inside the hunk; `↓` / `↑` go to another
    /// line; `Esc` gives the whole hunk back, and only then the files.
    #[test]
    fn shift_and_arrows_pick_changed_lines() {
        let (mut app, dir) = three_hunks("pick");
        shift(&mut app, KeyCode::Down);
        assert_eq!(picked(&app), ["-line 5"]);
        shift(&mut app, KeyCode::Down);
        shift(&mut app, KeyCode::Down);
        assert_eq!(picked(&app), ["-line 5", "+line 5!"]);
        shift(&mut app, KeyCode::Up);
        assert_eq!(picked(&app), ["-line 5"]);
        key(&mut app, KeyCode::Down);
        assert_eq!(picked(&app), ["+line 5!"]);
        keys(&mut app, "j");
        assert_eq!((picked(&app), staging(&app).hunk), (vec!["-line 30"], 1));
        key(&mut app, KeyCode::Up);
        assert_eq!((picked(&app), staging(&app).hunk), (vec!["+line 5!"], 0));
        shift(&mut app, KeyCode::Up);
        assert_eq!(picked(&app), ["-line 5", "+line 5!"]);
        key(&mut app, KeyCode::Esc);
        assert_eq!((staging(&app).pick, staging(&app).focus), (None, StagingFocus::Diff));
        // From the end of the hunk.
        shift(&mut app, KeyCode::Up);
        assert_eq!(picked(&app), ["+line 5!"]);
        keys(&mut app, "J");
        assert_eq!((staging(&app).pick, staging(&app).hunk), (None, 1));
        key(&mut app, KeyCode::Esc);
        assert_eq!(staging(&app).focus, StagingFocus::FileList);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `Space` takes only the picked lines, and the next changed line is
    /// picked then: pressed again it takes a line, never a whole hunk.
    /// The reading that comes after leaves the pick where it is.
    #[test]
    fn space_stages_only_the_picked_lines() {
        let (mut app, dir) = three_hunks("lines");
        let with = |from: &str, to: &str, text: String| text.replacen(from, to, 1);
        shift(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        keys(&mut app, " ");
        assert_eq!(index_of(&dir, "a.txt"), with("line 5\n", "line 5\nline 5!\n", text(&[])));
        assert_eq!(staging(&app).status_msg.as_deref(), Some("Staged 1 line of a.txt."));
        for _ in 0..2 {
            assert_eq!(picked(&app), ["-line 30"]);
            app.finish_staging_reading();
        }
        key(&mut app, KeyCode::Up);
        assert_eq!(picked(&app), ["-line 5"]);
        keys(&mut app, " ");
        assert_eq!(index_of(&dir, "a.txt"), text(&[5]));
        assert_eq!(picked(&app), ["-line 30"]);
        // The rest by lines, over to the next file: a line is picked there.
        keys(&mut app, "    ");
        assert_eq!(index_of(&dir, "a.txt"), text(&[5, 30, 55]));
        assert_eq!(staging(&app).selected_file().map(|file| file.path.as_str()), Some("b.txt"));
        assert_eq!(picked(&app), ["-line 7"]);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), text(&[5, 30, 55]));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A part of a file staged as new is taken back: the rest stays
    /// staged, the line is a change of the file, and the pick is kept when
    /// the entry turns from a new file into what the reading says.
    #[test]
    fn a_line_of_a_new_staged_file_is_taken_back() {
        let (mut app, dir) = three_hunks("new");
        std::fs::write(dir.join("new.txt"), "a\nb\nc\n").unwrap();
        run(&dir, &["add", "new.txt"]);
        app.staging = Some(StagingState::new(&dir).unwrap());
        key(&mut app, KeyCode::Tab);
        shift(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        keys(&mut app, " ");
        assert_eq!(index_of(&dir, "new.txt"), "a\nc\n");
        app.finish_staging_reading();
        assert_eq!(picked(&app), ["+c"]);
        assert!(rows(&app).contains(&("new.txt".into(), Unstaged)) && rows(&app).contains(&("new.txt".into(), Staged)));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Only the picked lines have the mark, the title and the keys of the
    /// first row count them; scrolled out of sight the pick goes to a
    /// changed line that is seen.
    #[test]
    fn picked_lines_are_drawn() {
        let (mut app, dir) = three_hunks("pick-drawn");
        // The first frame: how many lines the pane has is known after it.
        screen(&mut app, 220, 20);
        shift(&mut app, KeyCode::Down);
        shift(&mut app, KeyCode::Down);
        let rows = screen(&mut app, 220, 20);
        assert!(rows.iter().any(|row| row.contains("hunk 1 of 3 \u{b7} 2 lines")), "{rows:#?}");
        assert!(rows[0].contains("Space: stage 2 lines") && rows[0].contains("Esc: the whole hunk"), "{}", rows[0]);
        assert_eq!(rows.iter().filter(|row| row.contains('\u{258c}')).count(), 2, "{rows:#?}");
        keys(&mut app, "G");
        screen(&mut app, 220, 12);
        assert_eq!(picked(&app), ["-line 55"]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn question(app: &App) -> String {
        match app.mode() {
            Mode::Confirm(action @ ConfirmAction::RefOp { danger: true, .. }, false) => action.prompt_lines().join("\n"),
            other => panic!("no DANGER question with No preselected: {other:?}"),
        }
    }

    /// `x` in the diff asks about the marked hunk alone and names what is
    /// lost; `U` puts it back while the other hunks are still changed, and
    /// is refused when the file was changed since.
    #[test]
    fn x_in_the_diff_discards_one_hunk() {
        let (mut app, dir) = three_hunks("discard");
        let on_disk = || std::fs::read_to_string(dir.join("a.txt")).unwrap();
        keys(&mut app, "Jx");
        let asked = question(&app);
        assert!(asked.contains("Discard hunk 2 (not staged)?") && asked.contains("a.txt"), "{asked}");
        assert!(asked.contains("-line 30\n") && asked.contains("+line 30!") && !asked.contains("line 5"), "{asked}");
        key(&mut app, KeyCode::Enter);
        assert_eq!(on_disk(), text(&[5, 30, 55]), "No: nothing happened");

        keys(&mut app, "xy");
        assert_eq!(on_disk(), text(&[5, 55]));
        assert_eq!((staging(&app).hunks.len(), staging(&app).hunk, staging(&app).focus), (2, 1, StagingFocus::Diff));
        assert_eq!(staging(&app).status_msg.as_deref(), Some("Discarded hunk 2 of a.txt. U: undo"));
        app.finish_staging_reading();
        // The Undo view: that hunk and no other.
        let entry = app.undo.entries().last().unwrap().action.clone();
        assert_eq!(entry.title(), "Discarded hunk 2 of a.txt");
        let shown = git::changes_text(&dir, &entry.changes().unwrap()).unwrap();
        assert!(shown.contains("+line 30!") && !shown.contains("line 5!") && !shown.contains("line 7!"), "{shown}");

        // Edited since: refused, and nothing of the edit is lost.
        std::fs::write(dir.join("a.txt"), text(&[5, 40, 55])).unwrap();
        keys(&mut app, "U");
        let refused = app.status_message.clone().unwrap_or_default();
        assert!(refused.contains("a.txt was changed since"), "{refused}");
        assert_eq!(on_disk(), text(&[5, 40, 55]));
        std::fs::write(dir.join("a.txt"), text(&[5, 55])).unwrap();
        // Staging another hunk does not change the file: undone all the same.
        app.finish_staging_reading();
        app.staging = Some(StagingState::new(&dir).unwrap());
        key(&mut app, KeyCode::Tab);
        keys(&mut app, " U");
        key(&mut app, KeyCode::Enter);
        assert_eq!(on_disk(), text(&[5, 30, 55]), "{:?}", app.status_message);
        assert_eq!(index_of(&dir, "a.txt"), text(&[5]));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Picked lines are discarded alone; the last change of a file takes
    /// it off the list, and the keys go to the files. Every step is undone.
    #[test]
    fn picked_lines_are_discarded_and_the_last_one_ends_the_file() {
        let (mut app, dir) = three_hunks("discard-lines");
        let on_disk = || std::fs::read_to_string(dir.join("b.txt")).unwrap();
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Tab);
        shift(&mut app, KeyCode::Up);
        keys(&mut app, "x");
        let asked = question(&app);
        assert!(asked.contains("Discard 1 line (not staged)?") && !asked.contains("-line 7"), "{asked}");
        keys(&mut app, "y");
        assert_eq!(on_disk(), text(&[]).replacen("line 7\n", "", 1));
        assert_eq!(picked(&app), ["-line 7"]);
        keys(&mut app, "xy");
        assert_eq!(on_disk(), text(&[]));
        assert_eq!(rows(&app), [("a.txt".to_string(), Unstaged), ("new.txt".to_string(), Untracked)]);
        assert_eq!(staging(&app).focus, StagingFocus::FileList);
        for expected in [text(&[]).replacen("line 7\n", "", 1), text(&[7])] {
            keys(&mut app, "U");
            key(&mut app, KeyCode::Enter);
            assert_eq!(on_disk(), expected, "{:?}", app.status_message);
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Staged, outdated, without hunks: nothing is asked or nothing done.
    #[test]
    fn x_in_the_diff_is_refused() {
        let (mut app, dir) = three_hunks("discard-no");
        keys(&mut app, "x");
        std::fs::write(dir.join("a.txt"), text(&[4, 5])).unwrap();
        keys(&mut app, "y");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), text(&[4, 5]));
        let said = staging(&app).status_msg.clone().unwrap();
        assert!(said.contains("not as this diff shows it any more"), "{said}");
        assert!(app.undo.entries().is_empty());

        run(&dir, &["add", "a.txt"]);
        app.staging = Some(StagingState::new(&dir).unwrap());
        key(&mut app, KeyCode::Tab);
        keys(&mut app, "x");
        assert!(staging(&app).refusal.as_ref().unwrap().contains("a.txt is staged: x discards only"));
        app.staging.as_mut().unwrap().select_by(&dir, 9);
        keys(&mut app, "x");
        assert!(staging(&app).refusal.as_ref().unwrap().starts_with("new.txt is new"));
        assert!(matches!(app.mode(), Mode::Staging));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Lines of a new file are staged: it is in both groups then, the
    /// cursor stays on what is left and the next line is picked. Without a
    /// pick the key stages the file.
    #[test]
    fn lines_of_a_new_file_are_staged() {
        let (mut app, dir) = three_hunks("new-file");
        std::fs::write(dir.join("new.txt"), "a\nb\nc\n").unwrap();
        app.staging.as_mut().unwrap().select_by(&dir, 9);
        shift(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        assert_eq!(picked(&app), ["+b"]);
        keys(&mut app, " ");
        assert_eq!(index_of(&dir, "new.txt"), "b\n");
        for _ in 0..2 {
            let file = staging(&app).selected_file().unwrap();
            assert_eq!((file.path.as_str(), &file.stage_state), ("new.txt", &Unstaged));
            assert_eq!((picked(&app), staging(&app).focus), (vec!["+c"], StagingFocus::Diff));
            assert!(rows(&app).contains(&("new.txt".into(), Staged)) && !rows(&app).contains(&("new.txt".into(), Untracked)));
            app.finish_staging_reading();
        }
        assert_eq!(staging(&app).status_msg.as_deref(), Some("Staged 1 line of new.txt."));

        std::fs::write(dir.join("other.txt"), "a\nb\n").unwrap();
        app.staging = Some(StagingState::new(&dir).unwrap());
        key(&mut app, KeyCode::Tab);
        app.staging.as_mut().unwrap().select_by(&dir, 9);
        keys(&mut app, " ");
        assert_eq!(index_of(&dir, "other.txt"), "a\nb\n");
        assert_eq!(staging(&app).status_msg.as_deref(), Some("Staged other.txt."));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A click in the diff marks the hunk under it, also with wrapped
    /// lines; a right click does and offers it in the menu, for the picked
    /// lines when it is on them.
    #[test]
    fn clicks_mark_a_hunk_and_the_menu_is_about_it() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(ratatui::layout::Rect::new(0, 0, 120, 40))));
        let (mut app, dir) = three_hunks("mouse");
        let row_of = |app: &mut App, text: &str| screen(app, 120, 40).iter().position(|row| row.contains(text)).unwrap() as u16;
        let press_button = |app: &mut App, button, row| {
            let kind = MouseEventKind::Down(button);
            app.handle_mouse(MouseEvent { kind, column: 80, row, modifiers: KeyModifiers::NONE });
        };
        let labels = |app: &App| -> Vec<&'static str> {
            app.context_menu.as_ref().unwrap().actions.iter().map(|action| action.label(true)).collect()
        };
        key(&mut app, KeyCode::Esc);
        let row = row_of(&mut app, "+line 30!");
        press_button(&mut app, MouseButton::Left, row);
        assert_eq!((staging(&app).hunk, staging(&app).focus), (1, StagingFocus::Diff));

        // Wrapped: a long line above takes several rows.
        std::fs::write(dir.join("a.txt"), text(&[5, 30, 55]).replace("line 5!", &"long ".repeat(60))).unwrap();
        app.staging.as_mut().unwrap().refresh_diff(&dir);
        app.settings.resolved.diff_wrap = Some(true);
        let row = row_of(&mut app, "+line 55!");
        press_button(&mut app, MouseButton::Right, row);
        assert_eq!(staging(&app).hunk, 2);
        assert_eq!(labels(&app)[..2], ["Stage this hunk  Space", "Discard this hunk\u{2026}  x"]);
        app.context_menu = None;

        shift(&mut app, KeyCode::Up);
        let row = row_of(&mut app, "+line 55!");
        press_button(&mut app, MouseButton::Right, row);
        assert_eq!(labels(&app)[..2], ["Stage the picked lines  Space", "Discard the picked lines\u{2026}  x"]);
        // Enter on the first entry does what the key does.
        key(&mut app, KeyCode::Enter);
        assert!(index_of(&dir, "a.txt").contains("line 55\nline 55!\n"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

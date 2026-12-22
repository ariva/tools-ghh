//! The small types the app state is made of: modes, confirm questions,
//! the context menu, text selection, the rows of the commit list, and the
//! state of squash and move modes. No behaviour beyond what the types can
//! answer about themselves.

use std::collections::HashSet;

/// What a Yes/No question is about: the action a Yes carries out, with
/// what is needed to do it.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfirmAction {
    /// `[x]` of the shell's popup (`features::shell`). `busy`: a program
    /// runs in the shell.
    EndShell { busy: bool },
    /// Rewrite commit history via git::modify_commit.
    SaveEdit,
    /// Rewrite commit history after confirming from the multiline message editor.
    SaveEditFromMessageEditor,
    /// Discard changes in commit-edit multiline message editor.
    DiscardEditMessageEditor,
    /// Discard changes in staging multiline commit message editor.
    DiscardStagingMessageEditor,
    /// Discard changes in squash multiline message editor.
    DiscardSquashMessageEditor,
    /// Commit staged files with the given message.
    Commit { msg: String },
    /// Options view: every setting of this repository back to its
    /// default. `lines` is the question with what will change.
    RestoreOptions { lines: Vec<String> },
    /// Options view: switch `advanced_git_user` on.
    AdvancedGitUser,
    /// Remove one OR-joined segment (joiner + text) from a search input.
    RemoveOrSegment {
        field_index: usize,
        segment_index: usize,
        preview: String,
    },
    /// Squash selected commits into the base commit.
    Squash {
        base_hash: String,
        squash_hashes: Vec<String>,
        message: String,
    },
    /// Reorder commits: rebase from `lowest_hash` with `todo` (oldest first).
    Move {
        lowest_hash: String,
        todo: Vec<String>,
        /// "a1b2c3d 2 positions up" — for the prompt.
        summary: String,
    },
    /// Quit the program (`confirm_quit`).
    Quit,
    /// Apply a stash to the working tree and remove it from the stash list.
    StashPop { entry: crate::git::StashEntry },
    /// Delete a stash without applying it.
    StashDrop { entry: crate::git::StashEntry },
    /// Debug log, "Save as": the file is there already.
    OverwriteLog { path: std::path::PathBuf },
    /// About a file in conflict; the caller wrote the prompt, as for
    /// `RefOp`.
    Conflict {
        ask: crate::app::features::conflict::ConflictAsk,
        lines: Vec<String>,
        danger: bool,
    },
    /// A branch action (switch, delete, undo): the caller wrote the prompt
    /// and decided whether it is a DANGER one.
    RefOp {
        op: crate::app::features::ref_actions::RefOp,
        lines: Vec<String>,
        danger: bool,
    },
}

impl ConfirmAction {
    /// The question gets the DANGER row and the taller popup: a Yes
    /// rewrites history or deletes something.
    pub fn is_dangerous(&self) -> bool {
        matches!(
            self,
            ConfirmAction::SaveEdit
                | ConfirmAction::SaveEditFromMessageEditor
                | ConfirmAction::Squash { .. }
                | ConfirmAction::Move { .. }
                | ConfirmAction::StashDrop { .. }
                | ConfirmAction::AdvancedGitUser
                | ConfirmAction::OverwriteLog { .. }
                | ConfirmAction::RefOp { danger: true, .. }
                | ConfirmAction::Conflict { danger: true, .. }
        )
    }

    /// Title of the confirm popup.
    pub fn title(&self) -> &'static str {
        use crate::app::features::ref_actions::RefOp;
        match self {
            ConfirmAction::RefOp {
                op: RefOp::Undo { .. },
                ..
            } => "Confirm Undo",
            _ => "Confirm",
        }
    }

    /// The text of the question, one entry per popup row. The popup takes
    /// its height (and, for a long line, its width) from these.
    pub fn prompt_lines(&self) -> Vec<String> {
        match self {
            ConfirmAction::SaveEdit => vec![
                "Rewrite commit history?".into(),
                "This will amend the selected commit and rebase all descendants.".into(),
                "U can undo it.".into(),
            ],
            ConfirmAction::SaveEditFromMessageEditor => vec![
                "Save edited commit message?".into(),
                "This will rewrite the selected commit and rebase all descendants.".into(),
                "U can undo it.".into(),
            ],
            ConfirmAction::DiscardEditMessageEditor => vec![
                "Discard edited commit message?".into(),
                "Current message editor changes will be lost.".into(),
            ],
            ConfirmAction::DiscardStagingMessageEditor => vec![
                "Discard commit message changes?".into(),
                "Current message editor changes will be lost.".into(),
            ],
            ConfirmAction::DiscardSquashMessageEditor => vec![
                "Discard squash message changes?".into(),
                "Current message editor changes will be lost.".into(),
            ],
            ConfirmAction::Commit { msg } => vec![
                "Create a new commit?".into(),
                format!("Message: \"{}\"", msg.lines().next().unwrap_or("")),
            ],
            ConfirmAction::RemoveOrSegment { preview, .. } => vec![
                format!("Remove \"{preview}\" from the search input?"),
                "The joiner and its text are removed together.".into(),
            ],
            ConfirmAction::Squash {
                squash_hashes,
                message,
                ..
            } => vec![
                format!(
                    "Squash {} commit{} into base?",
                    squash_hashes.len(),
                    if squash_hashes.len() == 1 { "" } else { "s" }
                ),
                format!("Message: \"{}\"", message.lines().next().unwrap_or("")),
                "This rewrites commit history. U can undo it.".into(),
            ],
            // Keep these short: a line longer than the usual popup width
            // makes the popup wider, each line more makes it taller.
            ConfirmAction::Move { todo, summary, .. } => vec![
                format!("Move {summary}?"),
                format!("Rewrites history: {} commits get new hashes", todo.len()),
                "(every commit from the lowest moved row up to HEAD).".into(),
                "Already pushed? A force-push will be needed.".into(),
            ],
            ConfirmAction::StashPop { entry } => vec![
                format!("Pop {}?", entry.name),
                entry.message.chars().take(52).collect(),
                "Applies it to the working tree, then removes it".into(),
                "from the stash list (kept if it conflicts).".into(),
            ],
            ConfirmAction::StashDrop { entry } => vec![
                format!("Drop {}?", entry.name),
                entry.message.chars().take(52).collect(),
                "Its changes are deleted without being applied.".into(),
                "U puts the stash back, while ghh remembers it.".into(),
            ],
            ConfirmAction::RefOp { lines, .. }
            | ConfirmAction::RestoreOptions { lines }
            | ConfirmAction::Conflict { lines, .. } => lines.clone(),
            ConfirmAction::AdvancedGitUser => vec![
                "Preselect Yes on every question?".into(),
                "Enter will answer Yes to every question of ghh,".into(),
                "DANGER ones too: drop a stash, reset, rewrite".into(),
                "pushed commits, discard a message.".into(),
            ],
            ConfirmAction::OverwriteLog { path } => vec![
                "Overwrite the file?".into(),
                crate::ui::helpers::fit_path(&crate::ui::helpers::short_path(&path.to_string_lossy()), 52),
                "It is there already; what it holds now is lost.".into(),
            ],
            ConfirmAction::Quit => vec!["Quit ghh?".into()],
            ConfirmAction::EndShell { busy: false } => vec!["End the shell?".into()],
            ConfirmAction::EndShell { busy: true } => vec![
                "End the shell?".into(),
                "A program is running in it:".into(),
                "what it has not saved is lost.".into(),
            ],
        }
    }
}

/// What a stash made with `W` takes out of the working tree.
#[derive(Debug, Clone, PartialEq)]
pub enum StashWhat {
    /// What a plain `git stash` takes: the staged and unstaged changes
    /// of tracked files, a new file only when it is staged.
    Changes,
    /// The same and every untracked file (`-u`); ignored files stay.
    WithNewFiles,
    /// Only what is staged; the undo puts it back staged.
    Staged,
    /// One file, or one folder of new files (its path ends in `/`): the
    /// staged and the unstaged part together.
    Path(String),
}

/// The screen or popup that has the keys. The modes are kept on a stack
/// (`app/nav.rs`); the top one is the active one.
#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    /// The commit list: the root screen.
    Normal,
    /// The search popup over the commit list.
    Search,
    /// The commit-edit popup: message, author, date of one commit.
    Edit,
    /// The staging view: changed files, their diff, commit.
    Staging,
    /// Interactive squash: pick base + commits to squash into it.
    Squash,
    /// Multi-line commit message editor shown before a squash is executed.
    SquashMessage,
    /// Reordering: the picked commit follows ↑/↓ until Enter/Esc.
    Move,
    /// Stash browser: list, patch, details; apply / pop / drop.
    Stash,
    /// Branches and tags: lists with details, filter, preview.
    Refs,
    /// Key `u`: the undo journal as a list (`App::undo_view`).
    UndoList,
    /// Key `o`: every setting, changed in place (`App::options`).
    Options,
    /// Key `i`: the repositories ghh was used in (`App::repos`).
    Repos,
    /// Key `6`: the reflog of HEAD or of a branch (`App::reflog`).
    Reflog,
    /// Two commits, branches or tags compared, over the view they were
    /// chosen in (`App::compare`).
    Compare,
    /// A file in conflict, over staging (`App::conflict`).
    Conflict,
    /// The text of one of its conflicts in the message editor.
    EditConflict,
    /// Popup with several answers and, for some, a name to type
    /// (`App::ref_choice`): switch with changes, new branch, rename.
    RefChoice,
    /// Multi-line commit message editor opened from the staging view.
    EditCommitMessage,
    /// Multi-line message editor opened from within the commit-edit popup.
    EditCommitField,
    /// Debugger event-log overlay.
    Debugger,
    /// Waiting for confirmation before executing a destructive action.
    /// The `bool` is `true` when the **Yes** button is selected (default).
    Confirm(ConfirmAction, bool),
}

/// The fields of the commit-edit popup, in the order they are shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EditField {
    Message,
    AuthorName,
    AuthorEmail,
    Date,
}

impl EditField {
    /// The field below; from the last one around to the first.
    pub fn next(&self) -> Self {
        match self {
            EditField::Message => EditField::AuthorName,
            EditField::AuthorName => EditField::AuthorEmail,
            EditField::AuthorEmail => EditField::Date,
            EditField::Date => EditField::Message,
        }
    }

    /// The field above; from the first one around to the last.
    pub fn prev(&self) -> Self {
        match self {
            EditField::Message => EditField::Date,
            EditField::AuthorName => EditField::Message,
            EditField::AuthorEmail => EditField::AuthorName,
            EditField::Date => EditField::AuthorEmail,
        }
    }

    /// The name shown beside the field; for the date, also the format
    /// it is typed in.
    pub fn label(&self) -> &'static str {
        match self {
            EditField::Message => "Message",
            EditField::AuthorName => "Author Name",
            EditField::AuthorEmail => "Author Email",
            EditField::Date => "Date (YYYY-MM-DD HH:MM[:SS])",
        }
    }
}

/// The pane whose keys the first screen row names, the same for every
/// view: each view's own focus is mapped to one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HintPane {
    /// The list the view is named after (commits, refs, files to stage,
    /// stashes, undo entries, settings).
    #[default]
    List,
    /// Commit-info pane above the patch (commit list).
    Info,
    /// Commits of the selected ref (branches and tags).
    Commits,
    /// Changed files column.
    Files,
    /// The patch.
    Diff,
    /// Details pane of the "Uncommitted changes" row (commit list).
    Details,
    /// The button under the settings (options).
    Button,
}

/// The pane of the commit list screen that has the keys.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommitListFocus {
    /// The commit list itself.
    List,
    /// Commit-info pane on top of the diff column.
    DiffInfo,
    /// Changed files column left of the patch.
    Files,
    /// The patch pane.
    Diff,
    /// Bottom Details pane; only for the "Uncommitted changes" row, whose
    /// file list can be longer than the pane.
    Details,
}

/// One file of a commit's patch, as the Files column lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct CommitDiffFile {
    /// The path after the change (the new name of a renamed file).
    pub path: String,
    /// Index of the file's `diff --git` line in the patch lines: where
    /// its section starts.
    pub diff_line: usize,
    /// Lines added / removed, counted from the patch.
    pub additions: usize,
    pub deletions: usize,
    /// What happened to the file: A(dded) M(odified) D(eleted) R(enamed).
    pub status: char,
}

/// The files of a patch (`git show` / `git diff` output, one entry per
/// line), in patch order, with their status and line counts. Lines before
/// the first `diff --git` (a commit header) belong to no file.
pub fn parse_diff_files(lines: &[String]) -> Vec<CommitDiffFile> {
    let mut files = Vec::new();
    let mut current: Option<CommitDiffFile> = None;

    for (line_index, line) in lines.iter().enumerate() {
        // A `diff --git` line ends the file before it and starts the next.
        if let Some(path) = crate::git::diff_header_path(line) {
            if let Some(file) = current.take() {
                files.push(file);
            }
            current = Some(CommitDiffFile {
                path,
                diff_line: line_index,
                additions: 0,
                deletions: 0,
                status: 'M',
            });
            continue;
        }

        let Some(file) = current.as_mut() else {
            continue;
        };
        // `+++ b/<path>` is the exact new path; the header line of a
        // renamed file is split at " b/", wrong for a path that has it.
        if let Some(path) = line.strip_prefix("+++ b/") {
            // git puts a tab after a path with blanks in it.
            file.path = path.trim_end_matches('\t').to_string();
        } else if line.starts_with("new file mode") {
            file.status = 'A';
        } else if line.starts_with("deleted file mode") {
            file.status = 'D';
        } else if line.starts_with("rename from ") {
            file.status = 'R';
        // `+++` / `---` are the file name lines, not changed lines.
        } else if line.starts_with('+') && !line.starts_with("+++") {
            file.additions += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            file.deletions += 1;
        }
    }

    if let Some(file) = current {
        files.push(file);
    }
    files
}

/// Which pane border a mouse drag is resizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeTarget {
    /// Vertical border between the commit/file list and the diff column
    /// (shared by the commit list and staging screens).
    ListDiff,
    /// Horizontal border between the commit-info and patch panes.
    InfoPatch,
    /// Vertical border between the Files column and the patch pane.
    FilesPatch,
    /// Top border of the details footer.
    DetailsTop,
}

/// How the commit list draws history (`l` / `L` switch, setting `view`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommitListView {
    /// Commits only, no graph drawn.
    Simple,
    /// The classic lane graph.
    Graph,
    /// gitk-style layout: token-ordered lanes, arrow cuts, per-line colors.
    Focused,
}

impl CommitListView {
    /// The order `l` walks: focused, graph, simple, and around.
    pub fn next(self) -> Self {
        match self {
            CommitListView::Focused => CommitListView::Graph,
            CommitListView::Graph => CommitListView::Simple,
            CommitListView::Simple => CommitListView::Focused,
        }
    }

    /// The same walk backwards (`L`).
    pub fn prev(self) -> Self {
        match self {
            CommitListView::Focused => CommitListView::Simple,
            CommitListView::Graph => CommitListView::Focused,
            CommitListView::Simple => CommitListView::Graph,
        }
    }

    /// The name of the view as the settings file spells it (`view`).
    pub fn label(self) -> &'static str {
        match self {
            CommitListView::Simple => "simple",
            CommitListView::Graph => "graph",
            CommitListView::Focused => "focused",
        }
    }
}

/// A key of the view on screen as an entry of its menu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuKey {
    /// The text of the entry, the key at its end ("Pop\u{2026}  p").
    pub label: &'static str,
    pub key: crossterm::event::KeyCode,
    /// The section of the menu (`ContextMenuAction::section`).
    pub section: &'static str,
    /// Loses something: drawn red, under the entries that do not.
    pub danger: bool,
}

/// One entry of the right-click menu. Which ones a menu holds depends on
/// where the click was (`features/context_menu.rs`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ContextMenuAction {
    /// Copy the text selected with the mouse; first in the menu when
    /// there is a selection.
    CopySelection,
    ViewDetails,
    HideDetails,
    CopyHash,
    CopyAuthor,
    CopyCommitMessage,
    CopyChangedFiles,
    CopyAllInfo,
    CopyDiffPatch,
    /// Jump the cursor to the mainline merge that brought this commit in (m).
    GotoMergeCommit,
    /// Drill into that merge with this commit selected (`\` / Shift+Enter).
    DrillIntoMerge,
    /// A message editor: all of its text, selected or not.
    CopyWholeText,
    /// Paste the clipboard text; reads "No clipboard" when there is none.
    PasteClipboard,
    /// Open the branches / tags screen on a ref at this commit.
    ShowRefsHere,
    NewBranchHere,
    NewTagHere,
    /// Push the current branch up to this commit and no further (`w`).
    PushUpToHere,
    /// Pull into the current branch (`F`).
    Pull,
    /// Revert this commit on the current branch (`R`): a new commit, no
    /// history rewritten; asks first.
    RevertCommit,
    EditCommit,
    SquashFromHere,
    /// Put what is staged into this commit (`A`); asks first.
    PutStagedInto,
    /// Delete this commit from the current branch (`D`); asks first.
    DeleteCommit,
    /// Soft reset of the current branch to this commit.
    ResetSoftHere,
    /// Open the find bar of the diff pane (`/` there, `Ctrl+F`).
    FindInDiff,
    // The search of the diff that is kept: `n`, `N`, `z` (one of the
    // two, by what the pane shows) and `Z`.
    DiffFindNext,
    DiffFindPrevious,
    DiffFindOnly,
    DiffFindAll,
    DiffFindDrop,
    /// The setting `diff_changed_words` on or off (one of the two, by
    /// what it is now).
    MarkDiffWords,
    HideDiffWords,
    /// Open the `:` bar of the diff pane: go to a line.
    GoToLine,
    /// Open the `:` bar of the commit list: go to a row or a commit.
    GoTo,
    /// Open the find bar of the files pane (`/` there).
    FindFile,
    // The search for a file that is kept, as for the diff.
    FileFindNext,
    FileFindPrevious,
    FileFindOnly,
    FileFindAll,
    FileFindDrop,
    /// Open the search of the commit list (`/` there).
    SearchCommits,
    // The search of the commit list that has matches: `n`, `N`, `z`, `Z`.
    SearchNext,
    SearchPrevious,
    SearchOnly,
    SearchAll,
    SearchDrop,
    // About the file the menu was opened on (`App::menu_file`).
    /// Its path from the root of the repository.
    CopyFilePath,
    /// Root of the repository + that path.
    CopyFileFullPath,
    CopyFileName,
    /// `path:line` of the diff line the menu was opened on.
    CopyFilePathLine,
    /// The line of a diff under the menu: go to the commit that wrote it
    /// before (`features::line_origin`).
    ShowLineOrigin,
    /// Search the commit list for the commits that changed the file.
    FindFileInHistory,
    /// Narrow the patch to the file; `ShowAllFiles` shows all again.
    ShowOnlyFile,
    ShowAllFiles,
    /// Staging: what `Space` does with the file.
    StageFile,
    /// Staging, on a file with unstaged changes: what `x` does.
    DiscardFile,
    /// Staging, on an untracked file or folder: what `d` does.
    DeleteFile,
    /// Staging: the stash popup of `W`, on the answer for this file.
    StashFile,
    /// Staging, on the row of an untracked folder: what `Enter` does.
    OpenFolder,
    /// Staging, on a file in conflict: what `Enter` does.
    ResolveConflict,
    /// Staging, inside a folder: what `Esc` does.
    FolderUp,
    /// Hand the terminal to `$VISUAL` / `$EDITOR` with the file.
    OpenInEditor,
    // About the commit under the cursor of the commits pane (branches
    // and tags views).
    /// Cherry-pick it into the checked-out branch (`c` there); asks first.
    PickCommit,
    PaneCommitCopyHash,
    PaneCommitCopySubject,
    /// Open the filter of the commits pane (`/` there).
    PaneCommitFilter,
    // About the repository under the cursor of the Repositories view.
    RepoCopyName,
    RepoCopyPath,
    RepoCopyBranch,
    RepoCopyOrigin,
    /// Everything the Details pane says, as text.
    RepoCopyInfo,
    /// What `Enter`, `a` and `x` do there.
    RepoOpen,
    RepoAdd,
    RepoForget,
    // About the entry under the cursor of the Reflog view.
    /// What `n`, `t` and `c` do there.
    ReflogNewBranch,
    ReflogNewTag,
    ReflogPick,
    /// The branch the entry's checkout left, when it is gone: a new
    /// branch with its name where it was.
    ReflogBranchAgain,
    /// Check the commit of the entry out, without a branch.
    ReflogSwitch,
    /// Leave the view for the commit list, the cursor on the commit.
    ReflogShowInList,
    /// The Changes pane: what the entry changed, or its commit (`d`).
    ReflogEntryDiff,
    ReflogCopyHash,
    /// `HEAD@{3}`.
    ReflogCopySelector,
    /// Options view: the whole text of the "About this setting" pane.
    OptionCopyDescription,
    /// The whole text of the Details pane of the view on screen
    /// (`ui::screens::details_text`).
    CopyDetails,
    /// The whole diff of what the view on screen has selected
    /// (`App::diff_whole_lines`).
    CopyDiff,
    /// The part of that diff of the file the menu was opened on.
    CopyFileDiff,
    /// Staging: `git diff --cached`, every staged change.
    CopyStagedDiff,
    /// Staging: `git diff`, every change that is not staged.
    CopyUnstagedDiff,
    /// A key of the view on screen: the entry presses it, so it asks
    /// what the key asks and refuses what the key refuses. The menus of
    /// the Stashes, Undo and Branches and tags lists and of the debugger.
    ViewKey(MenuKey),
    /// Move the checked-out branch to the commit of the entry; asks first.
    ReflogPutBack,
    /// Keep this commit, branch or tag as the first of a comparison.
    CompareMark,
    CompareWithMarked,
    /// The same as `CompareMark`, while another one is marked.
    CompareMarkInstead,
    /// Drop the mark, on the marked one: there `|` does it too.
    CompareUnmark,
    /// Drop the mark, on another one.
    CompareForgetMark,
    /// The branch under the cursor with the one checked out.
    CompareWithCurrent,
    CompareWithDisk,
    /// Compare view: the other way to compare the same two.
    CompareSinceParted,
    CompareAsTheyAre,
    /// Conflict editor: what has no key there.
    Conflict(crate::app::features::conflict::ConflictEntry),
    /// The page of the commit, branch or tag on the web.
    Web(crate::app::features::web::WebEntry),
}

impl ContextMenuAction {
    /// An entry that is there only sometimes (selection, clipboard). It
    /// gets a separator after it, and when it leads the menu its number is
    /// 0, so the numbers of the fixed entries stay the same.
    pub fn is_dynamic(self) -> bool {
        matches!(self, Self::CopySelection | Self::PasteClipboard)
    }

    /// Rewrites history — rendered below a divider so the eye learns the
    /// fence between "look" and "touch".
    pub fn is_destructive(self) -> bool {
        match self {
            Self::ViewKey(key) => key.danger,
            Self::Conflict(entry) => entry.drops_choices(),
            _ => matches!(
                self,
                Self::EditCommit
                    | Self::SquashFromHere
                    | Self::PutStagedInto
                    | Self::DeleteCommit
                    | Self::ResetSoftHere
                    | Self::ReflogPutBack
            ),
        }
    }

    /// The entry that presses `key` of the view on screen.
    pub const fn key(label: &'static str, key: crossterm::event::KeyCode, section: &'static str) -> Self {
        Self::ViewKey(MenuKey { label, key, section, danger: false })
    }

    /// The same for a key that loses something (it asks first).
    pub const fn danger_key(label: &'static str, key: crossterm::event::KeyCode, section: &'static str) -> Self {
        Self::ViewKey(MenuKey { label, key, section, danger: true })
    }

    /// The section of the menu the entry is in. A separator is drawn
    /// between two sections and carries the name of the one under it;
    /// "" is a section without a name (the dynamic entries).
    pub fn section(self) -> &'static str {
        match self {
            Self::CopySelection | Self::CopyWholeText | Self::PasteClipboard => "",
            Self::CopyHash
            | Self::CopyAuthor
            | Self::CopyCommitMessage
            | Self::CopyChangedFiles
            | Self::CopyAllInfo
            | Self::CopyDiffPatch
            | Self::PaneCommitCopyHash
            | Self::PaneCommitCopySubject
            | Self::RepoCopyName
            | Self::RepoCopyPath
            | Self::RepoCopyBranch
            | Self::RepoCopyOrigin
            | Self::RepoCopyInfo
            | Self::ReflogCopyHash
            | Self::ReflogCopySelector
            | Self::OptionCopyDescription
            | Self::CopyDetails
            | Self::CopyDiff => "copy",
            Self::CopyStagedDiff | Self::CopyUnstagedDiff => "copy changes",
            Self::ViewKey(key) => key.section,
            Self::Conflict(entry) => entry.section(),
            Self::Web(entry) => entry.section(),
            Self::ReflogNewBranch | Self::ReflogBranchAgain | Self::ReflogNewTag => "create",
            Self::ReflogPick | Self::ReflogSwitch => "apply",
            Self::ReflogShowInList | Self::ReflogEntryDiff => "view",
            Self::ReflogPutBack => "rewrites history",
            Self::CompareMark
            | Self::CompareWithMarked
            | Self::CompareMarkInstead
            | Self::CompareUnmark
            | Self::CompareForgetMark
            | Self::CompareWithCurrent
            | Self::CompareWithDisk
            | Self::CompareSinceParted
            | Self::CompareAsTheyAre => "compare",
            Self::RepoOpen | Self::RepoAdd | Self::RepoForget => "repository",
            Self::GotoMergeCommit | Self::DrillIntoMerge => "merge",
            Self::ViewDetails
            | Self::HideDetails
            | Self::ShowRefsHere
            | Self::ShowLineOrigin
            | Self::MarkDiffWords
            | Self::HideDiffWords => "view",
            Self::NewBranchHere | Self::NewTagHere => "create",
            Self::PushUpToHere | Self::Pull => "remote",
            // The fence between "look" and "touch".
            Self::EditCommit
            | Self::SquashFromHere
            | Self::PutStagedInto
            | Self::DeleteCommit
            | Self::ResetSoftHere => "rewrites history",
            Self::FindInDiff
            | Self::GoToLine
            | Self::DiffFindNext
            | Self::DiffFindPrevious
            | Self::DiffFindOnly
            | Self::DiffFindAll
            | Self::DiffFindDrop => "find in diff",
            Self::FindFile
            | Self::FileFindNext
            | Self::FileFindPrevious
            | Self::FileFindOnly
            | Self::FileFindAll
            | Self::FileFindDrop => "find file",
            Self::SearchCommits
            | Self::GoTo
            | Self::SearchNext
            | Self::SearchPrevious
            | Self::SearchOnly
            | Self::SearchAll
            | Self::SearchDrop => "search",
            Self::CopyFilePath
            | Self::CopyFileFullPath
            | Self::CopyFileName
            | Self::CopyFilePathLine
            | Self::CopyFileDiff
            | Self::FindFileInHistory
            | Self::ShowOnlyFile
            | Self::ShowAllFiles
            | Self::StageFile
            | Self::DiscardFile
            | Self::DeleteFile
            | Self::StashFile
            | Self::OpenFolder
            | Self::ResolveConflict
            | Self::FolderUp
            | Self::OpenInEditor => "file",
            // Sections of their own, under the copy entries of the commit.
            Self::PickCommit | Self::RevertCommit => "apply",
            Self::PaneCommitFilter => "find",
        }
    }

    /// The text of the entry, with the key that does the same from the
    /// list where there is one. Only the paste entry reads differently
    /// without a clipboard.
    pub fn label(self, clipboard_available: bool) -> &'static str {
        match self {
            Self::Web(entry) => entry.label(),
            Self::CopySelection => "Copy selection  Ctrl+C",
            Self::FindInDiff => "Find in diff\u{2026}  /",
            Self::ShowLineOrigin => "Show where this line comes from",
            Self::MarkDiffWords => "Mark changed words",
            Self::HideDiffWords => "Do not mark changed words",
            Self::GoToLine => "Go to line\u{2026}  :",
            Self::GoTo => "Go to row, hash, author, file\u{2026}  :",
            Self::DiffFindNext => "Next match  n",
            Self::DiffFindPrevious => "Previous match  N",
            Self::DiffFindOnly => "Only lines with matches  z",
            Self::DiffFindAll => "All lines  z",
            Self::DiffFindDrop => "Drop the search  Z",
            Self::FindFile => "Find file\u{2026}  /",
            Self::FileFindNext => "Next file found  n",
            Self::FileFindPrevious => "Previous file found  N",
            Self::FileFindOnly => "Only files found  z",
            Self::FileFindAll => "All files  z",
            Self::FileFindDrop => "Drop the file search  Z",
            Self::SearchCommits => "Search commits\u{2026}  /",
            Self::SearchNext => "Next commit found  n",
            Self::SearchPrevious => "Previous commit found  N",
            Self::SearchOnly => "Only commits found  z",
            Self::SearchAll => "All commits  z",
            Self::SearchDrop => "Drop the search  Z",
            Self::CopyFilePath => "Copy relative path",
            Self::CopyFileFullPath => "Copy full path",
            Self::CopyFileName => "Copy file name",
            Self::CopyFilePathLine => "Copy path:line",
            Self::FindFileInHistory => "Find this file in history",
            Self::ShowOnlyFile => "Show only this file",
            Self::ShowAllFiles => "Show all files",
            Self::StageFile => "Stage / unstage  Space",
            Self::DiscardFile => "Discard changes  x",
            Self::DeleteFile => "Delete  d",
            Self::StashFile => "Stash this file\u{2026}  W",
            Self::OpenFolder => "Open folder  Enter",
            Self::ResolveConflict => "Resolve conflict\u{2026}  Enter",
            Self::FolderUp => "Up one folder  Esc",
            Self::OpenInEditor => "Open in editor",
            Self::PickCommit => "Cherry-pick into the current branch\u{2026}  c",
            Self::PaneCommitCopyHash => "Copy full hash",
            Self::PaneCommitCopySubject => "Copy subject",
            Self::PaneCommitFilter => "Filter the commits\u{2026}  /",
            Self::RepoCopyName => "Copy repository name  y",
            Self::RepoCopyPath => "Copy path",
            Self::RepoCopyBranch => "Copy branch name",
            Self::RepoCopyOrigin => "Copy origin URL",
            Self::RepoCopyInfo => "Copy all of the details",
            Self::RepoOpen => "Open this repository  Enter",
            Self::RepoAdd => "Add a repository\u{2026}  A",
            Self::RepoForget => "Take off the list\u{2026}  x",
            Self::ReflogNewBranch => "New branch here\u{2026}  B",
            Self::ReflogBranchAgain => "Make the branch left here again\u{2026}",
            Self::ReflogNewTag => "New tag here\u{2026}  T",
            Self::ReflogPick => "Cherry-pick into the current branch\u{2026}  c",
            Self::ReflogSwitch => "Switch to this commit (detached)\u{2026}",
            Self::ReflogShowInList => "Show in the commit list",
            Self::ReflogEntryDiff => "Changes of the entry / of its commit  d",
            Self::ReflogCopyHash => "Copy full hash  y",
            Self::ReflogCopySelector => "Copy the entry's name (HEAD@{n})",
            Self::OptionCopyDescription => "Copy description  y",
            Self::CopyDetails => "Copy details",
            Self::CopyDiff => "Copy all diff changes",
            Self::CopyFileDiff => "Copy diff of this file",
            Self::CopyStagedDiff => "Copy all staged changes",
            Self::CopyUnstagedDiff => "Copy all unstaged changes",
            Self::ViewKey(key) => key.label,
            Self::Conflict(entry) => entry.label(),
            Self::CompareMark => "Mark to compare  |",
            Self::CompareWithMarked => "Compare with the marked one  |",
            Self::CompareMarkInstead => "Mark this one instead",
            Self::CompareUnmark => "Unmark  |",
            Self::CompareForgetMark => "Unmark",
            Self::CompareWithCurrent => "Compare with the branch you are on",
            Self::CompareWithDisk => "Compare with the uncommitted changes",
            Self::CompareSinceParted => "Only what it did since they parted",
            Self::CompareAsTheyAre => "All that differs, as they are now",
            Self::ReflogPutBack => "Put the current branch back to this entry\u{2026}",
            Self::ViewDetails => "View details",
            Self::HideDetails => "Hide details",
            Self::CopyHash => "Copy hash",
            Self::CopyAuthor => "Copy author",
            Self::CopyCommitMessage => "Copy commit message",
            Self::CopyChangedFiles => "Copy changed files info",
            Self::CopyAllInfo => "Copy info",
            Self::CopyDiffPatch => "Copy diff/patch",
            Self::GotoMergeCommit => "Go to merge commit  m",
            Self::DrillIntoMerge => "Drill into merge  \\",
            Self::ShowRefsHere => "Branches / tags at this commit",
            Self::NewBranchHere => "New branch here\u{2026}  B",
            Self::NewTagHere => "New tag here\u{2026}  T",
            Self::PushUpToHere => "Push the branch up to here\u{2026}  w",
            Self::EditCommit => "Edit commit\u{2026}  e",
            Self::SquashFromHere => "Squash from here\u{2026}  C",
            Self::PutStagedInto => "Put the staged changes into this commit\u{2026}  A",
            Self::Pull => "Pull into the current branch  F",
            Self::RevertCommit => "Revert commit\u{2026}  R",
            Self::DeleteCommit => "Delete commit\u{2026}  D",
            Self::ResetSoftHere => "Reset branch to here, keep changes staged\u{2026} (soft)",
            Self::CopyWholeText => "Copy whole text",
            Self::PasteClipboard if clipboard_available => "Paste from clipboard",
            Self::PasteClipboard => "No clipboard",
        }
    }

    /// The text of the entry as the open menu has it: `label`, and which
    /// pull request it is.
    pub fn text(self, clipboard_available: bool) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Web(entry) => entry.text(),
            _ => self.label(clipboard_available).into(),
        }
    }
}

/// The open right-click menu.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenuState {
    /// Screen cell that was clicked: the menu's top-left corner, moved
    /// back inside the screen when it would not fit (`context_menu_rect`).
    pub x: u16,
    pub y: u16,
    pub actions: Vec<ContextMenuAction>,
    /// Index into `actions` of the highlighted entry.
    pub selected: usize,
    /// The clipboard had text when the menu was opened.
    pub clipboard_available: bool,
}

impl ContextMenuState {
    /// A separator row is drawn under entry `index`: after a dynamic
    /// entry and between two sections. Never under the last entry.
    pub fn has_separator_after(&self, index: usize) -> bool {
        index + 1 < self.actions.len()
            && (self.actions[index].is_dynamic()
                || self.actions[index].section() != self.actions[index + 1].section())
    }

    /// The text on the separator under entry `index`: the name of the
    /// section that starts there ("" when it has none).
    pub fn separator_label(&self, index: usize) -> &'static str {
        self.actions.get(index + 1).map_or("", |next| next.section())
    }

    /// Rows inside the menu's border: the entries and the separators.
    pub fn content_line_count(&self) -> usize {
        self.actions.len()
            + (0..self.actions.len())
                .filter(|&index| self.has_separator_after(index))
                .count()
    }

    /// The entry on content row `row` (0 = first row inside the border);
    /// `None` on a separator and below the last entry.
    pub fn action_index_at_content_row(&self, row: usize) -> Option<usize> {
        let mut content_row = 0;
        for index in 0..self.actions.len() {
            if row == content_row {
                return Some(index);
            }
            content_row += 1;
            if self.has_separator_after(index) {
                if row == content_row {
                    return None;
                }
                content_row += 1;
            }
        }
        None
    }

    /// The first content row drawn when `height` rows fit inside the
    /// border: a menu taller than the screen moves with its cursor.
    pub fn first_row(&self, height: usize) -> usize {
        let rows = self.content_line_count();
        let selected = (0..rows).find(|row| self.action_index_at_content_row(*row) == Some(self.selected));
        selected.unwrap_or(0).saturating_sub(height / 2).min(rows.saturating_sub(height))
    }

    /// The number key of entry `index`. Entries count from 1; a dynamic
    /// entry in front is 0, so the rest keep their numbers with or
    /// without it.
    pub fn shortcut_for(&self, index: usize) -> usize {
        if self
            .actions
            .first()
            .is_some_and(|action| action.is_dynamic())
        {
            index
        } else {
            index + 1
        }
    }

    /// The entry a number key picks; `None` when no entry has that number.
    pub fn action_index_for_shortcut(&self, shortcut: usize) -> Option<usize> {
        self.actions
            .iter()
            .enumerate()
            .find_map(|(index, _)| (self.shortcut_for(index) == shortcut).then_some(index))
    }
}

/// Text selected with the mouse, in screen cells. The mouse code only
/// knows cells; the words and the text under them are known when the
/// frame is drawn. So a double-click sets one of the request flags below
/// and the renderer (`ui/renderer.rs`) carries it out on the drawn buffer,
/// clears the flag and fills in `text`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextSelection {
    /// Where the selection starts and ends, both cells included. The end
    /// may be before the start (a drag up or left).
    pub start_column: u16,
    pub start_row: u16,
    pub end_column: u16,
    pub end_row: u16,
    /// The selected text as last drawn: what Ctrl+C copies.
    pub text: String,
    /// Request: make the selection the word under the start cell.
    pub select_word: bool,
    /// Request: grow the end to the end of the next word on the row.
    pub expand_next_word: bool,
    /// Request: grow the end to the right edge of the pane, same row.
    pub extend_to_row_end: bool,
    /// Request: grow the end to the last cell of the pane.
    pub extend_to_panel_end: bool,
    /// Request: select the whole pane.
    pub select_all_panel: bool,
    /// How far repeated double-clicks have grown the selection: 0 a drag,
    /// 1 a word, 2 plus the next word, 3 to the row's end, 4 to the pane's
    /// end, 5 the whole pane.
    pub word_selection_level: u8,
    /// The pane the selection started in; it never leaves these cells.
    pub panel_start_column: u16,
    pub panel_start_row: u16,
    pub panel_end_column: u16,
    pub panel_end_row: u16,
    /// Levels 4 and 5: the pane's own text (from the selection's start,
    /// or all of it), with the lines that are scrolled out of sight. When
    /// set, it is what gets copied, not what the cells show.
    pub all_panel_text: Option<String>,
}

/// A row in the visible commit list — either a real commit or a collapsed-branch placeholder.
#[derive(Debug, Clone)]
pub enum VisibleRow {
    Commit {
        /// Index into `App::commits`.
        idx: usize,
        /// Masked views (collapse/drill/filter) compute their own window
        /// prefixes; `None` means "read the commit's own prefix" — the plain
        /// list never clones prefix strings into rows.
        prefix_override: Option<(String, Vec<u8>)>,
        /// Nesting level under a group header (0 = top level). The renderer
        /// indents purely from this value, so any row producer (full list,
        /// drill scope, future filters) renders correctly.
        depth: usize,
    },
    /// Stands for the commits a collapsed merge brought in.
    CollapsedBranch {
        /// How many commits the row hides.
        count: usize,
        /// Full hash of the merge commit they belong to.
        merge_hash: String,
    },
    /// The drilled-into merge commit pinned at the top of a drill view.
    /// Read-only: not a `Commit` row, so drill/collapse/edit ignore it.
    /// Carries a graph prefix so the tree connects it to its branch rows.
    DrillHeader {
        idx: usize,
        prefix_override: Option<(String, Vec<u8>)>,
    },
    /// "Uncommitted changes" on top of the top-level list (see
    /// `features/working_tree.rs`). Not a commit: every commit action
    /// ignores it.
    WorkingTree,
}

/// State for the interactive squash mode.
pub struct SquashState {
    /// Index into `App::commits` of the commit that will be kept.
    pub base_idx: usize,
    /// Indices into `App::commits` of commits to absorb into the base.
    pub squash_set: HashSet<usize>,
}

/// State for move mode: a live preview only, git is untouched until confirm.
pub struct MoveState {
    /// Indices into `App::commits` of the movable run, newest first.
    pub chain: Vec<usize>,
    /// Chain position the commit came from / currently previews at.
    /// Equal when it has not been moved (yet, or back).
    pub from: usize,
    pub pos: usize,
}

impl MoveState {
    /// Which commit a row shows while the move is previewed: the row that
    /// normally shows `idx` shows the returned commit instead.
    pub fn display_idx(&self, idx: usize) -> usize {
        // Only the rows between the old and the new place change: the
        // moved commit shows at `pos`, the others shift one row towards
        // the place it left.
        let (lo, hi) = (self.from.min(self.pos), self.from.max(self.pos));
        let Some(k) = self.chain[lo..=hi]
            .iter()
            .position(|&i| i == idx)
            .map(|k| k + lo)
        else {
            return idx;
        };
        if k == self.pos {
            self.chain[self.from]
        } else if self.from < self.pos {
            self.chain[k + 1]
        } else {
            self.chain[k - 1]
        }
    }
}

#[cfg(test)]
mod tests {
    /// While a move is previewed the moved commit shows at its new place
    /// and the rows it passed shift by one; rows outside stay.
    #[test]
    fn move_state_previews_shifted_rows() {
        let chain = vec![10, 11, 12, 13];
        let shown = |from, pos| {
            let m = super::MoveState {
                chain: chain.clone(),
                from,
                pos,
            };
            chain.iter().map(|&i| m.display_idx(i)).collect::<Vec<_>>()
        };
        assert_eq!(shown(1, 1), [10, 11, 12, 13]);
        assert_eq!(shown(0, 2), [11, 12, 10, 13]); // moved down
        assert_eq!(shown(3, 1), [10, 13, 11, 12]); // moved up
    }

    /// `new file mode`, `deleted file mode` and `rename from` lines make
    /// a file A, D and R.
    #[test]
    fn diff_parser_detects_file_statuses() {
        let lines: Vec<String> = [
            "diff --git a/new.rs b/new.rs",
            "new file mode 100644",
            "+++ b/new.rs",
            "+hello",
            "diff --git a/gone.rs b/gone.rs",
            "deleted file mode 100644",
            "--- a/gone.rs",
            "-bye",
            "diff --git a/old.rs b/renamed.rs",
            "rename from old.rs",
            "rename to renamed.rs",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let statuses: Vec<char> = super::parse_diff_files(&lines)
            .into_iter()
            .map(|file| file.status)
            .collect();
        assert_eq!(statuses, vec!['A', 'D', 'R']);
    }

    use super::{ContextMenuAction, ContextMenuState};

    /// Destructive entries sit last, fenced by a separator, and keep working
    /// number shortcuts.
    #[test]
    fn context_menu_fences_destructive_actions() {
        let menu = ContextMenuState {
            x: 0,
            y: 0,
            actions: vec![
                ContextMenuAction::CopyHash,
                ContextMenuAction::ViewDetails,
                ContextMenuAction::EditCommit,
                ContextMenuAction::SquashFromHere,
            ],
            selected: 0,
            clipboard_available: false,
        };
        assert!(ContextMenuAction::EditCommit.is_destructive());
        assert!(ContextMenuAction::SquashFromHere.is_destructive());
        assert!(!ContextMenuAction::CopyHash.is_destructive());
        // Fence right before the first destructive entry...
        assert!(menu.has_separator_after(1));
        // ...but not between the two destructive entries.
        assert!(!menu.has_separator_after(2));
        // Shortcuts stay continuous across the fence.
        assert_eq!(menu.action_index_for_shortcut(3), Some(2));
        assert_eq!(menu.action_index_for_shortcut(4), Some(3));
    }

    use super::parse_diff_files;

    /// Each `diff --git` starts a file at its line; `+` / `-` lines are
    /// counted, the `+++` / `---` name lines are not.
    #[test]
    fn a_path_with_blanks_has_no_tab_at_its_end() {
        let lines = ["diff --git a/my dir/a b.txt b/my dir/a b.txt", "--- a/my dir/a b.txt\t", "+++ b/my dir/a b.txt\t"].map(String::from);
        assert_eq!(parse_diff_files(&lines)[0].path, "my dir/a b.txt");
    }

    #[test]
    fn parses_file_sections_and_line_counts() {
        let lines = vec![
            "diff --git a/src/a.rs b/src/a.rs".to_string(),
            "--- a/src/a.rs".to_string(),
            "+++ b/src/a.rs".to_string(),
            "+added".to_string(),
            "-removed".to_string(),
            "diff --git a/src/b.rs b/src/b.rs".to_string(),
            "+another".to_string(),
        ];

        assert_eq!(
            parse_diff_files(&lines),
            vec![
                super::CommitDiffFile {
                    path: "src/a.rs".into(),
                    diff_line: 0,
                    additions: 1,
                    deletions: 1,
                    status: 'M',
                },
                super::CommitDiffFile {
                    path: "src/b.rs".into(),
                    diff_line: 5,
                    additions: 1,
                    deletions: 0,
                    status: 'M',
                },
            ]
        );
    }
}

#[cfg(test)]
mod menu_and_view_tests {
    use super::{CommitListView, ContextMenuAction, ContextMenuState};

    fn menu(actions: Vec<ContextMenuAction>) -> ContextMenuState {
        ContextMenuState {
            x: 0,
            y: 0,
            actions,
            selected: 0,
            clipboard_available: true,
        }
    }

    /// The items are numbered from 1. "Copy selection" (or "Paste"), when
    /// it leads the menu, is 0: the numbers of the others do not change
    /// with it.
    #[test]
    fn menu_items_are_numbered_from_one_and_a_leading_dynamic_item_is_zero() {
        use ContextMenuAction::{CopyAuthor, CopyHash, CopySelection};
        let plain = menu(vec![CopyHash, CopyAuthor]);
        assert_eq!((plain.shortcut_for(0), plain.shortcut_for(1)), (1, 2));
        assert_eq!(plain.action_index_for_shortcut(1), Some(0));
        assert_eq!(plain.action_index_for_shortcut(2), Some(1));
        assert_eq!(plain.action_index_for_shortcut(0), None);
        assert_eq!(plain.action_index_for_shortcut(3), None);

        let with_selection = menu(vec![CopySelection, CopyHash, CopyAuthor]);
        assert_eq!(with_selection.action_index_for_shortcut(0), Some(0));
        assert_eq!(with_selection.action_index_for_shortcut(1), Some(1), "Copy hash is still 1");
        assert_eq!(with_selection.action_index_for_shortcut(2), Some(2));
    }

    /// Rows of the menu: an item a row, and a separator row after a
    /// dynamic item, before the details item and before the first
    /// rewriting one. A separator is no item.
    #[test]
    fn menu_rows_are_items_and_separators() {
        use ContextMenuAction::{CopyHash, CopySelection, EditCommit, SquashFromHere, ViewDetails};
        let state = menu(vec![
            CopySelection,
            CopyHash,
            ViewDetails,
            EditCommit,
            SquashFromHere,
        ]);
        let separators: Vec<bool> = (0..5).map(|index| state.has_separator_after(index)).collect();
        assert_eq!(separators, [true, true, true, false, false]);
        // Each separator names the section under it.
        let labels: Vec<&str> = (0..5).map(|index| state.separator_label(index)).collect();
        assert_eq!(labels, ["copy", "view", "rewrites history", "rewrites history", ""]);
        assert_eq!(state.content_line_count(), 8);
        let rows: Vec<Option<usize>> = (0..9)
            .map(|row| state.action_index_at_content_row(row))
            .collect();
        assert_eq!(
            rows,
            [
                Some(0),
                None,
                Some(1),
                None,
                Some(2),
                None,
                Some(3),
                Some(4),
                None
            ]
        );
        assert_eq!(menu(Vec::new()).content_line_count(), 0);
        assert_eq!(menu(Vec::new()).action_index_at_content_row(0), None);
    }

    /// The paste item says when there is nothing to paste; every other
    /// label is the same either way. No two items read the same.
    #[test]
    fn menu_labels_are_distinct_and_only_paste_depends_on_the_clipboard() {
        use ContextMenuAction::*;
        let all = [
            CopySelection,
            ViewDetails,
            HideDetails,
            CopyHash,
            CopyAuthor,
            CopyCommitMessage,
            CopyChangedFiles,
            CopyAllInfo,
            CopyDiffPatch,
            GotoMergeCommit,
            DrillIntoMerge,
            CopyWholeText,
            PasteClipboard,
            ShowRefsHere,
            NewBranchHere,
            NewTagHere,
            PushUpToHere,
            Pull,
            RevertCommit,
            EditCommit,
            SquashFromHere,
            PutStagedInto,
            DeleteCommit,
            ResetSoftHere,
            PickCommit,
            PaneCommitCopyHash,
            PaneCommitCopySubject,
            PaneCommitFilter,
            RepoCopyName,
            RepoCopyPath,
            RepoCopyBranch,
            RepoCopyOrigin,
            RepoCopyInfo,
            RepoOpen,
            RepoAdd,
            RepoForget,
            OptionCopyDescription,
            CopyDetails,
            CopyDiff,
            ShowLineOrigin,
            MarkDiffWords,
            HideDiffWords,
            CopyFileDiff,
            CopyStagedDiff,
            CopyUnstagedDiff,
            CompareMark,
            CompareWithMarked,
            CompareMarkInstead,
            CompareUnmark,
            CompareForgetMark,
            CompareWithCurrent,
            CompareWithDisk,
            CompareSinceParted,
            CompareAsTheyAre,
            ContextMenuAction::key("Apply  a", crossterm::event::KeyCode::Char('a'), "apply"),
        ];
        let mut labels = std::collections::HashSet::new();
        for action in all {
            let label = action.label(true);
            assert!(!label.is_empty());
            assert!(labels.insert(label), "{label:?} twice");
            if action == PasteClipboard {
                assert_eq!(label, "Paste from clipboard");
                assert_eq!(action.label(false), "No clipboard");
            } else {
                assert_eq!(action.label(false), label);
            }
            assert_eq!(
                action.is_dynamic(),
                matches!(action, CopySelection | PasteClipboard)
            );
        }
        // The labels name the key that does the same from the list.
        assert!(GotoMergeCommit.label(true).ends_with(" m"));
        assert!(DrillIntoMerge.label(true).ends_with("\\"));
        assert!(NewBranchHere.label(true).ends_with("  B"));
        assert!(NewTagHere.label(true).ends_with("  T"));
        assert!(PushUpToHere.label(true).ends_with("  w"));
        assert!(Pull.label(true).ends_with(" F"));
        assert!(PickCommit.label(true).ends_with(" c"));
        assert!(RevertCommit.label(true).ends_with(" R"));
    }

    /// `l` goes focused, graph, simple and around; `L` the other way; the
    /// label is what the settings file takes.
    #[test]
    fn list_views_cycle_both_ways() {
        let views = [
            CommitListView::Focused,
            CommitListView::Graph,
            CommitListView::Simple,
        ];
        for (at, view) in views.iter().enumerate() {
            assert_eq!(view.next(), views[(at + 1) % 3]);
            assert_eq!(view.prev(), views[(at + 2) % 3]);
            assert_eq!(view.next().prev(), *view);
        }
        let labels: Vec<&str> = views.iter().map(|view| view.label()).collect();
        assert_eq!(labels, ["focused", "graph", "simple"]);
    }
}

/// How the diff panes show their text, and where the one on screen
/// stands sideways. Wrapping, line numbers and changed words are settings
/// (`diff_wrap`, `diff_line_numbers`, `diff_changed_words`), the same for
/// every pane; the rest is what the last frame drew.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiffLook {
    /// Long lines go on in the next rows.
    pub wrap: bool,
    /// The old and the new line number stand before each line.
    pub numbers: bool,
    /// The words that changed are marked in a removed and an added line.
    pub words: bool,
    /// Columns cut off at the left. Keys only add to it; the drawing
    /// stops it at the longest line on screen. Nothing with wrapping.
    pub shift: usize,
    /// Which text the shift belongs to (where its lines are kept and how
    /// many they are): another commit or file starts at column 0 again.
    pub shown: (usize, usize),
    /// Staging: a column before everything else marks these lines (from,
    /// to the line after the last), the hunk the keys act on. An empty
    /// range keeps the column free, so the text does not move when the
    /// pane gets the keys. `None` in every other diff: no such column.
    pub mark: Option<(usize, usize)>,
    /// Columns the line numbers and the mark took in the last frame: no
    /// text there, so a selection by the mouse starts after them.
    pub gutter: u16,
    /// Columns of text the pane had in the last frame (the line numbers
    /// taken off), and how many lines of the diff it showed: a match of
    /// the search outside of these is scrolled to.
    pub columns: usize,
    pub lines_drawn: usize,
    /// The search inside the diff on screen (`features::diff_find`):
    /// its matches are marked in the text, its bar is on the lower border.
    pub find: crate::app::features::diff_find::DiffFind,
    /// The text `find` took from the code search of the commit list.
    pub code_find: Option<String>,
    /// The search for a file in the files pane on screen
    /// (`features::file_find`).
    pub file_find: crate::app::features::file_find::FileFind,
    /// The `:` bar while it is typed into (`features::go`): on the lower
    /// border of the diff pane, or of the commit list.
    pub go: Option<crate::app::features::go::GoBar>,
}

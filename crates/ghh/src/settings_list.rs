//! The list of settings: every setting a user sets, with its label, its
//! kind, its range, its default and its text. The Options view shows this
//! list; `get` and `set` read and change a setting of a `RepoSettings` by
//! its key (`pull_mode`, `splits.refs.list_pct`), so the view, the reload
//! of a changed file and the save need no code per setting.
//!
//! A setting added to `RepoSettings` gets a row here: the tests compare
//! this list with the example file and with `docs/SETTINGS.md`.

use crate::settings::RepoSettings;
use serde_json::Value;

/// What values a setting takes; `set` checks a value against it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// `yes` / `no`.
    Bool,
    /// One of these.
    Choice(&'static [&'static str]),
    /// A whole number from the first to the second.
    Number(u64, u64),
    /// Free text; empty = not set.
    Text,
}

/// One setting: a row of the Options view.
pub struct Setting {
    /// Where it is in a settings file: `pull_mode`, `splits.refs.list_pct`.
    pub key: &'static str,
    /// One of `GROUPS`.
    pub group: &'static str,
    /// The short name the list shows.
    pub label: &'static str,
    pub kind: Kind,
    /// The value when no file sets it, as `get` gives it.
    pub default: &'static str,
    /// A change works in the running program; else at the next start.
    pub at_once: bool,
    /// The explanation shown for the selected setting.
    pub text: &'static str,
}

/// The groups, in the order the view lists them.
pub const GROUPS: [&str; 8] = [
    "Session",
    "Remote",
    "Commit and input",
    "Undo",
    "Loading",
    "Looks",
    "Layout",
    "Diagnostics",
];

/// Every setting. Within a group, the view lists them in this order.
pub const SETTINGS: &[Setting] = &[
    Setting {
        key: "restore_session",
        group: "Session",
        label: "Start where you left",
        kind: Kind::Bool,
        default: "yes",
        at_once: false,
        text: "On start, put back the view, the selected commit, collapsed merges, the merge view, what was typed in the search, sort and filter of the branches lists, the file picked in a Files column and an uncommitted commit message. Kept per repository in .git/ghh/session.json. ghh --fresh skips it for one start.",
    },
    Setting {
        key: "restore_search",
        group: "Session",
        label: "Run the last search on start",
        kind: Kind::Bool,
        default: "no",
        at_once: false,
        text: "With 'Start where you left': run the search you left again on start, with its filter and n/N position. A search for a file or for code takes seconds to minutes on a large repository. Off: what was typed is back in the search popup (/), the search is not run.",
    },
    Setting {
        key: "session_conflict",
        group: "Session",
        label: "Another ghh saved its session",
        kind: Kind::Choice(&["ask", "keep", "overwrite"]),
        default: "ask",
        at_once: true,
        text: "Several ghh on one repository: another one saved its session since this one started. ask: asked on quit, keeping the other is preselected. keep: the other's session stays. overwrite: the last to quit wins.",
    },
    Setting {
        key: "confirm_quit",
        group: "Session",
        label: "Ask before quitting",
        kind: Kind::Bool,
        default: "no",
        at_once: true,
        text: "Ask 'Quit ghh?' before q quits. Ctrl+C never asks.",
    },
    Setting {
        key: "advanced_git_user",
        group: "Session",
        label: "Advanced git user",
        kind: Kind::Bool,
        default: "no",
        at_once: true,
        text: "Every Yes / No question has Yes preselected, the DANGER ones too: Enter drops a stash, resets, rewrites pushed commits, discards a message. So be careful!",
    },
    Setting {
        key: "pull_mode",
        group: "Remote",
        label: "Pull: both sides have new commits",
        kind: Kind::Choice(&["ask", "rebase", "merge"]),
        default: "ask",
        at_once: true,
        text: "Pull (F) when your branch and the remote one both have new commits. ask: the question, one answer preselected by what your commits are. rebase / merge: that one is preselected, and done without a question when nothing speaks against it. git's own branch.<name>.rebase and pull.rebase, when set, come before this.",
    },
    Setting {
        key: "tags_remote_check",
        group: "Remote",
        label: "Tags: ask the remote which it has",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The Remote column of the tags list (yes / no / differs): one 'git ls-remote --tags' in the background each time the list is opened. Off: nothing is asked and the column is hidden until r in the tags list asks by hand. For work without a network, or an ssh key that wants a touch for every connection.",
    },
    Setting {
        key: "main_branch",
        group: "Remote",
        label: "Main branch ('merged' is against it)",
        kind: Kind::Text,
        default: "",
        at_once: true,
        text: "The branch the branches lists measure 'merged' against: main, origin/develop. Empty: what the remote calls its main branch, else main, else master.",
    },
    Setting {
        key: "force_push.offer",
        group: "Remote",
        label: "Offer a force-push when a push is refused",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "A push that git refuses because the remote branch has commits yours does not build on (after a fixup, a squash or a move of pushed commits): ask whether to force it. The question is a DANGER one, lists what the remote would lose, has Cancel preselected, and the push only goes through while the remote is still at the commit shown. no: the refusal is an error and the two settings below do nothing.",
    },
    Setting {
        key: "force_push.main",
        group: "Remote",
        label: "Force-push: allow on the main branch",
        kind: Kind::Bool,
        default: "no",
        at_once: true,
        text: "no: a refused push of the main branch is never offered a force-push; the error says so. yes: it is asked like any other branch, with a line saying it is the main branch.",
    },
    Setting {
        key: "force_push.tags",
        group: "Remote",
        label: "Force-push: allow for tags",
        kind: Kind::Bool,
        default: "no",
        at_once: true,
        text: "no: a tag that is on the remote at another commit is never force-pushed from ghh; the error says so. yes: asked, showing the commit the tag is at there and the one it would move to.",
    },
    Setting {
        key: "delete_commit",
        group: "Commit and input",
        label: "D deletes a commit",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "Commit list: D, and 'Delete commit' in the menu, deletes the selected commit from the branch: the commits above it are applied again without it. It asks first, as a DANGER question when the commit is already on the remote; U brings the commit back. no: the key and the menu entry are off.",
    },
    Setting {
        key: "commit_mode",
        group: "Commit and input",
        label: "Enter in staging",
        kind: Kind::Choice(&["new", "fixup"]),
        default: "new",
        at_once: true,
        text: "new: Enter opens the message editor and makes a new commit. fixup: Enter puts the staged changes into the last commit instead, which keeps its message and gets a new hash (git commit --amend --no-edit); it asks first, as a DANGER question when that commit is already on the remote. With either, m does the fixup and c the new commit.",
    },
    Setting {
        key: "cherry_pick_committer",
        group: "Commit and input",
        label: "Cherry-pick: committer of the copy",
        kind: Kind::Choice(&["keep", "keep_date", "git"]),
        default: "keep",
        at_once: true,
        text: "Who the commit made by a cherry-pick (c) names as committer, and when; author and message are always those of the source commit. keep: committer and committer date of the source, so the copy differs only in parent and hash. keep_date: you as committer, with the date of the source. git: what git cherry-pick does, you and now. A revert is always your own commit.",
    },
    Setting {
        key: "staging_untracked",
        group: "Commit and input",
        label: "Untracked files in staging",
        kind: Kind::Choice(&["files", "folders"]),
        default: "folders",
        at_once: true,
        text: "files: every untracked file has its own row. folders: a folder git knows no file of is one row with the number of files in it, as git status prints it; Enter on it in staging goes into the folder, Esc or Backspace come back up, Space stages the whole folder. \\ in staging and on the Uncommitted changes row changes it too. The same for staging and for the Uncommitted changes row of the commit list (its Details, its diff and its Files column); the counts there are always files.",
    },
    Setting {
        key: "delete_untracked_big_mb",
        group: "Commit and input",
        label: "Big delete of new files, MB",
        kind: Kind::Number(1, 100000),
        default: "50",
        at_once: true,
        text: "Staging: d deletes the untracked file or folder under the cursor, D all of them. The files are kept inside .git for the undo (U), so the space on the disk is not freed before the undo entry is gone and git has collected what nothing uses (git gc). A delete of more megabytes than this is a big one: the next setting says what happens then.",
    },
    Setting {
        key: "delete_untracked_big",
        group: "Commit and input",
        label: "Big delete of new files",
        kind: Kind::Choice(&["undo", "no_undo"]),
        default: "undo",
        at_once: true,
        text: "A delete of untracked files (d / D in staging) over the size of the setting before. undo: kept for U like any other; the question says how much stays in .git. no_undo: the files are deleted for good and the space is free at once; the question says that it cannot be undone.",
    },
    Setting {
        key: "input_history",
        group: "Commit and input",
        label: "Remember what is typed",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "Keep what you type as commit messages, branch names and tag names (per repository, in .git/ghh/inputs.json) and offer it again: Up / Down walk it in the popups that ask for a name, Alt+p / Alt+n in a message editor (Up / Down too, starting from an empty message). With text typed, only the entries that match it. Ctrl+X forgets the entry that is in the input. no: nothing is read or written.",
    },
    Setting {
        key: "input_history_keep",
        group: "Commit and input",
        label: "Typed entries kept",
        kind: Kind::Number(0, 10000),
        default: "1000",
        at_once: true,
        text: "How many typed entries a repository keeps, messages and names together. Over it, the entry used longest ago goes. 0 keeps none.",
    },
    Setting {
        key: "complete_from_repo",
        group: "Commit and input",
        label: "Also offer what the repository has",
        kind: Kind::Bool,
        default: "no",
        at_once: true,
        text: "Where text is typed, also offer what the repository already holds, after your own entries: the subjects of its commits for a message, its branch names for a branch, its tag names for a tag. An existing name is something to build on (release/1.1 to release/1.2): the popup still refuses a name that is taken.",
    },
    Setting {
        key: "undo_keep",
        group: "Undo",
        label: "Changes the undo list keeps",
        kind: Kind::Number(1, 200),
        default: "20",
        at_once: true,
        text: "How many branch and tag changes the undo list (view u) keeps; older ones are dropped.",
    },
    Setting {
        key: "undo_journal",
        group: "Undo",
        label: "Where the undo list is kept",
        kind: Kind::Choice(&["disk", "session"]),
        default: "disk",
        at_once: false,
        text: "disk: in .git/ghh/undo.json, undo works after a restart. session: in memory only, forgotten on quit.",
    },
    Setting {
        key: "preload_diffs",
        group: "Loading",
        label: "Diffs read ahead at start",
        kind: Kind::Number(0, 500),
        default: "50",
        at_once: true,
        text: "How many commits around the cursor have their details and diff read in the background at start, so that moving to them shows the diff at once. Afterwards the 20 rows each side of the cursor are kept read. 0 = none of both; the selected commit is still read in the background, never on a key press.",
    },
    Setting {
        key: "watch_secs",
        group: "Loading",
        label: "Seconds between checks for changes",
        kind: Kind::Number(0, 60),
        default: "2",
        at_once: true,
        text: "How often ghh looks for changes made outside it (files, commits, a branch switch) while the commit list is shown. 0 = never; r still reloads.",
    },
    Setting {
        key: "watch_reload",
        group: "Loading",
        label: "Reload the list when HEAD moved outside",
        kind: Kind::Bool,
        default: "no",
        at_once: true,
        text: "A commit, pull, rebase or branch switch made outside ghh (another terminal, another ghh): yes loads the commit list again by itself, once HEAD stands still for two checks and no rebase or merge is under way. no: the status line says so and r reloads. Files and labels follow by themselves either way.",
    },
    Setting {
        key: "view",
        group: "Looks",
        label: "Commit list view",
        kind: Kind::Choice(&["focused", "graph", "simple"]),
        default: "focused",
        at_once: true,
        text: "How the commit list draws history: focused (like gitk), graph, or simple (no graph). l in the commit list changes it too.",
    },
    Setting {
        key: "show_details",
        group: "Looks",
        label: "Diff pane beside the commit list",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The changes of the selected commit beside the commit list. v in the commit list changes it too.",
    },
    Setting {
        key: "image_preview",
        group: "Looks",
        label: "Pictures of image files in a diff",
        kind: Kind::Choice(&["auto", "blocks", "terminal", "off"]),
        default: "auto",
        at_once: true,
        text: "An image file (png, jpg, gif, webp, bmp) in a diff is shown as a picture under its size and date: the version before and the one after side by side. auto: the real picture in kitty and Ghostty, drawn by the terminal when the picture is wholly in view; coloured half blocks everywhere else, and for a picture that is partly scrolled out. blocks: half blocks always — two pixels per character cell, coarse, works in every terminal. terminal: the real picture also in iTerm2, WezTerm, VS Code, foot and Windows Terminal (not tried there yet; Ctrl+L redraws a garbled screen, blocks is the way back). off: the text lines only. A file over 20 MB or 40 megapixels is not drawn.",
    },
    Setting {
        key: "diff_wrap",
        group: "Looks",
        label: "Wrap long lines of a diff",
        kind: Kind::Bool,
        default: "no",
        at_once: true,
        text: "A line of a diff that is longer than its pane goes on in the next rows, marked at their start, so all of it can be read. Off: the line is cut at the border and the pane scrolls sideways (Shift+Left / Shift+Right, or ( and ); ^ and $ go to the start and the end). ~ in a view with a diff changes it too. The same for every diff pane: commit list, staging, stashes, branches and tags, undo.",
    },
    Setting {
        key: "diff_line_numbers",
        group: "Looks",
        label: "Line numbers in a diff",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "Before each line of a diff: its line number in the file before the change and in the file after it. A removed line has only the first, an added line only the second. # in a view with a diff changes it too. The numbers are not part of the text: a selection by the mouse leaves them out.",
    },
    Setting {
        key: "diff_changed_words",
        group: "Looks",
        label: "Mark changed words in a diff",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The words that differ between a removed line and the added line that took its place stand on a dark red and a dark green ground. Not marked: a line without a partner, two lines with little in common, a line over 1000 bytes, a block of more than 200 changed lines, and a diff folded to the matches of a search (z). The menu of a diff (right click, or . in its pane) changes it too.",
    },
    Setting {
        key: "suggestion_width",
        group: "Looks",
        label: "Characters of one suggestion",
        kind: Kind::Number(10, 200),
        default: "40",
        at_once: true,
        text: "The most characters of one suggestion shown under an input (a name popup, a message editor). A longer one is cut with three dots; completing it still brings the whole text.",
    },
    Setting {
        key: "menu.options",
        group: "Looks",
        label: "Show Options view in menu",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "Name the Options view in the strip of the first line. Hidden, o still opens it, and it is named while it is open.",
    },
    Setting {
        key: "menu.undo",
        group: "Looks",
        label: "Show Undo view in menu",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "Name the Undo view in the strip of the first line. Hidden, u still opens it, and it is named while it is open.",
    },
    Setting {
        key: "menu.reflog",
        group: "Looks",
        label: "Show Reflog view in menu",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "Name the Reflog view in the strip of the first line. Hidden, 6 still opens it, and it is named while it is open.",
    },
    Setting {
        key: "splits.list_pct",
        group: "Layout",
        label: "Commit list: list width, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Width of the commit list in percent of the screen; the diff column gets the rest. Set by dragging the border too.",
    },
    Setting {
        key: "splits.diff_info_pct",
        group: "Layout",
        label: "Commit list: commit info height, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Height of the commit info in percent of the diff column; the patch gets the rest.",
    },
    Setting {
        key: "splits.files_pct",
        group: "Layout",
        label: "Files column width, %",
        kind: Kind::Number(15, 85),
        default: "30",
        at_once: true,
        text: "Width of the files column left of a patch, in percent of the pane both share; the patch gets the rest. One width for the commit list, stashes, the undo list and branches / tags.",
    },
    Setting {
        key: "splits.details_height",
        group: "Layout",
        label: "Commit list: details rows",
        kind: Kind::Number(3, 20),
        default: "8",
        at_once: true,
        text: "Rows of the Details pane under the commit list.",
    },
    Setting {
        key: "splits.staging.list_pct",
        group: "Layout",
        label: "Staging: list width, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Width of the list of the Staging view in percent of the screen.",
    },
    Setting {
        key: "splits.staging.top_pct",
        group: "Layout",
        label: "Staging: upper pane height, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Height of the upper pane beside the list of the Staging view in percent of that column. Used by the views that have two panes there.",
    },
    Setting {
        key: "splits.staging.details_height",
        group: "Layout",
        label: "Staging: details rows",
        kind: Kind::Number(3, 20),
        default: "8",
        at_once: true,
        text: "Rows of the bottom pane of the Staging view.",
    },
    Setting {
        key: "splits.stashes.list_pct",
        group: "Layout",
        label: "Stashes: list width, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Width of the list of the Stashes view in percent of the screen.",
    },
    Setting {
        key: "splits.stashes.top_pct",
        group: "Layout",
        label: "Stashes: upper pane height, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Height of the upper pane beside the list of the Stashes view in percent of that column. Used by the views that have two panes there.",
    },
    Setting {
        key: "splits.stashes.details_height",
        group: "Layout",
        label: "Stashes: details rows",
        kind: Kind::Number(3, 20),
        default: "8",
        at_once: true,
        text: "Rows of the bottom pane of the Stashes view.",
    },
    Setting {
        key: "splits.refs.list_pct",
        group: "Layout",
        label: "Branches and tags: list width, %",
        kind: Kind::Number(15, 85),
        default: "62",
        at_once: true,
        text: "Width of the list of the Branches and tags view in percent of the screen.",
    },
    Setting {
        key: "splits.refs.top_pct",
        group: "Layout",
        label: "Branches and tags: upper pane height, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Height of the upper pane beside the list of the Branches and tags view in percent of that column. Used by the views that have two panes there.",
    },
    Setting {
        key: "splits.refs.details_height",
        group: "Layout",
        label: "Branches and tags: details rows",
        kind: Kind::Number(3, 20),
        default: "8",
        at_once: true,
        text: "Rows of the bottom pane of the Branches and tags view.",
    },
    Setting {
        key: "splits.undo.list_pct",
        group: "Layout",
        label: "Undo: list width, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Width of the list of the Undo view in percent of the screen.",
    },
    Setting {
        key: "splits.undo.top_pct",
        group: "Layout",
        label: "Undo: upper pane height, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Height of the upper pane beside the list of the Undo view in percent of that column. Used by the views that have two panes there.",
    },
    Setting {
        key: "splits.undo.details_height",
        group: "Layout",
        label: "Undo: details rows",
        kind: Kind::Number(3, 20),
        default: "10",
        at_once: true,
        text: "Rows of the bottom pane of the Undo view.",
    },
    Setting {
        key: "splits.options.list_pct",
        group: "Layout",
        label: "Options: list width, %",
        kind: Kind::Number(15, 85),
        default: "55",
        at_once: true,
        text: "Width of this list in percent of the screen.",
    },
    Setting {
        key: "splits.repos.list_pct",
        group: "Layout",
        label: "Repositories: list width, %",
        kind: Kind::Number(15, 85),
        default: "55",
        at_once: true,
        text: "Width of the list of the Repositories view in percent of the screen.",
    },
    Setting {
        key: "splits.repos.top_pct",
        group: "Layout",
        label: "Repositories: upper pane height, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Height of the upper pane beside the list of the Repositories view in percent of that column. Used by the views that have two panes there.",
    },
    Setting {
        key: "splits.repos.details_height",
        group: "Layout",
        label: "Repositories: details rows",
        kind: Kind::Number(3, 20),
        default: "8",
        at_once: true,
        text: "Rows of the bottom pane of the Repositories view.",
    },
    Setting {
        key: "splits.reflog.list_pct",
        group: "Layout",
        label: "Reflog: list width, %",
        kind: Kind::Number(15, 85),
        default: "50",
        at_once: true,
        text: "Width of the list of the Reflog view in percent of the screen.",
    },
    Setting {
        key: "splits.reflog.top_pct",
        group: "Layout",
        label: "Reflog: upper pane height, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Height of the upper pane beside the list of the Reflog view in percent of that column. Used by the views that have two panes there.",
    },
    Setting {
        key: "splits.reflog.details_height",
        group: "Layout",
        label: "Reflog: details rows",
        kind: Kind::Number(3, 20),
        default: "6",
        at_once: true,
        text: "Rows of the bottom pane of the Reflog view.",
    },
    Setting {
        key: "splits.compare.list_pct",
        group: "Layout",
        label: "Compare: commits width, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Width of the commits pane of the Compare view in percent of the screen.",
    },
    Setting {
        key: "splits.compare.top_pct",
        group: "Layout",
        label: "Compare: upper pane height, %",
        kind: Kind::Number(15, 85),
        default: "40",
        at_once: true,
        text: "Height of the upper pane beside the list of the Compare view in percent of that column. Used by the views that have two panes there.",
    },
    Setting {
        key: "splits.compare.details_height",
        group: "Layout",
        label: "Compare: details rows",
        kind: Kind::Number(3, 20),
        default: "7",
        at_once: true,
        text: "Rows of the bottom pane of the Compare view.",
    },
    Setting {
        key: "side_panes.local",
        group: "Layout",
        label: "Panes beside local branches",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The panes beside the list of local branches. v in that view changes it too.",
    },
    Setting {
        key: "side_panes.remote",
        group: "Layout",
        label: "Panes beside remote branches",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The panes beside the list of remote branches. v in that view changes it too.",
    },
    Setting {
        key: "side_panes.tags",
        group: "Layout",
        label: "Panes beside tags",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The panes beside the list of tags. v in that view changes it too.",
    },
    Setting {
        key: "side_panes.undo",
        group: "Layout",
        label: "Panes beside the undo list",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The panes beside the list of the undo list. v in that view changes it too.",
    },
    Setting {
        key: "side_panes.options",
        group: "Layout",
        label: "Panes beside Options",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The panes beside the list of Options. v in that view changes it too.",
    },
    Setting {
        key: "side_panes.repos",
        group: "Layout",
        label: "Panes beside Repositories",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The panes beside the list of repositories. v in that view changes it too.",
    },
    Setting {
        key: "side_panes.reflog",
        group: "Layout",
        label: "Panes beside the reflog",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "The files and changes beside the list of the reflog. v in that view changes it too.",
    },
    Setting {
        key: "debug.log_level",
        group: "Diagnostics",
        label: "Debug log: lowest level shown",
        kind: Kind::Choice(&["TRACE", "DEBUG", "INFO", "WARN", "ERROR"]),
        default: "INFO",
        at_once: true,
        text: "Lowest level of trace rows in the debug log (F12), and the cap of what the log file gets.",
    },
    Setting {
        key: "debug.log_events",
        group: "Diagnostics",
        label: "Debug log: what ghh did",
        kind: Kind::Bool,
        default: "yes",
        at_once: true,
        text: "Show the rows of keys, screens, status messages, loading times and actions in the debug log, not only the trace rows.",
    },
    Setting {
        key: "debug.max_events",
        group: "Diagnostics",
        label: "Debug log: events kept",
        kind: Kind::Number(2000, 20000),
        default: "5000",
        at_once: true,
        text: "How many events the debug log (F12) keeps, 2000 to 20000. The oldest go first; the log file has them all.",
    },
    Setting {
        key: "logs.enabled",
        group: "Diagnostics",
        label: "Write a log file",
        kind: Kind::Bool,
        default: "yes",
        at_once: false,
        text: "Write the trace log file. ghh --logs turns it on whatever is set.",
    },
    Setting {
        key: "logs.path",
        group: "Diagnostics",
        label: "Log file",
        kind: Kind::Text,
        default: "/tmp/ghh/logs.txt",
        at_once: false,
        text: "Path of the log file. {REPO}, {HASH} and date parts ({YYYY-MM-DD}) are filled in. A new file is started on every run.",
    },
    Setting {
        key: "logs.log_level",
        group: "Diagnostics",
        label: "Log file: lowest level written",
        kind: Kind::Choice(&["TRACE", "DEBUG", "INFO", "WARN", "ERROR"]),
        default: "INFO",
        at_once: false,
        text: "Lowest level written to the log file; never more than the debug log's level.",
    },
    Setting {
        key: "logs.log_events",
        group: "Diagnostics",
        label: "Log file: key / screen events",
        kind: Kind::Bool,
        default: "yes",
        at_once: false,
        text: "Write key presses, screen changes and actions into the log file.",
    },
];

/// The row of `key`; `None` when no setting has that key.
pub fn find(key: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|setting| setting.key == key)
}

/// The settings as a JSON tree, `debug` and `logs` in their object form,
/// so that a dotted key can be followed into it. What is not set is not
/// in the tree.
fn as_json(settings: &RepoSettings) -> Value {
    serde_json::to_value(settings.clone().normalized()).unwrap_or(Value::Null)
}

/// The value at a dotted key; `None` when a part of the path is missing.
fn at<'a>(json: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.').try_fold(json, |value, part| value.get(part))
}

/// Does this section of a settings file say something about `key`?
pub fn is_set(layer: &RepoSettings, key: &str) -> bool {
    at(&as_json(layer), key).is_some()
}

/// The value of `key`, the default when nothing sets it.
pub fn get(settings: &RepoSettings, key: &str) -> String {
    let Some(setting) = find(key) else {
        return String::new();
    };
    let text = match at(&as_json(settings), key) {
        Some(Value::Bool(yes)) => if *yes { "yes" } else { "no" }.to_string(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::String(text)) => text.clone(),
        _ => return setting.default.to_string(),
    };
    // Files may spell a choice in another case (`info`).
    match setting.kind {
        Kind::Choice(choices) => (choices.iter())
            .find(|choice| choice.eq_ignore_ascii_case(&text))
            .map_or(text.clone(), |choice| choice.to_string()),
        _ => text,
    }
}

/// Set `key` to `value` (as `get` gives it). A number outside its range
/// is moved into it. `Err` says what the setting takes.
pub fn set(settings: &mut RepoSettings, key: &str, value: &str) -> Result<(), String> {
    let setting = find(key).ok_or_else(|| format!("no setting {key}"))?;
    let value = value.trim();
    // The value as JSON, checked against the kind of the setting.
    let json = match setting.kind {
        Kind::Bool => match value {
            "yes" => Value::Bool(true),
            "no" => Value::Bool(false),
            _ => return Err(format!("{key} is yes or no")),
        },
        Kind::Choice(choices) => {
            let choice = (choices.iter())
                .find(|choice| choice.eq_ignore_ascii_case(value))
                .ok_or_else(|| format!("{key} is one of: {}", choices.join(", ")))?;
            Value::String(choice.to_string())
        }
        Kind::Number(low, high) => {
            let number: u64 = (value.parse())
                .map_err(|_| format!("{key} is a number from {low} to {high}"))?;
            Value::from(number.clamp(low, high))
        }
        // Empty text takes the setting out again.
        Kind::Text if value.is_empty() => Value::Null,
        Kind::Text => Value::String(value.to_string()),
    };
    let mut changed = settings.clone().normalized();
    // A size set alone must not make the other sizes those of an empty
    // object: the sizes not named stay what they are, the defaults.
    if key.starts_with("splits.") {
        changed.splits.get_or_insert_with(Default::default);
    }
    // Put it at its place in the JSON tree, making the objects on the way
    // there, then read the tree back into the struct.
    let mut whole = serde_json::to_value(&changed).map_err(|error| error.to_string())?;
    let mut place = &mut whole;
    let mut parts = key.split('.').peekable();
    while let Some(part) = parts.next() {
        let Some(object) = place.as_object_mut() else {
            return Err(format!("{key} cannot be set"));
        };
        if parts.peek().is_none() {
            object.insert(part.to_string(), json);
            break;
        }
        place = (object.entry(part.to_string()))
            .or_insert_with(|| Value::Object(Default::default()));
    }
    *settings = serde_json::from_value(whole).map_err(|error| error.to_string())?;
    Ok(())
}

/// Put into `into` every setting whose value in `live` is not the one of
/// `base`: what was changed since `base` was read. Returns their keys.
pub fn merge_changed(
    into: &mut RepoSettings,
    live: &RepoSettings,
    base: &RepoSettings,
) -> Vec<&'static str> {
    let mut changed = Vec::new();
    for setting in SETTINGS {
        let value = get(live, setting.key);
        if value != get(base, setting.key) && set(into, setting.key, &value).is_ok() {
            changed.push(setting.key);
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing set: every setting has its default; set and read back.
    #[test]
    fn every_setting_reads_its_default_and_takes_a_value() {
        let empty = RepoSettings::default();
        for setting in SETTINGS {
            assert_eq!(get(&empty, setting.key), setting.default, "{}", setting.key);
            assert!(!is_set(&empty, setting.key), "{}", setting.key);
            assert!(GROUPS.contains(&setting.group), "{}", setting.key);
            let other = match setting.kind {
                Kind::Bool => if setting.default == "yes" { "no" } else { "yes" }.to_string(),
                Kind::Choice(choices) => choices[choices.len() - 1].to_string(),
                Kind::Number(low, _) => (low + 1).to_string(),
                Kind::Text => "some/text".to_string(),
            };
            let mut settings = RepoSettings::default();
            set(&mut settings, setting.key, &other).unwrap();
            assert_eq!(get(&settings, setting.key), other, "{}", setting.key);
            assert!(is_set(&settings, setting.key), "{}", setting.key);
            // Nothing else moved.
            for untouched in SETTINGS.iter().filter(|s| s.key != setting.key) {
                assert_eq!(
                    get(&settings, untouched.key),
                    untouched.default,
                    "{} after setting {}",
                    untouched.key,
                    setting.key
                );
            }
        }
    }

    /// A value of the wrong kind and an unknown key are refused; a number
    /// out of range is moved into it; a choice is taken in any case;
    /// empty text unsets.
    #[test]
    fn values_are_checked_and_numbers_kept_in_range() {
        let mut settings = RepoSettings::default();
        assert!(set(&mut settings, "pull_mode", "sometimes").is_err());
        assert!(set(&mut settings, "confirm_quit", "maybe").is_err());
        assert!(set(&mut settings, "watch_secs", "soon").is_err());
        assert!(set(&mut settings, "no_such", "1").is_err());
        set(&mut settings, "watch_secs", "900").unwrap();
        assert_eq!(get(&settings, "watch_secs"), "60");
        set(&mut settings, "debug.log_level", "warn").unwrap();
        assert_eq!(get(&settings, "debug.log_level"), "WARN");
        // Empty text: not set again.
        set(&mut settings, "main_branch", "develop").unwrap();
        set(&mut settings, "main_branch", "").unwrap();
        assert_eq!(settings.main_branch, None);
    }

    /// The plain string forms of `debug` and `logs` are read too.
    #[test]
    fn short_forms_of_debug_and_logs_are_understood() {
        let settings: RepoSettings =
            json5::from_str(r#"{ debug: "warn", logs: "/tmp/x.log" }"#).unwrap();
        assert_eq!(get(&settings, "debug.log_level"), "WARN");
        assert_eq!(get(&settings, "debug.log_events"), "yes");
        assert_eq!(get(&settings, "logs.path"), "/tmp/x.log");
        assert!(is_set(&settings, "logs.path") && !is_set(&settings, "logs.enabled"));
    }

    /// A setting somebody else changed in the file meanwhile stays
    /// theirs; only the one changed here is written over it.
    #[test]
    fn only_what_was_changed_is_merged() {
        let base: RepoSettings = json5::from_str(r#"{ pull_mode: "merge", watch_secs: 5 }"#).unwrap();
        let mut live = base.clone();
        set(&mut live, "watch_secs", "9").unwrap();
        // Somebody else changed pull_mode meanwhile; we changed watch_secs.
        let mut file: RepoSettings = json5::from_str(r#"{ pull_mode: "rebase", watch_secs: 5 }"#).unwrap();
        assert_eq!(merge_changed(&mut file, &live, &base), vec!["watch_secs"]);
        assert_eq!(get(&file, "pull_mode"), "rebase");
        assert_eq!(get(&file, "watch_secs"), "9");
    }

    /// The example file and `docs/SETTINGS.md` name every setting of the
    /// list, and the example names none the list does not have.
    #[test]
    fn the_list_the_example_and_the_document_agree() {
        let dir = std::env::temp_dir().join(format!("ghh-settings-list-{}", std::process::id()));
        crate::settings::write_example_file(&dir);
        let example = std::fs::read_to_string(dir.join("ghh-settings.example.json")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let parsed: Value = json5::from_str(&example).unwrap();
        let entry = &parsed["repos/example-repo-1a2b3c4d.json"];
        fn leaves(value: &Value, path: String, out: &mut Vec<String>) {
            match value.as_object() {
                Some(object) => {
                    for (key, value) in object {
                        let path = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                        leaves(value, path, out);
                    }
                }
                None => out.push(path),
            }
        }
        let mut in_example = Vec::new();
        leaves(entry, String::new(), &mut in_example);
        let identity = ["short_name", "path", "origin"];
        for key in &in_example {
            assert!(
                identity.contains(&key.as_str()) || find(key).is_some(),
                "{key} is in the example file and not in the settings list"
            );
        }
        let document = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/SETTINGS.md"),
        )
        .unwrap();
        for setting in SETTINGS {
            // main_branch has no default to show: it is there as a comment.
            assert!(
                in_example.iter().any(|key| key == setting.key) || setting.key == "main_branch",
                "{} is not in the example file",
                setting.key
            );
            let top = setting.key.split('.').next().unwrap();
            assert!(document.contains(&format!("`{top}")), "docs/SETTINGS.md does not name {top}");
            // The example's value is the default.
            if let Some(value) = at(entry, setting.key) {
                let mut settings = RepoSettings::default();
                let text = match value {
                    Value::Bool(yes) => if *yes { "yes" } else { "no" }.to_string(),
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                set(&mut settings, setting.key, &text).unwrap();
                assert_eq!(text, setting.default, "example value of {}", setting.key);
            }
        }
    }
}

//! Typed errors for everything the `git` layer can fail on.

pub type Result<T> = std::result::Result<T, Error>;

/// The `Display` text of a variant is written for the user: the app shows
/// it as it is.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    // Errors of the libraries underneath, passed on as they are.
    #[error(transparent)]
    Git(#[from] git2::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Utf8(#[from] std::string::FromUtf8Error),
    #[error(transparent)]
    ParseInt(#[from] std::num::ParseIntError),

    /// A `git` CLI step exited non-zero; `what` names the step.
    #[error("{what} failed: {stderr}")]
    Command { what: &'static str, stderr: String },
    /// A `git` CLI call failed and git's own message is the whole story.
    #[error("{0}")]
    Cli(String),
    /// A push git refused because the remote ref is not under what was
    /// pushed (`! [rejected]`: non-fast-forward, fetch first, a tag that
    /// already exists). The only refusal a force-push cures; a refusal by
    /// the server (`! [remote rejected]`) is a plain `Cli`.
    #[error("{0}")]
    PushRejected(String),
    /// `git rev-list` was started but its output pipe could not be taken.
    #[error("Cannot read rev-list output")]
    NoRevListOutput,

    // Looking up and editing commits.
    #[error("Commit not found: {0}")]
    CommitNotFound(String),
    /// The commit exists but is not reachable from `HEAD`: it cannot be
    /// rewritten from here.
    #[error("Commit '{0}' not found in the current branch history")]
    NotInBranchHistory(String),
    #[error("Nothing staged: choose the files in staging first (s, Space).")]
    NothingStaged,
    #[error("{0} is a merge: choose a commit with changes of its own.")]
    PutIntoMerge(String),
    /// The staged changes cannot be made in the commit `target` or in one
    /// above it. `by`: hash and subject of the commit in the way.
    #[error("Does not fit into {target}: {by} changed {path} after it. Nothing done.")]
    DoesNotFit { target: String, path: String, by: String },
    /// Two histories without a common commit: they never parted.
    #[error("The two have no commit in common. They can only be compared as they are now (. menu).")]
    NothingInCommon,
    #[error("The branch moved since the question.")]
    HeadMoved,
    /// The edit would mix two encodings in one commit.
    #[error("{hash} is in the encoding '{encoding}', which git cannot convert to UTF-8 here: only its date can be edited")]
    CommitEncoding { hash: String, encoding: String },
    /// Not a hex object id.
    #[error("invalid commit hash '{hash}': {source}")]
    InvalidHash { hash: String, source: git2::Error },
    /// A well-formed id with no commit behind it in this repository.
    #[error("commit object unavailable: {0}")]
    CommitUnavailable(#[source] git2::Error),
    /// `HEAD` does not resolve to a commit id.
    #[error("HEAD is not a direct reference")]
    HeadNotDirect,
    #[error("Cannot get HEAD ref name")]
    HeadRefName,
    /// A folder that is a git repository of its own was to be staged as
    /// a file.
    #[error("{0} is a git repository of its own and cannot be staged as a file")]
    NestedRepo(String),
    /// git has no such hunk: the file or the index was changed since the
    /// diff was read, or a filter makes git see another text.
    #[error("{0} is not as this diff shows it any more: nothing done, look again")]
    HunkGone(String),
    /// A choice of lines in a hunk with lines the diff pane leaves out.
    #[error("{0} has lines here that are not UTF-8 and not shown: only the whole hunk")]
    HiddenLines(String),
    /// The old last line has no line end, and the choice would put other
    /// lines after it.
    #[error("the last line of {0} had no line end: take it together with the new lines, - and +")]
    LinesAtTheEnd(String),
    /// The diff of a submodule is the commit it points at.
    #[error("{0} is a submodule: only as a whole (Space in the files)")]
    SubmoduleHunk(String),
    /// The line of a file in conflict where the markers stop making sense.
    #[error("line {0}: the conflict markers do not pair, so the sides cannot be told apart")]
    ConflictMarkers(usize),
    /// A file was to be written that is another one by now.
    #[error("{0} was changed outside ghh")]
    ChangedOutside(String),
    /// A bare repository: there are no files to stage or diff.
    #[error("No working directory")]
    NoWorkdir,
    /// git's configuration has no name or no e-mail for a commit.
    #[error("git does not know who you are. Set user.name and user.email with git config --global, then commit again")]
    NoIdentity,
    #[error(
        "Could not parse date '{0}'. Supported: YYYY-MM-DD, 'YYYY-MM-DD HH:MM', 'YYYY-MM-DD HH:MM:SS', or Unix timestamp"
    )]
    InvalidDate(String),

    // Squash.
    #[error("No commits selected for squashing")]
    NothingToSquash,
    #[error("Base commit '{0}' not found")]
    SquashBaseNotFound(String),
    #[error("Cannot find squash commit '{hash}': {source}")]
    SquashCommitNotFound { hash: String, source: Box<Error> },
    #[error("Cannot squash the base commit into itself")]
    SquashBaseIntoItself,
    #[error(
        "Some selected commits are not in the current branch history (found {found}/{selected} selected commits)"
    )]
    SquashNotInHistory { found: usize, selected: usize },
    /// Carries the short hash.
    #[error("Commit '{0}' is a merge commit — squashing merge commits is not supported")]
    SquashMerge(String),
    #[error(
        "Commit '{hash}' ({subject}) lies between selected commits but is not marked — only a contiguous range is supported"
    )]
    SquashGap { hash: String, subject: String },
    #[error("The selected commits are on parallel branches — only commits that follow each other can be squashed")]
    SquashParallel,
    #[error("Commit '{hash}' ({subject}) starts a branch inside the selection — squash the commits above or below that point")]
    SquashFork { hash: String, subject: String },

    // Moving a commit, stashes.
    #[error("Only commits above the newest merge on the current branch can be moved or deleted")]
    NotMovable,
    #[error("A rebase is already in progress")]
    RebaseInProgress,
    #[error("Working tree has uncommitted changes — commit or stash them before moving or deleting commits")]
    DirtyWorkTree,
    /// `stash@{n}` no longer names the stash that was listed: acting on it
    /// would hit another one.
    #[error("stash list changed outside the app — press r to reload")]
    StashListChanged,
}

impl Error {
    /// A failed `git` step, with its trimmed stderr after the name of the
    /// step.
    pub(crate) fn command(what: &'static str, stderr: &[u8]) -> Self {
        Error::Command {
            what,
            stderr: String::from_utf8_lossy(stderr).trim().to_string(),
        }
    }

    /// A failed `git` call whose trimmed stderr is shown as it is.
    pub(crate) fn cli(stderr: &[u8]) -> Self {
        Error::Cli(String::from_utf8_lossy(stderr).trim().to_string())
    }
}

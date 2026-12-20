//! Undo journal: what ghh changed in the repository's refs, newest last,
//! each entry with what reverses it and the conditions under which the
//! reverse is still correct. `U` takes back the newest entry; view `u`
//! (`u`) lists them all.
//!
//! Kept in `<git dir>/ghh/undo.json` (setting `undo_journal: "disk"`, the
//! default) or in memory for the running session (`"session"`). Commits an
//! entry needs are kept from garbage collection by `refs/ghh/undo/<id>`.

use crate::app::App;
use crate::app::features::debug_log::UNDO_CHANGES;
use crate::app::features::diff_files::{DiffFiles, SideFocus};
use crate::app::features::ref_actions::RefOp;
use crate::app::features::pins;
use crate::app::models::{ConfirmAction, Mode};
use crate::events::timed;
use crate::git;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Entries kept when the settings say nothing (`undo_keep`); older ones
/// are dropped with their hidden refs.
pub(crate) const DEFAULT_KEEP: usize = 20;
/// A journal longer than this is no help and its checks get slow.
const MOST_KEPT: usize = 200;

/// A discard of a part of one file (`UndoAction::Discarded`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscardedPart {
    /// `hunk 2` or `3 lines`.
    pub what: String,
    /// A commit that has the file as the discard left it.
    pub after: String,
}

/// What `M` did instead of a pull; `base` is the branch or tag that was
/// brought together with the checked-out one.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Work {
    Rebased { base: String },
    Merged { base: String },
    /// Moved forward, without a merge commit.
    Moved { base: String },
}

impl Work {
    /// "Merged main into x", "Rebased x based on main", "Moved x up to main".
    pub(crate) fn title(&self, branch: &str) -> String {
        match self {
            Self::Rebased { base } => format!("Rebased {branch} based on {base}"),
            Self::Merged { base } => format!("Merged {base} into {branch}"),
            Self::Moved { base } => format!("Moved {branch} up to {base}"),
        }
    }

    /// "merge": for "before the merge".
    fn noun(&self) -> &'static str {
        match self {
            Self::Rebased { .. } => "rebase",
            Self::Merged { .. } => "merge",
            Self::Moved { .. } => "move",
        }
    }
}

/// One change ghh made, with everything its reverse needs. Written to
/// the journal file as it is: a variant or field that is renamed makes
/// older journals unreadable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UndoAction {
    /// A local branch was deleted: where it was and what it tracked.
    BranchDeleted {
        name: String,
        hash: String,
        upstream: Option<String>,
    },
    /// A local branch was created at `hash`.
    BranchCreated {
        name: String,
        hash: String,
    },
    /// A local branch got another name.
    BranchRenamed {
        old: String,
        new: String,
    },
    /// Another branch (or commit) was checked out.
    Switched {
        /// Branch left behind, or the commit when HEAD was detached.
        from: String,
        /// `from` is a commit: HEAD was detached before the switch.
        from_detached: bool,
        /// Branch (or commit, detached) switched to.
        to: String,
        /// Stash made for the switch ("stash them, switch").
        stash: Option<String>,
        /// Changes saved before they were discarded.
        snapshot: Option<String>,
    },
    /// What `branch` tracks was changed; `None`: it tracks nothing.
    UpstreamSet {
        branch: String,
        before: Option<String>,
        after: Option<String>,
    },
    /// A local tag was deleted.
    TagDeleted {
        name: String,
        /// What the tag ref held: the tag object when annotated.
        object: String,
    },
    /// A local tag was created; `object` is what its ref holds.
    TagCreated {
        name: String,
        object: String,
    },
    /// A local tag got another name.
    TagRenamed {
        old: String,
        new: String,
    },
    /// A pull moved `branch` from `before` to `after` (`commits` came in).
    Pulled {
        branch: String,
        before: String,
        after: String,
        commits: usize,
        /// Not a pull: merged or rebased with `M`. Entries of an older
        /// ghh have none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        work: Option<Work>,
    },
    /// A soft reset moved `branch` back from `before` to `after`;
    /// `commits` left the branch, their changes were left staged.
    ResetSoft {
        branch: String,
        before: String,
        after: String,
        commits: usize,
    },
    /// Staged changes were put into the last commit of `branch` (a
    /// fixup): `before` is that commit as it was, `after` as it is. Or
    /// into an older one, `into` as it is now: then `before` and `after`
    /// are the last commits of the branch.
    Amended {
        branch: String,
        before: String,
        after: String,
        /// Not in the files of older versions.
        #[serde(default)]
        into: Option<String>,
    },
    /// A rewrite of history — a squash, an edit of a commit, a move —
    /// took `branch` from `before` to `after`. `what`: "Squashed 3
    /// commits".
    Rewrote {
        branch: String,
        before: String,
        after: String,
        what: String,
    },
    /// A stash was dropped: its commit, and its message for putting it back.
    StashDropped {
        hash: String,
        message: String,
    },
    /// `full_ref` on `remote` was forced from `before` to `after`.
    ForcePushed {
        remote: String,
        full_ref: String,
        before: String,
        after: String,
    },
    /// A branch or tag deleted on a remote (`refs/heads/x`, `refs/tags/v`).
    RemoteDeleted {
        remote: String,
        full_ref: String,
        /// What it held there; pushed back by the undo.
        object: String,
    },
    /// Staging: the unstaged changes of `paths` were thrown away.
    Discarded {
        /// The uncommitted changes of every tracked file as they were
        /// before (`git::snapshot_changes`): more than was discarded.
        /// The undo takes only `paths` out of it.
        snapshot: String,
        /// As the status names them, from the root of the working tree.
        paths: Vec<String>,
        /// Only a part of the one file in `paths` was thrown away.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<DiscardedPart>,
    },
    /// Staging: untracked files were deleted.
    DeletedUntracked {
        /// A stash-shaped commit that holds them
        /// (`git::IndexJob::delete_untracked`), in no list.
        snapshot: String,
        /// The rows that were deleted: files, and folders with their `/`.
        paths: Vec<String>,
    },
    /// A stash was popped: it left the list, its changes are in the
    /// working tree. Its commit, and its message for putting it back.
    StashPopped {
        hash: String,
        message: String,
    },
    /// A commit was made from staging on `branch`: `before` is its
    /// parent, `after` the commit.
    Committed {
        branch: String,
        before: String,
        after: String,
    },
    /// A stash was made from staging. `staged_only`: of the staged
    /// changes alone, so the undo puts them back staged.
    Stashed {
        hash: String,
        message: String,
        staged_only: bool,
    },
    /// A stash was applied and kept in the list. For taking its changes
    /// out again: snapshots of the uncommitted changes before and after
    /// the apply (`None`: there were none, the tree was as HEAD), the
    /// tracked files of the stash, and the untracked files it brought
    /// with the hash of their content.
    StashApplied {
        stash: String,
        message: String,
        before: Option<String>,
        after: Option<String>,
        paths: Vec<String>,
        new_files: Vec<(String, String)>,
    },
    /// A push created `full_ref` on `remote`, holding `object` (a commit,
    /// or a tag object). `tracking`: the local branch that tracks it since
    /// that push.
    Pushed {
        remote: String,
        full_ref: String,
        object: String,
        tracking: Option<String>,
    },
    /// On a detached HEAD: an edit, a squash, a move, a fixup or a new
    /// commit took HEAD from `before` to `after`. `what`: "Edited commit
    /// a1b2c3d". `staged`: the undo leaves the changes staged (a fixup, a
    /// commit); else it is a rewrite and nothing is left over.
    DetachedMoved {
        before: String,
        after: String,
        what: String,
        staged: bool,
    },
}

/// `changes of a.rs`, `hunk 2 of a.rs`, `3 lines of a.rs`.
fn discarded_words(paths: &[String], part: &Option<DiscardedPart>) -> String {
    match part {
        Some(part) => format!("{} of {}", part.what, files_words(paths)),
        None => format!("changes of {}", files_words(paths)),
    }
}

/// "a.txt" for one path, "3 files" for more.
pub(crate) fn files_words(paths: &[String]) -> String {
    match paths {
        [one] => one.clone(),
        _ => format!("{} files", paths.len()),
    }
}

/// The rows of a delete in staging: "new file n.txt", "new folder
/// new/", "3 new files and folders".
pub(crate) fn new_files_words(paths: &[String]) -> String {
    match paths {
        [one] if one.ends_with('/') => format!("new folder {one}"),
        [one] => format!("new file {one}"),
        _ if paths.iter().any(|path| path.ends_with('/')) => format!("{} new files and folders", paths.len()),
        _ => format!("{} new files", paths.len()),
    }
}

/// `refs/heads/x` → "branch x", `refs/tags/v1` → "tag v1".
fn ref_words(full_ref: &str) -> String {
    match full_ref.strip_prefix("refs/tags/") {
        Some(tag) => format!("tag {tag}"),
        None => format!(
            "branch {}",
            full_ref.strip_prefix("refs/heads/").unwrap_or(full_ref)
        ),
    }
}

/// The first 7 characters of a hash, as shown in messages.
fn short(hash: &str) -> &str {
    &hash[..7.min(hash.len())]
}

impl UndoAction {
    /// "Deleted branch topic" — what was done.
    pub fn title(&self) -> String {
        match self {
            Self::BranchDeleted { name, .. } => format!("Deleted branch {name}"),
            Self::BranchCreated { name, .. } => format!("Created branch {name}"),
            Self::BranchRenamed { old, new } => format!("Renamed {old} to {new}"),
            Self::Switched { to, .. } => format!("Switched to {to}"),
            Self::UpstreamSet { branch, .. } => format!("Changed upstream of {branch}"),
            Self::TagDeleted { name, .. } => format!("Deleted tag {name}"),
            Self::TagCreated { name, .. } => format!("Created tag {name}"),
            Self::TagRenamed { old, new } => format!("Renamed tag {old} to {new}"),
            Self::Pulled { branch, work: Some(work), .. } => work.title(branch),
            Self::Pulled {
                branch, commits, ..
            } => format!(
                "Pulled {commits} commit{} into {branch}",
                if *commits == 1 { "" } else { "s" }
            ),
            Self::ResetSoft {
                branch,
                after,
                commits,
                ..
            } => format!(
                "Reset {branch} to {} ({commits} commit{})",
                short(after),
                if *commits == 1 { "" } else { "s" }
            ),
            Self::RemoteDeleted {
                remote, full_ref, ..
            } => format!("Deleted {} on {remote}", ref_words(full_ref)),
            Self::Amended { branch, after, into, .. } => {
                format!("Put staged changes into {} on {branch}", short(into.as_ref().unwrap_or(after)))
            }
            Self::Rewrote { branch, what, .. } => format!("{what} on {branch}"),
            Self::StashDropped { hash, message } => {
                format!("Dropped stash {} \"{message}\"", short(hash))
            }
            Self::ForcePushed {
                remote, full_ref, ..
            } => format!("Force-pushed {} to {remote}", ref_words(full_ref)),
            Self::Discarded { paths, part, .. } => format!("Discarded {}", discarded_words(paths, part)),
            Self::DeletedUntracked { paths, .. } => format!("Deleted {}", new_files_words(paths)),
            Self::StashPopped { hash, message } => {
                format!("Popped stash {} \"{message}\"", short(hash))
            }
            Self::Committed { branch, after, .. } => format!("Committed {} on {branch}", short(after)),
            Self::Stashed { message, staged_only, .. } => match staged_only {
                true => format!("Stashed staged changes \"{message}\""),
                false => format!("Stashed \"{message}\""),
            },
            Self::DetachedMoved { what, .. } => format!("{what} on a detached HEAD"),
            Self::Pushed { remote, full_ref, .. } => {
                format!("Pushed {} to {remote} (new there)", ref_words(full_ref))
            }
            Self::StashApplied { stash, message, .. } => {
                format!("Applied stash {} \"{message}\"", short(stash))
            }
        }
    }

    /// The undo reaches the remote: it needs the network, runs in the
    /// background, and asks with a DANGER confirm.
    pub fn is_remote(&self) -> bool {
        matches!(self, Self::RemoteDeleted { .. } | Self::ForcePushed { .. } | Self::Pushed { .. })
    }

    /// The files this entry is about, for the Changes pane: the changes
    /// that were set aside for a switch (they come back on undo), else what
    /// differs between the two branches; the commit a deleted or created
    /// ref points at. `None`: only a name or an upstream changed.
    pub fn changes(&self) -> Option<git::ChangesOf> {
        use git::ChangesOf;
        match self {
            Self::BranchDeleted { hash, .. } | Self::BranchCreated { hash, .. } => {
                Some(ChangesOf::Commit(hash.clone()))
            }
            Self::TagDeleted { object, .. }
            | Self::TagCreated { object, .. }
            | Self::RemoteDeleted { object, .. }
            | Self::Pushed { object, .. } => Some(ChangesOf::Commit(object.clone())),
            Self::Switched {
                from,
                to,
                stash,
                snapshot,
                ..
            } => Some(match stash.as_ref().or(snapshot.as_ref()) {
                Some(saved) => ChangesOf::Stash(saved.clone()),
                None => ChangesOf::Between(from.clone(), to.clone()),
            }),
            // What the pull brought in.
            Self::Pulled { before, after, .. } => {
                Some(ChangesOf::Between(before.clone(), after.clone()))
            }
            // What the commits that left the branch had changed.
            Self::ResetSoft { before, after, .. } => {
                Some(ChangesOf::Between(after.clone(), before.clone()))
            }
            // What was put into the commit; what the remote had and has;
            // what the rewrite changed in the files (often nothing).
            Self::Amended { before, after, .. }
            | Self::ForcePushed { before, after, .. }
            | Self::Rewrote { before, after, .. }
            | Self::Committed { before, after, .. }
            | Self::DetachedMoved { before, after, .. } => {
                Some(ChangesOf::Between(before.clone(), after.clone()))
            }
            Self::StashDropped { hash, .. }
            | Self::StashPopped { hash, .. }
            | Self::Stashed { hash, .. }
            | Self::DeletedUntracked { snapshot: hash, .. }
            | Self::StashApplied { stash: hash, .. } => Some(ChangesOf::Stash(hash.clone())),
            // What the discard threw away, and no more: of these files,
            // what the working tree had over the index (the second parent
            // of a snapshot is the index of that moment). The snapshot
            // itself holds every changed file and what was staged too.
            // Of a part: what the file lost by it.
            Self::Discarded { snapshot, paths, part } => Some(ChangesOf::Paths {
                from: match part {
                    Some(part) => part.after.clone(),
                    None => format!("{snapshot}^2"),
                },
                to: snapshot.clone(),
                paths: paths.clone(),
            }),
            Self::BranchRenamed { .. } | Self::UpstreamSet { .. } | Self::TagRenamed { .. } => None,
        }
    }

    /// What the undo does, for the confirm popup.
    pub fn effect(&self) -> String {
        match self {
            Self::BranchDeleted { name, hash, .. } => {
                format!("Recreates {name} at {}.", short(hash))
            }
            Self::BranchCreated { name, .. } => format!("Deletes {name} again."),
            Self::BranchRenamed { old, .. } => format!("Renames it back to {old}."),
            Self::Switched {
                from,
                stash,
                snapshot,
                ..
            } => {
                let back = format!("Switches back to {}", short_if_hash(from));
                match (stash, snapshot) {
                    (Some(_), _) => format!("{back}, applies the stash."),
                    (_, Some(_)) => format!("{back}, restores the changes."),
                    _ => format!("{back}."),
                }
            }
            Self::UpstreamSet { before, .. } => match before {
                Some(before) => format!("Tracks {before} again."),
                None => "Removes the upstream again.".into(),
            },
            Self::TagDeleted { name, .. } => format!("Recreates tag {name} as it was."),
            Self::TagCreated { name, .. } => format!("Deletes tag {name} again."),
            Self::TagRenamed { old, .. } => format!("Renames the tag back to {old}."),
            Self::Pulled { branch, before, .. } | Self::ResetSoft { branch, before, .. } => {
                format!("Moves {branch} back to {}.", short(before))
            }
            Self::RemoteDeleted { remote, .. } => {
                format!("Pushes it back to {remote} (needs the network).")
            }
            Self::Amended { branch, before, into: Some(_), .. } => {
                format!("Moves {branch} back to {}; the changes are staged.", short(before))
            }
            Self::Amended { before, .. } => format!(
                "The commit is {} again; the changes are staged.",
                short(before)
            ),
            Self::ForcePushed { remote, before, .. } => format!(
                "Forces {remote} back to {} (needs the network).",
                short(before)
            ),
            Self::Rewrote { branch, before, .. } => format!(
                "Moves {branch} back to {}: the history as it was.",
                short(before)
            ),
            Self::StashDropped { .. } => "Puts it back into the stash list.".into(),
            Self::Discarded { paths, part, .. } => {
                match part {
                    Some(_) => format!("Puts {} back, not staged.", discarded_words(paths, part)),
                    None => format!("Puts the changes of {} back, not staged.", files_words(paths)),
                }
            }
            Self::DeletedUntracked { paths, .. } => {
                format!("Writes {} again, not staged.", new_files_words(paths))
            }
            Self::StashPopped { .. } => {
                "Puts it back into the stash list; the working tree stays as it is.".into()
            }
            Self::Committed { branch, before, .. } => format!(
                "Moves {branch} back to {}; the changes of the commit are staged.",
                short(before)
            ),
            Self::Stashed { staged_only, .. } => match staged_only {
                true => "Pops the stash: the changes are staged again.".into(),
                false => "Pops the stash: the changes are in the working tree again.".into(),
            },
            Self::StashApplied { .. } => {
                "Takes its changes out of the working tree again; the stash stays in the list.".into()
            }
            Self::Pushed { remote, .. } => {
                format!("Deletes it on {remote} again (needs the network).")
            }
            Self::DetachedMoved { before, staged, .. } => match staged {
                true => format!("Moves HEAD back to {}; the changes are staged.", short(before)),
                false => format!("Moves HEAD back to {}: the history as it was.", short(before)),
            },
        }
    }

    /// What the undo runs, in order: what it does in words, and the git
    /// command for it. The Details pane of the Undo view shows these.
    pub fn steps(&self) -> Vec<(String, String)> {
        let step = |does: String, command: String| (does, command);
        match self {
            Self::BranchDeleted {
                name,
                hash,
                upstream,
            } => {
                let mut steps = vec![step(
                    format!("create branch {name} at {}", short(hash)),
                    format!("git branch {name} {}", short(hash)),
                )];
                if let Some(upstream) = upstream {
                    steps.push(step(
                        format!("make it track {upstream}"),
                        format!("git branch --set-upstream-to={upstream} {name}"),
                    ));
                }
                steps
            }
            Self::BranchCreated { name, .. } => vec![step(
                format!("delete branch {name}"),
                format!("git branch -D {name}"),
            )],
            Self::BranchRenamed { old, new } => vec![step(
                format!("rename {new} back to {old}"),
                format!("git branch -m {new} {old}"),
            )],
            Self::Switched {
                from,
                from_detached,
                stash,
                snapshot,
                ..
            } => {
                let mut steps = vec![step(
                    format!("switch back to {}", short_if_hash(from)),
                    if *from_detached {
                        format!("git switch --detach {}", short(from))
                    } else {
                        format!("git switch {from}")
                    },
                )];
                if let Some(stash) = stash {
                    steps.push(step(
                        "apply the stash made for the switch, and drop it".into(),
                        format!("git stash pop  (stash {})", short(stash)),
                    ));
                }
                if let Some(snapshot) = snapshot {
                    steps.push(step(
                        "restore the changes that were discarded".into(),
                        format!("git stash apply --index {}", short(snapshot)),
                    ));
                }
                steps
            }
            Self::UpstreamSet { branch, before, .. } => vec![match before {
                Some(before) => step(
                    format!("make {branch} track {before} again"),
                    format!("git branch --set-upstream-to={before} {branch}"),
                ),
                None => step(
                    format!("remove the upstream of {branch}"),
                    format!("git branch --unset-upstream {branch}"),
                ),
            }],
            Self::TagDeleted { name, object } => vec![step(
                format!("recreate tag {name} as it was"),
                format!("git update-ref refs/tags/{name} {}", short(object)),
            )],
            Self::TagCreated { name, .. } => vec![step(
                format!("delete tag {name}"),
                format!("git tag -d {name}"),
            )],
            Self::RemoteDeleted {
                remote,
                full_ref,
                object,
            } => vec![step(
                format!("push {} back to {remote}", ref_words(full_ref)),
                format!("git push {remote} {}:{full_ref}", short(object)),
            )],
            Self::Pulled { branch, before, .. } => vec![step(
                format!("move {branch} back to {}, keeping uncommitted changes", short(before)),
                format!("git reset --keep {}", short(before)),
            )],
            Self::ResetSoft { branch, before, .. } => vec![step(
                format!("move {branch} forward again to {}; files and index stay", short(before)),
                format!("git reset --soft {}", short(before)),
            )],
            Self::Amended { branch, before, .. } => vec![step(
                format!("move {branch} to the commit as it was; the changes stay, staged"),
                format!("git reset --soft {}", short(before)),
            )],
            Self::Rewrote { branch, before, .. } => vec![step(
                format!("move {branch} back to {}, keeping uncommitted changes", short(before)),
                format!("git reset --keep {}", short(before)),
            )],
            Self::StashDropped { hash, message } => vec![step(
                "put the stash back into the stash list".into(),
                format!("git stash store -m \"{message}\" {}", short(hash)),
            )],
            Self::ForcePushed {
                remote,
                full_ref,
                before,
                after,
            } => vec![step(
                format!("force {} on {remote} back, if it is still where the push left it", ref_words(full_ref)),
                format!(
                    "git push --force-with-lease={full_ref}:{} {remote} {}:{full_ref}",
                    short(after),
                    short(before)
                ),
            )],
            Self::Discarded { snapshot, paths, .. } => vec![step(
                format!("write {} as before the discard; the index stays", files_words(paths)),
                format!(
                    "git restore --source={} --worktree -- {}",
                    short(snapshot),
                    match &paths[..] {
                        [one] => one.as_str(),
                        _ => "<the files>",
                    }
                ),
            )],
            Self::DeletedUntracked { snapshot, paths } => vec![step(
                format!("write {} again, untracked; the index stays", new_files_words(paths)),
                format!(
                    "git restore --source={}^3 --worktree -- {}",
                    short(snapshot),
                    match &paths[..] {
                        [one] if !one.ends_with('/') => one.as_str(),
                        _ => "<the files>",
                    }
                ),
            )],
            Self::StashPopped { hash, message } => vec![step(
                "put the stash back into the stash list; the working tree is not touched".into(),
                format!("git stash store -m \"{message}\" {}", short(hash)),
            )],
            Self::Committed { branch, before, .. } => vec![step(
                format!("move {branch} back to {}; the changes of the commit stay, staged", short(before)),
                format!("git reset --soft {}", short(before)),
            )],
            Self::Stashed { hash, staged_only, .. } => vec![step(
                "apply the stash and drop it".into(),
                format!(
                    "git stash pop{}  (stash {})",
                    if *staged_only { " --index" } else { "" },
                    short(hash)
                ),
            )],
            Self::StashApplied { before, paths, new_files, .. } => {
                let source = before.as_deref().map_or("HEAD", short);
                let mut steps = Vec::new();
                if !paths.is_empty() {
                    steps.push(step(
                        format!("write {} as before the apply", files_words(paths)),
                        format!("git restore --source={source} --worktree -- <the files>"),
                    ));
                    steps.push(step(
                        "put their index entries back as well".into(),
                        match before {
                            Some(before) => format!("git restore --source={}^2 --staged -- <the files>", short(before)),
                            None => "git restore --source=HEAD --staged -- <the files>".into(),
                        },
                    ));
                }
                if !new_files.is_empty() {
                    steps.push(step(
                        format!(
                            "delete the {} new file{} the stash brought",
                            new_files.len(),
                            if new_files.len() == 1 { "" } else { "s" }
                        ),
                        "rm <the files>".into(),
                    ));
                }
                steps
            }
            Self::Pushed { remote, full_ref, object, tracking } => {
                let mut steps = vec![step(
                    format!("delete {} on {remote}, if it is still where the push left it", ref_words(full_ref)),
                    format!("git push --force-with-lease={full_ref}:{} {remote} :{full_ref}", short(object)),
                )];
                if let Some(branch) = tracking {
                    steps.push(step(
                        format!("remove the upstream of {branch}"),
                        format!("git branch --unset-upstream {branch}"),
                    ));
                }
                steps
            }
            Self::DetachedMoved { before, staged, .. } => vec![match staged {
                true => step(
                    format!("move HEAD back to {}; the changes stay, staged", short(before)),
                    format!("git reset --soft {}", short(before)),
                ),
                false => step(
                    format!("move HEAD back to {}, keeping uncommitted changes", short(before)),
                    format!("git reset --keep {}", short(before)),
                ),
            }],
            Self::TagRenamed { old, new } => vec![
                step(
                    format!("point tag {old} at what {new} holds"),
                    format!("git update-ref refs/tags/{old} <object of {new}>"),
                ),
                step(format!("delete tag {new}"), format!("git tag -d {new}")),
            ],
        }
    }

    /// What the undo does not bring back, when there is something.
    pub fn not_restored(&self) -> Option<&'static str> {
        match self {
            Self::BranchDeleted { .. } => Some("the branch's own reflog"),
            Self::Switched { stash: Some(_), .. } => {
                Some("nothing; on a conflict the stash is kept instead of applied")
            }
            Self::Switched {
                snapshot: Some(_), ..
            } => Some("nothing; untracked files were never touched by the discard"),
            Self::RemoteDeleted { .. } => Some("what others did on the remote while it was gone"),
            Self::Pulled { work: Some(_), .. } => Some("nothing; the other branch keeps its commits"),
            Self::Pulled { .. } => {
                Some("nothing; the commits stay on the remote branch, F pulls them again")
            }
            Self::ResetSoft { .. } => {
                Some("nothing of the commits; a stash made for the reset stays in the stash list")
            }
            Self::ForcePushed { .. } => {
                Some("what others pushed after it: then the undo is refused, nothing is forced")
            }
            Self::Rewrote { .. } => Some(
                "nothing here; a remote that got the rewritten history keeps it (a push then asks about a force-push)",
            ),
            Self::StashDropped { .. } => Some("its place in the list: it comes back as the newest stash"),
            Self::StashPopped { .. } => Some(
                "its place in the list: it comes back as the newest stash; what the pop put into the files stays there",
            ),
            Self::Committed { .. } => Some("nothing here; a remote that got the commit keeps it"),
            Self::Stashed { .. } => Some("nothing; when the stash does not apply cleanly it is kept and nothing is undone"),
            Self::DetachedMoved { .. } => Some("nothing; HEAD stays detached"),
            Self::Pushed { .. } => {
                Some("what others pushed there after it: then the undo is refused, nothing is deleted")
            }
            Self::StashApplied { .. } => Some("nothing; the stash was never taken out of the list"),
            Self::Discarded { .. } => Some("nothing; staged changes and new files were never touched by the discard"),
            _ => None,
        }
    }

    /// What was changed, with the commit it concerns looked up in the
    /// repository (its short hash and "(unreadable)" while that commit
    /// cannot be read).
    pub fn was(&self, repo: &Path) -> String {
        let commit = |rev: &str| {
            git::commit_summary(repo, rev).unwrap_or_else(|| format!("{} (unreadable)", short(rev)))
        };
        let tracked = |upstream: &Option<String>| match upstream {
            Some(upstream) => upstream.clone(),
            None => "nothing".to_string(),
        };
        match self {
            Self::BranchDeleted { hash, upstream, .. } => match upstream {
                Some(upstream) => format!("Was at {}, tracking {upstream}", commit(hash)),
                None => format!("Was at {}", commit(hash)),
            },
            Self::BranchCreated { hash, .. } => format!("Created at {}", commit(hash)),
            Self::BranchRenamed { old, new } => format!("{old} is called {new} now"),
            Self::Switched {
                from,
                to,
                stash,
                snapshot,
                ..
            } => {
                let changes = match (stash, snapshot) {
                    (Some(_), _) => "; your changes were stashed",
                    (_, Some(_)) => "; your changes were discarded (a snapshot was kept)",
                    _ => "",
                };
                format!(
                    "From {} to {}{changes}",
                    short_if_hash(from),
                    short_if_hash(to)
                )
            }
            Self::UpstreamSet {
                branch,
                before,
                after,
            } => format!(
                "{branch} tracks {} now, before: {}",
                tracked(after),
                tracked(before)
            ),
            Self::TagDeleted { object, .. } => format!("Was at {}", commit(object)),
            Self::TagCreated { object, .. } => format!("Created at {}", commit(object)),
            Self::TagRenamed { old, new } => format!("Tag {old} is called {new} now"),
            Self::Pulled { branch, before, after, .. } => format!(
                "{branch} went from {} to {}",
                short(before),
                commit(after)
            ),
            Self::ResetSoft { branch, before, after, .. } => format!(
                "{branch} went back from {} to {}",
                commit(before),
                short(after)
            ),
            Self::RemoteDeleted { remote, object, .. } => {
                format!("Was at {} on {remote}", commit(object))
            }
            Self::Pushed { remote, object, .. } => format!("{remote} got {}", commit(object)),
            Self::Amended { branch, before, after, into: Some(_) } => {
                format!("{branch} was at {}, is at {} now", commit(before), short(after))
            }
            Self::Amended { before, after, .. } => {
                format!("Was {}, is {} now", commit(before), short(after))
            }
            Self::ForcePushed { remote, before, after, .. } => format!(
                "{remote} had {}, has {} now",
                commit(before),
                short(after)
            ),
            Self::Rewrote { branch, before, after, .. } => format!(
                "{branch} was at {}, is at {} now",
                commit(before),
                short(after)
            ),
            Self::StashDropped { hash, .. } | Self::StashPopped { hash, .. } => format!("Was {}", commit(hash)),
            Self::Committed { branch, before, after } => format!(
                "{branch} was at {}, is at {} now",
                short(before),
                commit(after)
            ),
            Self::Stashed { hash, .. } | Self::StashApplied { stash: hash, .. } => format!("Is {}", commit(hash)),
            Self::DetachedMoved { before, after, .. } => format!(
                "HEAD was at {}, is at {} now",
                commit(before),
                short(after)
            ),
            Self::Discarded { paths, part: part @ Some(_), .. } => {
                format!("Not staged before: {}", discarded_words(paths, part))
            }
            Self::Discarded { paths, .. } | Self::DeletedUntracked { paths, .. } => {
                let what = match self {
                    Self::Discarded { .. } => "Changes that were not staged, in",
                    _ => "New files git had no copy of:",
                };
                // A long list is not a line: the first few name it.
                const NAMED: usize = 3;
                let named = paths.iter().take(NAMED).map(String::as_str).collect::<Vec<_>>().join(", ");
                match paths.len().saturating_sub(NAMED) {
                    0 => format!("{what} {named}"),
                    more => format!("{what} {named} and {more} more"),
                }
            }
        }
    }

    /// Commits that must outlive garbage collection for the undo to work.
    fn keep_hashes(&self) -> Vec<&str> {
        // The snapshots of an apply are on no ref: both, when there are two.
        if let Self::StashApplied { before, after, .. } = self {
            return [before, after].into_iter().flatten().map(String::as_str).collect();
        }
        // What the file was after it: the undo compares with that.
        if let Self::Discarded { snapshot, part: Some(part), .. } = self {
            return vec![snapshot, &part.after];
        }
        self.keep_hash().into_iter().collect()
    }

    /// `keep_hashes` of every kind that needs one commit at most.
    fn keep_hash(&self) -> Option<&str> {
        match self {
            Self::BranchDeleted { hash, .. } => Some(hash),
            // After a rebase the commits before it are on no branch; after
            // a reset the commits that left it are not either.
            Self::Pulled { before, .. }
            | Self::ResetSoft { before, .. }
            | Self::Amended { before, .. }
            | Self::Rewrote { before, .. }
            | Self::DetachedMoved { before, .. }
            | Self::ForcePushed { before, .. } => Some(before),
            // A dropped or popped stash is on no ref at all.
            Self::StashDropped { hash, .. } | Self::StashPopped { hash, .. } => Some(hash),
            // A snapshot is on no ref either.
            Self::Discarded { snapshot, .. } | Self::DeletedUntracked { snapshot, .. } => Some(snapshot),
            Self::TagDeleted { object, .. } | Self::RemoteDeleted { object, .. } => Some(object),
            Self::Switched {
                snapshot: Some(snapshot),
                ..
            } => Some(snapshot),
            Self::Switched {
                from,
                from_detached: true,
                ..
            } => Some(from),
            _ => None,
        }
    }

    /// Why this cannot be undone right now, checked against the
    /// repository as it is; `None` = safe to undo.
    pub fn blocked(&self, repo: &Path) -> Option<String> {
        let branch = |name: &str| git::ref_hash(repo, &format!("refs/heads/{name}"));
        match self {
            Self::BranchDeleted { name, hash, .. } => {
                if branch(name).is_some() {
                    Some(format!("a branch named {name} exists again"))
                } else if git::ref_hash(repo, hash).is_none() {
                    Some(format!(
                        "commit {} is no longer in the repository",
                        short(hash)
                    ))
                } else {
                    None
                }
            }
            Self::BranchCreated { name, hash } => match branch(name) {
                None => Some(format!("{name} does not exist any more")),
                Some(now) if now != *hash => {
                    Some(format!("{name} has moved since (now {})", short(&now)))
                }
                Some(_) if git::current_branch(repo).as_deref() == Some(name) => {
                    Some(format!("{name} is checked out"))
                }
                Some(_) => None,
            },
            Self::BranchRenamed { old, new } => {
                if branch(new).is_none() {
                    Some(format!("{new} does not exist any more"))
                } else if branch(old).is_some() {
                    Some(format!("a branch named {old} exists again"))
                } else {
                    None
                }
            }
            Self::Switched { from, to, .. } => {
                // Going back is a switch: only from where the switch led.
                // Uncommitted changes go along (`apply`).
                let here = git::current_branch(repo).or_else(|| git::head_commit_hash(repo));
                if let Some(operation) = git::operation_in_progress(repo) {
                    Some(format!("a {operation} is in progress"))
                } else if here.as_deref() != Some(to.as_str()) {
                    Some(format!("you are no longer on {}", short_if_hash(to)))
                } else if git::ref_hash(repo, from).is_none() {
                    Some(format!("{} does not exist any more", short_if_hash(from)))
                } else {
                    None
                }
            }
            Self::UpstreamSet {
                branch: name,
                after,
                ..
            } => {
                if branch(name).is_none() {
                    Some(format!("{name} does not exist any more"))
                } else if git::upstream_of(repo, name) != *after {
                    Some(format!("the upstream of {name} was changed since"))
                } else {
                    None
                }
            }
            Self::TagDeleted { name, .. } => {
                git::tag_object(repo, name).map(|_| format!("a tag named {name} exists again"))
            }
            Self::TagCreated { name, object } => match git::tag_object(repo, name) {
                None => Some(format!("tag {name} does not exist any more")),
                Some(now) if now != *object => Some(format!("tag {name} was moved since")),
                Some(_) => None,
            },
            // Whether the remote has it again is asked when the undo runs:
            // that needs the network, this check must not.
            Self::RemoteDeleted { object, .. } | Self::ForcePushed { before: object, .. } => {
                git::commit_summary(repo, object)
                    .is_none()
                    .then(|| format!("commit {} is no longer in this repository", short(object)))
            }
            Self::Pulled {
                branch: name,
                before,
                after,
                ..
            }
            | Self::ResetSoft {
                branch: name,
                before,
                after,
                ..
            }
            | Self::Amended {
                branch: name,
                before,
                after,
                ..
            }
            | Self::Rewrote {
                branch: name,
                before,
                after,
                ..
            }
            | Self::Committed {
                branch: name,
                before,
                after,
            } => {
                if let Some(operation) = git::operation_in_progress(repo) {
                    Some(format!("a {operation} is in progress"))
                } else if git::current_branch(repo).as_deref() != Some(name.as_str()) {
                    Some(format!("you are no longer on {name}"))
                } else if branch(name).as_deref() != Some(after.as_str()) {
                    Some(format!(
                        "{name} has moved since the {}",
                        match self {
                            Self::Pulled { work, .. } => work.as_ref().map_or("pull", Work::noun),
                            Self::Amended { .. } => "fixup",
                            Self::Rewrote { .. } => "rewrite",
                            Self::Committed { .. } => "commit",
                            _ => "reset",
                        }
                    ))
                } else if git::ref_hash(repo, before).is_none() {
                    Some(format!("commit {} is no longer in the repository", short(before)))
                } else {
                    None
                }
            }
            // Nothing here is needed for it; whether the remote still has
            // what was pushed is asked when the undo runs.
            Self::Pushed { .. } => None,
            Self::DetachedMoved { before, after, .. } => {
                if let Some(operation) = git::operation_in_progress(repo) {
                    Some(format!("a {operation} is in progress"))
                } else if let Some(branch) = git::current_branch(repo) {
                    Some(format!("HEAD is on {branch} now, not detached"))
                } else if git::head_commit_hash(repo).as_deref() != Some(after.as_str()) {
                    Some("HEAD has moved since".into())
                } else if git::ref_hash(repo, before).is_none() {
                    Some(format!("commit {} is no longer in the repository", short(before)))
                } else {
                    None
                }
            }
            Self::StashApplied { before, after, paths, new_files, .. } => {
                if let Some(operation) = git::operation_in_progress(repo) {
                    return Some(format!("a {operation} is in progress"));
                }
                if let Some(gone) = [before, after]
                    .into_iter()
                    .flatten()
                    .find(|snapshot| git::commit_summary(repo, snapshot).is_none())
                {
                    return Some(format!("its snapshot {} is no longer in the repository", short(gone)));
                }
                // The undo writes the files as they were before the
                // apply: what was changed in them since would be gone.
                git::applied_changed_since(repo, after.as_deref(), paths, new_files)
                    .map(|file| format!("{file} was changed since the apply: the undo would overwrite it"))
            }
            Self::Stashed { hash, .. } => {
                if let Some(operation) = git::operation_in_progress(repo) {
                    Some(format!("a {operation} is in progress"))
                } else if !git::list_stashes(repo).is_ok_and(|list| list.iter().any(|s| s.hash == *hash)) {
                    Some("it is no longer in the stash list".into())
                } else {
                    None
                }
            }
            Self::StashDropped { hash, .. } | Self::StashPopped { hash, .. } => {
                if git::commit_summary(repo, hash).is_none() {
                    Some(format!("its commit {} is no longer in the repository", short(hash)))
                } else if git::list_stashes(repo).is_ok_and(|list| list.iter().any(|s| s.hash == *hash)) {
                    Some("it is in the stash list again".into())
                } else {
                    None
                }
            }
            Self::Discarded { snapshot, paths, part } => {
                if let Some(operation) = git::operation_in_progress(repo) {
                    return Some(format!("a {operation} is in progress"));
                }
                if git::commit_summary(repo, snapshot).is_none() {
                    return Some(format!("its snapshot {} is no longer in the repository", short(snapshot)));
                }
                // A part: the rest of its file is still changed, so it is
                // asked whether the file is as the discard left it.
                if let Some(part) = part {
                    let path = paths.first()?;
                    return (!git::worktree_has(repo, &part.after, path))
                        .then(|| format!("{path} was changed since: the undo would overwrite that"));
                }
                // The undo writes the files as they were: what was
                // changed in them since would be gone, with no snapshot.
                let discarded: std::collections::HashSet<&str> = paths.iter().map(String::as_str).collect();
                let changed = git::load_status(repo).ok()?.into_iter().find(|file| {
                    file.stage_state == git::StageState::Unstaged && discarded.contains(file.path.as_str())
                })?;
                Some(format!(
                    "{} has changes that are not staged: the undo would overwrite them",
                    changed.path
                ))
            }
            Self::DeletedUntracked { snapshot, .. } => {
                if git::commit_summary(repo, snapshot).is_none() {
                    return Some(format!("its snapshot {} is no longer in the repository", short(snapshot)));
                }
                // The undo writes the files as they were: one made anew
                // at the same place would be overwritten.
                let root = git::worktree_root(repo)?;
                let (again, _) = (git::stash_new_files(repo, snapshot).into_iter())
                    .find(|(path, _)| root.join(path).symlink_metadata().is_ok())?;
                Some(format!("{again} exists again: the undo would overwrite it"))
            }
            Self::TagRenamed { old, new } => {
                if git::tag_object(repo, new).is_none() {
                    Some(format!("tag {new} does not exist any more"))
                } else if git::tag_object(repo, old).is_some() {
                    Some(format!("a tag named {old} exists again"))
                } else {
                    None
                }
            }
        }
    }

    /// Run the reverse. The caller checked `blocked` first.
    pub fn apply(&self, repo: &Path) -> git::Result<String> {
        match self {
            Self::BranchDeleted {
                name,
                hash,
                upstream,
            } => {
                git::create_branch(repo, name, hash)?;
                let tracked = upstream
                    .as_deref()
                    .is_some_and(|upstream| git::set_upstream(repo, name, Some(upstream)).is_ok());
                Ok(match (upstream, tracked) {
                    (Some(upstream), false) => format!(
                        "Recreated {name} at {}; {upstream} is gone, no upstream set.",
                        short(hash)
                    ),
                    _ => format!("Recreated {name} at {}.", short(hash)),
                })
            }
            Self::BranchCreated { name, .. } => {
                git::delete_branch(repo, name)?;
                Ok(format!("Deleted {name} again."))
            }
            Self::BranchRenamed { old, new } => {
                git::rename_branch(repo, new, old)?;
                pins::renamed(repo, &format!("refs/heads/{new}"), &format!("refs/heads/{old}"));
                Ok(format!("Renamed {new} back to {old}."))
            }
            Self::Switched {
                from,
                from_detached,
                stash,
                snapshot,
                ..
            } => {
                // What is uncommitted now goes along, as on a switch: set
                // aside, and put back on top of what the undo restores.
                let dirty = git::load_status(repo).is_ok_and(|files| !files.is_empty());
                let carried = match dirty {
                    true => git::stash_all(repo, "ghh: before undo of switch")?,
                    false => None,
                };
                let switched = match from_detached {
                    true => git::switch_detached(repo, from, false),
                    false => git::switch_branch(repo, from, false),
                };
                if let Err(e) = switched {
                    // Nothing was switched: the changes go back where they were.
                    return Err(match carried.map(|hash| git::stash_pop_hash(repo, &hash)) {
                        Some(Err(kept)) => git::Error::Cli(format!(
                            "{e}\nYour changes are in the stash list (S): {kept}"
                        )),
                        _ => e,
                    });
                }
                let mut said = format!("Back on {}", short_if_hash(from));
                // A sentence that ends with what git said, or with a
                // command to type, gets no full stop after it.
                let mut full_stop = true;
                if let Some(stash) = stash {
                    match git::stash_pop_hash(repo, stash) {
                        Ok(()) => said.push_str(", stash applied"),
                        Err(e) => {
                            said.push_str(&format!("; your changes were not restored: {e}"));
                            full_stop = false;
                        }
                    }
                } else if let Some(snapshot) = snapshot {
                    match git::apply_snapshot(repo, snapshot) {
                        Ok(()) => said.push_str(", changes restored"),
                        Err(e) => {
                            said.push_str(&format!(
                                "; changes not restored ({e}): git stash apply {}",
                                short(snapshot)
                            ));
                            full_stop = false;
                        }
                    }
                }
                if let Some(carried) = carried {
                    match git::stash_pop_hash(repo, &carried) {
                        Ok(()) => {
                            said.push_str(if full_stop { ", " } else { ". " });
                            said.push_str("uncommitted changes carried over");
                            full_stop = true;
                        }
                        Err(e) => {
                            said.push_str(&format!(
                                "; the uncommitted changes are in the stash list (S), not applied: {e}"
                            ));
                            full_stop = false;
                        }
                    }
                }
                if full_stop {
                    said.push('.');
                }
                Ok(said)
            }
            Self::UpstreamSet { branch, before, .. } => {
                git::set_upstream(repo, branch, before.as_deref())?;
                Ok(match before {
                    Some(before) => format!("{branch} tracks {before} again."),
                    None => format!("{branch} tracks nothing again."),
                })
            }
            Self::TagDeleted { name, object } => {
                git::restore_tag(repo, name, object)?;
                Ok(format!("Recreated tag {name}."))
            }
            Self::TagCreated { name, .. } => {
                git::delete_tag(repo, name)?;
                Ok(format!("Deleted tag {name} again."))
            }
            Self::TagRenamed { old, new } => {
                rename_tag(repo, new, old)?;
                Ok(format!("Renamed tag {new} back to {old}."))
            }
            // `reset --keep`: uncommitted changes stay; git refuses when they
            // are in files the reset would rewrite.
            Self::Pulled { branch, before, work, .. } => {
                git::reset_keep(repo, before)?;
                let what = work.as_ref().map_or("pull", Work::noun);
                Ok(format!("{branch} is back at {} (before the {what}).", short(before)))
            }
            Self::ResetSoft { branch, before, .. } => {
                git::reset_soft(repo, before)?;
                Ok(format!("{branch} is at {} again (before the reset).", short(before)))
            }
            Self::Rewrote { branch, before, .. } => {
                git::reset_keep(repo, before)?;
                Ok(format!("{branch} is back at {} (before the rewrite).", short(before)))
            }
            Self::Committed { branch, before, .. } => {
                git::reset_soft(repo, before)?;
                Ok(format!(
                    "{branch} is at {} again; the changes of the commit are staged (s).",
                    short(before)
                ))
            }
            Self::DetachedMoved { before, staged, .. } => {
                match staged {
                    true => git::reset_soft(repo, before)?,
                    false => git::reset_keep(repo, before)?,
                }
                Ok(format!(
                    "HEAD is at {} again{}.",
                    short(before),
                    if *staged { "; the changes are staged (s)" } else { "" }
                ))
            }
            Self::Pushed { remote, full_ref, object, tracking } => {
                // The lease: only while the remote holds what the push put there.
                git::delete_on_remote_if(repo, remote, full_ref, object).map_err(|e| match e {
                    git::Error::PushRejected(_) => git::Error::Cli(format!(
                        "{} on {remote} changed since the push; nothing deleted",
                        ref_words(full_ref)
                    )),
                    other => other,
                })?;
                let mut said = format!("Deleted {} on {remote} again.", ref_words(full_ref));
                // The branch that tracks it since the push tracks nothing again.
                // Asked of the configuration: the remote-tracking ref went
                // with the delete.
                let pushed_to = full_ref.strip_prefix("refs/heads/").map(|name| (remote.clone(), name.to_string()));
                if let Some(branch) = tracking
                    && git::tracked_branch(repo, branch) == pushed_to
                    && git::set_upstream(repo, branch, None).is_ok()
                {
                    said.push_str(&format!(" {branch} tracks nothing again."));
                }
                Ok(said)
            }
            Self::StashApplied { stash, before, paths, new_files, .. } => {
                let new_files: Vec<String> = new_files.iter().map(|(path, _)| path.clone()).collect();
                git::unapply_stash(repo, before.as_deref(), paths, &new_files)?;
                Ok(format!(
                    "The changes of stash {} are out of the working tree again; it is still in the list (S).",
                    short(stash)
                ))
            }
            // git keeps the stash when it does not apply cleanly: then
            // this is an error and the entry stays.
            Self::Stashed { hash, staged_only, .. } => {
                git::stash_pop_hash_as(repo, hash, *staged_only)?;
                Ok(match staged_only {
                    true => "The stashed changes are staged again (s).".into(),
                    false => "The stashed changes are in the working tree again (s).".into(),
                })
            }
            Self::StashDropped { hash, message } | Self::StashPopped { hash, message } => {
                git::stash_store(repo, hash, message)?;
                Ok(format!("Stash {} is in the stash list again (S).", short(hash)))
            }
            Self::Discarded { snapshot, paths, part } => {
                git::restore_worktree(repo, Some(snapshot), paths)?;
                Ok(match part {
                    Some(_) => format!("Put back {}, not staged (s).", discarded_words(paths, part)),
                    None => format!("The changes of {} are back, not staged (s).", files_words(paths)),
                })
            }
            Self::DeletedUntracked { snapshot, paths } => {
                git::restore_deleted_untracked(repo, snapshot)?;
                Ok(format!("Restored {}, not staged (s).", new_files_words(paths)))
            }
            Self::Amended { branch, before, .. } => {
                git::reset_soft(repo, before)?;
                Ok(format!(
                    "{branch} is at {} again; the changes are staged (s).",
                    short(before)
                ))
            }
            Self::ForcePushed {
                remote,
                full_ref,
                before,
                after,
            } => {
                // The lease: only while the remote is where the push left it.
                git::force_push(repo, remote, before, full_ref, after).map_err(|e| match e {
                    git::Error::PushRejected(_) => git::Error::Cli(format!(
                        "{} on {remote} changed since the force-push; nothing pushed",
                        ref_words(full_ref)
                    )),
                    other => other,
                })?;
                Ok(format!(
                    "{} on {remote} is at {} again.",
                    ref_words(full_ref),
                    short(before)
                ))
            }
            Self::RemoteDeleted {
                remote,
                full_ref,
                object,
            } => {
                if git::remote_object(repo, remote, full_ref)?.is_some() {
                    return Err(git::Error::Cli(format!(
                        "{} exists on {remote} again; nothing pushed",
                        ref_words(full_ref)
                    )));
                }
                git::push_object(repo, remote, object, full_ref)?;
                Ok(format!("Pushed {} back to {remote}.", ref_words(full_ref)))
            }
        }
    }
}

/// A tag under another name: the new ref holds the same object, so an
/// annotated tag keeps its message (and the name written inside it).
pub(crate) fn rename_tag(repo: &Path, from: &str, to: &str) -> git::Result<()> {
    let object = git::tag_object(repo, from)
        .ok_or_else(|| git::Error::Cli(format!("tag {from} does not exist")))?;
    git::restore_tag(repo, to, &object)?;
    git::delete_tag(repo, from)?;
    pins::renamed(repo, &format!("refs/tags/{from}"), &format!("refs/tags/{to}"));
    Ok(())
}

/// Name of the `n`-th hidden ref of the entry `id`: the first is the id
/// itself, as before an entry could need two.
fn kept_ref(id: &str, n: usize) -> String {
    match n {
        0 => id.to_string(),
        n => format!("{id}-{n}"),
    }
}

/// Remove the hidden refs of an entry; one that is not there is no error.
fn drop_kept(repo: &Path, id: &str) {
    for n in 0..2 {
        git::drop_keep_alive(repo, &kept_ref(id, n));
    }
}

/// Hashes are shown short, branch names as they are.
fn short_if_hash(name: &str) -> &str {
    if name.len() == 40 && name.chars().all(|c| c.is_ascii_hexdigit()) {
        short(name)
    } else {
        name
    }
}

/// One line of the journal: a change, when it was made, and its id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UndoEntry {
    /// Names the hidden ref; unique per entry.
    pub id: String,
    /// Seconds since the epoch.
    pub at: u64,
    pub action: UndoAction,
}

impl UndoEntry {
    /// "2026-11-26 22:58", local time.
    pub fn when(&self) -> String {
        match chrono::TimeZone::timestamp_opt(&chrono::Local, self.at as i64, 0) {
            chrono::LocalResult::Single(time) => time.format("%Y-%m-%d %H:%M").to_string(),
            _ => String::new(),
        }
    }

    /// "2 min ago".
    pub fn age(&self) -> String {
        age_text(now().saturating_sub(self.at))
    }
}

/// "just now", "2 min ago", "3 h ago", "5 d ago".
pub(crate) fn age_text(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86400),
    }
}

/// Seconds since the epoch; 0 when the clock is before it.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The journal: what was changed, oldest first, capped at `keep`
/// entries. Shared through its file by every ghh on the repository.
#[derive(Default)]
pub struct UndoJournal {
    /// Oldest first: the last one is what `U` takes back.
    entries: Vec<UndoEntry>,
    /// Where the journal is saved; `None` = this session only.
    file: Option<PathBuf>,
    /// How many entries are kept.
    keep: usize,
}

impl UndoJournal {
    /// `on_disk`: read the entries a previous run left and save every
    /// change. A directory that is not a repository gets an empty journal.
    pub fn load(repo: &Path, on_disk: bool, keep: Option<usize>) -> Self {
        let file = on_disk
            .then(|| git2::Repository::discover(repo).ok())
            .flatten()
            .map(|repository| repository.path().join("ghh").join("undo.json"));
        let entries = file
            .as_deref()
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            entries,
            file,
            keep: keep.unwrap_or(DEFAULT_KEEP).clamp(1, MOST_KEPT),
        }
    }

    /// Reads the journal from disk again, so what another ghh on this
    /// repository recorded, undid or forgot is seen. Called before every
    /// change of ours and before the journal is shown or acted on. A file
    /// that cannot be read leaves what is in memory.
    pub fn reload(&mut self) {
        let read = (self.file.as_deref())
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|text| serde_json::from_str::<Vec<UndoEntry>>(&text).ok());
        if let Some(entries) = read {
            self.entries = entries;
        }
    }

    /// The newest entry: the one `U` takes back.
    pub fn last(&self) -> Option<&UndoEntry> {
        self.entries.last()
    }

    /// Oldest first.
    pub fn entries(&self) -> &[UndoEntry] {
        &self.entries
    }

    /// How many entries are kept at most.
    pub fn keep(&self) -> usize {
        self.keep
    }

    /// `undo_keep` changed while running: used at the next entry recorded.
    pub fn set_keep(&mut self, keep: Option<usize>) {
        self.keep = keep.unwrap_or(DEFAULT_KEEP).clamp(1, MOST_KEPT);
    }

    /// The entry with this id, when it is still in the journal.
    pub fn get(&self, id: &str) -> Option<&UndoEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// How many entries the journal holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Record a change just made, with the hidden ref its undo needs.
    pub fn record(&mut self, repo: &Path, action: UndoAction) {
        // The time in nanoseconds: unique, and it names the hidden ref.
        let id = format!(
            "{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos())
        );
        for (n, hash) in action.keep_hashes().into_iter().enumerate() {
            if let Err(e) = git::keep_alive(repo, &kept_ref(&id, n), hash) {
                tracing::warn!("undo: could not protect {}: {e}", short(hash));
            }
        }
        // On top of what another ghh on this repository wrote meanwhile.
        self.reload();
        self.entries.push(UndoEntry {
            id,
            at: now(),
            action,
        });
        // Over the cap: the oldest go, and git may collect their commits.
        while self.entries.len() > self.keep {
            let dropped = self.entries.remove(0);
            drop_kept(repo, &dropped.id);
        }
        self.save();
    }

    /// Remove an entry (it was undone, or is to be forgotten) and its
    /// hidden ref. Any entry, not only the newest: each stands on its own.
    /// `None` also when another ghh on this repository removed it first.
    pub fn remove(&mut self, repo: &Path, id: &str) -> Option<UndoEntry> {
        self.reload();
        let at = self.entries.iter().position(|entry| entry.id == id)?;
        let entry = self.entries.remove(at);
        drop_kept(repo, &entry.id);
        self.save();
        Some(entry)
    }

    /// Remove every entry and its hidden ref (`X` in the Undo view); the
    /// number removed. The journal of every ghh on this repository.
    pub fn clear(&mut self, repo: &Path) -> usize {
        self.reload();
        let count = self.entries.len();
        for entry in self.entries.drain(..) {
            drop_kept(repo, &entry.id);
        }
        self.save();
        count
    }

    /// A session-only journal ends with the session: its hidden refs go.
    pub fn end_session(&mut self, repo: &Path) {
        if self.file.is_none() {
            for entry in self.entries.drain(..) {
                drop_kept(repo, &entry.id);
            }
        }
    }

    /// Write the journal to its file; nothing for a session-only one. A
    /// failure is logged: the journal in memory goes on working.
    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        // Written beside the file and moved over it: a reader never sees
        // half a journal.
        let part = file.with_extension(format!("json.{}.part", std::process::id()));
        let written = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| {
                std::fs::write(
                    &part,
                    serde_json::to_string_pretty(&self.entries).unwrap_or_default(),
                )
            })
            .and_then(|()| std::fs::rename(&part, file));
        if let Err(e) = written {
            tracing::warn!("undo: journal not saved to {}: {e}", file.display());
        }
    }
}

// ── App impl: undo ───────────────────────────────────────────────────────────

impl App {
    /// `U`: ask to take back the newest change, or say why it cannot be.
    pub(crate) fn request_undo(&mut self) {
        self.undo.reload();
        match self.undo.last().map(|entry| entry.id.clone()) {
            Some(id) => self.request_undo_of(&id),
            None => self.status_message = Some("Nothing to undo.".into()),
        }
    }

    /// Ask to take back one entry, the newest or any other: each is
    /// checked against the repository on its own.
    pub(crate) fn request_undo_of(&mut self, id: &str) {
        // The staging view shows its own line before the general one: what
        // the undo says ("Cannot undo …", "Undone: …") must not hide
        // behind "Stashed … U: undo".
        if let Some(staging) = self.staging.as_mut() {
            staging.status_msg = None;
        }
        // Before the question, not after it: a delete or a restore that
        // runs changes the files this undo would check and write.
        let of_a_delete = self.undo.get(id).is_some_and(|entry| matches!(entry.action, UndoAction::DeletedUntracked { .. }));
        if of_a_delete && self.index_busy() {
            return;
        }
        let Some(entry) = self.undo.get(id) else {
            return;
        };
        if let Some(reason) = entry.action.blocked(&self.repo_path) {
            self.status_message = Some(format!(
                "Cannot undo \"{}\": {reason}.",
                entry.action.title()
            ));
            return;
        }
        let lines = vec![
            format!("Undo \"{}\"?", entry.action.title()),
            format!("({})", entry.age()),
            entry.action.effect(),
        ];
        let mut lines = lines;
        // A rewrite that was pushed: the undo is local, the remote keeps
        // the rewritten history.
        let pushed = match &entry.action {
            UndoAction::Rewrote { branch, after, .. } => Some((branch, after, "rewritten history")),
            UndoAction::Committed { branch, after, .. } => Some((branch, after, "commit")),
            _ => None,
        };
        if let Some((branch, after, what)) = pushed
            && let Some(upstream) = git::upstream_of(&self.repo_path, branch)
            && git::is_ancestor(&self.repo_path, after, &format!("refs/remotes/{upstream}"))
        {
            lines.push(format!("{upstream} has the {what} and keeps it:"));
            lines.push("a push will then ask about a force-push.".into());
        }
        if matches!(entry.action, UndoAction::Switched { .. })
            && git::load_status(&self.repo_path).is_ok_and(|files| !files.is_empty())
        {
            lines.push("Uncommitted changes are carried over.".into());
        }
        // An undo that reaches the remote is outward: DANGER, default No.
        let danger = entry.action.is_remote();
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: RefOp::Undo { id: id.to_string() },
                lines,
                danger,
            },
            !danger,
        ));
    }

    /// Confirmed: check again, run the reverse, drop the entry.
    pub(crate) fn execute_undo(&mut self, id: &str) {
        self.undo.reload();
        let Some(entry) = self.undo.get(id).cloned() else {
            self.status_message =
                Some("Not undone: that change was undone or forgotten elsewhere meanwhile.".into());
            self.refresh_undo_view();
            return;
        };
        // A delete or a restore that runs changes the files this undo
        // would check and write.
        if matches!(entry.action, UndoAction::DeletedUntracked { .. }) && self.index_busy() {
            return;
        }
        if let Some(reason) = entry.action.blocked(&self.repo_path) {
            self.status_message = Some(format!("Cannot undo: {reason}."));
            return;
        }
        // Deleted files are written again beside the UI, which takes
        // seconds for thousands of them; the entry is removed when they
        // are back (`staging_job_ended`).
        if let UndoAction::DeletedUntracked { snapshot, paths } = &entry.action {
            let work = crate::app::features::staging::StagingWork::RestoreUntracked {
                id: entry.id.clone(),
                snapshot: snapshot.clone(),
                paths: paths.clone(),
            };
            self.start_staging_job(work);
            return;
        }
        // On the remote: in the background; the entry is removed when the
        // command ended well (`NetDone::UndoDone`).
        if entry.action.is_remote() {
            self.execute_remote_undo(entry.id, entry.action);
            return;
        }
        match entry.action.apply(&self.repo_path) {
            Ok(done) => {
                self.undo.remove(&self.repo_path, id);
                let more = match self.undo.len() {
                    0 => String::new(),
                    _ => "  U: undo the newest change left".into(),
                };
                self.after_ref_change(format!("Undone: {done}{more}"));
            }
            Err(e) => self.status_message = Some(format!("Undo failed, nothing changed: {e}")),
        }
    }

    // ── View 7: the journal as a list ────────────────────────────────────

    /// Open the Undo view (`u`).
    pub(crate) fn enter_undo_view(&mut self) {
        self.undo_view = Some(UndoViewState {
            hide_changes: !self.side_panes.undo,
            ..Default::default()
        });
        self.refresh_undo_view();
        self.nav.push(Mode::UndoList);
        self.status_message = None;
    }

    /// Read the journal into the view, newest first, and check every entry
    /// against the repository. Done when the view opens, after a change and
    /// on `r` — not per frame: each check asks git.
    pub(crate) fn refresh_undo_view(&mut self) {
        // The list is the journal of every ghh on this repository.
        if self.undo_view.is_some() {
            self.undo.reload();
        }
        let Some(view) = self.undo_view.as_mut() else {
            return;
        };
        // The cursor stays on its entry; when that is gone, on its row.
        let keep = view.selected().map(|row| row.entry.id.clone());
        view.rows = self
            .undo
            .entries()
            .iter()
            .rev()
            .map(|entry| UndoRow {
                blocked: entry.action.blocked(&self.repo_path),
                was: entry.action.was(&self.repo_path),
                entry: entry.clone(),
            })
            .collect();
        let at = keep
            .and_then(|id| view.rows.iter().position(|row| row.entry.id == id))
            .or(view.list_state.selected())
            .unwrap_or(0);
        view.list_state
            .select((!view.rows.is_empty()).then(|| at.min(view.rows.len() - 1)));
    }

    /// Once per main loop turn while the view is open: the Changes pane.
    pub(crate) fn maybe_poll_undo_changes(&mut self) {
        if let Some(view) = self.undo_view.as_mut() {
            view.poll(&self.repo_path);
        }
    }

    /// The menu of the entry under the cursor, at cell (`x`, `y`): every
    /// entry is a key of the list.
    pub(crate) fn open_undo_menu(&mut self, x: u16, y: u16) {
        use crate::app::models::ContextMenuAction as Entry;
        if self.undo_view.as_ref().is_none_or(|view| view.selected().is_none()) {
            self.status_message = Some("No entry selected.".into());
            return;
        }
        let mut actions = vec![Entry::key("Copy the line  y", KeyCode::Char('y'), "copy"), Entry::CopyDetails];
        actions.extend(self.copy_diff_entry());
        actions.extend([
            Entry::key("Undo this change\u{2026}  Enter", KeyCode::Enter, "undo"),
            Entry::key("Check every entry again  r", KeyCode::Char('r'), "undo"),
            Entry::key("Forget this entry\u{2026}  x", KeyCode::Char('x'), "forget"),
            Entry::danger_key("Forget all entries\u{2026}  X", KeyCode::Char('X'), "forget"),
        ]);
        self.open_context_menu(x, y, actions);
    }

    /// Keys of the Undo view. `true`: quit ghh.
    pub(crate) fn handle_undo_list(&mut self, key: KeyEvent) -> bool {
        if self.handle_view_key(key) {
            return false;
        }
        let regions = self.undo_regions();
        let files_pct = self.splits.files_pct;
        let Some(view) = self.undo_view.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        let selected = view.selected().map(|row| row.entry.clone());
        // The pane is there when shown and the terminal is wide enough.
        let pane = regions
            .map(|(_, changes, _)| changes)
            .filter(|changes| changes.width > 0);
        if pane.is_none() {
            view.focus = SideFocus::List;
        }
        // The Files column and the patch inside the pane.
        let side = pane.map(|pane| crate::app::layout::files_split(pane, files_pct));
        let page = match (view.focus, regions, side) {
            (SideFocus::List, Some((list, ..)), _) => crate::app::layout::pane_page_step(list),
            (SideFocus::Files, _, Some((files, _))) => crate::app::layout::pane_page_step(files),
            (SideFocus::Changes, _, Some((_, patch))) => crate::app::layout::pane_page_step(patch),
            _ => 10,
        } as isize;
        // j/k, PgUp/PgDn, p/P, g/G and Home/End drive the pane that has
        // the focus.
        let step = |view: &mut UndoViewState, delta: isize| match view.focus {
            SideFocus::List => view.select_by(delta),
            // Not while "Reading…" stands for the patch.
            SideFocus::Files if view.changes_shown() => {
                view.files.move_row(delta, &mut view.changes_scroll)
            }
            SideFocus::Files => {}
            SideFocus::Changes => view.scroll_changes(delta),
        };
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            KeyCode::Esc | KeyCode::Backspace if view.focus != SideFocus::List => {
                view.focus = SideFocus::List
            }
            KeyCode::Esc | KeyCode::Backspace => self.switch_view_to(1),
            KeyCode::Char('v') => {
                view.hide_changes = !view.hide_changes;
                view.focus = SideFocus::List;
                self.side_panes.undo = !view.hide_changes;
            }
            KeyCode::Tab | KeyCode::BackTab if pane.is_some() => {
                view.focus = view.focus.next(key.code == KeyCode::Tab)
            }
            KeyCode::Down | KeyCode::Char('j') => step(view, 1),
            KeyCode::Up | KeyCode::Char('k') => step(view, -1),
            KeyCode::PageDown | KeyCode::Char('p') => step(view, page),
            KeyCode::PageUp | KeyCode::Char('P') => step(view, -page),
            KeyCode::Home | KeyCode::Char('g') => step(view, isize::MIN),
            KeyCode::End | KeyCode::Char('G') => step(view, isize::MAX),
            KeyCode::Char('r') => {
                self.refresh_undo_view();
                self.status_message = Some("Checked every entry again.".into());
            }
            KeyCode::Enter => {
                if let Some(entry) = selected {
                    self.request_undo_of(&entry.id);
                }
            }
            KeyCode::Char('y') => {
                if let Some(entry) = selected {
                    self.copy_text(&entry.action.title(), "the line");
                }
            }
            // From the list; the Files column and the patch have their
            // own (`handle_file_find_key`, `handle_diff_find_key`).
            KeyCode::Char('.') => {
                if let Some((list, ..)) = regions {
                    self.open_undo_menu(list.x.saturating_add(1), list.y.saturating_add(1));
                }
            }
            // Forget: not DANGER (nothing in the repository changes), but No
            // is the default — the way back is given up.
            KeyCode::Char('x') => {
                if let Some(entry) = selected {
                    let lines = vec![
                        format!("Forget \"{}\"?", entry.action.title()),
                        "The change itself stays as it is.".into(),
                        "It can then no longer be undone from here.".into(),
                    ];
                    self.nav.push(Mode::Confirm(
                        ConfirmAction::RefOp {
                            op: RefOp::Forget { id: entry.id },
                            lines,
                            danger: false,
                        },
                        false,
                    ));
                }
            }
            // Forget all: DANGER — every way back is given up at once, and
            // with it what only an entry kept (discarded changes, a
            // deleted branch's commits).
            KeyCode::Char('X') => {
                let count = view.rows.len();
                if count == 0 {
                    self.status_message = Some("Nothing to forget.".into());
                } else {
                    let lines = vec![
                        format!("Forget all {count} recorded changes?"),
                        "The changes themselves stay as they are.".into(),
                        "None of them can then be undone, and what only they".into(),
                        "kept (discarded changes, deleted commits) is lost.".into(),
                    ];
                    self.nav.push(Mode::Confirm(
                        ConfirmAction::RefOp {
                            op: RefOp::ForgetAll,
                            lines,
                            danger: true,
                        },
                        false,
                    ));
                }
            }
            _ => {}
        }
        false
    }

    /// A rewrite of history ended well: remember where the branch was
    /// (`before`: its tip just before the rewrite), so `U` can put it
    /// back. On a detached HEAD it is HEAD itself that is put back.
    /// Nothing is recorded when nothing moved.
    pub(crate) fn record_rewrite(&mut self, before: Option<String>, what: String) {
        let repo = self.repo_path.clone();
        let (Some(before), Some(after)) = (before, git::head_commit_hash(&repo)) else {
            return;
        };
        if before == after {
            return;
        }
        let action = match git::current_branch(&repo) {
            Some(branch) => UndoAction::Rewrote {
                branch,
                before,
                after,
                what,
            },
            None => UndoAction::DetachedMoved {
                before,
                after,
                what,
                staged: false,
            },
        };
        self.undo.record(&repo, action);
    }

    /// A commit was made from staging; `before` is HEAD as it was. `U`
    /// then takes the commit back and leaves its changes staged. `false`:
    /// not recorded — the first commit of a repository has nothing to go
    /// back to.
    pub(crate) fn record_commit(&mut self, before: Option<String>) -> bool {
        let repo = self.repo_path.clone();
        let (Some(before), Some(after)) = (before, git::head_commit_hash(&repo)) else {
            return false;
        };
        if before == after {
            return false;
        }
        let action = match git::current_branch(&repo) {
            Some(branch) => UndoAction::Committed {
                branch,
                before,
                after,
            },
            None => UndoAction::DetachedMoved {
                what: format!("Committed {}", short(&after)),
                before,
                after,
                staged: true,
            },
        };
        self.undo.record(&repo, action);
        true
    }

    /// Confirmed `X`: drop every entry, change nothing in the repository.
    pub(crate) fn forget_all_undo_entries(&mut self) {
        let count = self.undo.clear(&self.repo_path);
        self.status_message = Some(format!("Forgot {count} recorded changes."));
        self.refresh_undo_view();
    }

    /// Confirmed `x`: drop the entry, change nothing in the repository.
    pub(crate) fn forget_undo_entry(&mut self, id: &str) {
        if let Some(entry) = self.undo.remove(&self.repo_path, id) {
            self.status_message = Some(format!("Forgot \"{}\".", entry.action.title()));
        }
        self.refresh_undo_view();
    }
}

/// One line of the Undo view.
pub struct UndoRow {
    /// The journal entry, as it was when the view was last refreshed.
    pub entry: UndoEntry,
    /// Why it cannot be undone right now; `None` = it can.
    pub blocked: Option<String>,
    /// What was changed, with the commit described; read with `blocked`.
    pub was: String,
}

/// View `u`: every journal entry, newest first, each undoable on its own.
#[derive(Default)]
pub struct UndoViewState {
    /// Newest first: the reverse of the journal.
    pub rows: Vec<UndoRow>,
    pub list_state: ratatui::widgets::ListState,
    /// Changes pane: the files the selected entry is about.
    pub changes: Vec<String>,
    /// Id of the entry `changes` belongs to.
    pub changes_for: Option<String>,
    /// First line shown of `changes`, or of the picked file's part of it.
    pub changes_scroll: usize,
    /// The files of `changes` and the one picked in the Files column.
    pub files: DiffFiles,
    /// The pane the movement keys drive (Tab).
    pub focus: SideFocus,
    /// `v` hides the pane; shown by default.
    pub hide_changes: bool,
    /// The changes being read, with the entry they are for.
    pub(crate) changes_rx: Option<(String, Receiver<Vec<String>>)>,
}

impl UndoViewState {
    /// `changes` is the text of the selected entry, not the one of the
    /// entry before it while the new one is read.
    pub fn changes_shown(&self) -> bool {
        self.selected().map(|row| &row.entry.id) == self.changes_for.as_ref()
    }

    /// Scroll the Changes pane by `delta` lines, stopping at both ends.
    pub fn scroll_changes(&mut self, delta: isize) {
        let max = self.files.shown(&self.changes).len().saturating_sub(1);
        self.changes_scroll = self.changes_scroll.saturating_add_signed(delta).min(max);
    }

    /// Take the changes a background thread finished and start reading
    /// those of the selected entry when they are not the ones shown. One
    /// is read at a time, so holding `j` reads the row the cursor stops on.
    pub fn poll(&mut self, repo_path: &Path) {
        if let Some((id, rx)) = self.changes_rx.take() {
            match rx.try_recv() {
                Ok(lines) => {
                    self.files.set(&lines);
                    self.changes = lines;
                    self.changes_for = Some(id);
                    self.changes_scroll = 0;
                }
                Err(TryRecvError::Empty) => self.changes_rx = Some((id, rx)),
                Err(TryRecvError::Disconnected) => {}
            }
        }
        let wanted = self.selected().map(|row| row.entry.id.clone());
        if self.hide_changes || self.changes_rx.is_some() || wanted == self.changes_for {
            return;
        }
        let Some(row) = self.selected() else {
            self.changes.clear();
            self.files.clear();
            self.changes_for = None;
            return;
        };
        let (id, what) = (row.entry.id.clone(), row.entry.action.changes());
        let repo_path = repo_path.to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let lines = timed(UNDO_CHANGES.into(), || match what {
                None => vec!["No file changes: only the name or the upstream changed.".into()],
                Some(what) => match git::changes_text(&repo_path, &what) {
                    Ok(text) if text.trim().is_empty() => vec!["No file changes.".into()],
                    Ok(text) => text.lines().map(String::from).collect(),
                    Err(e) => vec![
                        "The changes cannot be shown: what they belong to is gone.".into(),
                        e.to_string(),
                    ],
                },
            });
            let _ = tx.send(lines);
        });
        self.changes_rx = Some((id, rx));
    }

    /// The row under the cursor; `None` when the journal is empty.
    pub fn selected(&self) -> Option<&UndoRow> {
        self.rows.get(self.list_state.selected()?)
    }

    /// Move the cursor by `delta` rows, stopping at the first and the last.
    pub fn select_by(&mut self, delta: isize) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let row = self.list_state.selected().unwrap_or(0);
        self.list_state
            .select(Some(row.saturating_add_signed(delta).min(last)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Every action: do it, undo it, the repository is as before.
    /// A rewrite of history (an edit of a commit, a squash) is taken back:
    /// the branch is at the commit it was at, log and files as before.
    /// With a commit made on top since, the undo is blocked.
    #[test]
    fn rewrites_are_undone_and_blocked_when_the_branch_moved_on() {
        use crate::git::refs::testing::commit;
        let dir = repo("undo-rewrite");
        commit(&dir, "one.txt", "work one");
        commit(&dir, "two.txt", "work two");
        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        let head = || git::head_commit_hash(&dir).unwrap();
        let log = || {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(["log", "--format=%H %s", "-5"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let (before, log_before) = (head(), log());

        // An edit of the commit under the tip.
        let target = git::ref_hash(&dir, "HEAD~1").unwrap();
        git::modify_commit(&dir, &target, Some("work one, reworded"), None, None, None).unwrap();
        app.record_rewrite(Some(before.clone()), "Edited commit abc1234".into());
        assert_ne!(head(), before);
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(entry.action.title(), "Edited commit abc1234 on main");
        assert_eq!(entry.action.blocked(&dir), None);
        entry.action.apply(&dir).unwrap();
        assert_eq!((head(), log()), (before.clone(), log_before.clone()));

        // A squash of the two commits.
        git::squash_commits(&dir, &target, std::slice::from_ref(&before), "both").unwrap();
        app.record_rewrite(Some(before.clone()), "Squashed 2 commits".into());
        let entry = app.undo.last().unwrap().clone();
        assert!(matches!(&entry.action, UndoAction::Rewrote { before: b, .. } if *b == before));
        assert!(dir.join("two.txt").exists());
        // Uncommitted work survives the undo (`reset --keep`).
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        entry.action.apply(&dir).unwrap();
        assert_eq!((head(), log()), (before.clone(), log_before));
        assert!(dir.join("notes.txt").exists());

        // The branch moved on after a rewrite: not undone over it.
        git::modify_commit(&dir, &before, Some("work two, reworded"), None, None, None).unwrap();
        app.record_rewrite(Some(before.clone()), "Edited commit def5678".into());
        let entry = app.undo.last().unwrap().clone();
        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        commit(&dir, "three.txt", "made on top");
        let blocked = entry.action.blocked(&dir).unwrap();
        assert!(blocked.contains("has moved since the rewrite"), "{blocked}");
        // Nothing moved, nothing recorded.
        let entries = app.undo.entries().len();
        app.record_rewrite(Some(head()), "Edited nothing".into());
        assert_eq!(app.undo.entries().len(), entries);
        cleanup(&dir);
    }

    /// A move of a commit, done with the keys, is recorded when the
    /// rebase has ended, and `U` puts the old order back.
    #[test]
    fn a_moved_commit_is_put_back() {
        use crate::git::refs::testing::commit;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = repo("undo-move");
        for n in 1..=3 {
            commit(&dir, &format!("file{n}.txt"), &format!("work {n}"));
        }
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        let subjects = || {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(["log", "--format=%s", "-3"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let before = git::head_commit_hash(&dir).unwrap();
        let press = |app: &mut App, code| app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
        // The newest commit one row down, confirmed.
        let top = app.commits.iter().position(|c| c.message == "work 3").unwrap();
        app.select_commit_idx(top);
        press(&mut app, KeyCode::Char('E'));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(subjects(), "work 2\nwork 3\nwork 1\n", "{:?}", app.status_message);
        assert!(app.status_message.as_deref().is_some_and(|said| said.ends_with("U: undo")));
        let entry = app.undo.last().unwrap().clone();
        assert!(entry.action.title().starts_with("Moved "), "{}", entry.action.title());
        assert!(entry.action.title().ends_with("1 position down on main"), "{}", entry.action.title());
        // U: asked, then the order as it was.
        app.request_undo();
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::head_commit_hash(&dir).unwrap(), before, "{:?}", app.status_message);
        assert_eq!(subjects(), "work 3\nwork 2\nwork 1\n");
        cleanup(&dir);
    }

    /// A move that stops on a conflict: nothing is recorded while the
    /// rebase is open; aborted, nothing is recorded at all; continued to
    /// its end, the move is recorded with the tip from before it started,
    /// and `U` puts that history back.
    #[test]
    fn a_move_through_a_conflict_is_recorded_when_it_ends() {
        use crate::git::refs::testing::commit;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = repo("undo-move-conflict");
        // Two commits that write the same file: swapping them conflicts.
        commit(&dir, "x.txt", "alpha");
        commit(&dir, "x.txt", "beta");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let press = |app: &mut App, code| app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
        let head = || git::head_commit_hash(&dir).unwrap();
        let in_conflict = |app: &App| app.ref_choice.as_ref().is_some_and(|choice| choice.title == "Rebase: conflict");
        let answer = |app: &mut App, label: &str| {
            let choice = app.ref_choice.as_mut().unwrap();
            choice.selected = choice.options.iter().position(|option| option.label.starts_with(label)).unwrap();
            press(app, KeyCode::Enter);
        };
        let start_move = |app: &mut App| {
            let commits = git::load_commits(&dir, app.commit_sort).unwrap();
            app.replace_commits(commits);
            let top = app.commits.iter().position(|c| c.message == "beta").unwrap();
            app.select_commit_idx(top);
            press(app, KeyCode::Char('E'));
            press(app, KeyCode::Down);
            press(app, KeyCode::Enter);
            press(app, KeyCode::Char('y'));
        };
        let before = head();
        let recorded = app.undo.entries().len();

        // Stopped: open, not recorded.
        start_move(&mut app);
        assert!(in_conflict(&app), "{:?} {:?}", app.mode(), app.status_message);
        assert!(git::operation_in_progress(&dir).is_some());
        assert_eq!(app.undo.entries().len(), recorded);
        assert!(app.move_before.is_some());
        // Aborted: the history as it was, and nothing to undo.
        answer(&mut app, "Abort");
        assert_eq!(head(), before);
        assert_eq!(app.undo.entries().len(), recorded);
        assert!(app.move_before.is_none());
        assert!(git::operation_in_progress(&dir).is_none());

        // Again, and this time resolved and continued, as often as it stops.
        start_move(&mut app);
        assert!(in_conflict(&app));
        for round in 0..4 {
            if !in_conflict(&app) {
                break;
            }
            std::fs::write(dir.join("x.txt"), format!("resolved {round}\n")).unwrap();
            run(&dir, &["add", "x.txt"]);
            // Resolved outside: the popup on screen does not know yet.
            press(&mut app, KeyCode::Esc);
            press(&mut app, KeyCode::Char('E'));
            answer(&mut app, "Continue");
        }
        assert!(!in_conflict(&app), "{:?}", app.status_message);
        assert!(git::operation_in_progress(&dir).is_none());
        assert_ne!(head(), before);
        assert_eq!(app.undo.entries().len(), recorded + 1, "recorded once, when it ended");
        let entry = app.undo.last().unwrap().clone();
        assert!(
            matches!(&entry.action, UndoAction::Rewrote { before: b, after, .. } if *b == before && *after == head()),
            "{:?}",
            entry.action
        );
        assert!(entry.action.title().starts_with("Moved "), "{}", entry.action.title());
        assert!(app.move_before.is_none());
        // U: the history from before the move.
        app.request_undo();
        press(&mut app, KeyCode::Enter);
        assert_eq!(head(), before, "{:?}", app.status_message);
        cleanup(&dir);
    }

    /// The app's own squash and edit of a commit each leave an entry, and
    /// `U` takes each back: the places that rewrite are the places that record.
    #[test]
    fn squash_and_edit_from_the_app_are_recorded_and_undone() {
        use crate::git::refs::testing::commit;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = repo("undo-app-rewrites");
        commit(&dir, "one.txt", "work one");
        commit(&dir, "two.txt", "work two");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let head = || git::head_commit_hash(&dir).unwrap();
        let reload = |app: &mut App| {
            let commits = git::load_commits(&dir, app.commit_sort).unwrap();
            app.replace_commits(commits);
        };
        let undo_newest = |app: &mut App| {
            app.request_undo();
            app.process_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        };
        let before = head();

        // Edit of the commit under the tip.
        reload(&mut app);
        let at = app.commits.iter().position(|c| c.message == "work one").unwrap();
        let edited = app.commits[at].hash.clone();
        app.select_commit_idx(at);
        app.enter_edit();
        app.edit.as_mut().unwrap().message = "work one, reworded".into();
        app.execute_save_edit();
        assert_ne!(head(), before, "{:?}", app.status_message);
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(entry.action.title(), format!("Edited commit {} on main", &edited[..7]));
        undo_newest(&mut app);
        assert_eq!(head(), before, "{:?}", app.status_message);

        // Squash of the two commits.
        app.execute_squash_with_message(edited.clone(), vec![before.clone()], "both".into());
        assert_ne!(head(), before, "{:?}", app.status_message);
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(entry.action.title(), "Squashed 2 commits on main");
        assert!(matches!(&entry.action, UndoAction::Rewrote { before: b, .. } if *b == before));
        undo_newest(&mut app);
        assert_eq!(head(), before, "{:?}", app.status_message);
        assert!(dir.join("one.txt").exists() && dir.join("two.txt").exists());
        cleanup(&dir);
    }

    /// The edges of a rewrite's undo: a pushed rewrite says in its
    /// question that the remote keeps it; on another branch, during an
    /// operation, or with the old commit gone, it is blocked; a rewrite
    /// on a detached HEAD is not recorded.
    #[test]
    fn a_rewrites_undo_says_what_it_cannot_do() {
        use crate::app::models::{ConfirmAction, Mode};
        let dir = repo("undo-rewrite-edges");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        let head = || git::head_commit_hash(&dir).unwrap();
        // main is pushed: reword its tip and push the rewritten history.
        let before = head();
        git::modify_commit(&dir, &before, Some("main, reworded"), None, None, None).unwrap();
        app.record_rewrite(Some(before.clone()), "Edited commit abc1234".into());
        run(&dir, &["push", "-q", "--force", "origin", "main"]);
        run(&dir, &["fetch", "-q", "origin"]);
        app.request_undo();
        let Mode::Confirm(action @ ConfirmAction::RefOp { .. }, _) = app.mode().clone() else {
            panic!("no question: {:?}", app.status_message);
        };
        let text = action.prompt_lines().join("\n");
        assert!(text.contains("origin/main has the rewritten history and keeps it"), "{text}");
        app.nav.pop();

        let entry = app.undo.last().unwrap().clone();
        // Another branch checked out.
        run(&dir, &["checkout", "-q", "topic"]);
        assert!(entry.action.blocked(&dir).unwrap().contains("no longer on main"));
        run(&dir, &["checkout", "-q", "main"]);
        assert_eq!(entry.action.blocked(&dir), None);
        // The old commit is not in the repository.
        let gone = UndoAction::Rewrote {
            branch: "main".into(),
            before: "0123456789abcdef0123456789abcdef01234567".into(),
            after: head(),
            what: "Edited commit abc1234".into(),
        };
        assert!(gone.blocked(&dir).unwrap().contains("no longer in the repository"));

        // Detached HEAD: there is no branch to put back, HEAD itself is.
        run(&dir, &["checkout", "-q", "--detach"]);
        let detached = head();
        git::modify_commit(&dir, &detached, Some("on no branch"), None, None, None).unwrap();
        let rewritten = head();
        app.record_rewrite(Some(detached.clone()), "Edited commit abc1234".into());
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(
            entry.action,
            UndoAction::DetachedMoved {
                before: detached.clone(),
                after: rewritten.clone(),
                what: "Edited commit abc1234".into(),
                staged: false,
            }
        );
        assert_eq!(entry.action.title(), "Edited commit abc1234 on a detached HEAD");
        assert_eq!(entry.action.blocked(&dir), None);
        // Not from a branch, and not once HEAD went elsewhere.
        run(&dir, &["checkout", "-q", "main"]);
        assert!(entry.action.blocked(&dir).unwrap().contains("HEAD is on main now"));
        run(&dir, &["checkout", "-q", "--detach", &detached]);
        assert!(entry.action.blocked(&dir).unwrap().contains("HEAD has moved since"));
        run(&dir, &["checkout", "-q", "--detach", &rewritten]);
        app.request_undo();
        app.process_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert_eq!(head(), detached, "{:?}", app.status_message);
        assert_eq!(git::current_branch(&dir), None, "still detached");
        cleanup(&dir);
    }

    /// A dropped stash comes back with its changes; once it is in the
    /// list again the entry says so.
    #[test]
    fn a_dropped_stash_is_put_back() {
        let dir = repo("undo-stash");
        std::fs::write(dir.join("a.txt"), "stashed work\n").unwrap();
        run(&dir, &["stash", "push", "-q", "-m", "half an idea"]);
        let stashes = git::list_stashes(&dir).unwrap();
        let entry = stashes[0].clone();
        let mut app = App::new(dir.clone(), true);
        app.initial_history_loader_rx = None;
        app.execute_stash_drop(entry.clone());
        assert!(git::list_stashes(&dir).unwrap().is_empty());
        let undo = app.undo.last().unwrap().clone();
        assert!(matches!(&undo.action, UndoAction::StashDropped { hash, .. } if *hash == entry.hash));
        assert!(undo.action.title().starts_with("Dropped stash"), "{}", undo.action.title());
        assert_eq!(undo.action.blocked(&dir), None);
        undo.action.apply(&dir).unwrap();
        let back = git::list_stashes(&dir).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].hash, entry.hash, "the same stash, changes and all");
        assert!(back[0].message.contains("half an idea"), "{}", back[0].message);
        let blocked = undo.action.blocked(&dir).unwrap();
        assert!(blocked.contains("in the stash list again"), "{blocked}");
        cleanup(&dir);
    }

    #[test]
    fn each_action_is_reversed() {
        let dir = repo("undo-each");
        let branch = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}"));

        // Delete: back at the same commit, tracking the same branch.
        let tip = branch("topic").unwrap();
        let deleted = UndoAction::BranchDeleted {
            name: "topic".into(),
            hash: tip.clone(),
            upstream: git::upstream_of(&dir, "topic"),
        };
        git::delete_branch(&dir, "topic").unwrap();
        assert_eq!(deleted.blocked(&dir), None);
        deleted.apply(&dir).unwrap();
        assert_eq!(branch("topic"), Some(tip.clone()));
        assert_eq!(
            git::upstream_of(&dir, "topic").as_deref(),
            Some("origin/topic")
        );

        // Create.
        git::create_branch(&dir, "fresh", "main").unwrap();
        let created = UndoAction::BranchCreated {
            name: "fresh".into(),
            hash: branch("fresh").unwrap(),
        };
        assert_eq!(created.blocked(&dir), None);
        created.apply(&dir).unwrap();
        assert_eq!(branch("fresh"), None);

        // Rename.
        git::rename_branch(&dir, "done", "finished").unwrap();
        let renamed = UndoAction::BranchRenamed {
            old: "done".into(),
            new: "finished".into(),
        };
        assert_eq!(renamed.blocked(&dir), None);
        renamed.apply(&dir).unwrap();
        assert!(branch("done").is_some() && branch("finished").is_none());

        // Upstream.
        git::set_upstream(&dir, "done", Some("origin/main")).unwrap();
        let upstream = UndoAction::UpstreamSet {
            branch: "done".into(),
            before: None,
            after: Some("origin/main".into()),
        };
        assert_eq!(upstream.blocked(&dir), None);
        upstream.apply(&dir).unwrap();
        assert_eq!(git::upstream_of(&dir, "done"), None);

        // Switch with a stash: back on main with the change in place.
        std::fs::write(dir.join("b.txt"), "edited\n").unwrap();
        let stash = git::stash_all(&dir, "ghh: before switch").unwrap();
        git::switch_branch(&dir, "topic", false).unwrap();
        let switched = UndoAction::Switched {
            from: "main".into(),
            from_detached: false,
            to: "topic".into(),
            stash,
            snapshot: None,
        };
        assert_eq!(switched.blocked(&dir), None);
        assert!(switched.apply(&dir).unwrap().contains("stash applied"));
        assert_eq!(git::current_branch(&dir).as_deref(), Some("main"));
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "edited\n"
        );

        // Switch that discarded: the snapshot brings the change back.
        let snapshot = git::snapshot_changes(&dir).unwrap();
        git::switch_branch(&dir, "topic", true).unwrap();
        let discarded = UndoAction::Switched {
            from: "main".into(),
            from_detached: false,
            to: "topic".into(),
            stash: None,
            snapshot,
        };
        assert_eq!(discarded.blocked(&dir), None);
        assert!(discarded.apply(&dir).unwrap().contains("changes restored"));
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "edited\n"
        );
        cleanup(&dir);
    }

    #[test]
    fn tag_actions_are_reversed() {
        let dir = repo("undo-tags");
        // v2 is annotated ("release two").
        let object = git::tag_object(&dir, "v2").unwrap();
        let deleted = UndoAction::TagDeleted {
            name: "v2".into(),
            object: object.clone(),
        };
        git::delete_tag(&dir, "v2").unwrap();
        assert_eq!(deleted.blocked(&dir), None);
        deleted.apply(&dir).unwrap();
        assert_eq!(
            git::tag_object(&dir, "v2"),
            Some(object.clone()),
            "same tag object"
        );
        assert!(deleted.blocked(&dir).unwrap().contains("exists again"));

        rename_tag(&dir, "v2", "v2.0").unwrap();
        let renamed = UndoAction::TagRenamed {
            old: "v2".into(),
            new: "v2.0".into(),
        };
        assert_eq!(renamed.blocked(&dir), None);
        renamed.apply(&dir).unwrap();
        assert_eq!(git::tag_object(&dir, "v2"), Some(object));
        assert_eq!(git::tag_object(&dir, "v2.0"), None);

        git::create_tag(&dir, "v3", "refs/heads/main", None).unwrap();
        let created = UndoAction::TagCreated {
            name: "v3".into(),
            object: git::tag_object(&dir, "v3").unwrap(),
        };
        assert_eq!(created.blocked(&dir), None);
        created.apply(&dir).unwrap();
        assert_eq!(git::tag_object(&dir, "v3"), None);
        assert!(created.blocked(&dir).unwrap().contains("does not exist"));
        cleanup(&dir);
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// The Changes pane: what each kind of entry shows, and its keys.
    #[test]
    fn changes_pane_shows_what_the_entry_is_about() {
        let dir = repo("undo-changes");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let tip = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}")).unwrap();

        // Oldest first: a switch that stashed, a clean switch, a rename, a
        // deleted branch (shown on top).
        std::fs::write(dir.join("a.txt"), "edited by hand\n").unwrap();
        let stash = git::stash_all(&dir, "ghh: test").unwrap();
        assert!(stash.is_some());
        let switched = |stash| UndoAction::Switched {
            from: "main".into(),
            from_detached: false,
            to: "topic".into(),
            stash,
            snapshot: None,
        };
        app.undo.record(&dir, switched(stash));
        app.undo.record(&dir, switched(None));
        app.undo.record(
            &dir,
            UndoAction::BranchRenamed {
                old: "x".into(),
                new: "y".into(),
            },
        );
        app.undo.record(
            &dir,
            UndoAction::BranchDeleted {
                name: "topic".into(),
                hash: tip("topic"),
                upstream: None,
            },
        );
        // Each kind names what it reads.
        assert_eq!(
            switched(None).changes(),
            Some(git::ChangesOf::Between("main".into(), "topic".into()))
        );
        assert!(matches!(
            app.undo.entries()[0].action.changes(),
            Some(git::ChangesOf::Stash(_))
        ));

        press(&mut app, KeyCode::Char('u'));
        // The pane is read in the background: wait for the selected row.
        let read = |app: &mut App| -> String {
            for _ in 0..500 {
                app.maybe_poll_undo_changes();
                let view = app.undo_view.as_ref().unwrap();
                if view.selected().map(|row| &row.entry.id) == view.changes_for.as_ref() {
                    return view.changes.join("\n");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("changes never read");
        };
        let deleted = read(&mut app);
        assert!(deleted.contains("topic two"), "{deleted}");
        assert!(deleted.contains("+topic two"), "{deleted}");
        // The Files column has the files of that text.
        let paths = |app: &App| -> Vec<String> {
            let view = app.undo_view.as_ref().unwrap();
            view.files.files.iter().map(|file| file.path.clone()).collect()
        };
        assert_eq!(paths(&app), ["t.txt"]);
        press(&mut app, KeyCode::Char('j'));
        assert!(read(&mut app).starts_with("No file changes: only the name"));
        assert!(paths(&app).is_empty(), "a rename changes no file");
        press(&mut app, KeyCode::Char('j'));
        let between = read(&mut app);
        assert!(between.contains("t.txt") && between.contains("+topic two"), "{between}");
        press(&mut app, KeyCode::Char('j'));
        let stashed = read(&mut app);
        assert!(stashed.contains("+edited by hand"), "{stashed}");

        // An object that is gone is said so, not an error popup.
        let view = app.undo_view.as_mut().unwrap();
        view.rows[0].entry.action = UndoAction::BranchDeleted {
            name: "gone".into(),
            hash: "1".repeat(40),
            upstream: None,
        };
        view.changes_for = None;
        press(&mut app, KeyCode::Char('g'));
        assert!(read(&mut app).starts_with("The changes cannot be shown"));

        // v hides the pane and nothing is read; v again shows it.
        press(&mut app, KeyCode::Char('v'));
        let view = app.undo_view.as_mut().unwrap();
        assert!(view.hide_changes);
        view.changes_for = None;
        app.maybe_poll_undo_changes();
        assert!(app.undo_view.as_ref().unwrap().changes_rx.is_none());
        press(&mut app, KeyCode::Char('v'));
        assert!(!app.undo_view.as_ref().unwrap().hide_changes);
        // Scrolling stops at the last line.
        let view = app.undo_view.as_mut().unwrap();
        view.changes = vec!["a".into(), "b".into(), "c".into()];
        view.scroll_changes(isize::MAX);
        assert_eq!(view.changes_scroll, 2);
        view.scroll_changes(-1);
        assert_eq!(view.changes_scroll, 1);
        cleanup(&dir);
    }

    /// Two ghh on one repository share the journal on disk: neither loses
    /// what the other recorded, and what one undid is not brought back by
    /// the other's next save.
    #[test]
    fn two_instances_share_the_journal() {
        let dir = repo("undo-shared");
        let renamed = |n: u32| UndoAction::BranchRenamed {
            old: format!("old-{n}"),
            new: format!("new-{n}"),
        };
        let titles = |journal: &UndoJournal| -> Vec<String> {
            journal.entries().iter().map(|e| e.action.title()).collect()
        };
        let mut one = UndoJournal::load(&dir, true, None);
        let mut two = UndoJournal::load(&dir, true, None);
        one.record(&dir, renamed(1));
        // The other one records on top of it, not over it.
        two.record(&dir, renamed(2));
        assert_eq!(titles(&two), ["Renamed old-1 to new-1", "Renamed old-2 to new-2"]);
        assert_eq!(titles(&one).len(), 1, "until it looks again");
        one.reload();
        assert_eq!(titles(&one), titles(&two));
        // One undoes the first entry; the other records: it stays gone.
        let first = one.entries()[0].id.clone();
        assert!(one.remove(&dir, &first).is_some());
        two.record(&dir, renamed(3));
        assert_eq!(titles(&two), ["Renamed old-2 to new-2", "Renamed old-3 to new-3"]);
        // And it cannot be undone a second time from the other.
        assert!(two.remove(&dir, &first).is_none());
        // A third start reads the same.
        assert_eq!(titles(&UndoJournal::load(&dir, true, None)), titles(&two));
        // A file that does not read leaves what is in memory, and the next
        // change writes a good one again.
        let file = dir.join(".git/ghh/undo.json");
        std::fs::write(&file, "{ half").unwrap();
        two.reload();
        assert_eq!(titles(&two).len(), 2);
        two.record(&dir, renamed(4));
        assert_eq!(titles(&UndoJournal::load(&dir, true, None)).len(), 3);
        // No part files are left behind.
        let left: Vec<_> = std::fs::read_dir(file.parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".part"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        // A session-only journal has no file to share and is not touched.
        let mut session = UndoJournal::load(&dir, false, None);
        session.record(&dir, renamed(9));
        session.reload();
        assert_eq!(titles(&session), ["Renamed old-9 to new-9"]);
        cleanup(&dir);
    }

    /// View `u`: an older entry is undone while newer ones stay; a line that
    /// cannot be undone says why; x forgets without changing anything.
    #[test]
    fn undo_view_takes_back_any_entry_in_any_order() {
        let dir = repo("undo-view");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let branch = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}"));

        // Three changes, oldest first: delete done, rename topic, tag v9.
        let done_tip = branch("done").unwrap();
        git::delete_branch(&dir, "done").unwrap();
        app.undo.record(
            &dir,
            UndoAction::BranchDeleted {
                name: "done".into(),
                hash: done_tip.clone(),
                upstream: None,
            },
        );
        git::rename_branch(&dir, "topic", "subject").unwrap();
        app.undo.record(
            &dir,
            UndoAction::BranchRenamed {
                old: "topic".into(),
                new: "subject".into(),
            },
        );
        git::create_tag(&dir, "v9", "refs/heads/main", None).unwrap();
        app.undo.record(
            &dir,
            UndoAction::TagCreated {
                name: "v9".into(),
                object: git::tag_object(&dir, "v9").unwrap(),
            },
        );

        press(&mut app, KeyCode::Char('u'));
        assert!(matches!(app.mode(), Mode::UndoList));
        let titles = |app: &App| -> Vec<String> {
            let view = app.undo_view.as_ref().unwrap();
            view.rows
                .iter()
                .map(|row| row.entry.action.title())
                .collect()
        };
        assert_eq!(
            titles(&app),
            [
                "Created tag v9",
                "Renamed topic to subject",
                "Deleted branch done"
            ],
            "newest first"
        );
        assert!(
            app.undo_view
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .all(|row| row.blocked.is_none())
        );

        // The oldest one, out of order: the two newer lines stay.
        press(&mut app, KeyCode::Char('G'));
        press(&mut app, KeyCode::Enter);
        assert!(matches!(
            app.mode(),
            Mode::Confirm(ConfirmAction::RefOp { danger: false, .. }, true)
        ));
        press(&mut app, KeyCode::Enter);
        assert_eq!(branch("done"), Some(done_tip));
        assert_eq!(titles(&app), ["Created tag v9", "Renamed topic to subject"]);
        assert!(branch("subject").is_some() && git::tag_object(&dir, "v9").is_some());

        // Blocked: someone takes the old name; the line says so, Enter
        // explains instead of asking.
        git::create_branch(&dir, "topic", "main").unwrap();
        press(&mut app, KeyCode::Char('r'));
        let view = app.undo_view.as_ref().unwrap();
        assert!(
            view.rows[1]
                .blocked
                .as_deref()
                .unwrap()
                .contains("exists again")
        );
        assert!(view.rows[0].blocked.is_none());
        press(&mut app, KeyCode::Char('G'));
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.mode(), Mode::UndoList),
            "no confirm for a blocked line"
        );
        assert!(
            app.status_message
                .as_deref()
                .unwrap()
                .contains("Cannot undo")
        );

        // d is no longer a key here.
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.mode(), Mode::UndoList), "d asks nothing");
        // x forgets it: default No, then yes; nothing in the repository moves.
        press(&mut app, KeyCode::Char('x'));
        assert!(matches!(
            app.mode(),
            Mode::Confirm(ConfirmAction::RefOp { danger: false, .. }, false)
        ));
        press(&mut app, KeyCode::Enter);
        assert_eq!(titles(&app).len(), 2, "Enter on No keeps it");
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(titles(&app), ["Created tag v9"]);
        assert!(branch("subject").is_some(), "the rename itself stays");

        // u in the view takes the newest; then the list is empty.
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::tag_object(&dir, "v9"), None);
        assert!(titles(&app).is_empty());

        // X forgets every line: DANGER, default No, then yes; the
        // repository stays as it is. Nothing recorded: no question.
        press(&mut app, KeyCode::Char('X'));
        assert!(matches!(app.mode(), Mode::UndoList), "empty: asks nothing");
        assert_eq!(app.status_message.as_deref(), Some("Nothing to forget."));
        for n in 1..=2 {
            git::create_branch(&dir, &format!("gone-{n}"), "main").unwrap();
            let hash = branch(&format!("gone-{n}")).unwrap();
            git::delete_branch(&dir, &format!("gone-{n}")).unwrap();
            app.undo.record(
                &dir,
                UndoAction::BranchDeleted {
                    name: format!("gone-{n}"),
                    hash,
                    upstream: None,
                },
            );
        }
        // The hidden refs that keep the deleted commits alive.
        let hidden: Vec<String> = (app.undo.entries().iter())
            .map(|entry| format!("refs/ghh/undo/{}", entry.id))
            .collect();
        assert!(hidden.iter().all(|name| git::ref_hash(&dir, name).is_some()));
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(titles(&app).len(), 2);
        press(&mut app, KeyCode::Char('X'));
        assert!(matches!(
            app.mode(),
            Mode::Confirm(ConfirmAction::RefOp { danger: true, .. }, false)
        ));
        press(&mut app, KeyCode::Enter);
        assert_eq!(titles(&app).len(), 2, "Enter on No keeps them");
        press(&mut app, KeyCode::Char('X'));
        press(&mut app, KeyCode::Char('y'));
        assert!(titles(&app).is_empty() && app.undo.entries().is_empty());
        assert_eq!(app.status_message.as_deref(), Some("Forgot 2 recorded changes."));
        assert!(branch("gone-1").is_none() && branch("subject").is_some());
        assert!(hidden.iter().all(|name| git::ref_hash(&dir, name).is_none()), "hidden refs go too");
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal) && app.undo_view.is_none());
        cleanup(&dir);
    }

    /// Every kind of entry says what its undo runs, step by step.
    #[test]
    fn steps_name_what_undo_does_and_the_command() {
        let hash = "7c1d2aa0".repeat(5);
        let steps = |action: UndoAction| -> Vec<String> {
            action
                .steps()
                .into_iter()
                .map(|(does, command)| format!("{does} | {command}"))
                .collect()
        };
        assert_eq!(
            steps(UndoAction::BranchDeleted {
                name: "topic".into(),
                hash: hash.clone(),
                upstream: Some("origin/topic".into()),
            }),
            [
                "create branch topic at 7c1d2aa | git branch topic 7c1d2aa",
                "make it track origin/topic | git branch --set-upstream-to=origin/topic topic",
            ]
        );
        assert_eq!(
            steps(UndoAction::BranchCreated {
                name: "x".into(),
                hash: hash.clone(),
            }),
            ["delete branch x | git branch -D x"]
        );
        assert_eq!(
            steps(UndoAction::BranchRenamed {
                old: "a".into(),
                new: "b".into(),
            }),
            ["rename b back to a | git branch -m b a"]
        );
        let switched = UndoAction::Switched {
            from: "main".into(),
            from_detached: false,
            to: "topic".into(),
            stash: Some(hash.clone()),
            snapshot: None,
        };
        assert_eq!(
            steps(switched.clone()),
            [
                "switch back to main | git switch main",
                "apply the stash made for the switch, and drop it | git stash pop  (stash 7c1d2aa)",
            ]
        );
        assert!(switched.not_restored().unwrap().contains("stash is kept"));
        assert_eq!(
            steps(UndoAction::Switched {
                from: hash.clone(),
                from_detached: true,
                to: "topic".into(),
                stash: None,
                snapshot: Some(hash.clone()),
            }),
            [
                "switch back to 7c1d2aa | git switch --detach 7c1d2aa",
                "restore the changes that were discarded | git stash apply --index 7c1d2aa",
            ]
        );
        assert_eq!(
            steps(UndoAction::UpstreamSet {
                branch: "x".into(),
                before: None,
                after: Some("origin/x".into()),
            }),
            ["remove the upstream of x | git branch --unset-upstream x"]
        );
        assert_eq!(
            steps(UndoAction::TagDeleted {
                name: "v1".into(),
                object: hash.clone(),
            }),
            ["recreate tag v1 as it was | git update-ref refs/tags/v1 7c1d2aa"]
        );
        assert_eq!(
            steps(UndoAction::TagCreated {
                name: "v1".into(),
                object: hash,
            }),
            ["delete tag v1 | git tag -d v1"]
        );
        let renamed = UndoAction::TagRenamed {
            old: "a".into(),
            new: "b".into(),
        };
        assert_eq!(renamed.steps().len(), 2);
        assert_eq!(renamed.not_restored(), None);
    }

    /// The Details text names the commit a deleted branch was at; a click
    /// selects the line under it and a double click asks to undo it.
    #[test]
    fn undo_view_describes_the_commit_and_follows_the_mouse() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let dir = repo("undo-mouse");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let tip = git::ref_hash(&dir, "refs/heads/topic").unwrap();
        git::delete_branch(&dir, "topic").unwrap();
        app.undo.record(
            &dir,
            UndoAction::BranchDeleted {
                name: "topic".into(),
                hash: tip.clone(),
                upstream: Some("origin/topic".into()),
            },
        );
        git::rename_branch(&dir, "done", "finished").unwrap();
        app.undo.record(
            &dir,
            UndoAction::BranchRenamed {
                old: "done".into(),
                new: "finished".into(),
            },
        );
        press(&mut app, KeyCode::Char('u'));
        let view = app.undo_view.as_ref().unwrap();
        assert_eq!(view.list_state.selected(), Some(0));
        assert_eq!(view.rows[0].was, "done is called finished now");
        let expected = format!(
            "Was at {} \"topic two\" (Tester), tracking origin/topic",
            &tip[..7]
        );
        assert_eq!(view.rows[1].was, expected);
        assert_eq!(view.rows[1].entry.when().len(), 16);

        // The mouse router lays the view out for the terminal it finds;
        // without one there is nothing to click on.
        let Some((list, _, _)) = app.undo_regions() else {
            cleanup(&dir);
            return;
        };
        let click = |app: &mut App, row: u16| {
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: list.x + 5,
                row,
                modifiers: KeyModifiers::NONE,
            });
        };
        let selected = |app: &App| app.undo_view.as_ref().unwrap().list_state.selected();
        click(&mut app, list.y); // border
        assert_eq!(selected(&app), Some(0));
        click(&mut app, list.y + 2); // second line
        assert_eq!(selected(&app), Some(1));
        assert!(
            matches!(app.mode(), Mode::UndoList),
            "one click only selects"
        );
        click(&mut app, list.y + 3); // below the last line
        assert_eq!(selected(&app), Some(1));
        // Two clicks on the same line right away = Enter.
        click(&mut app, list.y + 2);
        assert!(matches!(app.mode(), Mode::UndoList));
        click(&mut app, list.y + 2);
        assert!(matches!(
            app.mode(),
            Mode::Confirm(ConfirmAction::RefOp { .. }, true)
        ));
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::ref_hash(&dir, "refs/heads/topic"), Some(tip));
        cleanup(&dir);
    }

    #[test]
    fn journal_size_follows_the_setting() {
        let dir = repo("undo-keep");
        let renamed = |n: usize| UndoAction::BranchRenamed {
            old: format!("a{n}"),
            new: format!("b{n}"),
        };
        let mut small = UndoJournal::load(&dir, false, Some(3));
        for n in 0..5 {
            small.record(&dir, renamed(n));
        }
        assert_eq!((small.len(), small.keep()), (3, 3));
        assert_eq!(small.entries()[0].action, renamed(2), "the oldest went");
        assert_eq!(UndoJournal::load(&dir, false, None).keep(), DEFAULT_KEEP);
        assert_eq!(UndoJournal::load(&dir, false, Some(0)).keep(), 1);
        assert_eq!(UndoJournal::load(&dir, false, Some(100_000)).keep(), 200);
        cleanup(&dir);
    }

    #[test]
    fn an_undo_that_is_no_longer_safe_is_refused() {
        let dir = repo("undo-blocked");
        let tip = git::ref_hash(&dir, "refs/heads/topic").unwrap();
        let deleted = UndoAction::BranchDeleted {
            name: "topic".into(),
            hash: tip.clone(),
            upstream: None,
        };
        assert!(
            deleted.blocked(&dir).unwrap().contains("exists again"),
            "the name is taken"
        );

        let created = UndoAction::BranchCreated {
            name: "done".into(),
            hash: tip,
        };
        assert!(created.blocked(&dir).unwrap().contains("moved since"));
        let checked_out = UndoAction::BranchCreated {
            name: "main".into(),
            hash: git::ref_hash(&dir, "refs/heads/main").unwrap(),
        };
        assert!(checked_out.blocked(&dir).unwrap().contains("checked out"));

        let renamed = UndoAction::BranchRenamed {
            old: "done".into(),
            new: "topic".into(),
        };
        assert!(renamed.blocked(&dir).unwrap().contains("exists again"));

        let switched = UndoAction::Switched {
            from: "main".into(),
            from_detached: false,
            to: "topic".into(),
            stash: None,
            snapshot: None,
        };
        assert!(
            switched
                .blocked(&dir)
                .unwrap()
                .contains("no longer on topic"),
            "HEAD is on main"
        );
        git::switch_branch(&dir, "topic", false).unwrap();
        // Uncommitted changes are not in the way: the undo carries them.
        std::fs::write(dir.join("t.txt"), "dirty\n").unwrap();
        assert_eq!(switched.blocked(&dir), None);
        cleanup(&dir);
    }

    #[test]
    fn journal_is_saved_capped_and_keeps_commits_alive() {
        let dir = repo("undo-journal");
        let tip = git::ref_hash(&dir, "refs/heads/topic").unwrap();
        let hidden = |dir: &Path| -> usize {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["for-each-ref", "refs/ghh/undo"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).lines().count()
        };

        let mut journal = UndoJournal::load(&dir, true, None);
        assert_eq!(journal.len(), 0);
        journal.record(
            &dir,
            UndoAction::BranchDeleted {
                name: "topic".into(),
                hash: tip.clone(),
                upstream: None,
            },
        );
        assert_eq!(hidden(&dir), 1, "the tip is protected");

        // A new run reads it back.
        let mut reloaded = UndoJournal::load(&dir, true, None);
        assert_eq!(reloaded.len(), 1);
        assert_eq!(
            reloaded.last().unwrap().action.title(),
            "Deleted branch topic"
        );
        assert_eq!(reloaded.last().unwrap().age(), "just now");

        for n in 0..DEFAULT_KEEP + 3 {
            reloaded.record(
                &dir,
                UndoAction::BranchRenamed {
                    old: format!("a{n}"),
                    new: format!("b{n}"),
                },
            );
        }
        assert_eq!(reloaded.len(), DEFAULT_KEEP);
        assert_eq!(hidden(&dir), 0, "the oldest entry went, with its ref");
        let newest = reloaded.last().unwrap().id.clone();
        reloaded.remove(&dir, &newest);
        assert_eq!(UndoJournal::load(&dir, true, None).len(), DEFAULT_KEEP - 1);

        // Session only: nothing on disk, hidden refs removed at the end.
        let mut session = UndoJournal::load(&dir, false, None);
        assert_eq!(session.len(), 0, "does not read the file");
        session.record(
            &dir,
            UndoAction::BranchDeleted {
                name: "x".into(),
                hash: tip,
                upstream: None,
            },
        );
        assert_eq!(hidden(&dir), 1);
        session.end_session(&dir);
        assert_eq!((session.len(), hidden(&dir)), (0, 0));
        run(&dir, &["status"]);
        cleanup(&dir);
    }

    /// The app on a repository the test prepared, the commit list on screen.
    fn open(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    /// The open question: its text, whether it is DANGER, whether Yes is
    /// selected.
    fn question(app: &App) -> (String, bool, bool) {
        match app.mode() {
            Mode::Confirm(action @ ConfirmAction::RefOp { danger, .. }, yes) => {
                (action.prompt_lines().join("\n"), *danger, *yes)
            }
            other => panic!("no question: {other:?} {:?}", app.status_message),
        }
    }

    /// A hash of a commit that is in no repository.
    fn gone() -> String {
        "deadbeef".repeat(5)
    }

    /// An entry that needs no commit: a branch rename.
    fn renamed(old: &str, new: &str) -> UndoAction {
        UndoAction::BranchRenamed {
            old: old.into(),
            new: new.into(),
        }
    }

    /// Every kind of entry: the line of the list, what the question says
    /// the undo does, whether it reaches the remote, and what the Changes
    /// pane reads for it.
    #[test]
    fn every_kind_of_entry_names_what_was_done_and_what_undo_does() {
        use git::ChangesOf::{Between, Commit, Stash};
        let (h, g) = ("7c1d2aa0".repeat(5), "9f8e7d6c".repeat(5));
        let switched = |from: &str, stash: Option<&str>, snapshot: Option<&str>| UndoAction::Switched {
            from: from.into(),
            from_detached: from.len() == 40,
            to: "topic".into(),
            stash: stash.map(String::from),
            snapshot: snapshot.map(String::from),
        };
        let on_remote = |full_ref: &str| UndoAction::RemoteDeleted {
            remote: "origin".into(),
            full_ref: full_ref.into(),
            object: h.clone(),
        };
        let pulled = |commits| UndoAction::Pulled {
            branch: "main".into(),
            before: h.clone(),
            after: g.clone(),
            commits,
            work: None,
        };
        let reset = |commits| UndoAction::ResetSoft {
            branch: "main".into(),
            before: h.clone(),
            after: g.clone(),
            commits,
        };
        let between = || Some(Between(h.clone(), g.clone()));
        let commit = || Some(Commit(h.clone()));
        // (entry, title, effect, reaches the remote, changes)
        let table: Vec<(UndoAction, &str, &str, bool, Option<git::ChangesOf>)> = vec![
            (
                UndoAction::BranchDeleted { name: "topic".into(), hash: h.clone(), upstream: None },
                "Deleted branch topic",
                "Recreates topic at 7c1d2aa.",
                false,
                commit(),
            ),
            (
                UndoAction::BranchCreated { name: "x".into(), hash: h.clone() },
                "Created branch x",
                "Deletes x again.",
                false,
                commit(),
            ),
            (renamed("a", "b"), "Renamed a to b", "Renames it back to a.", false, None),
            (
                switched("main", None, None),
                "Switched to topic",
                "Switches back to main.",
                false,
                Some(Between("main".into(), "topic".into())),
            ),
            (
                switched("main", Some(&g), None),
                "Switched to topic",
                "Switches back to main, applies the stash.",
                false,
                Some(Stash(g.clone())),
            ),
            (
                switched(&h, None, Some(&g)),
                "Switched to topic",
                "Switches back to 7c1d2aa, restores the changes.",
                false,
                Some(Stash(g.clone())),
            ),
            (
                UndoAction::UpstreamSet { branch: "x".into(), before: Some("origin/x".into()), after: None },
                "Changed upstream of x",
                "Tracks origin/x again.",
                false,
                None,
            ),
            (
                UndoAction::UpstreamSet { branch: "x".into(), before: None, after: Some("origin/x".into()) },
                "Changed upstream of x",
                "Removes the upstream again.",
                false,
                None,
            ),
            (
                UndoAction::TagDeleted { name: "v1".into(), object: h.clone() },
                "Deleted tag v1",
                "Recreates tag v1 as it was.",
                false,
                commit(),
            ),
            (
                UndoAction::TagCreated { name: "v1".into(), object: h.clone() },
                "Created tag v1",
                "Deletes tag v1 again.",
                false,
                commit(),
            ),
            (
                UndoAction::TagRenamed { old: "a".into(), new: "b".into() },
                "Renamed tag a to b",
                "Renames the tag back to a.",
                false,
                None,
            ),
            (pulled(1), "Pulled 1 commit into main", "Moves main back to 7c1d2aa.", false, between()),
            (pulled(3), "Pulled 3 commits into main", "Moves main back to 7c1d2aa.", false, between()),
            (
                reset(1),
                "Reset main to 9f8e7d6 (1 commit)",
                "Moves main back to 7c1d2aa.",
                false,
                // What the commits that left the branch had changed.
                Some(Between(g.clone(), h.clone())),
            ),
            (
                reset(2),
                "Reset main to 9f8e7d6 (2 commits)",
                "Moves main back to 7c1d2aa.",
                false,
                Some(Between(g.clone(), h.clone())),
            ),
            (
                UndoAction::Amended { branch: "main".into(), before: h.clone(), after: g.clone(), into: None },
                "Put staged changes into 9f8e7d6 on main",
                "The commit is 7c1d2aa again; the changes are staged.",
                false,
                between(),
            ),
            (
                UndoAction::Rewrote {
                    branch: "main".into(),
                    before: h.clone(),
                    after: g.clone(),
                    what: "Squashed 3 commits".into(),
                },
                "Squashed 3 commits on main",
                "Moves main back to 7c1d2aa: the history as it was.",
                false,
                between(),
            ),
            (
                UndoAction::StashDropped { hash: h.clone(), message: "On main: idea".into() },
                "Dropped stash 7c1d2aa \"On main: idea\"",
                "Puts it back into the stash list.",
                false,
                Some(Stash(h.clone())),
            ),
            (
                UndoAction::ForcePushed {
                    remote: "origin".into(),
                    full_ref: "refs/heads/topic".into(),
                    before: h.clone(),
                    after: g.clone(),
                },
                "Force-pushed branch topic to origin",
                "Forces origin back to 7c1d2aa (needs the network).",
                true,
                between(),
            ),
            (
                on_remote("refs/heads/feature/x"),
                "Deleted branch feature/x on origin",
                "Pushes it back to origin (needs the network).",
                true,
                commit(),
            ),
            (
                on_remote("refs/tags/v1"),
                "Deleted tag v1 on origin",
                "Pushes it back to origin (needs the network).",
                true,
                commit(),
            ),
            (
                UndoAction::StashPopped { hash: h.clone(), message: "On main: idea".into() },
                "Popped stash 7c1d2aa \"On main: idea\"",
                "Puts it back into the stash list; the working tree stays as it is.",
                false,
                Some(Stash(h.clone())),
            ),
            (
                UndoAction::Committed { branch: "main".into(), before: h.clone(), after: g.clone() },
                "Committed 9f8e7d6 on main",
                "Moves main back to 7c1d2aa; the changes of the commit are staged.",
                false,
                between(),
            ),
            (
                UndoAction::Stashed { hash: h.clone(), message: "idea".into(), staged_only: false },
                "Stashed \"idea\"",
                "Pops the stash: the changes are in the working tree again.",
                false,
                Some(Stash(h.clone())),
            ),
            (
                UndoAction::Stashed { hash: h.clone(), message: "idea".into(), staged_only: true },
                "Stashed staged changes \"idea\"",
                "Pops the stash: the changes are staged again.",
                false,
                Some(Stash(h.clone())),
            ),
            (
                UndoAction::DetachedMoved {
                    before: h.clone(),
                    after: g.clone(),
                    what: "Squashed 2 commits".into(),
                    staged: false,
                },
                "Squashed 2 commits on a detached HEAD",
                "Moves HEAD back to 7c1d2aa: the history as it was.",
                false,
                between(),
            ),
            (
                UndoAction::DetachedMoved {
                    before: h.clone(),
                    after: g.clone(),
                    what: "Committed 9f8e7d6".into(),
                    staged: true,
                },
                "Committed 9f8e7d6 on a detached HEAD",
                "Moves HEAD back to 7c1d2aa; the changes are staged.",
                false,
                between(),
            ),
            (
                UndoAction::StashApplied {
                    stash: h.clone(),
                    message: "On main: idea".into(),
                    before: None,
                    after: Some(g.clone()),
                    paths: vec!["a.txt".into()],
                    new_files: vec![("new.txt".into(), g.clone())],
                },
                "Applied stash 7c1d2aa \"On main: idea\"",
                "Takes its changes out of the working tree again; the stash stays in the list.",
                false,
                Some(Stash(h.clone())),
            ),
            (
                UndoAction::Pushed {
                    remote: "origin".into(),
                    full_ref: "refs/tags/v1".into(),
                    object: h.clone(),
                    tracking: None,
                },
                "Pushed tag v1 to origin (new there)",
                "Deletes it on origin again (needs the network).",
                true,
                commit(),
            ),
        ];
        for (action, title, effect, remote, changes) in table {
            assert_eq!(action.title(), title);
            assert_eq!(action.effect(), effect, "{title}");
            assert_eq!(action.is_remote(), remote, "{title}");
            assert_eq!(action.changes(), changes, "{title}");
            assert!(!action.steps().is_empty(), "{title}: the undo runs something");
            // Written to the journal and read back, it is the same entry.
            let json = serde_json::to_string(&action).unwrap();
            assert_eq!(serde_json::from_str::<UndoAction>(&json).unwrap(), action, "{title}");
        }
    }

    /// The steps of the kinds that came after branches and tags, and
    /// what each of them does not bring back.
    #[test]
    fn steps_of_pulls_resets_rewrites_stashes_and_remote_changes() {
        let (h, g) = ("7c1d2aa0".repeat(5), "9f8e7d6c".repeat(5));
        let steps = |action: &UndoAction| -> Vec<String> {
            let steps = action.steps();
            steps.into_iter().map(|(does, command)| format!("{does} | {command}")).collect()
        };
        let moved = |action: fn(String, String, String) -> UndoAction| action("main".into(), h.clone(), g.clone());
        let pulled = moved(|branch, before, after| UndoAction::Pulled { branch, before, after, commits: 2, work: None });
        assert_eq!(
            steps(&pulled),
            ["move main back to 7c1d2aa, keeping uncommitted changes | git reset --keep 7c1d2aa"]
        );
        assert!(pulled.not_restored().unwrap().contains("F pulls them again"));
        let reset = moved(|branch, before, after| UndoAction::ResetSoft { branch, before, after, commits: 2 });
        assert_eq!(
            steps(&reset),
            ["move main forward again to 7c1d2aa; files and index stay | git reset --soft 7c1d2aa"]
        );
        assert!(reset.not_restored().unwrap().contains("stays in the stash list"));
        let amended = moved(|branch, before, after| UndoAction::Amended { branch, before, after, into: None });
        assert_eq!(
            steps(&amended),
            ["move main to the commit as it was; the changes stay, staged | git reset --soft 7c1d2aa"]
        );
        assert_eq!(amended.not_restored(), None);
        let rewrote = moved(|branch, before, after| UndoAction::Rewrote {
            branch,
            before,
            after,
            what: "Edited commit abc1234".into(),
        });
        assert_eq!(steps(&rewrote), steps(&pulled), "the same move back");
        assert!(rewrote.not_restored().unwrap().contains("force-push"));

        let dropped = UndoAction::StashDropped { hash: h.clone(), message: "On main: idea".into() };
        assert_eq!(
            steps(&dropped),
            ["put the stash back into the stash list | git stash store -m \"On main: idea\" 7c1d2aa"]
        );
        assert!(dropped.not_restored().unwrap().contains("newest stash"));

        let forced = UndoAction::ForcePushed {
            remote: "origin".into(),
            full_ref: "refs/heads/topic".into(),
            before: h.clone(),
            after: g.clone(),
        };
        assert_eq!(
            steps(&forced),
            ["force branch topic on origin back, if it is still where the push left it \
              | git push --force-with-lease=refs/heads/topic:9f8e7d6 origin 7c1d2aa:refs/heads/topic"]
        );
        assert!(forced.not_restored().unwrap().contains("the undo is refused"));
        let deleted = UndoAction::RemoteDeleted {
            remote: "origin".into(),
            full_ref: "refs/tags/v1".into(),
            object: h.clone(),
        };
        assert_eq!(steps(&deleted), ["push tag v1 back to origin | git push origin 7c1d2aa:refs/tags/v1"]);
        assert!(deleted.not_restored().unwrap().contains("others did on the remote"));

        // The rest of the branch kinds.
        let tracked = UndoAction::UpstreamSet {
            branch: "x".into(),
            before: Some("origin/x".into()),
            after: None,
        };
        assert_eq!(
            steps(&tracked),
            ["make x track origin/x again | git branch --set-upstream-to=origin/x x"]
        );
        let untracked = UndoAction::BranchDeleted { name: "x".into(), hash: h.clone(), upstream: None };
        assert_eq!(steps(&untracked), ["create branch x at 7c1d2aa | git branch x 7c1d2aa"]);
        assert_eq!(untracked.not_restored(), Some("the branch's own reflog"));
        let discarded = UndoAction::Switched {
            from: "main".into(),
            from_detached: false,
            to: "topic".into(),
            stash: None,
            snapshot: Some(g),
        };
        assert!(discarded.not_restored().unwrap().contains("untracked files were never touched"));
        for nothing_lost in [
            renamed("a", "b"),
            UndoAction::BranchCreated { name: "x".into(), hash: h.clone() },
            UndoAction::TagCreated { name: "v".into(), object: h.clone() },
            UndoAction::TagDeleted { name: "v".into(), object: h },
        ] {
            assert_eq!(nothing_lost.not_restored(), None, "{}", nothing_lost.title());
        }
    }

    /// The Details line of an entry describes the commit it concerns,
    /// looked up in the repository; a commit that is gone is said so.
    #[test]
    fn an_entry_describes_the_commit_it_concerns() {
        let dir = repo("undo-was");
        let hash = |rev: &str| git::ref_hash(&dir, rev).unwrap();
        let (main, root) = (hash("refs/heads/main"), hash("refs/tags/v1"));
        let (at_main, at_root) = (
            format!("{} \"main two\" (Tester)", &main[..7]),
            format!("{} \"root\" (Tester)", &root[..7]),
        );
        std::fs::write(dir.join("a.txt"), "stashed\n").unwrap();
        run(&dir, &["stash", "push", "-q", "-m", "idea"]);
        let stash = git::list_stashes(&dir).unwrap().remove(0);
        let was = |action: UndoAction| action.was(&dir);
        let switched = |from: &str, stash: Option<&str>, snapshot: Option<&str>| UndoAction::Switched {
            from: from.into(),
            from_detached: false,
            to: "topic".into(),
            stash: stash.map(String::from),
            snapshot: snapshot.map(String::from),
        };

        assert_eq!(
            was(UndoAction::BranchDeleted { name: "x".into(), hash: root.clone(), upstream: None }),
            format!("Was at {at_root}")
        );
        assert_eq!(
            was(UndoAction::BranchCreated { name: "x".into(), hash: main.clone() }),
            format!("Created at {at_main}")
        );
        assert_eq!(was(switched("main", None, None)), "From main to topic");
        assert_eq!(
            was(switched(&root, Some(&stash.hash), None)),
            format!("From {} to topic; your changes were stashed", &root[..7])
        );
        assert_eq!(
            was(switched("main", None, Some(&stash.hash))),
            "From main to topic; your changes were discarded (a snapshot was kept)"
        );
        assert_eq!(
            was(UndoAction::UpstreamSet {
                branch: "done".into(),
                before: None,
                after: Some("origin/main".into()),
            }),
            "done tracks origin/main now, before: nothing"
        );
        // An annotated tag: the commit it points at.
        let object = git::tag_object(&dir, "v2").unwrap();
        assert_eq!(
            was(UndoAction::TagDeleted { name: "v2".into(), object: object.clone() }),
            format!("Was at {at_main}")
        );
        assert_eq!(
            was(UndoAction::TagCreated { name: "v2".into(), object: object.clone() }),
            format!("Created at {at_main}")
        );
        assert_eq!(
            was(UndoAction::TagRenamed { old: "a".into(), new: "b".into() }),
            "Tag a is called b now"
        );
        assert_eq!(
            was(UndoAction::Pulled { branch: "main".into(), before: root.clone(), after: main.clone(), commits: 1, work: None }),
            format!("main went from {} to {at_main}", &root[..7])
        );
        assert_eq!(
            was(UndoAction::ResetSoft { branch: "main".into(), before: main.clone(), after: root.clone(), commits: 1 }),
            format!("main went back from {at_main} to {}", &root[..7])
        );
        assert_eq!(
            was(UndoAction::Amended { branch: "main".into(), before: root.clone(), after: main.clone(), into: None }),
            format!("Was {at_root}, is {} now", &main[..7])
        );
        assert_eq!(
            was(UndoAction::Rewrote {
                branch: "main".into(),
                before: root.clone(),
                after: main.clone(),
                what: "Squashed 2 commits".into(),
            }),
            format!("main was at {at_root}, is at {} now", &main[..7])
        );
        assert_eq!(
            was(UndoAction::ForcePushed {
                remote: "origin".into(),
                full_ref: "refs/heads/main".into(),
                before: root.clone(),
                after: main.clone(),
            }),
            format!("origin had {at_root}, has {} now", &main[..7])
        );
        assert_eq!(
            was(UndoAction::RemoteDeleted {
                remote: "origin".into(),
                full_ref: "refs/tags/v2".into(),
                object,
            }),
            format!("Was at {at_main} on origin")
        );
        let dropped = was(UndoAction::StashDropped { hash: stash.hash.clone(), message: stash.message });
        assert!(dropped.starts_with(&format!("Was {} \"On main: idea\"", &stash.hash[..7])), "{dropped}");
        assert_eq!(
            was(UndoAction::BranchDeleted { name: "x".into(), hash: gone(), upstream: Some("origin/x".into()) }),
            "Was at deadbee (unreadable), tracking origin/x"
        );
        cleanup(&dir);
    }

    /// The reasons an entry is blocked that no other test asks for: what
    /// it would act on is gone, was changed again, or its commit is no
    /// longer in the repository.
    #[test]
    fn an_entry_is_blocked_when_what_it_needs_is_gone_or_changed() {
        let dir = repo("undo-blocked-more");
        let main = git::ref_hash(&dir, "refs/heads/main").unwrap();
        let root = git::ref_hash(&dir, "refs/tags/v1").unwrap();
        let blocked = |action: UndoAction| action.blocked(&dir);
        let reason = |action: UndoAction| blocked(action).expect("blocked");

        assert_eq!(
            reason(UndoAction::BranchDeleted { name: "ghost".into(), hash: gone(), upstream: None }),
            "commit deadbee is no longer in the repository"
        );
        assert_eq!(
            reason(UndoAction::BranchCreated { name: "ghost".into(), hash: main.clone() }),
            "ghost does not exist any more"
        );
        assert_eq!(reason(renamed("old", "ghost")), "ghost does not exist any more");
        assert_eq!(blocked(renamed("old", "topic")), None);

        let tracks = |branch: &str, after: Option<&str>| UndoAction::UpstreamSet {
            branch: branch.into(),
            before: None,
            after: after.map(String::from),
        };
        assert_eq!(reason(tracks("ghost", None)), "ghost does not exist any more");
        assert_eq!(
            reason(tracks("topic", Some("origin/main"))),
            "the upstream of topic was changed since"
        );
        assert_eq!(reason(tracks("topic", None)), "the upstream of topic was changed since");
        assert_eq!(blocked(tracks("topic", Some("origin/topic"))), None);
        assert_eq!(blocked(tracks("done", None)), None);

        // v1 points at root; an entry that says it was made at main.
        assert_eq!(
            reason(UndoAction::TagCreated { name: "v1".into(), object: main.clone() }),
            "tag v1 was moved since"
        );
        let tag_renamed = |old: &str, new: &str| UndoAction::TagRenamed { old: old.into(), new: new.into() };
        assert_eq!(reason(tag_renamed("v0", "ghost")), "tag ghost does not exist any more");
        assert_eq!(reason(tag_renamed("v1", "v2")), "a tag named v1 exists again");
        assert_eq!(blocked(tag_renamed("v0", "v2")), None);

        let on_remote = |object: &str| UndoAction::RemoteDeleted {
            remote: "origin".into(),
            full_ref: "refs/heads/x".into(),
            object: object.into(),
        };
        let forced = |before: &str| UndoAction::ForcePushed {
            remote: "origin".into(),
            full_ref: "refs/heads/x".into(),
            before: before.into(),
            after: main.clone(),
        };
        assert_eq!(reason(on_remote(&gone())), "commit deadbee is no longer in this repository");
        assert_eq!(reason(forced(&gone())), "commit deadbee is no longer in this repository");
        // Whether the remote has it again is not asked here: no network.
        assert_eq!(blocked(on_remote(&root)), None);
        assert_eq!(blocked(forced(&root)), None);
        assert_eq!(
            reason(UndoAction::StashDropped { hash: gone(), message: "idea".into() }),
            "its commit deadbee is no longer in the repository"
        );

        let switched = |from: &str, to: &str| UndoAction::Switched {
            from: from.into(),
            from_detached: false,
            to: to.into(),
            stash: None,
            snapshot: None,
        };
        assert_eq!(reason(switched("ghost", "main")), "ghost does not exist any more");
        assert_eq!(blocked(switched("topic", "main")), None);
        cleanup(&dir);
    }

    /// The entries that put the checked-out branch back — a pull, a soft
    /// reset, a fixup, a rewrite — are blocked on another branch, once
    /// the branch moved on, when the old commit is gone, and, like a
    /// switch, while a rebase is open.
    #[test]
    fn a_branch_is_not_moved_back_once_it_moved_on() {
        use crate::git::refs::testing::commit;
        let dir = repo("undo-moved-on");
        let root = git::ref_hash(&dir, "refs/tags/v1").unwrap();
        let tip = || git::ref_hash(&dir, "refs/heads/main").unwrap();
        // A name for the messages, and the entry made from (before, after).
        type Kind = (&'static str, fn(String, String) -> UndoAction);
        let kinds: [Kind; 4] = [
            ("pull", |before, after| UndoAction::Pulled { branch: "main".into(), before, after, commits: 1, work: None }),
            ("reset", |before, after| UndoAction::ResetSoft { branch: "main".into(), before, after, commits: 1 }),
            ("fixup", |before, after| UndoAction::Amended { branch: "main".into(), before, after, into: None }),
            ("rewrite", |before, after| UndoAction::Rewrote {
                branch: "main".into(),
                before,
                after,
                what: "Edited commit abc1234".into(),
            }),
        ];
        let was = tip();
        for (word, make) in kinds {
            assert_eq!(make(root.clone(), was.clone()).blocked(&dir), None, "{word}: as it was left");
            assert_eq!(
                make(gone(), was.clone()).blocked(&dir).as_deref(),
                Some("commit deadbee is no longer in the repository"),
                "{word}"
            );
        }
        run(&dir, &["checkout", "-q", "done"]);
        for (word, make) in kinds {
            assert_eq!(
                make(root.clone(), was.clone()).blocked(&dir).as_deref(),
                Some("you are no longer on main"),
                "{word}"
            );
        }
        run(&dir, &["checkout", "-q", "main"]);
        commit(&dir, "more.txt", "made on top");
        for (word, make) in kinds {
            assert_eq!(
                make(root.clone(), was.clone()).blocked(&dir),
                Some(format!("main has moved since the {word}"))
            );
        }

        // A rebase stopped on a conflict: nothing is moved under it.
        run(&dir, &["checkout", "-q", "topic"]);
        commit(&dir, "b.txt", "topic side");
        let rebase = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["rebase", "main"])
            .output()
            .unwrap();
        assert!(!rebase.status.success(), "conflict expected");
        for (word, make) in kinds {
            assert_eq!(
                make(root.clone(), tip()).blocked(&dir).as_deref(),
                Some("a rebase is in progress"),
                "{word}"
            );
        }
        let switched = UndoAction::Switched {
            from: "main".into(),
            from_detached: false,
            to: "topic".into(),
            stash: None,
            snapshot: None,
        };
        assert_eq!(switched.blocked(&dir).as_deref(), Some("a rebase is in progress"));
        cleanup(&dir);
    }

    /// What `apply` does at the edges: the remote branch a deleted branch
    /// tracked is gone; an upstream is set back to what it was; a switch
    /// away from a detached HEAD goes back to that commit; a stash or a
    /// snapshot that cannot be put back is said, the switch still made.
    #[test]
    fn apply_says_what_it_could_not_bring_back() {
        let dir = repo("undo-apply-edges");
        let root = git::ref_hash(&dir, "refs/tags/v1").unwrap();
        let on = || git::current_branch(&dir);

        let deleted = UndoAction::BranchDeleted {
            name: "back".into(),
            hash: root.clone(),
            upstream: Some("origin/no-such".into()),
        };
        assert_eq!(
            deleted.apply(&dir).unwrap(),
            format!("Recreated back at {}; origin/no-such is gone, no upstream set.", &root[..7])
        );
        assert_eq!(git::ref_hash(&dir, "refs/heads/back"), Some(root.clone()));
        assert_eq!(git::upstream_of(&dir, "back"), None);

        git::set_upstream(&dir, "topic", Some("origin/main")).unwrap();
        let tracked = UndoAction::UpstreamSet {
            branch: "topic".into(),
            before: Some("origin/topic".into()),
            after: Some("origin/main".into()),
        };
        assert_eq!(tracked.blocked(&dir), None);
        assert_eq!(tracked.apply(&dir).unwrap(), "topic tracks origin/topic again.");
        assert_eq!(git::upstream_of(&dir, "topic").as_deref(), Some("origin/topic"));

        // Detached at v1, then to topic: back is the commit, on no branch.
        git::switch_detached(&dir, "refs/tags/v1", false).unwrap();
        git::switch_branch(&dir, "topic", false).unwrap();
        let from_detached = UndoAction::Switched {
            from: root.clone(),
            from_detached: true,
            to: "topic".into(),
            stash: None,
            snapshot: None,
        };
        assert_eq!(from_detached.blocked(&dir), None);
        assert_eq!(from_detached.apply(&dir).unwrap(), format!("Back on {}.", &root[..7]));
        assert_eq!((on(), git::head_commit_hash(&dir)), (None, Some(root.clone())));

        // The stash made for a switch was dropped by hand meanwhile.
        git::switch_branch(&dir, "topic", false).unwrap();
        let stash_gone = UndoAction::Switched {
            from: "main".into(),
            from_detached: false,
            to: "topic".into(),
            stash: Some(gone()),
            snapshot: None,
        };
        let said = stash_gone.apply(&dir).unwrap();
        assert!(said.starts_with("Back on main; your changes were not restored:"), "{said}");
        assert!(said.contains("no longer in the stash list"), "{said}");
        assert_eq!(on().as_deref(), Some("main"));
        git::switch_branch(&dir, "topic", false).unwrap();
        let snapshot_gone = UndoAction::Switched {
            from: "main".into(),
            from_detached: false,
            to: "topic".into(),
            stash: None,
            snapshot: Some(gone()),
        };
        let said = snapshot_gone.apply(&dir).unwrap();
        assert!(said.starts_with("Back on main; changes not restored ("), "{said}");
        assert!(said.ends_with("git stash apply deadbee"), "the way to try by hand: {said}");
        assert_eq!(on().as_deref(), Some("main"));
        cleanup(&dir);
    }

    /// Between the question and its Yes the repository is read again: an
    /// entry another ghh took meanwhile is not undone twice, one that got
    /// blocked is refused and kept, and an undo git refuses changes
    /// nothing and keeps its entry.
    #[test]
    fn a_confirmed_undo_is_checked_again_before_it_runs() {
        use crate::git::refs::testing::commit;
        let dir = repo("undo-recheck");
        let mut app = open(&dir);
        let branch = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}"));

        // Undone from another ghh on the same repository while asked.
        git::rename_branch(&dir, "done", "finished").unwrap();
        app.undo.record(&dir, renamed("done", "finished"));
        press(&mut app, KeyCode::Char('U'));
        let (text, danger, yes) = question(&app);
        assert!(!danger && yes, "a local undo: plain, Yes preselected");
        assert!(text.contains("Undo \"Renamed done to finished\"?") && text.contains("(just now)"), "{text}");
        let id = app.undo.last().unwrap().id.clone();
        let mut other = UndoJournal::load(&dir, true, None);
        assert!(other.remove(&dir, &id).is_some());
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            status(&app),
            "Not undone: that change was undone or forgotten elsewhere meanwhile."
        );
        assert!(branch("finished").is_some() && branch("done").is_none(), "nothing renamed");
        assert_eq!(app.undo.len(), 0);

        // The old name is taken while the question is open.
        app.undo.record(&dir, renamed("done", "finished"));
        press(&mut app, KeyCode::Char('U'));
        git::create_branch(&dir, "done", "main").unwrap();
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(status(&app), "Cannot undo: a branch named done exists again.");
        assert!(branch("finished").is_some());
        assert_eq!(app.undo.len(), 1, "the entry stays");
        // And asked again it does not get as far as the question.
        press(&mut app, KeyCode::Char('U'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(
            status(&app),
            "Cannot undo \"Renamed done to finished\": a branch named done exists again."
        );
        let id = app.undo.last().unwrap().id.clone();
        app.undo.remove(&dir, &id);

        // git refuses: the move back would overwrite an uncommitted change.
        let before = git::head_commit_hash(&dir).unwrap();
        commit(&dir, "b.txt", "rewritten");
        let after = git::head_commit_hash(&dir).unwrap();
        app.undo.record(
            &dir,
            UndoAction::Rewrote {
                branch: "main".into(),
                before,
                after: after.clone(),
                what: "Edited commit abc1234".into(),
            },
        );
        std::fs::write(dir.join("b.txt"), "not committed\n").unwrap();
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert!(status(&app).starts_with("Undo failed, nothing changed:"), "{}", status(&app));
        assert_eq!(git::head_commit_hash(&dir), Some(after));
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "not committed\n");
        assert_eq!(app.undo.len(), 1, "the entry stays");

        // No on the question: nothing happens, the entry stays.
        std::fs::write(dir.join("b.txt"), "rewritten\n").unwrap();
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Char('n'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(app.undo.len(), 1);
        cleanup(&dir);
    }

    /// The commit an entry needs is held by a hidden ref for as long as
    /// the entry is in the journal: a dropped stash, a snapshot of
    /// discarded changes, the commit a detached HEAD was on, what a
    /// rewrite left behind. An entry that needs no commit has none.
    #[test]
    fn the_commit_an_entry_needs_is_kept_until_the_entry_goes() {
        let dir = repo("undo-keep-alive");
        let root = git::ref_hash(&dir, "refs/tags/v1").unwrap();
        std::fs::write(dir.join("a.txt"), "set aside\n").unwrap();
        let snapshot = git::snapshot_changes(&dir).unwrap().unwrap();
        let kept = |id: &str| git::ref_hash(&dir, &format!("refs/ghh/undo/{id}"));
        let switched = |from: &str, snapshot: Option<&str>| UndoAction::Switched {
            from: from.into(),
            from_detached: from.len() == 40,
            to: "topic".into(),
            stash: None,
            snapshot: snapshot.map(String::from),
        };
        let cases: Vec<(UndoAction, Option<&str>)> = vec![
            (UndoAction::StashDropped { hash: snapshot.clone(), message: "idea".into() }, Some(&snapshot)),
            (switched("main", Some(&snapshot)), Some(&snapshot)),
            (switched(&root, None), Some(&root)),
            (switched("main", None), None),
            (
                UndoAction::Rewrote {
                    branch: "main".into(),
                    before: root.clone(),
                    after: snapshot.clone(),
                    what: "Squashed 2 commits".into(),
                },
                Some(&root),
            ),
            (UndoAction::Amended { branch: "main".into(), before: root.clone(), after: snapshot.clone(), into: None }, Some(&root)),
            (UndoAction::TagDeleted { name: "v1".into(), object: root.clone() }, Some(&root)),
            (
                UndoAction::RemoteDeleted {
                    remote: "origin".into(),
                    full_ref: "refs/heads/x".into(),
                    object: root.clone(),
                },
                Some(&root),
            ),
            (UndoAction::BranchCreated { name: "x".into(), hash: root.clone() }, None),
            (UndoAction::TagCreated { name: "x".into(), object: root.clone() }, None),
            (renamed("a", "b"), None),
        ];
        let mut journal = UndoJournal::load(&dir, false, None);
        for (action, needs) in cases {
            let title = action.title();
            journal.record(&dir, action);
            let id = journal.last().unwrap().id.clone();
            assert_eq!(kept(&id).as_deref(), needs, "{title}");
            assert_eq!(journal.get(&id).map(|entry| entry.action.title()), Some(title.clone()));
            assert!(journal.remove(&dir, &id).is_some());
            assert_eq!(kept(&id), None, "{title}: gone with its entry");
            assert!(journal.get(&id).is_none());
        }
        assert_eq!(journal.len(), 0);
        cleanup(&dir);
    }

    /// The keys of the list: `u` opens it from the commit list, the
    /// cursor stops at both ends, Tab gives the moving keys to the
    /// Changes pane where there is one, Esc first goes back to the list,
    /// `v` hides the pane and is remembered.
    #[test]
    fn the_undo_list_moves_and_hands_its_keys_to_the_changes() {
        use ratatui::layout::Rect;
        let screen = |width| {
            crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, width, 40))))
        };
        screen(160);
        let dir = repo("undo-keys");
        let mut app = open(&dir);
        // Nothing recorded: the view opens empty and its keys do nothing.
        press(&mut app, KeyCode::Char('u'));
        assert!(matches!(app.mode(), Mode::UndoList));
        assert!(app.undo_view.as_ref().unwrap().rows.is_empty());
        for code in [KeyCode::Enter, KeyCode::Char('x'), KeyCode::Char('X'), KeyCode::Char('j'), KeyCode::Char('G')] {
            press(&mut app, code);
            assert!(matches!(app.mode(), Mode::UndoList), "{code:?} asks nothing");
        }
        assert_eq!(app.undo_view.as_ref().unwrap().list_state.selected(), None);
        press(&mut app, KeyCode::Backspace);
        assert!(matches!(app.mode(), Mode::Normal) && app.undo_view.is_none());

        for n in 1..=3 {
            app.undo.record(&dir, renamed(&format!("old-{n}"), &format!("new-{n}")));
        }
        press(&mut app, KeyCode::Char('u'));
        let view = |app: &App| {
            let view = app.undo_view.as_ref().unwrap();
            (view.list_state.selected().unwrap(), view.focus == SideFocus::Changes, view.changes_scroll)
        };
        let titles: Vec<String> = (app.undo_view.as_ref().unwrap().rows.iter())
            .map(|row| row.entry.action.title())
            .collect();
        assert_eq!(titles[0], "Renamed old-3 to new-3", "newest first");
        // Entries whose branch is gone are listed, and say why not.
        assert!(app.undo_view.as_ref().unwrap().rows.iter().all(|row| row.blocked.is_some()));

        press(&mut app, KeyCode::Char('k'));
        assert_eq!(view(&app).0, 0, "stops at the first line");
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(view(&app).0, 2, "stops at the last line");
        press(&mut app, KeyCode::Up);
        assert_eq!(view(&app).0, 1);
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::PageDown);
        assert_eq!(view(&app).0, 2);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(view(&app).0, 0);
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(view(&app), (1, false, 0));

        // The Changes pane takes the same keys while it has the focus.
        app.undo_view.as_mut().unwrap().changes = (0..50).map(|n| format!("line {n}")).collect();
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.undo_view.as_ref().unwrap().focus, SideFocus::Files);
        // A rename has no files: the column has nothing to move in.
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(view(&app), (1, false, 0));
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Down);
        assert_eq!(view(&app), (1, true, 2), "the list stays where it was");
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(view(&app).2, 49, "stops at the last line");
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(view(&app).2, 0);
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::UndoList), "Esc: back to the list first");
        assert_eq!(view(&app), (1, false, 0));
        for _ in 0..3 {
            press(&mut app, KeyCode::Tab);
        }
        assert_eq!(app.undo_view.as_ref().unwrap().focus, SideFocus::List, "around");
        press(&mut app, KeyCode::BackTab);
        assert!(view(&app).1, "Shift+Tab: the other way");
        press(&mut app, KeyCode::Esc);

        // v hides the pane: nothing to focus; remembered for the next time.
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('v'));
        assert!(app.undo_view.as_ref().unwrap().hide_changes && !view(&app).1);
        assert!(!app.side_panes.undo);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.undo_view.as_ref().unwrap().focus, SideFocus::List, "no pane, no focus");
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
        press(&mut app, KeyCode::Char('u'));
        assert!(app.undo_view.as_ref().unwrap().hide_changes, "still hidden");
        press(&mut app, KeyCode::Char('v'));
        assert!(app.side_panes.undo && !app.undo_view.as_ref().unwrap().hide_changes);
        // A narrow terminal has no room for the pane either.
        screen(90);
        press(&mut app, KeyCode::Tab);
        assert!(!view(&app).1);
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(status(&app), "Checked every entry again.");
        assert!(press_quits(&mut app), "q quits");
        cleanup(&dir);
    }

    /// Press `q`; whether the app asks to quit.
    fn press_quits(app: &mut App) -> bool {
        app.process_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
    }

    #[test]
    fn age_is_said_in_the_largest_whole_unit() {
        for (seconds, said) in [
            (0, "just now"),
            (59, "just now"),
            (60, "1 min ago"),
            (3599, "59 min ago"),
            (3600, "1 h ago"),
            (86_399, "23 h ago"),
            (86_400, "1 d ago"),
            (10 * 86_400 + 5, "10 d ago"),
        ] {
            assert_eq!(age_text(seconds), said, "{seconds} s");
        }
        let entry = UndoEntry {
            id: "1".into(),
            at: now() - 7200,
            action: renamed("a", "b"),
        };
        assert_eq!(entry.age(), "2 h ago");
        assert_eq!(entry.when().len(), "2026-11-26 22:58".len());
    }
}

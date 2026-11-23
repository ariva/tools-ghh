//! Undo journal: what ghh changed in the repository's refs, newest last,
//! each entry with what reverses it and the conditions under which the
//! reverse is still correct. `U` takes back the newest entry; view 0
//! (`u`) lists them all.
//!
//! Kept in `<git dir>/ghh/undo.json` (setting `undo_journal: "disk"`, the
//! default) or in memory for the running session (`"session"`). Commits an
//! entry needs are kept from garbage collection by `refs/ghh/undo/<id>`.

use crate::app::App;
use crate::app::features::ref_actions::RefOp;
use crate::app::models::{ConfirmAction, Mode};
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UndoAction {
    BranchDeleted {
        name: String,
        hash: String,
        upstream: Option<String>,
    },
    BranchCreated {
        name: String,
        hash: String,
    },
    BranchRenamed {
        old: String,
        new: String,
    },
    Switched {
        /// Branch left behind, or the commit when HEAD was detached.
        from: String,
        from_detached: bool,
        /// Branch (or commit, detached) switched to.
        to: String,
        /// Stash made for the switch ("stash them, switch").
        stash: Option<String>,
        /// Changes saved before they were discarded.
        snapshot: Option<String>,
    },
    UpstreamSet {
        branch: String,
        before: Option<String>,
        after: Option<String>,
    },
    TagDeleted {
        name: String,
        /// What the tag ref held: the tag object when annotated.
        object: String,
    },
    TagCreated {
        name: String,
        object: String,
    },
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
    /// fixup): `before` is that commit as it was, `after` as it is.
    Amended {
        branch: String,
        before: String,
        after: String,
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
            Self::Amended { branch, after, .. } => {
                format!("Put staged changes into {} on {branch}", short(after))
            }
            Self::ForcePushed {
                remote, full_ref, ..
            } => format!("Force-pushed {} to {remote}", ref_words(full_ref)),
        }
    }

    /// The undo reaches the remote: it needs the network, runs in the
    /// background, and asks with a DANGER confirm.
    pub fn is_remote(&self) -> bool {
        matches!(self, Self::RemoteDeleted { .. } | Self::ForcePushed { .. })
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
            | Self::RemoteDeleted { object, .. } => Some(ChangesOf::Commit(object.clone())),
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
            // What was put into the commit; what the remote had and has.
            Self::Amended { before, after, .. } | Self::ForcePushed { before, after, .. } => {
                Some(ChangesOf::Between(before.clone(), after.clone()))
            }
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
            Self::Amended { before, .. } => format!(
                "The commit is {} again; the changes are staged.",
                short(before)
            ),
            Self::ForcePushed { remote, before, .. } => format!(
                "Forces {remote} back to {} (needs the network).",
                short(before)
            ),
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
            Self::Pulled { .. } => {
                Some("nothing; the commits stay on the remote branch, F pulls them again")
            }
            Self::ResetSoft { .. } => {
                Some("nothing of the commits; a stash made for the reset stays in the stash list")
            }
            Self::ForcePushed { .. } => {
                Some("what others pushed after it: then the undo is refused, nothing is forced")
            }
            _ => None,
        }
    }

    /// What was changed, with the commit it concerns looked up in the
    /// repository (`None` while that commit cannot be read).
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
            Self::Amended { before, after, .. } => {
                format!("Was {}, is {} now", commit(before), short(after))
            }
            Self::ForcePushed { remote, before, after, .. } => format!(
                "{remote} had {}, has {} now",
                commit(before),
                short(after)
            ),
        }
    }

    /// Commit that must outlive garbage collection for the undo to work.
    fn keep_hash(&self) -> Option<&str> {
        match self {
            Self::BranchDeleted { hash, .. } => Some(hash),
            // After a rebase the commits before it are on no branch; after
            // a reset the commits that left it are not either.
            Self::Pulled { before, .. }
            | Self::ResetSoft { before, .. }
            | Self::Amended { before, .. }
            | Self::ForcePushed { before, .. } => Some(before),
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
                let here = git::current_branch(repo).or_else(|| git::head_commit_hash(repo));
                if let Some(operation) = git::operation_in_progress(repo) {
                    Some(format!("a {operation} is in progress"))
                } else if here.as_deref() != Some(to.as_str()) {
                    Some(format!("you are no longer on {}", short_if_hash(to)))
                } else if git::ref_hash(repo, from).is_none() {
                    Some(format!("{} does not exist any more", short_if_hash(from)))
                } else if git::load_status(repo).is_ok_and(|files| !files.is_empty()) {
                    Some("there are uncommitted changes: commit or stash them first".into())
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
            } => {
                if let Some(operation) = git::operation_in_progress(repo) {
                    Some(format!("a {operation} is in progress"))
                } else if git::current_branch(repo).as_deref() != Some(name.as_str()) {
                    Some(format!("you are no longer on {name}"))
                } else if branch(name).as_deref() != Some(after.as_str()) {
                    Some(format!(
                        "{name} has moved since the {}",
                        match self {
                            Self::Pulled { .. } => "pull",
                            Self::Amended { .. } => "fixup",
                            _ => "reset",
                        }
                    ))
                } else if git::ref_hash(repo, before).is_none() {
                    Some(format!("commit {} is no longer in the repository", short(before)))
                } else {
                    None
                }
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
                Ok(format!("Renamed {new} back to {old}."))
            }
            Self::Switched {
                from,
                from_detached,
                stash,
                snapshot,
                ..
            } => {
                if *from_detached {
                    git::switch_detached(repo, from, false)?;
                } else {
                    git::switch_branch(repo, from, false)?;
                }
                let back = format!("Back on {}", short_if_hash(from));
                if let Some(stash) = stash {
                    return Ok(match git::stash_pop_hash(repo, stash) {
                        Ok(()) => format!("{back}, stash applied."),
                        Err(e) => format!("{back}; the stash was kept: {e}"),
                    });
                }
                if let Some(snapshot) = snapshot {
                    return Ok(match git::apply_snapshot(repo, snapshot) {
                        Ok(()) => format!("{back}, changes restored."),
                        Err(e) => format!(
                            "{back}; changes not restored ({e}): git stash apply {}",
                            short(snapshot)
                        ),
                    });
                }
                Ok(format!("{back}."))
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
            Self::Pulled { branch, before, .. } => {
                git::reset_keep(repo, before)?;
                Ok(format!("{branch} is back at {} (before the pull).", short(before)))
            }
            Self::ResetSoft { branch, before, .. } => {
                git::reset_soft(repo, before)?;
                Ok(format!("{branch} is at {} again (before the reset).", short(before)))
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
    git::delete_tag(repo, from)
}

/// Hashes are shown short, branch names as they are.
fn short_if_hash(name: &str) -> &str {
    if name.len() == 40 && name.chars().all(|c| c.is_ascii_hexdigit()) {
        short(name)
    } else {
        name
    }
}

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

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[derive(Default)]
pub struct UndoJournal {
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

    /// Take the journal as it is on disk now. Every change is saved at
    /// once, so the file is the newest state of all ghh running on this
    /// repository: an entry another one recorded is there, an entry
    /// another one undid or forgot is gone. Called before every change of
    /// ours and before the journal is shown or acted on. A file that
    /// cannot be read leaves what is in memory.
    pub fn reload(&mut self) {
        let read = (self.file.as_deref())
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|text| serde_json::from_str::<Vec<UndoEntry>>(&text).ok());
        if let Some(entries) = read {
            self.entries = entries;
        }
    }

    pub fn last(&self) -> Option<&UndoEntry> {
        self.entries.last()
    }

    /// Oldest first.
    pub fn entries(&self) -> &[UndoEntry] {
        &self.entries
    }

    pub fn keep(&self) -> usize {
        self.keep
    }

    /// `undo_keep` changed while running: used at the next entry recorded.
    pub fn set_keep(&mut self, keep: Option<usize>) {
        self.keep = keep.unwrap_or(DEFAULT_KEEP).clamp(1, MOST_KEPT);
    }

    pub fn get(&self, id: &str) -> Option<&UndoEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Record a change just made, with the hidden ref its undo needs.
    pub fn record(&mut self, repo: &Path, action: UndoAction) {
        let id = format!(
            "{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos())
        );
        if let Some(hash) = action.keep_hash()
            && let Err(e) = git::keep_alive(repo, &id, hash)
        {
            tracing::warn!("undo: could not protect {}: {e}", short(hash));
        }
        // On top of what another ghh on this repository wrote meanwhile.
        self.reload();
        self.entries.push(UndoEntry {
            id,
            at: now(),
            action,
        });
        while self.entries.len() > self.keep {
            let dropped = self.entries.remove(0);
            git::drop_keep_alive(repo, &dropped.id);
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
        git::drop_keep_alive(repo, &entry.id);
        self.save();
        Some(entry)
    }

    /// A session-only journal ends with the session: its hidden refs go.
    pub fn end_session(&mut self, repo: &Path) {
        if self.file.is_none() {
            for entry in self.entries.drain(..) {
                git::drop_keep_alive(repo, &entry.id);
            }
        }
    }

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
        if let Some(reason) = entry.action.blocked(&self.repo_path) {
            self.status_message = Some(format!("Cannot undo: {reason}."));
            return;
        }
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

    pub(crate) fn maybe_poll_undo_changes(&mut self) {
        if let Some(view) = self.undo_view.as_mut() {
            view.poll(&self.repo_path);
        }
    }

    pub(crate) fn handle_undo_list(&mut self, key: KeyEvent) -> bool {
        if self.handle_view_key(key) {
            return false;
        }
        let regions = self.undo_regions();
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
            view.changes_focused = false;
        }
        let page = match (view.changes_focused, regions) {
            (true, Some((_, changes, _))) => crate::app::layout::pane_page_step(changes),
            (false, Some((list, ..))) => crate::app::layout::pane_page_step(list),
            _ => 10,
        } as isize;
        // j/k, PgUp/PgDn, p/P, g/G and Home/End drive the pane that has
        // the focus.
        let step = |view: &mut UndoViewState, delta: isize| {
            if view.changes_focused {
                view.scroll_changes(delta);
            } else {
                view.select_by(delta);
            }
        };
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            KeyCode::Esc | KeyCode::Backspace if view.changes_focused => {
                view.changes_focused = false
            }
            KeyCode::Esc | KeyCode::Backspace => self.switch_view_to(1),
            KeyCode::Char('v') => {
                view.hide_changes = !view.hide_changes;
                view.changes_focused = false;
                self.side_panes.undo = !view.hide_changes;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                view.changes_focused = pane.is_some() && !view.changes_focused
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
            KeyCode::Char('d') => {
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
            _ => {}
        }
        false
    }

    /// Confirmed `d`: drop the entry, change nothing in the repository.
    pub(crate) fn forget_undo_entry(&mut self, id: &str) {
        if let Some(entry) = self.undo.remove(&self.repo_path, id) {
            self.status_message = Some(format!("Forgot \"{}\".", entry.action.title()));
        }
        self.refresh_undo_view();
    }
}

/// One line of the Undo view.
pub struct UndoRow {
    pub entry: UndoEntry,
    /// Why it cannot be undone right now; `None` = it can.
    pub blocked: Option<String>,
    /// What was changed, with the commit described; read with `blocked`.
    pub was: String,
}

/// View 0: every journal entry, newest first, each undoable on its own.
#[derive(Default)]
pub struct UndoViewState {
    pub rows: Vec<UndoRow>,
    pub list_state: ratatui::widgets::ListState,
    /// Changes pane: the files the selected entry is about.
    pub changes: Vec<String>,
    /// Id of the entry `changes` belongs to.
    pub changes_for: Option<String>,
    pub changes_scroll: usize,
    pub changes_focused: bool,
    /// `v` hides the pane; shown by default.
    pub hide_changes: bool,
    /// The changes being read, with the entry they are for.
    pub(crate) changes_rx: Option<(String, Receiver<Vec<String>>)>,
}

impl UndoViewState {
    pub fn scroll_changes(&mut self, delta: isize) {
        let max = self.changes.len().saturating_sub(1);
        self.changes_scroll = self.changes_scroll.saturating_add_signed(delta).min(max);
    }

    /// Take the changes a background thread finished and start reading
    /// those of the selected entry when they are not the ones shown. One
    /// is read at a time, so holding `j` reads the row the cursor stops on.
    pub fn poll(&mut self, repo_path: &Path) {
        if let Some((id, rx)) = self.changes_rx.take() {
            match rx.try_recv() {
                Ok(lines) => {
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
            self.changes_for = None;
            return;
        };
        let (id, what) = (row.entry.id.clone(), row.entry.action.changes());
        let repo_path = repo_path.to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let lines = match what {
                None => vec!["No file changes: only the name or the upstream changed.".into()],
                Some(what) => match git::changes_text(&repo_path, &what) {
                    Ok(text) if text.trim().is_empty() => vec!["No file changes.".into()],
                    Ok(text) => text.lines().map(String::from).collect(),
                    Err(e) => vec![
                        "The changes cannot be shown: what they belong to is gone.".into(),
                        e.to_string(),
                    ],
                },
            };
            let _ = tx.send(lines);
        });
        self.changes_rx = Some((id, rx));
    }

    pub fn selected(&self) -> Option<&UndoRow> {
        self.rows.get(self.list_state.selected()?)
    }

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

        press(&mut app, KeyCode::Char('0'));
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
        press(&mut app, KeyCode::Char('j'));
        assert!(read(&mut app).starts_with("No file changes: only the name"));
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

    /// View 0: an older entry is undone while newer ones stay; a line that
    /// cannot be undone says why; d forgets without changing anything.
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

        press(&mut app, KeyCode::Char('0'));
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

        // d forgets it: default No, then yes; nothing in the repository moves.
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(
            app.mode(),
            Mode::Confirm(ConfirmAction::RefOp { danger: false, .. }, false)
        ));
        press(&mut app, KeyCode::Enter);
        assert_eq!(titles(&app).len(), 2, "Enter on No keeps it");
        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(titles(&app), ["Created tag v9"]);
        assert!(branch("subject").is_some(), "the rename itself stays");

        // u in the view takes the newest; then the list is empty.
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::tag_object(&dir, "v9"), None);
        assert!(titles(&app).is_empty());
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
        press(&mut app, KeyCode::Char('0'));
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
        // A second click on the same line right away = Enter.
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
        std::fs::write(dir.join("t.txt"), "dirty\n").unwrap();
        assert!(switched.blocked(&dir).unwrap().contains("uncommitted"));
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
}

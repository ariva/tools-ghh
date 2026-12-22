//! Changing branches from the Refs screen and the commit list: switch
//! (local, remote, previous, detached), create, rename, delete, upstream.
//! Every action re-reads the ref first, asks where something can be lost,
//! and records its reverse in the undo journal (ticket G-0013, phase 2).
//! Tags are created, renamed and deleted here too.
//!
//! Also here: the popup with more than two answers (`RefChoice`,
//! `Mode::RefChoice`) and what waits behind a confirm (`RefOp`). Pull,
//! reset, the remote commands and the quit question use both.

use crate::app::App;
use crate::app::editor::line::{LineEdit, edit_line_selecting};
use crate::app::features::pins;
use crate::app::features::undo::UndoAction;
use crate::app::models::{ConfirmAction, Mode, StashWhat};
use crate::git::{self, RefGroup};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What to do with uncommitted changes at a switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changes {
    /// Stash them (untracked files too), switch.
    Stash,
    /// Take them along; git refuses when they clash.
    Carry,
    /// Throw them away (a snapshot is kept for the undo).
    Discard,
}

/// Where a switch goes.
#[derive(Debug, Clone, PartialEq)]
pub enum SwitchTarget {
    /// A local branch.
    Branch(String),
    /// A tag or a remote branch without a local one: no branch afterwards.
    Detached { name: String, rev: String },
    /// New local branch `name` tracking the remote branch `remote`.
    NewTracking { name: String, remote: String },
}

impl SwitchTarget {
    /// The name the messages use for the target.
    fn label(&self) -> &str {
        match self {
            Self::Branch(name) | Self::NewTracking { name, .. } | Self::Detached { name, .. } => {
                name
            }
        }
    }

    /// The ref whose commit must still be the one the list showed.
    fn rev(&self) -> String {
        match self {
            Self::Branch(name) => format!("refs/heads/{name}"),
            Self::Detached { rev, .. } => rev.clone(),
            Self::NewTracking { remote, .. } => format!("refs/remotes/{remote}"),
        }
    }
}

/// A switch on its way through the questions it may need answered.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingSwitch {
    pub target: SwitchTarget,
    /// Commit the target led to when the user chose it.
    pub hash: String,
    /// "Detached HEAD" was confirmed.
    pub detached_ok: bool,
    /// Decided for the uncommitted changes; `None` = not asked yet.
    pub changes: Option<Changes>,
    /// The DANGER confirm of a discard was answered Yes.
    pub discard_ok: bool,
}

/// An action waiting behind the two-button confirm popup.
#[derive(Debug, Clone, PartialEq)]
pub enum RefOp {
    /// A switch that needed a confirm (detached HEAD, discarding changes):
    /// goes on with the next question, or switches.
    Switch(PendingSwitch),
    /// Delete the local branch `name`, while it is still at `hash`.
    Delete {
        name: String,
        hash: String,
    },
    /// Delete the local tag `name`, while it still holds `object`.
    DeleteTag {
        name: String,
        object: String,
    },
    /// Take back the journal entry with this id.
    Undo {
        id: String,
    },
    /// Drop the journal entry without undoing it.
    Forget {
        id: String,
    },
    /// Drop every journal entry without undoing any (DANGER).
    ForgetAll,
    /// A push that is not forced.
    Push(crate::app::features::remote_actions::PushWhat),
    /// Force `full_ref` on `remote` from `expect` to `source` (DANGER);
    /// `label` is "feature/x" / "tag v1" for the messages.
    ForcePush {
        remote: String,
        full_ref: String,
        source: String,
        expect: String,
        label: String,
    },
    /// Put the staged changes into the last commit, which was `expect`
    /// when the question was asked.
    Fixup {
        expect: String,
    },
    /// Delete `full_ref` on `remote`; `object` is what it holds, kept for
    /// the undo; `label` is "branch x" / "tag v1" for the messages.
    DeleteOnRemote {
        remote: String,
        full_ref: String,
        object: String,
        label: String,
    },
    /// Soft reset of the current branch to a commit (DANGER).
    ResetSoft(crate::app::features::reset::PendingReset),
    /// Reflog view: move `branch`, while it is still at `before`, to
    /// `target`, keeping uncommitted changes (DANGER).
    PutBack {
        branch: String,
        before: String,
        target: String,
    },
    /// Pull (`F`) on a branch that tracks nothing: make it track
    /// `upstream`, then pull.
    TrackAndPull {
        branch: String,
        upstream: String,
    },
    /// `M`: a rebase of commits that are on the remote (DANGER).
    Integrate(crate::app::features::pull::Integrate),
    /// Delete the commit `hash` from the current branch: a rebase from it
    /// that picks `todo` (the commits above it, oldest first).
    DeleteCommit {
        hash: String,
        todo: Vec<String>,
    },
    /// Put what is staged into the commit `hash`; `head` was the last
    /// commit when the question was asked.
    PutInto {
        hash: String,
        head: String,
    },
    /// Cherry-pick the commit `hash` into `branch`, the checked-out one
    /// when the question was asked — or revert it there.
    Pick {
        operation: crate::git::Operation,
        branch: String,
        hash: String,
    },
    /// Staging: make the nested repository at `path` a submodule cloned
    /// from `url`.
    SubmoduleAdd {
        path: String,
        url: String,
    },
    /// Staging: take back submodules that are added and not committed;
    /// `unstage_all`: unstage everything else with them (`A`).
    SubmoduleTakeBack {
        paths: Vec<String>,
        unstage_all: bool,
    },
    /// Staging: throw away the unstaged changes of `paths` (DANGER).
    Discard {
        paths: Vec<String>,
    },
    /// Staging: throw away one hunk of `file`, or the picked lines of it
    /// (DANGER). The fields are those of `StagingWork::Hunk`.
    DiscardPart {
        file: crate::git::FileStatus,
        lines: Vec<String>,
        number: usize,
        picked: Option<std::ops::Range<usize>>,
    },
    /// Staging: delete the untracked rows `paths` (DANGER). `keep`:
    /// kept for the undo; else deleted for good.
    DeleteUntracked {
        paths: Vec<String>,
        keep: bool,
    },
    /// Repositories view: take the row of `path` off the list.
    ForgetRepo {
        path: String,
    },
}

/// What an option of the choice popup does when accepted.
#[derive(Debug, Clone, PartialEq)]
pub enum ChoiceAction {
    /// Close the popup; nothing happens.
    Cancel,
    /// Pull: stash the uncommitted changes, fast-forward, put them back.
    PullStash {
        branch: String,
        upstream: String,
    },
    /// Pull, or `M`, with both sides having commits: rebase, merge, or
    /// move forward.
    Integrate(crate::app::features::pull::Integrate),
    /// Soft reset: what to do with the uncommitted changes was chosen;
    /// the DANGER confirm follows.
    ResetSoft(crate::app::features::reset::PendingReset),
    /// Quit, with another ghh's session on disk: keep it / save this one.
    QuitKeepSession,
    QuitSaveSession,
    /// Conflict popup of a pull.
    PullContinue,
    PullAbort,
    /// Conflict popup of a cherry-pick or a revert.
    PickContinue,
    PickAbort,
    /// Conflict popup of a move or a delete.
    MoveContinue,
    MoveAbort,
    /// Every conflict popup: the first file in conflict, opened.
    ResolveConflicts,
    /// A file in conflict that has no lines to choose in: this side's
    /// file stays (none, when that side deleted it).
    TakeWholeFile {
        path: String,
        side: git::Side,
    },
    /// A switch, with what to do about uncommitted changes decided.
    Switch(PendingSwitch),
    /// A push whose remote branch has another name than the local one:
    /// where it goes was chosen (`ask_push_other_name`).
    Push(crate::app::features::remote_actions::PushWhat),
    /// The same, into the main branch of the remote: the DANGER confirm
    /// with these lines follows.
    PushIntoMain {
        what: crate::app::features::remote_actions::PushWhat,
        lines: Vec<String>,
    },
    /// `a` in staging with untracked files: what to stage was chosen.
    /// `below`: the folder the list stands in. `untracked`: everything,
    /// else only the changed files git knows.
    StageAll {
        below: Option<String>,
        untracked: bool,
    },
    /// Remote proposal: local branch named by the input, tracking `remote`.
    SwitchNewTracking {
        remote: String,
        hash: String,
    },
    /// New branch named by the input at `start`.
    Create {
        start: String,
        switch: bool,
    },
    /// Rename `old` to the input.
    Rename {
        old: String,
    },
    /// `branch` tracks what the input names; empty = nothing.
    SetUpstream {
        branch: String,
    },
    /// New tag named by the input at `target`; an annotated one asks for
    /// its message next.
    CreateTag {
        target: String,
        annotated: bool,
    },
    /// Second step of an annotated tag: the input is the message.
    TagMessage {
        name: String,
        target: String,
    },
    /// Rename the tag `old` to the input.
    RenameTag {
        old: String,
    },
    /// `W`: stash `what`; the input is the name of the stash, empty =
    /// the one ghh gives it.
    Stash {
        what: StashWhat,
    },
    /// Staging: the URL of the submodule to be made of `path`, picked
    /// from the remotes of that repository (`from` is the remote's name).
    SubmoduleUrl {
        path: String,
        url: String,
        from: String,
    },
    /// The same, with the input as the URL.
    SubmoduleUrlTyped {
        path: String,
    },
    /// Repositories view: the input is the path of a repository to put
    /// on the list; `open`: and to open.
    AddRepo {
        open: bool,
    },
}

/// One answer of the choice popup.
#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceOption {
    pub label: String,
    /// Drawn as DANGER: accepting it can lose something.
    pub danger: bool,
    pub action: ChoiceAction,
    /// What it does: drawn at the bottom of the popup while the cursor is
    /// on it. Empty when the label says it all.
    pub help: Vec<String>,
}

/// Popup with more than two answers, and a name to type for those that
/// need one (`Mode::RefChoice`).
#[derive(Debug, Clone, PartialEq)]
pub struct RefChoice {
    /// Title of the popup. Also tells the name popups apart (`kind_of` in
    /// `input_history.rs` reads "New branch", "New tag", "Rename …").
    pub title: String,
    /// The text above the input and the options.
    pub lines: Vec<String>,
    /// Label and text of the one-line input, when the popup has one.
    pub input: Option<(String, String)>,
    /// Cursor in the input's text, in characters; `open_choice` puts it
    /// at the end.
    pub cursor: usize,
    /// Why the input was not accepted.
    pub error: Option<String>,
    /// The first of `lines` is drawn in yellow: it must not be missed.
    pub warn_first: bool,
    /// The answers, top to bottom, and the one the cursor is on.
    pub options: Vec<ChoiceOption>,
    pub selected: usize,
}

/// An answer that is not DANGER.
pub(crate) fn option(label: impl Into<String>, action: ChoiceAction) -> ChoiceOption {
    ChoiceOption {
        label: label.into(),
        danger: false,
        action,
        help: Vec::new(),
    }
}

/// The first 7 characters of a hash, as shown in messages.
fn short(hash: &str) -> &str {
    &hash[..7.min(hash.len())]
}

/// Cut for the confirm popup (54 characters inside).
fn fit(text: &str) -> String {
    crate::ui::helpers::truncate(text, 52)
}

impl App {
    /// Open the choice popup, the cursor at the end of its input. A walk
    /// through the input history left from another popup is dropped.
    pub(crate) fn open_choice(&mut self, mut choice: RefChoice) {
        choice.cursor = choice.input.as_ref().map_or(0, |(_, text)| text.chars().count());
        self.input_walk = None;
        self.ref_choice = Some(choice);
        self.nav.push(Mode::RefChoice);
    }

    /// Ask with the two-button confirm; `yes`: Yes is the selected answer.
    fn confirm_ref_op(&mut self, op: RefOp, lines: Vec<String>, danger: bool, yes: bool) {
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp { op, lines, danger },
            yes,
        ));
    }

    /// Refused, with the reason, while a rebase or merge is in progress.
    fn refuse_in_progress(&mut self, what: &str) -> bool {
        if let Some(operation) = git::operation_in_progress(&self.repo_path) {
            self.status_message = Some(format!(
                "Cannot {what}: a {operation} is in progress. Finish or abort it first."
            ));
            return true;
        }
        false
    }

    /// After any change of a ref: lists, labels and (when HEAD moved) the
    /// history are read again; `status` is what the status line says.
    pub(crate) fn after_ref_change(&mut self, status: String) {
        if self.refs.is_some() {
            self.reload_refs();
        }
        self.refresh_undo_view();
        // A switch from the staging or the stash view leaves it open: what
        // it lists may have changed (carried files, a stash made on the way).
        // The staging list is read again in the background, by the
        // reading every path below starts.
        let repo = self.repo_path.clone();
        if let Some(staging) = self.staging.as_mut() {
            staging.refreshing = true;
            // Its own line would stand in front of `status`.
            staging.status_msg = None;
        }
        if let Some(stash) = self.stash.as_mut() {
            let _ = stash.reload(&repo);
        }
        // Every change of a ref is a new entry of a reflog.
        self.reload_reflog(None);
        if git::head_commit_hash(&self.repo_path) != self.head_hash {
            // The result of the action outlives the reload it causes.
            self.result_after_reload = Some(status.clone());
            self.reload_history(status);
        } else {
            self.ref_labels = git::load_ref_labels(&self.repo_path);
            self.refresh_working_tree();
            self.status_message = Some(status);
        }
    }

    // ── Switch ───────────────────────────────────────────────────────────

    /// `Enter` in the Refs screen.
    pub(crate) fn switch_to_selected_ref(&mut self) {
        let Some(refs) = self.refs.as_ref() else {
            return;
        };
        let Some(entry) = refs.selected().cloned() else {
            return;
        };
        // A switch nothing was asked about yet.
        let pending = |target| PendingSwitch {
            target,
            hash: entry.hash.clone(),
            detached_ok: false,
            changes: None,
            discard_ok: false,
        };
        match entry.group {
            RefGroup::Local if entry.is_head => {
                self.status_message = Some(format!("Already on {}.", entry.name));
            }
            RefGroup::Local if entry.worktree.is_some() => {
                self.status_message = Some(format!(
                    "{} is checked out in the worktree at {}: switch there.",
                    entry.name,
                    entry.worktree.as_deref().unwrap_or("")
                ));
            }
            RefGroup::Local => self.continue_switch(pending(SwitchTarget::Branch(entry.name))),
            RefGroup::Tag => self.continue_switch(pending(SwitchTarget::Detached {
                name: entry.name,
                rev: entry.full_name,
            })),
            // A remote branch: the local branch that tracks it is what is
            // switched to; without one, a local branch is proposed.
            RefGroup::Remote => match refs.tracking_local(&entry.name).cloned() {
                Some(local) if local.is_head => {
                    self.status_message =
                        Some(format!("Already on {}, which tracks it.", local.name));
                }
                Some(local) => self.continue_switch(PendingSwitch {
                    target: SwitchTarget::Branch(local.name),
                    hash: local.hash,
                    detached_ok: false,
                    changes: None,
                    discard_ok: false,
                }),
                None => self.propose_local_branch(&entry.name, &entry.full_name, &entry.hash),
            },
        }
    }

    /// A remote branch nobody tracks: propose the local branch for it.
    fn propose_local_branch(&mut self, remote: &str, full_name: &str, hash: &str) {
        // origin/feature/x -> feature/x; taken names get -2, -3, …
        let base = remote.split_once('/').map_or(remote, |(_, rest)| rest);
        let free = |name: &str| git::branch_name_problem(&self.repo_path, name).is_none();
        let name = std::iter::once(base.to_string())
            .chain((2..100).map(|n| format!("{base}-{n}")))
            .find(|name| free(name))
            .unwrap_or_else(|| base.to_string());
        let mut lines = vec!["No local branch tracks it yet.".to_string()];
        if name != base {
            lines.push(format!("{base} exists and tracks something else."));
        }
        self.open_choice(RefChoice {
            title: format!("Check out {remote}"),
            lines,
            input: Some(("Local branch".into(), name)),
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option(
                    format!("Create it, tracking {remote}, and switch"),
                    ChoiceAction::SwitchNewTracking {
                        remote: remote.to_string(),
                        hash: hash.to_string(),
                    },
                ),
                option(
                    "Check out detached (no branch)",
                    ChoiceAction::Switch(PendingSwitch {
                        target: SwitchTarget::Detached {
                            name: remote.to_string(),
                            rev: full_name.to_string(),
                        },
                        hash: hash.to_string(),
                        detached_ok: false,
                        changes: None,
                        discard_ok: false,
                    }),
                ),
                option("Cancel", ChoiceAction::Cancel),
            ],
            selected: 0,
        });
    }

    /// `-`: back to the branch checked out before this one.
    pub(crate) fn switch_to_previous_branch(&mut self) {
        let current = git::current_branch(&self.repo_path);
        let previous = git::checkout_history(&self.repo_path)
            .into_iter()
            .filter(|name| Some(name) != current.as_ref())
            .find_map(|name| {
                git::ref_hash(&self.repo_path, &format!("refs/heads/{name}"))
                    .map(|hash| (name, hash))
            });
        match previous {
            Some((name, hash)) => self.continue_switch(PendingSwitch {
                target: SwitchTarget::Branch(name),
                hash,
                detached_ok: false,
                changes: None,
                discard_ok: false,
            }),
            None => self.status_message = Some("No previous branch to go back to.".into()),
        }
    }

    /// Ask what is still open, in order; switch when nothing is.
    pub(crate) fn continue_switch(&mut self, mut pending: PendingSwitch) {
        if self.refuse_in_progress("switch") {
            return;
        }
        let label = pending.target.label().to_string();
        // The list may be old: the target must still be at the commit the
        // user saw.
        if git::ref_hash(&self.repo_path, &pending.target.rev()).as_deref() != Some(&pending.hash) {
            self.after_ref_change(format!(
                "{label} changed since the list was read. Nothing done; list reloaded."
            ));
            return;
        }
        if matches!(pending.target, SwitchTarget::Detached { .. }) && !pending.detached_ok {
            let lines = vec![
                fit(&format!("Check out {label}, detached?")),
                "HEAD will be on no branch: commits made there".into(),
                "belong to no branch until you create one.".into(),
            ];
            // Marked as answered: a Yes comes back here and goes on.
            pending.detached_ok = true;
            self.confirm_ref_op(RefOp::Switch(pending), lines, false, true);
            return;
        }
        if pending.changes.is_none() {
            let files = git::load_status(&self.repo_path).unwrap_or_default();
            if !files.is_empty() {
                self.ask_about_changes(pending, &files);
                return;
            }
            // Clean tree: nothing to carry, nothing asked.
            pending.changes = Some(Changes::Carry);
        }
        if pending.changes == Some(Changes::Discard) && !pending.discard_ok {
            let lines = vec![
                fit(&format!("Discard your changes and switch to {label}?")),
                "Staged and unstaged changes are thrown away.".into(),
                "Untracked files stay. U can bring them back.".into(),
            ];
            // Marked as answered: a Yes comes back here and goes on.
            pending.discard_ok = true;
            self.confirm_ref_op(RefOp::Switch(pending), lines, true, false);
            return;
        }
        self.execute_switch(pending);
    }

    /// The working tree is not clean: stash, take along or discard. Each
    /// answer comes back to `continue_switch` with the decision set.
    fn ask_about_changes(&mut self, pending: PendingSwitch, files: &[git::FileStatus]) {
        let count =
            |state: git::StageState| files.iter().filter(|f| f.stage_state == state).count();
        let parts: Vec<String> = [
            (count(git::StageState::Staged), "staged"),
            (count(git::StageState::Unstaged), "unstaged"),
            (count(git::StageState::Untracked), "untracked"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
        let with = |changes| {
            ChoiceAction::Switch(PendingSwitch {
                changes: Some(changes),
                ..pending.clone()
            })
        };
        self.open_choice(RefChoice {
            title: format!("Switch to {}", pending.target.label()),
            lines: vec![format!(
                "You have uncommitted changes: {}.",
                parts.join(", ")
            )],
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option(
                    "Stash them, switch        (kept in the stash list)",
                    with(Changes::Stash),
                ),
                option(
                    "Take them along           (git refuses if they clash)",
                    with(Changes::Carry),
                ),
                ChoiceOption {
                    label: "Discard them and switch   DANGER: changes are lost".into(),
                    danger: true,
                    action: with(Changes::Discard),
                    help: Vec::new(),
                },
                option("Cancel", ChoiceAction::Cancel),
            ],
            selected: 0,
        });
    }

    /// Every question is answered: set the changes aside as decided, switch,
    /// record the undo. A switch git refuses changes nothing: what was
    /// stashed for it is put back.
    fn execute_switch(&mut self, pending: PendingSwitch) {
        let repo = self.repo_path.clone();
        let label = pending.target.label().to_string();
        let from_branch = git::current_branch(&repo);
        // Where the undo goes back to: the branch, or the commit of a
        // detached HEAD.
        let Some(from) = from_branch.clone().or_else(|| git::head_commit_hash(&repo)) else {
            self.status_message = Some("Cannot switch: no commit is checked out.".into());
            return;
        };
        // A stash of the changes (they come back with the undo), or a snapshot
        // of what is discarded (kept only so the undo can restore it).
        let (mut stash, mut snapshot) = (None, None);
        let prepared = match pending.changes {
            Some(Changes::Stash) => {
                git::stash_all(&repo, &format!("ghh: before switch to {label}"))
                    .map(|hash| stash = hash)
            }
            Some(Changes::Discard) => git::snapshot_changes(&repo).map(|hash| snapshot = hash),
            _ => Ok(()),
        };
        if let Err(e) = prepared {
            self.status_message = Some(format!("Nothing changed: {e}"));
            return;
        }
        let discard = pending.changes == Some(Changes::Discard);
        let switched = match &pending.target {
            SwitchTarget::Branch(name) => git::switch_branch(&repo, name, discard),
            SwitchTarget::Detached { rev, .. } => git::switch_detached(&repo, rev, discard),
            SwitchTarget::NewTracking { name, remote } => {
                git::switch_new_tracking(&repo, name, remote, discard)
            }
        };
        if let Err(e) = switched {
            // What ghh stashed for this switch goes back where it was.
            let restored = match &stash {
                Some(hash) => match git::stash_pop_hash(&repo, hash) {
                    Ok(()) => " Your changes are back in place.".to_string(),
                    Err(pop) => format!(" Your changes are in the stash (S): {pop}"),
                },
                None => String::new(),
            };
            self.status_message = Some(format!("Nothing changed: {e}{restored}"));
            self.refresh_working_tree();
            return;
        }
        // What the undo entry names as the place switched to.
        let to = match &pending.target {
            SwitchTarget::Detached { .. } => pending.hash.clone(),
            other => other.label().to_string(),
        };
        // Two entries, the switch last: U goes back first, and a second U
        // deletes the branch that was created.
        if let SwitchTarget::NewTracking { name, .. } = &pending.target {
            self.undo.record(
                &repo,
                UndoAction::BranchCreated {
                    name: name.clone(),
                    hash: pending.hash.clone(),
                },
            );
        }
        let stashed = stash.is_some();
        self.undo.record(
            &repo,
            UndoAction::Switched {
                from: from.clone(),
                from_detached: from_branch.is_none(),
                to,
                stash,
                snapshot,
            },
        );
        let mut status = match &pending.target {
            SwitchTarget::Detached { .. } => {
                format!("Detached at {label} ({}).", short(&pending.hash))
            }
            SwitchTarget::NewTracking { remote, .. } => {
                format!("On new branch {label}, tracking {remote}.")
            }
            SwitchTarget::Branch(_) => format!("On {label}."),
        };
        if let Some(previous) = &from_branch {
            status.push_str(&format!(" Previous: {previous} (-)."));
        }
        if stashed {
            status.push_str(" Your changes are in the stash (S).");
        }
        status.push_str(" U: undo");
        self.after_ref_change(status);
    }

    // ── Create, rename, upstream ─────────────────────────────────────────

    /// `B` in the Refs screen: new branch at the selected ref.
    pub(crate) fn ask_new_branch(&mut self) {
        if let Some(entry) = self.refs.as_ref().and_then(|refs| refs.selected()).cloned() {
            self.ask_new_branch_at(
                format!("{} ({})", entry.name, short(&entry.hash)),
                entry.full_name,
            );
        }
    }

    /// `B` / `T` in the commit list, and its context menu: a new branch or
    /// a new tag at the selected commit.
    pub(crate) fn ask_new_ref_at_selected_commit(&mut self, tag: bool) {
        let Some(commit) = self.selected_commit() else {
            return;
        };
        let (place, start) = (
            format!("{} \"{}\"", commit.short_hash(), fit(&commit.message)),
            commit.hash.clone(),
        );
        if tag {
            self.ask_new_tag_at(place, start);
        } else {
            self.ask_new_branch_at(place, start);
        }
    }

    /// The "New branch" popup. `place` is how the popup names the starting
    /// point, `start` the ref or hash the branch is created at.
    pub(crate) fn ask_new_branch_at(&mut self, place: String, start: String) {
        self.open_choice(RefChoice {
            title: "New branch".into(),
            lines: vec![fit(&format!("At {place}."))],
            input: Some(("Name".into(), String::new())),
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option(
                    "Create",
                    ChoiceAction::Create {
                        start: start.clone(),
                        switch: false,
                    },
                ),
                option(
                    "Create and switch to it",
                    ChoiceAction::Create {
                        start,
                        switch: true,
                    },
                ),
                option("Cancel", ChoiceAction::Cancel),
            ],
            selected: 0,
        });
    }

    /// `T` in the Refs screen: new tag at the selected ref.
    pub(crate) fn ask_new_tag(&mut self) {
        if let Some(entry) = self.refs.as_ref().and_then(|refs| refs.selected()).cloned() {
            self.ask_new_tag_at(
                format!("{} ({})", entry.name, short(&entry.hash)),
                entry.full_name,
            );
        }
    }

    /// The "New tag" popup: lightweight, or annotated with a message asked
    /// for next. `place` is how the popup names `target`.
    pub(crate) fn ask_new_tag_at(&mut self, place: String, target: String) {
        let create = |annotated| ChoiceAction::CreateTag {
            target: target.clone(),
            annotated,
        };
        self.open_choice(RefChoice {
            title: "New tag".into(),
            lines: vec![fit(&format!("At {place}."))],
            input: Some(("Name".into(), String::new())),
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option("Create lightweight tag", create(false)),
                option("Create annotated tag (asks for a message)", create(true)),
                option("Cancel", ChoiceAction::Cancel),
            ],
            selected: 0,
        });
    }

    /// `R`: rename the selected local branch or tag.
    pub(crate) fn ask_rename_branch(&mut self) {
        let Some(entry) = self.refs.as_ref().and_then(|refs| refs.selected()).cloned() else {
            return;
        };
        if entry.group == RefGroup::Tag {
            self.open_choice(RefChoice {
                title: format!("Rename tag {}", entry.name),
                lines: vec!["Local only: a pushed tag keeps its name on the remote.".into()],
                input: Some(("New name".into(), entry.name.clone())),
                cursor: 0,
                error: None,
                warn_first: false,
                options: vec![
                    option("Rename", ChoiceAction::RenameTag { old: entry.name }),
                    option("Cancel", ChoiceAction::Cancel),
                ],
                selected: 0,
            });
            return;
        }
        if entry.group != RefGroup::Local {
            self.status_message = Some("A remote branch cannot be renamed here.".into());
            return;
        }
        let mut lines = Vec::new();
        if let Some(upstream) = entry.upstream.as_ref().filter(|_| !entry.upstream_gone) {
            lines.push(format!("{upstream} keeps its name on the remote."));
        }
        self.open_choice(RefChoice {
            title: format!("Rename branch {}", entry.name),
            lines,
            input: Some(("New name".into(), entry.name.clone())),
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option("Rename", ChoiceAction::Rename { old: entry.name }),
                option("Cancel", ChoiceAction::Cancel),
            ],
            selected: 0,
        });
    }

    /// `^`: what the selected local branch tracks.
    pub(crate) fn ask_upstream(&mut self) {
        let Some(entry) = self.refs.as_ref().and_then(|refs| refs.selected()).cloned() else {
            return;
        };
        if entry.group != RefGroup::Local {
            self.status_message = Some("Only a local branch has an upstream.".into());
            return;
        }
        // The input starts with what it tracks now, or the branch of the same
        // name on origin.
        let proposal = entry
            .upstream
            .clone()
            .unwrap_or_else(|| format!("origin/{}", entry.name));
        self.open_choice(RefChoice {
            title: format!("Upstream of {}", entry.name),
            lines: vec![
                match &entry.upstream {
                    Some(upstream) => format!("Tracks {upstream} now."),
                    None => "Tracks nothing now.".into(),
                },
                "A remote branch, like origin/main. Empty: track nothing.".into(),
            ],
            input: Some(("Track".into(), proposal)),
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option("Set", ChoiceAction::SetUpstream { branch: entry.name }),
                option("Cancel", ChoiceAction::Cancel),
            ],
            selected: 0,
        });
    }

    // ── Delete ───────────────────────────────────────────────────────────

    /// `d`: delete the selected local branch or tag, after the confirm that
    /// fits what would be lost. A branch whose commits are nowhere else,
    /// and the main branch, ask as DANGER.
    pub(crate) fn ask_delete_branch(&mut self) {
        let Some(refs) = self.refs.as_ref() else {
            return;
        };
        let Some(entry) = refs.selected().cloned() else {
            return;
        };
        let is_main = refs.main.as_deref() == Some(entry.full_name.as_str());
        if entry.group == RefGroup::Tag {
            let Some(object) = git::tag_object(&self.repo_path, &entry.name) else {
                self.after_ref_change(format!("Tag {} is gone; list reloaded.", entry.name));
                return;
            };
            let lines = vec![
                fit(&format!("Delete tag {}?", entry.name)),
                fit(&format!("At {} \"{}\"", short(&entry.hash), entry.subject)),
                "Local only: a pushed tag stays on the remote.".into(),
            ];
            // Not DANGER (U brings it back), but No is the default.
            self.confirm_ref_op(
                RefOp::DeleteTag {
                    name: entry.name,
                    object,
                },
                lines,
                false,
                false,
            );
            return;
        }
        if entry.group != RefGroup::Local {
            self.status_message =
                Some("d deletes local branches and tags; X deletes this one on the remote.".into());
            return;
        }
        if entry.is_head {
            self.status_message = Some(format!(
                "{} is checked out: switch to another branch first.",
                entry.name
            ));
            return;
        }
        if let Some(path) = &entry.worktree {
            self.status_message = Some(format!(
                "{} is checked out in the worktree at {path}: it cannot be deleted from here.",
                entry.name
            ));
            return;
        }
        if self.refuse_in_progress("delete a branch") {
            return;
        }
        let only_here = match git::commits_only_on(&self.repo_path, &entry.name) {
            Ok(count) => count,
            Err(e) => {
                self.status_message = Some(format!("Cannot check {}: {e}", entry.name));
                return;
            }
        };
        let mut lines = vec![fit(&format!("Delete branch {}?", entry.name))];
        if is_main {
            lines.push("This is the main branch.".into());
        }
        if only_here > 0 {
            lines.push(format!(
                "{only_here} commit{} exist{} only on it: unreachable after.",
                if only_here == 1 { "" } else { "s" },
                if only_here == 1 { "s" } else { "" },
            ));
        } else {
            lines.push("Its commits are on other branches or tags too.".into());
        }
        lines.push(fit(&format!(
            "Tip: {} \"{}\"",
            short(&entry.hash),
            entry.subject
        )));
        let danger = only_here > 0 || is_main;
        self.confirm_ref_op(
            RefOp::Delete {
                name: entry.name,
                hash: entry.hash,
            },
            lines,
            danger,
            !danger,
        );
    }

    /// The delete confirm was answered Yes. Nothing is deleted when the
    /// branch moved since the list was read.
    fn execute_delete_branch(&mut self, name: String, hash: String) {
        let repo = self.repo_path.clone();
        if git::ref_hash(&repo, &format!("refs/heads/{name}")).as_deref() != Some(&hash) {
            self.after_ref_change(format!(
                "{name} changed since the list was read. Nothing deleted; list reloaded."
            ));
            return;
        }
        // Read before the delete: the undo sets it again.
        let upstream = git::upstream_of(&repo, &name);
        match git::delete_branch(&repo, &name) {
            Ok(()) => {
                tracing::info!(
                    "deleted branch {name} (was {hash}); manual undo: git branch {name} {hash}"
                );
                self.undo.record(
                    &repo,
                    UndoAction::BranchDeleted {
                        name: name.clone(),
                        hash: hash.clone(),
                        upstream: upstream.clone(),
                    },
                );
                let remote = match upstream {
                    Some(upstream) => format!(" {upstream} still exists."),
                    None => String::new(),
                };
                self.after_ref_change(format!(
                    "Deleted branch {name} (was {}).{remote} U: undo",
                    short(&hash)
                ));
            }
            Err(e) => self.status_message = Some(format!("Nothing deleted: {e}")),
        }
    }

    // ── Popups ───────────────────────────────────────────────────────────

    /// The confirm popup was answered Yes: carry out what waited behind it.
    pub(crate) fn execute_ref_op(&mut self, op: RefOp) {
        match op {
            RefOp::Switch(pending) => self.continue_switch(pending),
            RefOp::Delete { name, hash } => self.execute_delete_branch(name, hash),
            RefOp::DeleteTag { name, object } => self.execute_delete_tag(name, object),
            RefOp::Undo { id } => self.execute_undo(&id),
            RefOp::Forget { id } => self.forget_undo_entry(&id),
            RefOp::ForgetAll => self.forget_all_undo_entries(),
            RefOp::Push(what) => self.execute_push(what),
            RefOp::ForcePush {
                remote,
                full_ref,
                source,
                expect,
                label,
            } => self.execute_force_push(remote, full_ref, source, expect, label),
            RefOp::Fixup { expect } => self.execute_fixup(expect),
            RefOp::PutInto { hash, head } => self.execute_put_into(hash, head),
            RefOp::Integrate(job) => self.integrate(job),
            RefOp::TrackAndPull { branch, upstream } => self.track_and_pull(branch, upstream),
            RefOp::Pick { operation, branch, hash } => self.execute_pick(operation, branch, hash),
            RefOp::DeleteCommit { hash, todo } => self.execute_delete_commit(hash, todo),
            RefOp::SubmoduleAdd { path, url } => self.execute_submodule_add(path, url),
            RefOp::SubmoduleTakeBack { paths, unstage_all } => {
                self.execute_submodule_take_back(paths, unstage_all)
            }
            RefOp::Discard { paths } => self.execute_discard(paths),
            RefOp::DiscardPart { file, lines, number, picked } => self.execute_discard_part(file, lines, number, picked),
            RefOp::DeleteUntracked { paths, keep } => self.execute_delete_untracked(paths, keep),
            RefOp::ForgetRepo { path } => self.forget_repo(&path),
            RefOp::ResetSoft(pending) => self.execute_reset_soft(pending),
            RefOp::PutBack { branch, before, target } => self.execute_put_back(branch, before, target),
            RefOp::DeleteOnRemote {
                remote,
                full_ref,
                object,
                label,
            } => self.execute_delete_on_remote(remote, full_ref, object, label),
        }
    }

    /// Keys of the choice popup. `true`: quit ghh.
    pub(crate) fn handle_ref_choice(&mut self, key: KeyEvent) -> bool {
        // Tab completes what is typed from the history, when there is
        // something to complete; else it moves between the options.
        if key.code == KeyCode::Tab && self.complete_choice() {
            return false;
        }
        let Some(choice) = self.ref_choice.as_mut() else {
            self.nav.pop();
            return false;
        };
        let last = choice.options.len().saturating_sub(1);
        // With an input, letters are text: j / k do not move the options.
        let typing = choice.input.is_some();
        // The input has a history (a branch or tag name, a tag message).
        let history = crate::app::features::input_history::kind_of(choice).is_some();
        match key.code {
            // Ctrl+C copies what is selected in the input and quits when
            // nothing is; Ctrl+X cuts it (with a candidate of the history
            // in the input it forgets that candidate, as before).
            KeyCode::Char('c') | KeyCode::Char('x')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && (key.code == KeyCode::Char('c') || self.input_walk.is_none())
                    && crate::app::editor::line::selection(
                        choice.input.as_ref().map_or("", |(_, text)| text),
                        choice.cursor,
                        self.input_anchor,
                    )
                    .is_some() =>
            {
                let taken = choice.input.as_mut().and_then(|(_, text)| {
                    crate::app::editor::line::copy_key(text, &mut choice.cursor, &mut self.input_anchor, key)
                });
                if key.code == KeyCode::Char('x') {
                    choice.error = None;
                    self.refresh_path_offer();
                }
                if let Some(Some(text)) = taken {
                    self.report_copy(&text, false);
                }
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            // A candidate of the history is in the input: back to what
            // was typed first.
            KeyCode::Esc if self.input_walk.is_some() => {
                if let Some(walk) = self.input_walk.take()
                    && let Some((_, text)) = choice.input.as_mut()
                {
                    *text = walk.draft;
                    choice.cursor = text.chars().count();
                }
            }
            KeyCode::Esc => self.close_choice(),
            KeyCode::Char('x') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.forget_walked_choice()
            }
            // In an input that has a history the arrows walk it; the
            // options keep Tab and take Ctrl with the arrows.
            KeyCode::Up | KeyCode::Down
                if history && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.walk_choice(key.code == KeyCode::Up)
            }
            KeyCode::Down | KeyCode::Tab => choice.selected = (choice.selected + 1).min(last),
            KeyCode::Up | KeyCode::BackTab => choice.selected = choice.selected.saturating_sub(1),
            KeyCode::Char('j') if !typing => choice.selected = (choice.selected + 1).min(last),
            KeyCode::Char('k') if !typing => choice.selected = choice.selected.saturating_sub(1),
            KeyCode::Enter => {
                // What is accepted is remembered — when the popup took it
                // (it is gone, or another one follows), not when it said no.
                let asked = crate::app::features::input_history::kind_of(choice)
                    .zip(choice.input.as_ref().map(|(_, text)| text.trim().to_string()))
                    .filter(|_| {
                        (choice.options.get(choice.selected))
                            .is_some_and(|option| option.action != ChoiceAction::Cancel)
                    });
                let title = choice.title.clone();
                self.accept_choice();
                // Still the same popup: the name was refused, nothing to remember.
                let taken = self.ref_choice.as_ref().is_none_or(|open| open.title != title);
                if taken {
                    self.input_walk = None;
                    if let Some((kind, text)) = asked {
                        self.input_history.add(kind, &text);
                    }
                }
            }
            // The rest edits the name: arrows, Home, End, Delete, typing.
            _ => {
                if let Some((_, text)) = choice.input.as_mut()
                    && edit_line_selecting(text, &mut choice.cursor, &mut self.input_anchor, key)
                        == LineEdit::Changed
                {
                    choice.error = None;
                    // Typed over a candidate: a draft of its own again.
                    self.input_walk = None;
                    self.refresh_path_offer();
                }
            }
        }
        false
    }

    /// Close the popup; nothing is done.
    fn close_choice(&mut self) {
        self.input_walk = None;
        self.ref_choice = None;
        self.nav.pop();
    }

    /// Run the selected option. A name git does not take keeps the popup
    /// open with the reason under the input.
    fn accept_choice(&mut self) {
        let Some(choice) = self.ref_choice.clone() else {
            return;
        };
        let Some(chosen) = choice.options.get(choice.selected) else {
            return;
        };
        let text = choice
            .input
            .as_ref()
            .map(|(_, text)| text.trim().to_string())
            .unwrap_or_default();
        let repo = self.repo_path.clone();
        // Keeps the popup open and says why under the input.
        let reject = |app: &mut App, reason: String| {
            if let Some(choice) = app.ref_choice.as_mut() {
                choice.error = Some(reason);
            }
        };
        match chosen.action.clone() {
            ChoiceAction::Cancel => self.close_choice(),
            ChoiceAction::AddRepo { open } => match self.add_repo(&text) {
                Err(reason) => reject(self, reason),
                Ok(root) => {
                    self.close_choice();
                    if open {
                        self.request_switch(&root);
                    }
                }
            },
            ChoiceAction::PullStash { branch, upstream } => {
                self.close_choice();
                self.fast_forward_pull(branch, upstream, true);
            }
            ChoiceAction::Integrate(job) => {
                self.close_choice();
                self.start_integrate(job);
            }
            ChoiceAction::Push(what) => {
                self.close_choice();
                self.execute_push(what);
            }
            ChoiceAction::StageAll { below, untracked } => {
                use crate::app::features::staging::StagingWork;
                self.close_choice();
                self.start_staging_job(match untracked {
                    true => StagingWork::StageAll(below),
                    false => StagingWork::StageTracked(below),
                });
            }
            ChoiceAction::PushIntoMain { what, lines } => {
                self.close_choice();
                self.confirm_ref_op(RefOp::Push(what), lines, true, false);
            }
            ChoiceAction::ResetSoft(pending) => {
                self.close_choice();
                self.confirm_reset_soft(pending);
            }
            ChoiceAction::QuitKeepSession => {
                self.close_choice();
                self.quit_with_session_answer(false);
            }
            ChoiceAction::QuitSaveSession => {
                self.close_choice();
                self.quit_with_session_answer(true);
            }
            ChoiceAction::PullContinue => {
                self.close_choice();
                self.continue_pull();
            }
            ChoiceAction::PullAbort => {
                self.close_choice();
                self.abort_pull();
            }
            ChoiceAction::MoveContinue => {
                self.close_choice();
                self.resolve_move_conflict(true);
            }
            ChoiceAction::MoveAbort => {
                self.close_choice();
                self.resolve_move_conflict(false);
            }
            ChoiceAction::ResolveConflicts => {
                self.close_choice();
                self.resolve_conflicts();
            }
            ChoiceAction::TakeWholeFile { path, side } => {
                self.close_choice();
                self.take_whole_file(&path, side);
            }
            ChoiceAction::PickContinue => {
                self.close_choice();
                self.continue_pick();
            }
            ChoiceAction::PickAbort => {
                self.close_choice();
                self.abort_pick();
            }
            ChoiceAction::Switch(pending) => {
                self.close_choice();
                self.continue_switch(pending);
            }
            ChoiceAction::SwitchNewTracking { remote, hash } => {
                if let Some(problem) = git::branch_name_problem(&repo, &text) {
                    return reject(self, problem);
                }
                self.close_choice();
                self.continue_switch(PendingSwitch {
                    target: SwitchTarget::NewTracking { name: text, remote },
                    hash,
                    detached_ok: false,
                    changes: None,
                    discard_ok: false,
                });
            }
            ChoiceAction::Create { start, switch } => {
                if let Some(problem) = git::branch_name_problem(&repo, &text) {
                    return reject(self, problem);
                }
                let Some(hash) = git::ref_hash(&repo, &start) else {
                    return reject(self, "The starting point is gone.".into());
                };
                if let Err(e) = git::create_branch(&repo, &text, &start) {
                    return reject(self, e.to_string());
                }
                self.close_choice();
                self.undo.record(
                    &repo,
                    UndoAction::BranchCreated {
                        name: text.clone(),
                        hash: hash.clone(),
                    },
                );
                self.after_ref_change(format!(
                    "Created branch {text} at {}. U: undo",
                    short(&hash)
                ));
                // "Create and switch": the usual switch, questions included.
                if switch {
                    self.continue_switch(PendingSwitch {
                        target: SwitchTarget::Branch(text),
                        hash,
                        detached_ok: false,
                        changes: None,
                        discard_ok: false,
                    });
                }
            }
            ChoiceAction::Rename { old } => {
                // The same name: nothing to rename.
                if text == old {
                    return self.close_choice();
                }
                if let Some(problem) = git::branch_name_problem(&repo, &text) {
                    return reject(self, problem);
                }
                if let Err(e) = git::rename_branch(&repo, &old, &text) {
                    return reject(self, e.to_string());
                }
                pins::renamed(&repo, &format!("refs/heads/{old}"), &format!("refs/heads/{text}"));
                self.close_choice();
                self.undo.record(
                    &repo,
                    UndoAction::BranchRenamed {
                        old: old.clone(),
                        new: text.clone(),
                    },
                );
                self.after_ref_change(format!("Renamed {old} to {text}. U: undo"));
            }
            ChoiceAction::SetUpstream { branch } => {
                let before = git::upstream_of(&repo, &branch);
                let after = (!text.is_empty()).then(|| text.clone());
                // Tracks that already: nothing to set.
                if after == before {
                    return self.close_choice();
                }
                if let Some(upstream) = &after
                    && git::ref_hash(&repo, &format!("refs/remotes/{upstream}")).is_none()
                {
                    return reject(self, format!("No remote branch {upstream}."));
                }
                if let Err(e) = git::set_upstream(&repo, &branch, after.as_deref()) {
                    return reject(self, e.to_string());
                }
                self.close_choice();
                let status = match &after {
                    Some(upstream) => format!("{branch} tracks {upstream}. U: undo"),
                    None => format!("{branch} tracks nothing. U: undo"),
                };
                self.undo.record(
                    &repo,
                    UndoAction::UpstreamSet {
                        branch,
                        before,
                        after,
                    },
                );
                self.after_ref_change(status);
            }
            ChoiceAction::CreateTag { target, annotated } => {
                if let Some(problem) = git::tag_name_problem(&repo, &text) {
                    return reject(self, problem);
                }
                self.close_choice();
                if annotated {
                    self.open_choice(RefChoice {
                        title: format!("Annotated tag {text}"),
                        lines: vec!["One line; it is shown in the tag list.".into()],
                        input: Some(("Message".into(), String::new())),
                        cursor: 0,
                        error: None,
                        warn_first: false,
                        options: vec![
                            option("Create", ChoiceAction::TagMessage { name: text, target }),
                            option("Cancel", ChoiceAction::Cancel),
                        ],
                        selected: 0,
                    });
                } else {
                    self.create_tag(&text, &target, None);
                }
            }
            ChoiceAction::TagMessage { name, target } => {
                if text.is_empty() {
                    return reject(self, "An annotated tag needs a message.".into());
                }
                self.close_choice();
                self.create_tag(&name, &target, Some(&text));
            }
            ChoiceAction::RenameTag { old } => {
                if text == old {
                    return self.close_choice();
                }
                if let Some(problem) = git::tag_name_problem(&repo, &text) {
                    return reject(self, problem);
                }
                if let Err(e) = crate::app::features::undo::rename_tag(&repo, &old, &text) {
                    return reject(self, e.to_string());
                }
                self.close_choice();
                self.undo.record(
                    &repo,
                    UndoAction::TagRenamed {
                        old: old.clone(),
                        new: text.clone(),
                    },
                );
                self.after_ref_change(format!("Renamed tag {old} to {text}. U: undo"));
            }
            ChoiceAction::Stash { what } => {
                self.close_choice();
                self.execute_stash(&text, what);
            }
            ChoiceAction::SubmoduleUrl { path, url, from } => {
                self.close_choice();
                self.submodule_url_chosen(&path, url, format!("{from} of {path}/"));
            }
            ChoiceAction::SubmoduleUrlTyped { path } => {
                if let Some(problem) = git::submodule_url_problem(&text) {
                    return reject(self, problem);
                }
                self.close_choice();
                self.submodule_url_chosen(&path, text, "typed".into());
            }
        }
    }

    /// Create the tag and record it for undo. `message`: an annotated tag
    /// with this message; `None`: a lightweight one.
    fn create_tag(&mut self, name: &str, target: &str, message: Option<&str>) {
        let repo = self.repo_path.clone();
        match git::create_tag(&repo, name, target, message) {
            Ok(()) => {
                if let Some(object) = git::tag_object(&repo, name) {
                    self.undo.record(
                        &repo,
                        UndoAction::TagCreated {
                            name: name.to_string(),
                            object,
                        },
                    );
                }
                self.after_ref_change(format!("Created tag {name}. U: undo"));
            }
            Err(e) => self.status_message = Some(format!("No tag created: {e}")),
        }
    }

    /// The delete confirm of a tag was answered Yes. Nothing is deleted when
    /// the tag holds something else than when the list was read.
    fn execute_delete_tag(&mut self, name: String, object: String) {
        let repo = self.repo_path.clone();
        if git::tag_object(&repo, &name).as_deref() != Some(&object) {
            self.after_ref_change(format!(
                "Tag {name} changed since the list was read. Nothing deleted."
            ));
            return;
        }
        match git::delete_tag(&repo, &name) {
            Ok(()) => {
                tracing::info!("deleted tag {name} (was {object})");
                self.undo.record(
                    &repo,
                    UndoAction::TagDeleted {
                        name: name.clone(),
                        object,
                    },
                );
                self.after_ref_change(format!("Deleted tag {name}. U: undo"));
            }
            Err(e) => self.status_message = Some(format!("Nothing deleted: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};
    use std::path::Path;

    /// The Refs screen open on the test repository (main checked out;
    /// topic: 2 own commits, 1 unpushed; done: merged; tags v1, v2).
    fn app(name: &str) -> (App, std::path::PathBuf) {
        let dir = repo(name);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_refs(RefGroup::Local);
        (app, dir)
    }

    /// In the commit list `B` asks for the name of a branch at the
    /// selected commit and `T` for a tag's — the popups of the `.` menu —
    /// and the branch is made there. Nothing on the row of uncommitted
    /// changes.
    #[test]
    fn b_and_t_make_a_branch_and_a_tag_at_the_selected_commit() {
        let (mut app, dir) = app("keys-b-t");
        press(&mut app, KeyCode::Char('1'));
        let commits = git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        // An older commit, not the tip.
        let at = app.commits.iter().position(|c| c.message == "root").unwrap();
        app.select_commit_idx(at);
        let root = app.commits[at].hash.clone();
        let title = |app: &App| app.ref_choice.as_ref().map(|choice| choice.title.clone());

        press(&mut app, KeyCode::Char('T'));
        assert!(matches!(app.mode(), Mode::RefChoice));
        assert_eq!(title(&app).as_deref(), Some("New tag"));
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));

        press(&mut app, KeyCode::Char('B'));
        assert_eq!(title(&app).as_deref(), Some("New branch"));
        type_text(&mut app, "from-the-list");
        press(&mut app, KeyCode::Enter);
        let made = git::ref_hash(&dir, "refs/heads/from-the-list");
        // Made at the selected commit (switched to or not: the popup's choice).
        assert_eq!(made.as_deref(), Some(root.as_str()), "{:?}", app.status_message);
        cleanup(&dir);
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    /// Put the cursor on `name` in `group`.
    fn select(app: &mut App, group: RefGroup, name: &str) {
        let refs = app.refs.as_mut().unwrap();
        refs.set_group(group);
        let row = refs
            .rows
            .iter()
            .position(|&index| refs.entries[index].name == name)
            .unwrap_or_else(|| panic!("{name} not listed"));
        let current = refs.list_state.selected().unwrap_or(0);
        refs.select_by(row as isize - current as isize);
    }

    /// The checked-out branch; `None` on a detached HEAD.
    fn on(dir: &Path) -> Option<String> {
        git::current_branch(dir)
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    /// A confirm is open, with this DANGER flag and this answer selected.
    fn confirm_is(app: &App, danger: bool, yes: bool) -> bool {
        matches!(app.mode(), Mode::Confirm(ConfirmAction::RefOp { danger: d, .. }, y)
            if *d == danger && *y == yes)
    }

    #[test]
    fn clean_switch_asks_nothing_and_u_goes_back() {
        let (mut app, dir) = app("act-switch");
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("topic"));
        assert!(matches!(app.mode(), Mode::Refs), "no popup on a clean tree");
        assert!(status(&app).contains("On topic.") && status(&app).contains("U: undo"));

        // Enter on the branch already checked out does nothing.
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        assert!(status(&app).contains("Already on topic"));

        // `-` goes to the branch before, and back again.
        press(&mut app, KeyCode::Char('-'));
        assert_eq!(on(&dir).as_deref(), Some("main"));
        press(&mut app, KeyCode::Char('-'));
        assert_eq!(on(&dir).as_deref(), Some("topic"));

        // u asks first (default Yes), then reverses the last switch.
        press(&mut app, KeyCode::Char('U'));
        assert!(confirm_is(&app, false, true));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert!(status(&app).starts_with("Undone: Back on main"));
        cleanup(&dir);
    }

    /// The name in a popup is edited in place: the cursor starts after the
    /// proposed name and moves with the arrows, Home and End.
    #[test]
    fn name_input_has_a_cursor() {
        let (mut app, dir) = app("act-cursor");
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('R'));
        let input = |app: &App| {
            let choice = app.ref_choice.as_ref().unwrap();
            (choice.input.clone().unwrap().1, choice.cursor)
        };
        assert_eq!(input(&app), ("topic".into(), 5));
        press(&mut app, KeyCode::Home);
        type_text(&mut app, "my-");
        press(&mut app, KeyCode::End);
        type_text(&mut app, "sX");
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Delete);
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Backspace);
        assert_eq!(input(&app), ("my-topic".into(), 8));
        // Pasted text lands at the cursor, as one line.
        press(&mut app, KeyCode::Home);
        assert!(app.can_paste_here());
        app.handle_paste("x/\n".into());
        assert_eq!(input(&app), ("x/my-topic".into(), 2));
        press(&mut app, KeyCode::Enter);
        assert!(git::ref_hash(&dir, "refs/heads/x/my-topic").is_some());
        assert!(git::ref_hash(&dir, "refs/heads/topic").is_none());
        cleanup(&dir);
    }

    #[test]
    fn dirty_switch_offers_stash_first_and_undo_restores() {
        let (mut app, dir) = app("act-stash");
        std::fs::write(dir.join("b.txt"), "edited\n").unwrap();
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::RefChoice));
        let choice = app.ref_choice.clone().unwrap();
        assert!(choice.lines[0].contains("1 unstaged"));
        assert_eq!(choice.selected, 0, "stash is preselected");
        assert!(choice.options[0].label.starts_with("Stash them"));
        assert!(choice.options[2].danger);
        assert_eq!(on(&dir).as_deref(), Some("main"), "nothing happened yet");

        // Esc: nothing changed.
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Refs) && app.ref_choice.is_none());
        assert_eq!(on(&dir).as_deref(), Some("main"));

        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter); // accept "Stash them, switch"
        assert_eq!(on(&dir).as_deref(), Some("topic"));
        assert!(git::load_status(&dir).unwrap().is_empty(), "tree is clean");
        assert!(status(&app).contains("in the stash"));

        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "edited\n"
        );
        assert!(git::list_stashes(&dir).unwrap().is_empty(), "stash popped");
        cleanup(&dir);
    }

    #[test]
    fn discard_needs_a_danger_confirm_and_can_be_undone() {
        let (mut app, dir) = app("act-discard");
        std::fs::write(dir.join("b.txt"), "edited\n").unwrap();
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter); // "Discard them and switch"
        assert!(confirm_is(&app, true, false), "DANGER, default No");
        assert_eq!(on(&dir).as_deref(), Some("main"));

        // Enter on the default answers No: nothing changed.
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "edited\n"
        );

        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(on(&dir).as_deref(), Some("topic"));
        assert!(git::load_status(&dir).unwrap().is_empty());

        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "edited\n",
            "the snapshot brought the discarded change back"
        );
        cleanup(&dir);
    }

    #[test]
    fn remote_branch_proposes_a_local_one() {
        let (mut app, dir) = app("act-remote");
        run(&dir, &["push", "-q", "origin", "done:shared"]);
        app.reload_refs();

        // Tracked already: straight to the local branch, no popup.
        select(&mut app, RefGroup::Remote, "origin/topic");
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("topic"));
        press(&mut app, KeyCode::Char('-'));

        select(&mut app, RefGroup::Remote, "origin/shared");
        press(&mut app, KeyCode::Enter);
        let choice = app.ref_choice.clone().unwrap();
        assert_eq!(choice.input, Some(("Local branch".into(), "shared".into())));
        assert!(choice.options[1].label.contains("detached"));

        // A taken name is refused with the reason; the popup stays.
        for _ in 0.."shared".len() {
            press(&mut app, KeyCode::Backspace);
        }
        type_text(&mut app, "main");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::RefChoice));
        assert!(
            app.ref_choice
                .as_ref()
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("exists already")
        );
        type_text(&mut app, "-copy");
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main-copy"));
        assert_eq!(
            git::upstream_of(&dir, "main-copy").as_deref(),
            Some("origin/shared")
        );

        // A tag: detached, after a plain confirm.
        select(&mut app, RefGroup::Tag, "v1");
        press(&mut app, KeyCode::Enter);
        assert!(confirm_is(&app, false, true));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir), None, "detached");
        assert!(status(&app).contains("Detached at v1"));
        cleanup(&dir);
    }

    #[test]
    fn delete_confirms_by_what_is_lost_and_undo_brings_it_back() {
        let (mut app, dir) = app("act-delete");
        let branch = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}"));

        // Checked out: refused.
        select(&mut app, RefGroup::Local, "main");
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.mode(), Mode::Refs));
        assert!(status(&app).contains("checked out"));

        // Merged: plain confirm, Yes preselected.
        select(&mut app, RefGroup::Local, "done");
        press(&mut app, KeyCode::Char('d'));
        assert!(confirm_is(&app, false, true));
        press(&mut app, KeyCode::Esc);
        assert!(branch("done").is_some(), "Esc deletes nothing");

        // Commits only there: DANGER, No preselected.
        let tip = branch("topic").unwrap();
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('d'));
        assert!(confirm_is(&app, true, false));
        if let Mode::Confirm(action, _) = app.mode() {
            let text = action.prompt_lines().join("\n");
            assert!(text.contains("1 commit exists only on it"), "{text}");
        }
        press(&mut app, KeyCode::Enter);
        assert!(branch("topic").is_some(), "Enter on No deletes nothing");

        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(branch("topic"), None);
        assert!(status(&app).contains("Deleted branch topic"));
        assert!(status(&app).contains("origin/topic still exists"));

        press(&mut app, KeyCode::Char('U'));
        if let Mode::Confirm(action, _) = app.mode() {
            let text = action.prompt_lines().join("\n");
            assert!(text.contains("Undo \"Deleted branch topic\"?"), "{text}");
            assert!(text.contains("Recreates topic at"), "{text}");
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(branch("topic"), Some(tip));
        assert_eq!(
            git::upstream_of(&dir, "topic").as_deref(),
            Some("origin/topic")
        );
        press(&mut app, KeyCode::Char('U'));
        assert!(status(&app).contains("Nothing to undo"));
        cleanup(&dir);
    }

    #[test]
    fn tags_are_created_renamed_deleted_and_undone() {
        let (mut app, dir) = app("act-tags");
        let tag = |name: &str| git::tag_object(&dir, name);

        // Lightweight tag on a branch tip.
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('T'));
        type_text(&mut app, "v1"); // taken
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::RefChoice));
        type_text(&mut app, ".5");
        press(&mut app, KeyCode::Enter);
        assert_eq!(tag("v1.5"), git::ref_hash(&dir, "refs/heads/topic"));

        // Annotated: name, then the message.
        press(&mut app, KeyCode::Char('T'));
        type_text(&mut app, "v3");
        // The options: Tab (the arrows walk the history of the input).
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Enter);
        assert!(
            app.ref_choice
                .as_ref()
                .unwrap()
                .title
                .contains("Annotated tag v3")
        );
        press(&mut app, KeyCode::Enter);
        assert!(tag("v3").is_none(), "no message, no tag");
        type_text(&mut app, "third");
        press(&mut app, KeyCode::Enter);
        let refs = git::list_refs(&dir).unwrap();
        let v3 = refs.iter().find(|e| e.name == "v3").unwrap();
        assert!(v3.annotated && v3.subject == "third");

        // Delete: confirm, not DANGER, No preselected; u restores it whole.
        let object = tag("v3").unwrap();
        select(&mut app, RefGroup::Tag, "v3");
        press(&mut app, KeyCode::Char('d'));
        assert!(confirm_is(&app, false, false));
        press(&mut app, KeyCode::Enter);
        assert!(tag("v3").is_some(), "Enter on No");
        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(tag("v3"), None);
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(tag("v3"), Some(object), "the same tag object");

        select(&mut app, RefGroup::Tag, "v1.5");
        press(&mut app, KeyCode::Char('R'));
        press(&mut app, KeyCode::Backspace);
        type_text(&mut app, "6");
        press(&mut app, KeyCode::Enter);
        assert!(tag("v1.5").is_none() && tag("v1.6").is_some());
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert!(tag("v1.5").is_some() && tag("v1.6").is_none());
        cleanup(&dir);
    }

    /// A branch made in another terminal shows by itself: the second
    /// reading that differs reloads the lists, cursor on its ref.
    #[test]
    fn refs_lists_follow_outside_changes() {
        let (mut app, dir) = app("act-outside");
        select(&mut app, RefGroup::Local, "topic");
        let read = |app: &mut App| {
            let snapshot = git::repo_snapshot(&app.repo_path).unwrap();
            app.apply_repo_snapshot(snapshot);
        };
        read(&mut app); // baseline
        let listed = |app: &App, name: &str| {
            let refs = app.refs.as_ref().unwrap();
            refs.entries.iter().any(|entry| entry.name == name)
        };
        run(&dir, &["branch", "made-outside", "main"]);
        assert!(!listed(&app, "made-outside"));
        read(&mut app);
        assert!(listed(&app, "made-outside"), "list reloaded by the reading");
        assert_eq!(
            app.refs.as_ref().unwrap().selected().unwrap().name,
            "topic",
            "cursor stays on its ref"
        );
        run(&dir, &["tag", "v9"]);
        read(&mut app);
        assert!(listed(&app, "v9"));
        cleanup(&dir);
    }

    /// A branch another worktree has checked out is marked and neither
    /// switched to nor deleted from here.
    #[test]
    fn worktree_branches_are_left_alone() {
        let (mut app, dir) = app("act-worktree");
        let other = dir.parent().unwrap().join("other");
        run(
            &dir,
            &["worktree", "add", "-q", other.to_str().unwrap(), "topic"],
        );
        app.reload_refs();
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        assert!(status(&app).contains("checked out in the worktree"));
        assert_eq!(on(&dir).as_deref(), Some("main"));
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.mode(), Mode::Refs), "no confirm opened");
        assert!(status(&app).contains("cannot be deleted from here"));
        cleanup(&dir);
    }

    /// From the commit list: a branch and a tag at the selected commit,
    /// and the Refs screen opened on a ref that points at it.
    #[test]
    fn commit_list_menu_makes_refs_at_a_commit() {
        let dir = repo("act-menu");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        // Second commit of main's history: "root" (v1 and done point at it).
        let root = app
            .commits
            .iter()
            .position(|commit| commit.message == "root")
            .unwrap();
        app.select_commit_idx(root);
        let root_hash = app.commits[root].hash.clone();

        app.ask_new_ref_at_selected_commit(false);
        assert!(app.ref_choice.as_ref().unwrap().lines[0].contains("root"));
        type_text(&mut app, "from-root");
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            git::ref_hash(&dir, "refs/heads/from-root"),
            Some(root_hash.clone())
        );
        assert!(
            matches!(app.mode(), Mode::Normal),
            "still in the commit list"
        );

        app.ask_new_ref_at_selected_commit(true);
        type_text(&mut app, "v0");
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::tag_object(&dir, "v0"), Some(root_hash));

        app.show_refs_at_selected_commit();
        assert!(matches!(app.mode(), Mode::Refs));
        let refs = app.refs.as_ref().unwrap();
        assert_eq!(refs.group, RefGroup::Local);
        assert!(
            ["done", "from-root"].contains(&refs.selected().unwrap().name.as_str()),
            "a branch at that commit is selected"
        );
        cleanup(&dir);
    }

    #[test]
    fn create_rename_and_upstream_take_a_name() {
        let (mut app, dir) = app("act-names");
        let branch = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}"));

        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('B'));
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.mode(), Mode::RefChoice),
            "an empty name is refused"
        );
        type_text(&mut app, "bad name");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::RefChoice));
        for _ in 0.."bad name".len() {
            press(&mut app, KeyCode::Backspace);
        }
        type_text(&mut app, "feature/new");
        press(&mut app, KeyCode::Tab); // "Create and switch to it"
        press(&mut app, KeyCode::Enter);
        assert_eq!(branch("feature/new"), branch("topic"));
        assert_eq!(on(&dir).as_deref(), Some("feature/new"));

        select(&mut app, RefGroup::Local, "done");
        press(&mut app, KeyCode::Char('R'));
        assert_eq!(
            app.ref_choice.as_ref().unwrap().input.as_ref().unwrap().1,
            "done",
            "starts from the old name"
        );
        type_text(&mut app, "-and-dusted");
        press(&mut app, KeyCode::Enter);
        assert!(branch("done").is_none() && branch("done-and-dusted").is_some());
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert!(branch("done").is_some() && branch("done-and-dusted").is_none());

        select(&mut app, RefGroup::Local, "done");
        press(&mut app, KeyCode::Char('^'));
        // Proposal is origin/done, which does not exist.
        press(&mut app, KeyCode::Enter);
        assert!(
            app.ref_choice
                .as_ref()
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("No remote branch")
        );
        for _ in 0.."done".len() {
            press(&mut app, KeyCode::Backspace);
        }
        type_text(&mut app, "main");
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            git::upstream_of(&dir, "done").as_deref(),
            Some("origin/main")
        );
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::upstream_of(&dir, "done"), None);
        cleanup(&dir);
    }

    /// The Refs screen on a repository prepared by the test.
    fn open(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_refs(RefGroup::Local);
        app
    }

    /// The text of the open confirm.
    fn question(app: &App) -> String {
        match app.mode() {
            Mode::Confirm(action, _) => action.prompt_lines().join("\n"),
            other => panic!("no question asked: {other:?} {:?}", app.status_message),
        }
    }

    /// The open choice popup.
    fn popup(app: &App) -> &RefChoice {
        app.ref_choice.as_ref().unwrap_or_else(|| panic!("no popup: {:?}", app.status_message))
    }

    /// Empty the input of the popup with Backspace.
    fn clear_input(app: &mut App) {
        let typed = popup(app).input.as_ref().unwrap().1.chars().count();
        for _ in 0..typed {
            press(app, KeyCode::Backspace);
        }
    }

    /// A rebase stopped on a conflict, HEAD on no branch.
    fn rebase_in_progress(dir: &Path) {
        use crate::git::refs::testing::commit;
        run(dir, &["checkout", "-q", "topic"]);
        commit(dir, "b.txt", "topic side");
        let rebase = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rebase", "main"])
            .output()
            .unwrap();
        assert!(!rebase.status.success(), "conflict expected");
    }

    /// While a rebase is open no ref is switched to or deleted: the
    /// status line says why and nothing is asked.
    #[test]
    fn switch_and_delete_are_refused_while_a_rebase_is_in_progress() {
        let dir = repo("act-in-progress");
        rebase_in_progress(&dir);
        let head = git::head_commit_hash(&dir);
        let mut app = open(&dir);

        select(&mut app, RefGroup::Local, "done");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Refs), "nothing asked");
        assert_eq!(
            status(&app),
            "Cannot switch: a rebase is in progress. Finish or abort it first."
        );
        press(&mut app, KeyCode::Char('-'));
        assert!(status(&app).starts_with("Cannot switch: a rebase"), "{}", status(&app));
        select(&mut app, RefGroup::Tag, "v1");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Refs), "no detached question either");
        assert!(status(&app).starts_with("Cannot switch: a rebase"), "{}", status(&app));

        select(&mut app, RefGroup::Local, "done");
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.mode(), Mode::Refs));
        assert_eq!(
            status(&app),
            "Cannot delete a branch: a rebase is in progress. Finish or abort it first."
        );
        assert!(git::ref_hash(&dir, "refs/heads/done").is_some());
        assert_eq!(git::head_commit_hash(&dir), head, "HEAD did not move");
        assert_eq!(git::operation_in_progress(&dir), Some("rebase"));
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// Before acting the ref is read again: one that moved or vanished
    /// since the list was drawn is not switched to and not deleted, also
    /// when it moved while the question was open; the list is reloaded.
    #[test]
    fn a_ref_that_changed_since_the_list_was_read_is_left_alone() {
        let (mut app, dir) = app("act-stale");
        let branch = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}"));
        let listed = |app: &App, name: &str| {
            let refs = app.refs.as_ref().unwrap();
            let entry = refs.entries.iter().find(|entry| entry.name == name);
            entry.map(|entry| entry.hash.clone())
        };

        // Moved in another terminal: no switch.
        run(&dir, &["branch", "-f", "done", "topic"]);
        assert_ne!(listed(&app, "done"), branch("done"), "the list is stale");
        select(&mut app, RefGroup::Local, "done");
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert_eq!(
            status(&app),
            "done changed since the list was read. Nothing done; list reloaded."
        );
        assert_eq!(listed(&app, "done"), branch("done"), "read again");

        // Moved while the delete question was open: not deleted.
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.mode(), Mode::Confirm(..)));
        run(&dir, &["branch", "-f", "topic", "main"]);
        press(&mut app, KeyCode::Char('y'));
        assert!(branch("topic").is_some());
        assert_eq!(
            status(&app),
            "topic changed since the list was read. Nothing deleted; list reloaded."
        );
        assert_eq!(app.undo.len(), 0);

        // A tag moved while its question was open; a tag that is gone.
        select(&mut app, RefGroup::Tag, "v1");
        press(&mut app, KeyCode::Char('d'));
        run(&dir, &["tag", "-f", "v1", "main"]);
        press(&mut app, KeyCode::Char('y'));
        assert!(git::tag_object(&dir, "v1").is_some());
        assert_eq!(
            status(&app),
            "Tag v1 changed since the list was read. Nothing deleted."
        );
        run(&dir, &["tag", "-d", "v2"]);
        select(&mut app, RefGroup::Tag, "v2");
        press(&mut app, KeyCode::Char('d'));
        assert!(matches!(app.mode(), Mode::Refs), "nothing to ask about");
        assert_eq!(status(&app), "Tag v2 is gone; list reloaded.");
        assert_eq!(listed(&app, "v2"), None);
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// The undo of a switch takes uncommitted changes back with it. A
    /// change that cannot go there (its file is not on that branch) is
    /// kept in the stash list, and the status line says so.
    #[test]
    fn the_undo_of_a_switch_carries_uncommitted_changes() {
        let (mut app, dir) = app("act-undo-carry");
        let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("topic"));
        // t.txt is on topic only: its change cannot go back to main.
        std::fs::write(dir.join("t.txt"), "clashes\n").unwrap();
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"), "{}", status(&app));
        assert!(status(&app).contains("are in the stash list (S), not applied"), "{}", status(&app));
        assert_eq!(git::list_stashes(&dir).unwrap().len(), 1, "kept, not lost");
        // git leaves the conflict in the files, as after any pop that clashes.
        run(&dir, &["reset", "-q", "--hard"]);
        run(&dir, &["clean", "-fdq"]);
        run(&dir, &["stash", "drop", "-q"]);

        // a.txt is the same on both branches, new.txt is on neither.
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        std::fs::write(dir.join("a.txt"), "carried\n").unwrap();
        std::fs::write(dir.join("new.txt"), "untracked\n").unwrap();
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"), "{}", status(&app));
        assert!(status(&app).contains("uncommitted changes carried over"), "{}", status(&app));
        assert_eq!((read("a.txt").as_str(), read("new.txt").as_str()), ("carried\n", "untracked\n"));
        assert!(git::list_stashes(&dir).unwrap().is_empty());
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// "Take them along": the changes are still there on the other
    /// branch and nothing is stashed. Its undo takes them along as well,
    /// and says so. When git refuses because they clash, nothing has
    /// changed.
    #[test]
    fn take_them_along_carries_the_changes_or_changes_nothing() {
        let (mut app, dir) = app("act-carry");
        let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
        // a.txt is the same on both branches: it can go along.
        std::fs::write(dir.join("a.txt"), "carried\n").unwrap();
        std::fs::write(dir.join("new.txt"), "untracked\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        assert_eq!(popup(&app).lines[0], "You have uncommitted changes: 1 staged, 1 untracked.");
        // No name to type in this popup: j/k move as the arrows do.
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('k'));
        assert!(popup(&app).options[popup(&app).selected].label.starts_with("Take them along"));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("topic"));
        assert_eq!((read("a.txt").as_str(), read("new.txt").as_str()), ("carried\n", "untracked\n"));
        assert!(git::list_stashes(&dir).unwrap().is_empty(), "nothing stashed");
        assert!(status(&app).starts_with("On topic.") && !status(&app).contains("stash"), "{}", status(&app));

        // Back takes them along too, and the question says so. No: nothing done.
        press(&mut app, KeyCode::Char('U'));
        let Mode::Confirm(action, _) = app.mode().clone() else {
            panic!("no question: {}", status(&app));
        };
        let text = action.prompt_lines().join("\n");
        assert!(text.contains("Uncommitted changes are carried over."), "{text}");
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(on(&dir).as_deref(), Some("topic"));
        assert_eq!(app.undo.len(), 1, "the entry stays");

        // t.txt is on topic only: its change cannot go to main.
        run(&dir, &["reset", "-q", "--hard"]);
        std::fs::remove_file(dir.join("new.txt")).unwrap();
        std::fs::write(dir.join("t.txt"), "clashes\n").unwrap();
        select(&mut app, RefGroup::Local, "main");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("topic"), "{}", status(&app));
        assert!(status(&app).starts_with("Nothing changed:"), "{}", status(&app));
        assert_eq!(read("t.txt"), "clashes\n");
        assert_eq!(app.undo.len(), 1, "no switch recorded");
        cleanup(&dir);
    }

    /// git refuses the switch after ghh stashed for it: the stash is put
    /// back, the changes are in the files again, nothing is recorded.
    #[test]
    fn a_refused_switch_puts_the_stash_back() {
        let (mut app, dir) = app("act-refused");
        std::fs::write(dir.join("a.txt"), "mine\n").unwrap();
        std::fs::write(dir.join("new.txt"), "untracked\n").unwrap();
        // Checked out elsewhere after the list was read: git will refuse.
        let other = dir.parent().unwrap().join("other");
        run(&dir, &["worktree", "add", "-q", other.to_str().unwrap(), "topic"]);
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::RefChoice));
        press(&mut app, KeyCode::Enter); // "Stash them, switch"
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert!(status(&app).starts_with("Nothing changed:"), "{}", status(&app));
        assert!(status(&app).ends_with("Your changes are back in place."), "{}", status(&app));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "mine\n");
        assert_eq!(std::fs::read_to_string(dir.join("new.txt")).unwrap(), "untracked\n");
        assert!(git::list_stashes(&dir).unwrap().is_empty(), "the stash was popped");
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// Cancel is an answer of every popup, and it changes nothing.
    #[test]
    fn cancel_in_a_popup_changes_nothing() {
        let (mut app, dir) = app("act-cancel");
        let refs_before = git::list_refs(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        let last = |app: &mut App| {
            for _ in 0..popup(app).options.len() {
                press(app, KeyCode::Tab);
            }
            assert_eq!(popup(app).options[popup(app).selected].action, ChoiceAction::Cancel);
        };

        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        last(&mut app);
        // The selection stops at both ends.
        press(&mut app, KeyCode::Down);
        assert_eq!(popup(&app).selected, 3);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(popup(&app).selected, 2);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Refs) && app.ref_choice.is_none());
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited\n");

        // With a name typed: new branch, new tag, rename, upstream.
        for (key, name) in [('B', "never"), ('T', "v-never"), ('R', "-never"), ('^', "x")] {
            press(&mut app, KeyCode::Char(key));
            assert!(matches!(app.mode(), Mode::RefChoice), "{key} opens a popup");
            type_text(&mut app, name);
            last(&mut app);
            press(&mut app, KeyCode::Enter);
            assert!(matches!(app.mode(), Mode::Refs) && app.ref_choice.is_none(), "{key}");
        }
        assert_eq!(git::list_refs(&dir).unwrap(), refs_before, "no ref changed");
        assert_eq!(git::upstream_of(&dir, "topic").as_deref(), Some("origin/topic"));
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// A remote branch nobody tracks, checked out detached from its
    /// proposal: asked first (a plain question that says what detached
    /// means), No changes nothing, and `U` goes back to the branch. A
    /// switch away from a detached HEAD is undone back to that commit.
    #[test]
    fn detached_checkout_is_asked_about_and_undone() {
        let (mut app, dir) = app("act-detached");
        run(&dir, &["push", "-q", "origin", "done:shared"]);
        run(&dir, &["fetch", "-q", "origin"]);
        app.reload_refs();
        let shared = git::ref_hash(&dir, "refs/remotes/origin/shared").unwrap();
        let head = || git::head_commit_hash(&dir).unwrap();

        select(&mut app, RefGroup::Remote, "origin/shared");
        press(&mut app, KeyCode::Enter);
        assert_eq!(popup(&app).title, "Check out origin/shared");
        assert_eq!(popup(&app).lines, ["No local branch tracks it yet."]);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Enter); // "Check out detached (no branch)"
        assert!(confirm_is(&app, false, true), "plain question, Yes preselected");
        let text = question(&app);
        assert!(text.contains("Check out origin/shared, detached?"), "{text}");
        assert!(text.contains("HEAD will be on no branch"), "{text}");
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(on(&dir).as_deref(), Some("main"), "No changes nothing");
        assert!(git::ref_hash(&dir, "refs/heads/shared").is_none(), "no branch made");

        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('y'));
        assert_eq!((on(&dir), head()), (None, shared.clone()));
        assert_eq!(
            status(&app),
            format!("Detached at origin/shared ({}). Previous: main (-). U: undo", &shared[..7])
        );
        // From no branch to a branch: nothing "previous" to name, and the
        // undo goes back to the commit.
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Enter);
        assert_eq!(status(&app), "On topic. U: undo");
        press(&mut app, KeyCode::Char('U'));
        let text = question(&app);
        assert!(text.contains(&format!("Switches back to {}.", &shared[..7])), "{text}");
        press(&mut app, KeyCode::Enter);
        assert_eq!((on(&dir), head()), (None, shared.clone()), "{}", status(&app));
        assert!(status(&app).contains("U: undo the newest change left"), "{}", status(&app));
        // And the checkout itself.
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert_eq!(app.undo.len(), 0);

        // A tag: No leaves HEAD where it is.
        select(&mut app, RefGroup::Tag, "v2");
        press(&mut app, KeyCode::Enter);
        assert!(confirm_is(&app, false, true));
        press(&mut app, KeyCode::Esc);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        cleanup(&dir);
    }

    /// The proposal for a remote branch whose name is taken here by a
    /// branch that tracks something else: the next free name, and the
    /// popup says why. Its undo is two steps: back, then the branch.
    #[test]
    fn a_taken_name_gets_a_numbered_proposal_and_the_new_branch_is_undone() {
        let (mut app, dir) = app("act-proposal");
        run(&dir, &["push", "-q", "origin", "topic:done"]);
        run(&dir, &["fetch", "-q", "origin"]);
        app.reload_refs();
        let branch = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}"));

        // The remote branch main tracks, while on main: nothing to do.
        select(&mut app, RefGroup::Remote, "origin/main");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Refs));
        assert_eq!(status(&app), "Already on main, which tracks it.");

        select(&mut app, RefGroup::Remote, "origin/done");
        press(&mut app, KeyCode::Enter);
        let choice = popup(&app).clone();
        assert_eq!(choice.input, Some(("Local branch".into(), "done-2".into())));
        assert_eq!(choice.cursor, 6, "the cursor is after the name");
        assert_eq!(choice.lines[1], "done exists and tracks something else.");
        assert_eq!(choice.options[0].label, "Create it, tracking origin/done, and switch");
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("done-2"));
        assert_eq!(git::upstream_of(&dir, "done-2").as_deref(), Some("origin/done"));
        assert_eq!(branch("done-2"), git::ref_hash(&dir, "refs/remotes/origin/done"));
        assert_eq!(
            status(&app),
            "On new branch done-2, tracking origin/done. Previous: main (-). U: undo"
        );
        let titles: Vec<String> = (app.undo.entries().iter()).map(|e| e.action.title()).collect();
        assert_eq!(titles, ["Created branch done-2", "Switched to done-2"]);

        // The branch cannot go while it is checked out; the switch can.
        let created = app.undo.entries()[0].action.clone();
        assert_eq!(created.blocked(&dir).as_deref(), Some("done-2 is checked out"));
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        press(&mut app, KeyCode::Char('U'));
        assert!(question(&app).contains("Deletes done-2 again."), "{}", question(&app));
        press(&mut app, KeyCode::Enter);
        assert_eq!(branch("done-2"), None);
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// `-` with no other branch that was checked out and still exists.
    #[test]
    fn minus_says_when_there_is_no_previous_branch() {
        let (mut app, dir) = app("act-no-previous");
        run(&dir, &["branch", "-q", "-D", "topic", "done"]);
        press(&mut app, KeyCode::Char('-'));
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert_eq!(status(&app), "No previous branch to go back to.");
        assert!(matches!(app.mode(), Mode::Refs));
        cleanup(&dir);
    }

    /// The main branch is deleted only after a DANGER question, also when
    /// all its commits are on the remote; undo brings it back, tracking.
    #[test]
    fn deleting_the_main_branch_is_a_danger_question() {
        let dir = repo("act-delete-main");
        run(&dir, &["checkout", "-q", "topic"]);
        let mut app = open(&dir);
        let main = || git::ref_hash(&dir, "refs/heads/main");
        let tip = main();

        select(&mut app, RefGroup::Local, "main");
        press(&mut app, KeyCode::Char('d'));
        assert!(confirm_is(&app, true, false), "DANGER, No preselected");
        let text = question(&app);
        assert!(text.contains("Delete branch main?"), "{text}");
        assert!(text.contains("This is the main branch."), "{text}");
        assert!(text.contains("Its commits are on other branches or tags too."), "{text}");
        assert!(text.contains("\"main two\""), "the tip is named: {text}");
        for no in [KeyCode::Enter, KeyCode::Char('n'), KeyCode::Esc] {
            press(&mut app, no);
            assert_eq!(main(), tip, "{no:?} deletes nothing");
            press(&mut app, KeyCode::Char('d'));
        }
        // The other button, chosen with the arrow, then Enter.
        press(&mut app, KeyCode::Left);
        assert!(confirm_is(&app, true, true));
        press(&mut app, KeyCode::Enter);
        assert_eq!(main(), None);
        let said = status(&app).to_string();
        assert!(said.starts_with("Deleted branch main (was "), "{said}");
        assert!(said.ends_with("origin/main still exists. U: undo"), "{said}");
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(main(), tip);
        assert_eq!(git::upstream_of(&dir, "main").as_deref(), Some("origin/main"));
        cleanup(&dir);
    }

    /// A branch whose commits are all on its remote branch is deleted
    /// with the plain question: nothing becomes unreachable.
    #[test]
    fn a_pushed_branch_is_deleted_with_the_plain_question() {
        let (mut app, dir) = app("act-delete-pushed");
        run(&dir, &["push", "-q", "origin", "topic"]);
        app.reload_refs();
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('d'));
        assert!(confirm_is(&app, false, true), "plain, Yes preselected");
        assert!(question(&app).contains("Its commits are on other branches or tags too."));
        press(&mut app, KeyCode::Char('n'));
        assert!(git::ref_hash(&dir, "refs/heads/topic").is_some());
        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::ref_hash(&dir, "refs/heads/topic"), None);
        cleanup(&dir);
    }

    /// Keys that do not act on the list shown say so on the status line
    /// and open nothing.
    #[test]
    fn keys_that_do_not_fit_the_list_say_so() {
        let (mut app, dir) = app("act-wrong-list");
        let refs_before = git::list_refs(&dir).unwrap();
        select(&mut app, RefGroup::Remote, "origin/topic");
        for (key, said) in [
            ('d', "d deletes local branches and tags; X deletes this one on the remote."),
            ('R', "A remote branch cannot be renamed here."),
            ('^', "Only a local branch has an upstream."),
        ] {
            app.status_message = None;
            press(&mut app, KeyCode::Char(key));
            assert!(matches!(app.mode(), Mode::Refs), "{key} asks nothing");
            assert_eq!(status(&app), said, "{key}");
        }
        select(&mut app, RefGroup::Tag, "v1");
        press(&mut app, KeyCode::Char('^'));
        assert!(matches!(app.mode(), Mode::Refs));
        assert_eq!(status(&app), "Only a local branch has an upstream.");
        assert_eq!(git::list_refs(&dir).unwrap(), refs_before);
        cleanup(&dir);
    }

    /// Rename: the name it has closes the popup with nothing done; a
    /// taken name is refused with the reason and the popup stays; the
    /// checked-out branch can be renamed, and the popup says the remote
    /// branch keeps its name.
    #[test]
    fn rename_refuses_a_taken_name_and_takes_the_checked_out_branch() {
        let (mut app, dir) = app("act-rename");
        let branch = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}"));
        select(&mut app, RefGroup::Local, "done");
        press(&mut app, KeyCode::Char('R'));
        assert_eq!(popup(&app).title, "Rename branch done");
        assert!(popup(&app).lines.is_empty(), "done tracks nothing");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Refs), "same name: closed");
        assert_eq!(app.undo.len(), 0);

        press(&mut app, KeyCode::Char('R'));
        clear_input(&mut app);
        type_text(&mut app, "topic");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::RefChoice));
        assert_eq!(popup(&app).error.as_deref(), Some("A branch named topic exists already."));
        // Typing takes the reason away; a name git does not accept.
        type_text(&mut app, "..x");
        assert_eq!(popup(&app).error, None);
        press(&mut app, KeyCode::Enter);
        assert_eq!(popup(&app).error.as_deref(), Some("Not a valid branch name."));
        press(&mut app, KeyCode::Esc);
        assert!(branch("done").is_some() && app.undo.len() == 0);

        select(&mut app, RefGroup::Local, "main");
        press(&mut app, KeyCode::Char('R'));
        assert_eq!(popup(&app).lines, ["origin/main keeps its name on the remote."]);
        clear_input(&mut app);
        type_text(&mut app, "trunk");
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("trunk"));
        assert_eq!(status(&app), "Renamed main to trunk. U: undo");
        assert_eq!(git::upstream_of(&dir, "trunk").as_deref(), Some("origin/main"));
        press(&mut app, KeyCode::Char('U'));
        assert!(question(&app).contains("Renames it back to main."), "{}", question(&app));
        press(&mut app, KeyCode::Enter);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        assert!(branch("trunk").is_none());
        cleanup(&dir);
    }

    /// `^`: the popup says what is tracked now; the same name changes
    /// nothing; an empty name removes the upstream and undo sets it back.
    #[test]
    fn an_empty_upstream_removes_it_and_undo_sets_it_back() {
        let (mut app, dir) = app("act-upstream");
        let upstream = || git::upstream_of(&dir, "topic");
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('^'));
        assert_eq!(popup(&app).title, "Upstream of topic");
        assert_eq!(popup(&app).lines[0], "Tracks origin/topic now.");
        assert_eq!(popup(&app).input, Some(("Track".into(), "origin/topic".into())));
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Refs), "unchanged: closed");
        assert_eq!(app.undo.len(), 0);

        press(&mut app, KeyCode::Char('^'));
        clear_input(&mut app);
        press(&mut app, KeyCode::Enter);
        assert_eq!(upstream(), None);
        assert_eq!(status(&app), "topic tracks nothing. U: undo");
        // Nothing tracked: the proposal is origin/<name>.
        press(&mut app, KeyCode::Char('^'));
        assert_eq!(popup(&app).lines[0], "Tracks nothing now.");
        assert_eq!(popup(&app).input, Some(("Track".into(), "origin/topic".into())));
        press(&mut app, KeyCode::Esc);

        press(&mut app, KeyCode::Char('U'));
        assert!(question(&app).contains("Tracks origin/topic again."), "{}", question(&app));
        press(&mut app, KeyCode::Enter);
        assert_eq!(upstream().as_deref(), Some("origin/topic"));
        assert_eq!(status(&app), "Undone: topic tracks origin/topic again.");
        cleanup(&dir);
    }

    /// `B`: a branch at the selected ref — a tag, a remote branch — made
    /// without leaving the branch one is on; `U` deletes it again. With
    /// "Create and switch" and uncommitted changes the branch is made
    /// and the switch asks about the changes.
    #[test]
    fn shift_b_makes_a_branch_at_any_ref_and_u_deletes_it() {
        let (mut app, dir) = app("act-create");
        let branch = |name: &str| git::ref_hash(&dir, &format!("refs/heads/{name}"));
        let v1 = git::ref_hash(&dir, "refs/tags/v1").unwrap();

        select(&mut app, RefGroup::Tag, "v1");
        press(&mut app, KeyCode::Char('B'));
        assert_eq!(popup(&app).title, "New branch");
        assert_eq!(popup(&app).lines, [format!("At v1 ({}).", &v1[..7])]);
        assert_eq!(popup(&app).input, Some(("Name".into(), String::new())));
        type_text(&mut app, "from-tag");
        press(&mut app, KeyCode::Enter); // "Create"
        assert_eq!(branch("from-tag"), Some(v1.clone()));
        assert_eq!(on(&dir).as_deref(), Some("main"), "not switched");
        assert_eq!(status(&app), format!("Created branch from-tag at {}. U: undo", &v1[..7]));
        let refs = app.refs.as_ref().unwrap();
        assert!(refs.entries.iter().any(|entry| entry.name == "from-tag"), "list reloaded");
        press(&mut app, KeyCode::Char('U'));
        assert!(question(&app).contains("Undo \"Created branch from-tag\"?"), "{}", question(&app));
        press(&mut app, KeyCode::Enter);
        assert_eq!(branch("from-tag"), None);
        assert_eq!(status(&app), "Undone: Deleted from-tag again.");

        select(&mut app, RefGroup::Remote, "origin/topic");
        press(&mut app, KeyCode::Char('B'));
        type_text(&mut app, "from-remote");
        press(&mut app, KeyCode::Enter);
        assert_eq!(branch("from-remote"), git::ref_hash(&dir, "refs/remotes/origin/topic"));
        assert_eq!(git::upstream_of(&dir, "from-remote"), None, "a branch, not a tracking one");

        // Create and switch, with a change in the way of nothing.
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('B'));
        type_text(&mut app, "feature/dirty");
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Enter);
        assert_eq!(branch("feature/dirty"), branch("topic"), "made");
        assert_eq!(popup(&app).title, "Switch to feature/dirty", "and asked about the changes");
        press(&mut app, KeyCode::Esc);
        assert_eq!(on(&dir).as_deref(), Some("main"));
        cleanup(&dir);
    }

    /// `T` works on every list; a tag made here is deleted again by `U`,
    /// unless it was moved since. An annotated tag that gets no message
    /// is not made. A rename to the same or a taken name changes nothing.
    #[test]
    fn tag_names_are_checked_and_a_new_tag_is_undone() {
        let (mut app, dir) = app("act-tag-edges");
        let tag = |name: &str| git::tag_object(&dir, name);
        let v1 = tag("v1").unwrap();

        // On a tag: the new one points at the same commit.
        select(&mut app, RefGroup::Tag, "v1");
        press(&mut app, KeyCode::Char('T'));
        assert_eq!(popup(&app).title, "New tag");
        assert_eq!(popup(&app).lines, [format!("At v1 ({}).", &v1[..7])]);
        type_text(&mut app, "-x");
        press(&mut app, KeyCode::Enter);
        assert!(popup(&app).error.is_some(), "a name git does not accept");
        clear_input(&mut app);
        type_text(&mut app, "v1.1");
        press(&mut app, KeyCode::Enter);
        assert_eq!(tag("v1.1"), Some(v1.clone()));
        assert_eq!(status(&app), "Created tag v1.1. U: undo");
        press(&mut app, KeyCode::Char('U'));
        assert!(question(&app).contains("Deletes tag v1.1 again."), "{}", question(&app));
        press(&mut app, KeyCode::Enter);
        assert_eq!(tag("v1.1"), None);

        // On a remote branch; moved outside afterwards: not deleted.
        select(&mut app, RefGroup::Remote, "origin/topic");
        press(&mut app, KeyCode::Char('T'));
        type_text(&mut app, "v0.9");
        press(&mut app, KeyCode::Enter);
        assert_eq!(tag("v0.9"), git::ref_hash(&dir, "refs/remotes/origin/topic"));
        run(&dir, &["tag", "-f", "v0.9", "main"]);
        press(&mut app, KeyCode::Char('U'));
        assert!(matches!(app.mode(), Mode::Refs), "nothing asked");
        assert_eq!(status(&app), "Cannot undo \"Created tag v0.9\": tag v0.9 was moved since.");
        assert!(tag("v0.9").is_some());

        // Annotated, given up at the message.
        press(&mut app, KeyCode::Char('T'));
        type_text(&mut app, "v5");
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Enter);
        assert_eq!(popup(&app).title, "Annotated tag v5");
        press(&mut app, KeyCode::Enter);
        assert_eq!(popup(&app).error.as_deref(), Some("An annotated tag needs a message."));
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Refs));
        assert_eq!(tag("v5"), None);

        // Rename: same name, then a taken one.
        let recorded = app.undo.len();
        select(&mut app, RefGroup::Tag, "v2");
        press(&mut app, KeyCode::Char('R'));
        assert_eq!(popup(&app).title, "Rename tag v2");
        assert_eq!(popup(&app).lines, ["Local only: a pushed tag keeps its name on the remote."]);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Refs), "same name: closed");
        press(&mut app, KeyCode::Char('R'));
        press(&mut app, KeyCode::Backspace);
        type_text(&mut app, "1");
        press(&mut app, KeyCode::Enter);
        assert_eq!(popup(&app).error.as_deref(), Some("A tag named v1 exists already."));
        press(&mut app, KeyCode::Esc);
        assert!(tag("v2").is_some());
        assert_eq!(app.undo.len(), recorded);

        // The delete question of a tag says where it points and that the
        // remote keeps it.
        press(&mut app, KeyCode::Char('d'));
        let text = question(&app);
        assert!(text.contains("Delete tag v2?"), "{text}");
        assert!(text.contains("Local only: a pushed tag stays on the remote."), "{text}");
        press(&mut app, KeyCode::Esc);
        assert!(tag("v2").is_some());
        cleanup(&dir);
    }
}

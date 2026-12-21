//! Fetch, push and delete on the remote, from the Refs screen; `w` in the
//! commit list pushes the current branch up to a commit. A push git
//! refuses because the remote has other commits may be forced, after a
//! DANGER question (ticket G-0019).
//!
//! Each command runs on a background thread (`NetJob`): the screen stays
//! usable, the status line says what is running, and the result lands
//! when it is done. Ticket G-0013, phase 4.

use crate::app::App;
use crate::app::features::ref_actions::{ChoiceAction, ChoiceOption, RefChoice, RefOp, option};
use crate::app::features::undo::UndoAction;
use crate::app::models::{ConfirmAction, Mode};
use crate::git::{self, RefGroup};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

/// What to push.
#[derive(Debug, Clone, PartialEq)]
pub enum PushWhat {
    /// A local branch, whole.
    Branch {
        remote: String,
        local: String,
        remote_branch: String,
        /// First push: the local branch tracks the remote one afterwards.
        set_upstream: bool,
    },
    /// A tag.
    Tag {
        remote: String,
        name: String,
    },
    /// The current branch, but only up to one of its commits.
    BranchUpTo {
        remote: String,
        local: String,
        remote_branch: String,
        hash: String,
        /// First push: the local branch tracks the remote one afterwards.
        set_upstream: bool,
    },
}

impl PushWhat {
    /// The remote the push goes to.
    fn remote(&self) -> &str {
        match self {
            Self::Branch { remote, .. } | Self::Tag { remote, .. } | Self::BranchUpTo { remote, .. } => {
                remote
            }
        }
    }

    /// The ref the push writes on the remote.
    fn full_ref(&self) -> String {
        match self {
            Self::Branch { remote_branch, .. } | Self::BranchUpTo { remote_branch, .. } => {
                format!("refs/heads/{remote_branch}")
            }
            Self::Tag { name, .. } => format!("refs/tags/{name}"),
        }
    }

    /// "feature/x", "tag v1": for the messages.
    fn label(&self) -> String {
        match self {
            Self::Branch { remote_branch, .. } | Self::BranchUpTo { remote_branch, .. } => {
                remote_branch.clone()
            }
            Self::Tag { name, .. } => format!("tag {name}"),
        }
    }

    /// "origin/main", "origin/tag v1": where the push goes, for the messages.
    pub(crate) fn target(&self) -> String {
        format!("{}/{}", self.remote(), self.label())
    }

    /// The same push to the branch of the local name on that remote; the
    /// local branch tracks it afterwards.
    fn under_own_name(&self) -> Self {
        let mut own = self.clone();
        if let Self::Branch { local, remote_branch, set_upstream, .. }
        | Self::BranchUpTo { local, remote_branch, set_upstream, .. } = &mut own
        {
            *remote_branch = local.clone();
            *set_upstream = true;
        }
        own
    }

    /// A branch goes to a remote branch that is not called as it is.
    fn has_other_name(&self) -> bool {
        match self {
            Self::Branch { local, remote_branch, .. } | Self::BranchUpTo { local, remote_branch, .. } => {
                local != remote_branch
            }
            Self::Tag { .. } => false,
        }
    }

    /// What the push puts there: a commit, or the object of a tag.
    fn source(&self, repo: &Path) -> Option<String> {
        match self {
            Self::Branch { local, .. } => git::ref_hash(repo, &format!("refs/heads/{local}")),
            Self::BranchUpTo { hash, .. } => Some(hash.clone()),
            Self::Tag { name, .. } => git::tag_object(repo, name),
        }
    }
}

/// What happens in the app when a network command ended well.
pub(crate) enum NetDone {
    /// Lists and labels are read again.
    Refresh,
    /// A push: as `Refresh` when it went through; refused because the
    /// remote is not under what was pushed, a force-push may be offered.
    /// The command fills the slot when the push created its ref on the
    /// remote: that is recorded for undo.
    Pushed(PushWhat, Arc<Mutex<Option<UndoAction>>>),
    /// The look at the remote before the force-push question ended: the
    /// command's text is what the remote holds at the ref now.
    ForceOffer(PushWhat),
    /// The change is recorded for undo, then as `Refresh`.
    Record(UndoAction),
    /// The undo entry with this id was carried out: remove it.
    UndoDone { id: String },
    /// A rebase / merge step of a pull ended: see how.
    PullStep,
    /// A cherry-pick or a revert, or its continuation, ended: see how.
    PickStep,
    /// The fetch of a pull (`F`): go on with the pull itself.
    Pull {
        branch: String,
        remote: String,
        remote_branch: String,
    },
}

/// A network command in flight.
pub struct NetJob {
    /// "Fetching all remotes" — shown on the status line while it runs.
    pub label: String,
    /// When it started: how long it has been running is shown with the label.
    pub started: Instant,
    /// Where the thread sends its result: the text for the status line,
    /// or the error.
    rx: Receiver<git::Result<String>>,
    /// What the app does when the command ended well.
    done: NetDone,
}

impl NetJob {
    /// Where the push goes ("origin/main") when this command is one, or
    /// the look at the remote before the force-push question.
    pub(crate) fn push_target(&self) -> Option<String> {
        match &self.done {
            NetDone::Pushed(what, _) | NetDone::ForceOffer(what) => Some(what.target()),
            _ => None,
        }
    }
}

/// The first 7 characters of a hash, as shown in messages.
fn short(hash: &str) -> &str {
    &hash[..7.min(hash.len())]
}

/// A line of a question, cut to 52 columns.
fn fit(text: &str) -> String {
    crate::ui::helpers::truncate(text, 52)
}

impl App {
    /// Run `work` on a thread. One network command at a time: a second
    /// one is refused while the first is still running.
    pub(crate) fn start_net_job(
        &mut self,
        label: String,
        done: NetDone,
        work: impl FnOnce(&Path) -> git::Result<String> + Send + 'static,
    ) {
        if let Some(job) = &self.net_job {
            self.status_message = Some(format!(
                "Still working: {}. Try again when it is done.",
                job.label
            ));
            return;
        }
        let repo = self.repo_path.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(work(&repo));
        });
        self.status_message = None;
        self.net_job = Some(NetJob {
            label,
            started: Instant::now(),
            rx,
            done,
        });
    }

    /// Once per main loop turn: take the result of the command, if it ended.
    pub(crate) fn maybe_finish_net_job(&mut self) {
        let Some(job) = self.net_job.take() else {
            return;
        };
        let result = job.rx.try_recv();
        // Whatever went to or came from the remote: its tags may differ now.
        if !matches!(result, Err(TryRecvError::Empty))
            && let Some(refs) = self.refs.as_mut()
        {
            refs.ask_remote_tags_again();
        }
        match result {
            // Still running: looked at again on the next turn.
            Err(TryRecvError::Empty) => self.net_job = Some(job),
            Err(TryRecvError::Disconnected) => {
                self.status_message = Some(format!("{} stopped without a result.", job.label));
            }
            // A push the remote refused is not just an error: a force-push
            // may be offered.
            Ok(Err(git::Error::PushRejected(said))) if matches!(job.done, NetDone::Pushed(..)) => {
                tracing::warn!("{} refused: {}", job.label, crate::events::without_passwords(&said));
                if let NetDone::Pushed(what, _) = job.done {
                    self.push_refused(what);
                }
            }
            Ok(Err(e)) => {
                tracing::warn!("{} failed: {}", job.label, crate::events::without_passwords(&e.to_string()));
                // The lists are read again all the same: a refused push
                // changes nothing, a half-done fetch may have.
                self.after_ref_change(format!("{} failed, nothing changed: {e}", job.label));
            }
            Ok(Ok(said)) => {
                let repo = self.repo_path.clone();
                match job.done {
                    NetDone::Pull {
                        branch,
                        remote,
                        remote_branch,
                    } => return self.pull_after_fetch(branch, remote, remote_branch),
                    NetDone::PullStep => return self.pull_step_done(said),
                    NetDone::PickStep => return self.pick_step_done(said),
                    NetDone::ForceOffer(what) => return self.ask_force_push(what, said),
                    NetDone::Refresh => {}
                    NetDone::Pushed(_, created) => {
                        if let Some(action) = created.lock().ok().and_then(|mut slot| slot.take()) {
                            self.undo.record(&repo, action);
                        }
                    }
                    NetDone::Record(action) => self.undo.record(&repo, action),
                    NetDone::UndoDone { id } => {
                        self.undo.remove(&repo, &id);
                    }
                }
                self.after_ref_change(said);
            }
        }
    }

    /// `f`: fetch every remote, pruning what is gone there.
    pub(crate) fn fetch_remotes(&mut self) {
        self.start_net_job("Fetching all remotes".into(), NetDone::Refresh, |repo| {
            git::fetch_prune(repo).map(|summary| format!("Fetched: {summary}."))
        });
    }

    /// `w`: push the selected local branch or tag, after a confirm.
    pub(crate) fn ask_push(&mut self) {
        let Some(entry) = self.refs.as_ref().and_then(|refs| refs.selected()).cloned() else {
            return;
        };
        let repo = self.repo_path.clone();
        // True of every push: whether the remote has the ref is known
        // only once git has asked it.
        let undo_of = |what: &str| format!("U can undo it only when it creates the {what} there.");
        match entry.group {
            RefGroup::Remote => {
                self.status_message =
                    Some("A remote branch is not pushed: select the local branch (2).".into());
            }
            RefGroup::Tag => {
                let Some(remote) = git::default_remote(&repo) else {
                    self.status_message = Some("No remote to push to.".into());
                    return;
                };
                let lines = vec![
                    fit(&format!("Push tag {} to {remote}?", entry.name)),
                    fit(&format!("At {} \"{}\"", short(&entry.hash), entry.subject)),
                    undo_of("tag"),
                ];
                self.confirm_net(
                    RefOp::Push(PushWhat::Tag {
                        remote,
                        name: entry.name,
                    }),
                    lines,
                    false,
                );
            }
            RefGroup::Local => {
                // The remote branch it tracks, while that still exists; else a
                // first push to the default remote, under the same name.
                let tracked = entry
                    .upstream
                    .as_ref()
                    .filter(|_| !entry.upstream_gone)
                    .and_then(|upstream| git::split_remote_branch(&repo, upstream));
                let (remote, remote_branch, set_upstream) = match tracked {
                    Some((remote, branch)) => (remote, branch, false),
                    None => match git::default_remote(&repo) {
                        Some(remote) => (remote, entry.name.clone(), true),
                        None => {
                            self.status_message = Some("No remote to push to.".into());
                            return;
                        }
                    },
                };
                let what = match (set_upstream, entry.upstream_ahead_behind) {
                    (true, _) => format!(
                        "First push: {} will track {remote}/{remote_branch}.",
                        entry.name
                    ),
                    // Nothing ahead of the remote: nothing to ask about.
                    (false, Some((0, behind))) => {
                        self.status_message = Some(if behind > 0 {
                            format!(
                                "Nothing to push: {} is {behind} behind {remote}/{remote_branch}.",
                                entry.name
                            )
                        } else {
                            format!("Nothing to push: {} is in step.", entry.name)
                        });
                        return;
                    }
                    (false, Some((ahead, 0))) => {
                        format!(
                            "{ahead} commit{} to push.",
                            if ahead == 1 { "" } else { "s" }
                        )
                    }
                    (false, Some((ahead, behind))) => {
                        format!("{ahead} to push, but {behind} behind: git will refuse.")
                    }
                    (false, None) => String::new(),
                };
                let lines = vec![
                    fit(&format!("Push {} to {remote}/{remote_branch}?", entry.name)),
                    fit(&what),
                    undo_of("branch"),
                ];
                let push = PushWhat::Branch {
                    remote,
                    local: entry.name,
                    remote_branch,
                    set_upstream,
                };
                if push.has_other_name() {
                    return self.ask_push_other_name(push);
                }
                self.confirm_net(RefOp::Push(push), lines, false);
            }
        }
    }

    /// `w` in the commit list: push the current branch up to the selected
    /// commit and no further, after a confirm. What is newer stays local.
    pub(crate) fn ask_push_up_to_selected(&mut self) {
        let repo = self.repo_path.clone();
        let Some(commit) = self.selected_commit().cloned() else {
            self.status_message = Some("Select the commit to push up to.".into());
            return;
        };
        let Some(branch) = git::current_branch(&repo) else {
            self.status_message = Some("Not on a branch (detached HEAD): nothing to push.".into());
            return;
        };
        let at = short(&commit.hash).to_string();
        if !git::is_ancestor(&repo, &commit.hash, &format!("refs/heads/{branch}")) {
            self.status_message = Some(format!("{at} is not on {branch}: not pushed."));
            return;
        }
        // The branch it tracks, when that still exists on the remote.
        let tracked = git::upstream_of(&repo, &branch).and_then(|upstream| {
            let hash = git::ref_hash(&repo, &format!("refs/remotes/{upstream}"))?;
            let (remote, remote_branch) = git::split_remote_branch(&repo, &upstream)?;
            Some((remote, remote_branch, hash))
        });
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        // Where the push goes, how many commits go, and what to warn about.
        let (remote, remote_branch, set_upstream, goes, warning) = match tracked {
            Some((remote, remote_branch, there)) => {
                if git::is_ancestor(&repo, &commit.hash, &there) {
                    self.status_message = Some(format!(
                        "Nothing to push: {at} is already on {remote}/{remote_branch}."
                    ));
                    return;
                }
                let goes = git::count_commits(&repo, &[&format!("{there}..{}", commit.hash)]);
                let warning = (!git::is_ancestor(&repo, &there, &commit.hash)).then(|| {
                    format!("{remote}/{remote_branch} has other commits: git will refuse.")
                });
                (remote, remote_branch, false, goes, warning)
            }
            None => {
                let Some(remote) = git::default_remote(&repo) else {
                    self.status_message = Some("No remote to push to.".into());
                    return;
                };
                // No remote branch to count from: the commits no branch of the
                // remote has yet.
                let known = format!("--remotes={remote}");
                let goes = git::count_commits(&repo, &[&commit.hash, "--not", &known]);
                let first = Some(format!("First push: {branch} will track {remote}/{branch}."));
                (remote, branch.clone(), true, goes, first)
            }
        };
        if remote_branch != branch {
            // What goes and what stays is said there by the answers.
            return self.ask_push_other_name(PushWhat::BranchUpTo {
                remote,
                local: branch,
                remote_branch,
                hash: commit.hash,
                set_upstream,
            });
        }
        // The commits above the selected one: not pushed.
        let stay = git::count_commits(&repo, &[&format!("{}..refs/heads/{branch}", commit.hash)]);
        let mut lines = vec![
            fit(&format!("Push {branch} to {remote}/{remote_branch} up to {at}?")),
            // The message gives way, so the line still ends with its
            // quote and the author.
            {
                let author = crate::ui::helpers::truncate(&commit.author_name, 18);
                let room = 52usize.saturating_sub(author.chars().count() + 5);
                let message = crate::ui::helpers::truncate(&commit.message, room);
                format!("\"{message}\" ({author})")
            },
            // What goes and what stays, set apart: it is the answer to
            // "how much am I about to share".
            String::new(),
            fit(&format!(
                "{goes} commit{} go{}, {stay} newer stay{} local.",
                plural(goes),
                if goes == 1 { "es" } else { "" },
                if stay == 1 { "s" } else { "" }
            )),
            String::new(),
        ];
        lines.extend(warning.map(|text| fit(&text)));
        lines.push("U can undo it only when it creates the branch there.".into());
        self.confirm_net(
            RefOp::Push(PushWhat::BranchUpTo {
                remote,
                local: branch,
                remote_branch,
                hash: commit.hash,
                set_upstream,
            }),
            lines,
            false,
        );
    }

    /// `X`: delete the selected branch or tag on the remote — DANGER.
    pub(crate) fn ask_delete_on_remote(&mut self) {
        let Some(entry) = self.refs.as_ref().and_then(|refs| refs.selected()).cloned() else {
            return;
        };
        let repo = self.repo_path.clone();
        let (remote, full_ref, object, label) = match entry.group {
            RefGroup::Tag => {
                let (Some(remote), Some(object)) = (
                    git::default_remote(&repo),
                    git::tag_object(&repo, &entry.name),
                ) else {
                    self.status_message = Some("No remote to delete the tag on.".into());
                    return;
                };
                (
                    remote,
                    format!("refs/tags/{}", entry.name),
                    object,
                    format!("tag {}", entry.name),
                )
            }
            RefGroup::Remote | RefGroup::Local => {
                // A local branch stands for the remote branch it tracks.
                let remote_name = match entry.group {
                    RefGroup::Remote => Some(entry.name.clone()),
                    _ => entry.upstream.clone().filter(|_| !entry.upstream_gone),
                };
                let found = remote_name.as_deref().and_then(|name| {
                    let (remote, branch) = git::split_remote_branch(&repo, name)?;
                    let hash = git::ref_hash(&repo, &format!("refs/remotes/{name}"))?;
                    Some((remote, branch, hash))
                });
                let Some((remote, branch, hash)) = found else {
                    self.status_message = Some(format!(
                        "{} has no branch on a remote to delete.",
                        entry.name
                    ));
                    return;
                };
                (
                    remote,
                    format!("refs/heads/{branch}"),
                    hash,
                    format!("branch {branch}"),
                )
            }
        };
        let lines = vec![
            fit(&format!("Delete {label} on {remote}?")),
            fit(&format!("It is gone for everyone using {remote}.")),
            fit(&format!(
                "At {}",
                git::commit_summary(&repo, &object).unwrap_or_default()
            )),
            "What is local stays as it is.".into(),
        ];
        self.confirm_net(
            RefOp::DeleteOnRemote {
                remote,
                full_ref,
                object,
                label,
            },
            lines,
            true,
        );
    }

    /// `into` would put the commits of a branch into a remote branch of
    /// another name (`input-probe` into `origin/main`). Asked with a choice:
    /// the answer the cursor is on pushes under the branch's own name
    /// instead. Into the main branch a DANGER question follows. Ticket
    /// G-0089.
    fn ask_push_other_name(&mut self, into: PushWhat) {
        let repo = self.repo_path.clone();
        let (PushWhat::Branch { remote, local, remote_branch, .. }
        | PushWhat::BranchUpTo { remote, local, remote_branch, .. }) = &into
        else {
            return;
        };
        let Some(source) = into.source(&repo) else {
            return;
        };
        let up_to = match &into {
            PushWhat::BranchUpTo { hash, .. } => format!(" up to {}", short(hash)),
            _ => String::new(),
        };
        let commits = |n: usize| format!("{n} commit{}", if n == 1 { "" } else { "s" });
        // The branch `name` of the remote has commits the push does not
        // build on: git refuses it.
        let refuses = |name: &str| {
            git::ref_hash(&repo, &format!("refs/remotes/{name}"))
                .is_some_and(|there| !git::is_ancestor(&repo, &there, &source))
        };
        let own = into.under_own_name();
        let (target, own_target) = (into.target(), own.target());
        let range = format!("refs/remotes/{target}..{source}");
        let goes = git::count_commits(&repo, &[&range]);
        let go = if goes == 1 { "goes" } else { "go" };
        let refused = refuses(&target).then(|| format!("{target} has other commits: git will refuse."));

        let mut lines = vec![
            format!("{local} tracks {target}: a branch with another name."),
            format!("{} would go into {target}{up_to}.", commits(goes)),
        ];
        lines.extend(refused.clone());

        let tracks = format!("{local} tracks it from now.");
        let own_option = match git::ref_hash(&repo, &format!("refs/remotes/{own_target}")) {
            None => ChoiceOption {
                help: vec![format!("New branch on {remote}. {tracks}"), "U can undo it.".into()],
                ..option(format!("Push as {own_target}"), ChoiceAction::Push(own))
            },
            Some(_) if refuses(&own_target) => ChoiceOption {
                help: vec![format!("{own_target} has other commits: git will refuse."), String::new()],
                ..option(format!("Push to {own_target}"), ChoiceAction::Push(own))
            },
            Some(there) => ChoiceOption {
                help: vec![
                    format!(
                        "{} to push there. {tracks}",
                        commits(git::count_commits(&repo, &[&format!("{there}..{source}")]))
                    ),
                    "U cannot undo it.".into(),
                ],
                ..option(format!("Push to {own_target}"), ChoiceAction::Push(own))
            },
        };

        let is_main = self.is_main_branch(remote, remote_branch);
        let mut help = vec![format!("{} of {local} {go} into {remote_branch}.", commits(goes))];
        let action = if is_main {
            help.push(format!("It is the main branch of {remote}: asked once more."));
            let mut lines = vec![
                format!("Push {local}{up_to} into {target}?"),
                format!("{target} is the main branch of {remote}."),
                format!("{} of {local} {go} into it:", commits(goes)),
            ];
            const LISTED: usize = 4;
            // Whole, not cut: the popup grows to the longest line.
            lines.extend(git::commit_lines(&repo, &range, LISTED).into_iter().map(|line| format!("  {line}")));
            if goes > LISTED {
                lines.push(format!("  and {} more", goes - LISTED));
            }
            lines.extend(refused);
            lines.push("U cannot undo it.".into());
            ChoiceAction::PushIntoMain { what: into.clone(), lines }
        } else {
            help.push("U cannot undo it.".into());
            ChoiceAction::Push(into.clone())
        };
        let into_option = ChoiceOption {
            label: format!("Push into {target}"),
            danger: is_main,
            action,
            help,
        };
        self.open_choice(RefChoice {
            title: format!("Push {local}{up_to}"),
            lines,
            input: None,
            cursor: 0,
            error: None,
            warn_first: true,
            options: vec![own_option, into_option, option("Cancel", ChoiceAction::Cancel)],
            selected: 0,
        });
    }

    /// `branch` on `remote` is the main branch, as the settings or the
    /// remote name it.
    fn is_main_branch(&self, remote: &str, branch: &str) -> bool {
        git::main_branch(&self.repo_path, self.settings.resolved.main_branch.as_deref()).is_some_and(|main| {
            main == format!("refs/heads/{branch}") || main == format!("refs/remotes/{remote}/{branch}")
        })
    }

    /// Ask before a command on the remote. A DANGER question starts on No,
    /// a plain one on Yes.
    fn confirm_net(&mut self, op: RefOp, lines: Vec<String>, danger: bool) {
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp { op, lines, danger },
            !danger,
        ));
    }

    /// The push confirm was answered Yes.
    pub(crate) fn execute_push(&mut self, what: PushWhat) {
        // A push that creates its ref on the remote can be taken back:
        // the command says so here, and ends its text with `U: undo`.
        let created = Arc::new(Mutex::new(None));
        let slot = created.clone();
        let new_there = move |action: UndoAction, said: &mut String| {
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(action);
                said.push_str(" U: undo");
            }
        };
        // `what` is kept for the case that git refuses the push.
        let pushed = NetDone::Pushed(what.clone(), created);
        match what {
            PushWhat::Branch {
                remote,
                local,
                remote_branch,
                set_upstream,
            } => {
                let label = format!("Pushing {local} to {remote}");
                self.start_net_job(label, pushed, move |repo| {
                    // What the push sends: the branch may move while it runs.
                    let tip = git::ref_hash(repo, &format!("refs/heads/{local}"));
                    let is_new = git::push_branch(repo, &remote, &local, &remote_branch, set_upstream)?;
                    let mut said = format!("Pushed {local} to {remote}/{remote_branch}.");
                    if let (true, Some(object)) = (is_new, tip) {
                        let action = UndoAction::Pushed {
                            full_ref: format!("refs/heads/{remote_branch}"),
                            tracking: set_upstream.then(|| local.clone()),
                            remote: remote.clone(),
                            object,
                        };
                        new_there(action, &mut said);
                    }
                    Ok(said)
                });
            }
            PushWhat::BranchUpTo {
                remote,
                local,
                remote_branch,
                hash,
                set_upstream,
            } => {
                let at = short(&hash).to_string();
                let label = format!("Pushing {local} up to {at} to {remote}");
                self.start_net_job(label, pushed, move |repo| {
                    // Asked a moment ago; the branch may have been rewritten since.
                    let branch_ref = format!("refs/heads/{local}");
                    if !git::is_ancestor(repo, &hash, &branch_ref) {
                        return Err(git::Error::Cli(format!("{at} is no longer on {local}")));
                    }
                    let is_new = git::push_commit(repo, &remote, &hash, &remote_branch)?;
                    let mut said = format!("Pushed {local} up to {at} to {remote}/{remote_branch}.");
                    let mut tracks = false;
                    if set_upstream {
                        let upstream = format!("{remote}/{remote_branch}");
                        match git::set_upstream(repo, &local, Some(&upstream)) {
                            Ok(()) => {
                                tracks = true;
                                said.push_str(&format!(" {local} tracks it now."))
                            }
                            Err(e) => said.push_str(&format!(" Tracking not set: {e}")),
                        }
                    }
                    let stay = git::count_commits(repo, &[&format!("{hash}..{branch_ref}")]);
                    if stay > 0 {
                        said.push_str(&format!(
                            " {stay} commit{} still local.",
                            if stay == 1 { "" } else { "s" }
                        ));
                    }
                    if is_new {
                        let action = UndoAction::Pushed {
                            full_ref: format!("refs/heads/{remote_branch}"),
                            tracking: tracks.then(|| local.clone()),
                            remote: remote.clone(),
                            object: hash.clone(),
                        };
                        new_there(action, &mut said);
                    }
                    Ok(said)
                });
            }
            PushWhat::Tag { remote, name } => {
                let label = format!("Pushing tag {name} to {remote}");
                self.start_net_job(label, pushed, move |repo| {
                    let object = git::tag_object(repo, &name);
                    let is_new = git::push_tag(repo, &remote, &name)?;
                    let mut said = format!("Pushed tag {name} to {remote}.");
                    if let (true, Some(object)) = (is_new, object) {
                        let action = UndoAction::Pushed {
                            full_ref: format!("refs/tags/{name}"),
                            tracking: None,
                            remote: remote.clone(),
                            object,
                        };
                        new_there(action, &mut said);
                    }
                    Ok(said)
                });
            }
        }
    }

    /// git refused a push because the remote is not under what was
    /// pushed. Where the settings allow a force-push for it, look at the
    /// remote and ask; else say why nothing is offered.
    fn push_refused(&mut self, what: PushWhat) {
        let force = self.settings.resolved.force_push.unwrap_or_default();
        let (remote, label) = (what.remote().to_string(), what.label());
        let is_tag = matches!(what, PushWhat::Tag { .. });
        let is_main = !is_tag && self.is_main_branch(&remote, &label);
        // Why no force-push is offered, when the settings rule it out.
        let off = if !force.offer {
            Some("Offering a force-push is off (Options).")
        } else if is_tag && !force.tags {
            Some("Force-pushing tags is off (Options: Force-push: allow for tags).")
        } else if is_main && !force.main {
            Some("Force-pushing the main branch is off (Options: Force-push: allow on the main branch).")
        } else {
            None
        };
        if let Some(off) = off {
            let what_is = match is_tag {
                true => format!("{label} is on {remote} at another commit"),
                false => format!("{remote}/{label} has commits yours does not build on"),
            };
            return self.after_ref_change(format!("Push refused, nothing changed: {what_is}. {off}"));
        }
        let full_ref = what.full_ref();
        self.start_net_job(
            format!("Looking at {label} on {remote}"),
            NetDone::ForceOffer(what),
            move |repo| {
                // The commits the remote would lose must be here to be
                // listed. Not for a tag: a fetch refuses to move one.
                if !is_tag {
                    git::fetch_remote(repo, &remote)?;
                }
                git::remote_object(repo, &remote, &full_ref)?.ok_or_else(|| {
                    git::Error::Cli(format!("{label} is not on {remote} any more: push again"))
                })
            },
        );
    }

    /// The DANGER question of a force-push: what the remote holds at the
    /// ref (`theirs`) and would lose.
    fn ask_force_push(&mut self, what: PushWhat, theirs: String) {
        let repo = self.repo_path.clone();
        let (remote, label, full_ref) = (what.remote().to_string(), what.label(), what.full_ref());
        let Some(source) = what.source(&repo) else {
            return self.after_ref_change(format!("{label} is not here any more. Nothing pushed."));
        };
        let is_tag = matches!(what, PushWhat::Tag { .. });
        if source == theirs {
            return self.after_ref_change(format!("{label} on {remote} is what you have. Nothing to push."));
        }
        // The remote turned out to be under ours after all: no force.
        if !is_tag && git::is_ancestor(&repo, &theirs, &source) {
            return self.execute_push(what);
        }
        // `commit_summary` is hash, message, author: written here as
        // the question popups colour it — hash "message" (author).
        let summary = |rev: &str| match git::commit_summary(&repo, rev) {
            Some(text) => text,
            None => short(rev).to_string(),
        };
        let mut lines = Vec::new();
        if is_tag {
            lines.push(fit(&format!("{label} is on {remote} at another commit.")));
            lines.push(String::new());
            lines.push("A force-push moves it there:".into());
            lines.push(format!("  from {}", summary(&theirs)));
            lines.push(format!("  to   {}", summary(&source)));
            lines.push(String::new());
            lines.push("Who fetched the tag keeps the old one.".into());
        } else {
            // What the remote has and ours does not: gone after a force-push.
            let lost_range = format!("{source}..{theirs}");
            let lost = git::count_commits(&repo, &[&lost_range]);
            let mine = git::count_commits(&repo, &[&format!("{theirs}..{source}")]);
            let commits = |n: usize| format!("{n} commit{}", if n == 1 { "" } else { "s" });
            lines.push(fit(&format!("{remote}/{label} has {}", commits(lost))));
            lines.push("your branch does not build on.".into());
            if what.has_other_name()
                && let PushWhat::Branch { local, .. } | PushWhat::BranchUpTo { local, .. } = &what
            {
                lines.push(fit(&format!("{local} tracks it: a branch with another name.")));
            }
            lines.push(String::new());
            lines.push(format!(
                "A force-push removes {} from the remote:",
                if lost == 1 { "it" } else { "them" }
            ));
            const LISTED: usize = 4;
            // Whole, not cut: the popup grows to the longest line.
            for line in git::commit_lines(&repo, &lost_range, LISTED) {
                lines.push(format!("  {line}"));
            }
            if lost > LISTED {
                lines.push(format!("  and {} more", lost - LISTED));
            }
            lines.push(String::new());
            lines.push(fit(&format!("Your {} take{} their place.", commits(mine), if mine == 1 { "s" } else { "" })));
            let main = git::main_branch(&repo, self.settings.resolved.main_branch.as_deref());
            if main.is_some_and(|main| main.ends_with(&format!("/{label}"))) {
                lines.push("This is the main branch.".into());
            }
            lines.push("Who pulled them has to repair their branch.".into());
            lines.push(String::new());
            lines.push("To keep them instead: No, then F (pull).".into());
        }
        lines.push("U can put the old one back.".into());
        self.confirm_net(
            RefOp::ForcePush {
                remote,
                full_ref,
                source,
                expect: theirs,
                label,
            },
            lines,
            true,
        );
    }

    /// The DANGER question was answered Yes: force, but only while the
    /// remote still holds what the question showed.
    pub(crate) fn execute_force_push(
        &mut self,
        remote: String,
        full_ref: String,
        source: String,
        expect: String,
        label: String,
    ) {
        // Recorded only when the push went through (`NetDone::Record`).
        let action = UndoAction::ForcePushed {
            remote: remote.clone(),
            full_ref: full_ref.clone(),
            before: expect.clone(),
            after: source.clone(),
        };
        tracing::info!("force-pushing {full_ref} on {remote}: {expect} -> {source}");
        self.start_net_job(
            format!("Force-pushing {label} to {remote}"),
            NetDone::Record(action),
            move |repo| {
                // With a lease on `expect`: git refuses when the remote moved again.
                git::force_push(repo, &remote, &source, &full_ref, &expect).map_err(|e| match e {
                    git::Error::PushRejected(_) => git::Error::Cli(format!(
                        "{label} on {remote} changed again since the question"
                    )),
                    other => other,
                })?;
                Ok(format!(
                    "Force-pushed {label}: {remote} had {}, has {} now. U puts the old one back.",
                    short(&expect),
                    short(&source)
                ))
            },
        );
    }

    /// The DANGER confirm of a delete on the remote was answered Yes.
    pub(crate) fn execute_delete_on_remote(
        &mut self,
        remote: String,
        full_ref: String,
        object: String,
        label: String,
    ) {
        let action = UndoAction::RemoteDeleted {
            remote: remote.clone(),
            full_ref: full_ref.clone(),
            object,
        };
        tracing::info!("deleting {full_ref} on {remote}");
        self.start_net_job(
            format!("Deleting {label} on {remote}"),
            NetDone::Record(action),
            move |repo| {
                git::delete_on_remote(repo, &remote, &full_ref)?;
                Ok(format!("Deleted {label} on {remote}. U: undo"))
            },
        );
    }

    /// Undo of something on the remote: it needs the network, so it runs
    /// like every other remote command instead of blocking the screen.
    pub(crate) fn execute_remote_undo(&mut self, id: String, action: UndoAction) {
        let label = format!("Undoing \"{}\"", action.title());
        self.start_net_job(label, NetDone::UndoDone { id }, move |repo| {
            action.apply(repo).map(|done| format!("Undone: {done}"))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::time::Duration;

    /// The app on a test repository with a remote, the local branches open.
    fn app(name: &str) -> (App, std::path::PathBuf) {
        let dir = repo(name);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_refs(RefGroup::Local);
        (app, dir)
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// Put the cursor on the ref called `name` of the list `group`.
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

    /// A push that creates the branch or the tag on the remote is
    /// recorded: `U` asks with DANGER and deletes it there again, and the
    /// branch that tracks it since tracks nothing. A push to a branch the
    /// remote has is not recorded. The remote moved since the push: the
    /// undo is refused and nothing is deleted.
    #[test]
    fn u_takes_back_a_push_that_created_the_ref_on_the_remote() {
        let (mut app, dir) = app("net-push-undo");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full_ref: &str| git::ref_hash(&origin, full_ref);
        let push = |app: &mut App, group: RefGroup, name: &str| {
            select(app, group, name);
            press(app, KeyCode::Char('w'));
            press(app, KeyCode::Enter);
            finish(app);
        };
        let undo = |app: &mut App| {
            press(app, KeyCode::Char('U'));
            let Mode::Confirm(action, yes) = app.mode().clone() else {
                panic!("no question: {}", status(app));
            };
            assert!(!yes && action.is_dangerous(), "it reaches the remote: DANGER, No preselected");
            press(app, KeyCode::Char('y'));
            finish(app);
            action.prompt_lines().join("\n")
        };

        // topic is on origin already, one commit behind: nothing to take back.
        push(&mut app, RefGroup::Local, "topic");
        assert_eq!(on_origin("refs/heads/topic"), git::ref_hash(&dir, "refs/heads/topic"));
        assert!(!status(&app).contains("U: undo"), "{}", status(&app));
        assert_eq!(app.undo.len(), 0);

        // done was never pushed.
        push(&mut app, RefGroup::Local, "done");
        assert!(status(&app).ends_with("U: undo"), "{}", status(&app));
        assert!(on_origin("refs/heads/done").is_some());
        assert_eq!(git::upstream_of(&dir, "done").as_deref(), Some("origin/done"));
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(entry.action.title(), "Pushed branch done to origin (new there)");
        let text = undo(&mut app);
        assert!(text.contains("Deletes it on origin again"), "{text}");
        assert_eq!(on_origin("refs/heads/done"), None, "{}", status(&app));
        assert_eq!(git::upstream_of(&dir, "done"), None);
        assert!(status(&app).contains("Deleted branch done on origin again. done tracks nothing again."), "{}", status(&app));
        assert!(git::ref_hash(&dir, "refs/heads/done").is_some(), "the local branch stays");
        assert_eq!(app.undo.len(), 0);

        // A tag; somebody moves it on the remote before the undo.
        push(&mut app, RefGroup::Tag, "v1");
        assert!(status(&app).ends_with("U: undo"), "{}", status(&app));
        let moved = git::ref_hash(&dir, "refs/heads/main").unwrap();
        run(&origin, &["update-ref", "refs/tags/v1", &moved]);
        undo(&mut app);
        assert!(status(&app).contains("changed since the push; nothing deleted"), "{}", status(&app));
        assert_eq!(on_origin("refs/tags/v1"), Some(moved));
        assert_eq!(app.undo.len(), 1, "the entry stays");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The open choice popup.
    fn choice(app: &App) -> &RefChoice {
        assert!(matches!(app.mode(), Mode::RefChoice), "no choice asked: {:?}", app.status_message);
        app.ref_choice.as_ref().unwrap()
    }

    /// A branch that tracks a remote branch of another name (ticket
    /// G-0089): `w` asks where to push, and `Enter` pushes under the
    /// branch's own name. Into the main branch of the remote takes a
    /// second answer and a DANGER question; into another branch only the
    /// second answer.
    #[test]
    fn a_push_into_a_branch_of_another_name_is_not_one_enter_away() {
        use crate::git::refs::testing::commit;
        let (mut app, dir) = app("net-push-other-name");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full: &str| git::ref_hash(&origin, full);
        run(&dir, &["checkout", "-q", "-b", "probe", "--track", "origin/main"]);
        commit(&dir, "p.txt", "probe 1");
        commit(&dir, "p.txt", "probe 2");
        run(&dir, &["checkout", "-q", "-b", "side", "--track", "origin/topic"]);
        commit(&dir, "s.txt", "side 1");
        run(&dir, &["checkout", "-q", "main"]);
        app.reload_refs();
        let main_before = on_origin("refs/heads/main");
        let tip = git::ref_hash(&dir, "refs/heads/probe");

        select(&mut app, RefGroup::Local, "probe");
        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/main"), main_before, "origin/main as it was");
        assert_eq!(on_origin("refs/heads/probe"), tip, "{}", status(&app));
        assert_eq!(git::upstream_of(&dir, "probe").as_deref(), Some("origin/probe"));
        assert!(status(&app).ends_with("U: undo"), "{}", status(&app));

        // Tracking origin/main again; origin/probe exists now.
        run(&dir, &["branch", "-q", "--set-upstream-to=origin/main", "probe"]);
        app.reload_refs();
        select(&mut app, RefGroup::Local, "probe");
        press(&mut app, KeyCode::Char('w'));
        let asked = choice(&app).clone();
        assert_eq!(asked.title, "Push probe");
        assert!(asked.warn_first);
        assert_eq!(asked.lines[0], "probe tracks origin/main: a branch with another name.");
        assert_eq!(asked.lines[1], "2 commits would go into origin/main.");
        assert_eq!(asked.selected, 0);
        assert_eq!(asked.options[0].label, "Push to origin/probe");
        assert_eq!(asked.options[0].help[0], "0 commits to push there. probe tracks it from now.");
        assert_eq!(asked.options[1].label, "Push into origin/main");
        assert!(asked.options[1].danger, "the main branch: red");
        // The second answer asks once more: DANGER, No preselected.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert!(confirm_is(&app, true, false), "{}", status(&app));
        let text = question(&app);
        assert!(text.contains("Push probe into origin/main?"), "{text}");
        assert!(text.contains("origin/main is the main branch of origin."), "{text}");
        assert!(text.contains("2 commits of probe go into it:"), "{text}");
        assert!(text.contains("\"probe 2\" (Tester)"), "{text}");
        assert!(text.contains("U cannot undo it."), "{text}");
        press(&mut app, KeyCode::Enter);
        assert!(app.net_job.is_none(), "Enter is No");
        assert_eq!(on_origin("refs/heads/main"), main_before);
        // Yes: it goes into origin/main, as asked.
        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('y'));
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/main"), tip, "{}", status(&app));

        // Another name that is not the main branch: no second question.
        let side = git::ref_hash(&dir, "refs/heads/side");
        select(&mut app, RefGroup::Local, "side");
        press(&mut app, KeyCode::Char('w'));
        let asked = choice(&app).clone();
        assert_eq!(asked.options[0].label, "Push as origin/side");
        assert!(!asked.options[1].danger);
        assert_eq!(asked.options[1].help[0], "1 commit of side goes into topic.");
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/topic"), side, "{}", status(&app));
        assert_eq!(on_origin("refs/heads/side"), None);
        cleanup(&dir);
    }

    /// The same from the commit list: `w` on a commit of a branch that
    /// tracks `origin/main` under another name, then `Enter`.
    #[test]
    fn push_up_to_a_commit_asks_when_the_remote_branch_has_another_name() {
        use crate::git::refs::testing::commit;
        let dir = repo("net-push-upto-other-name");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full: &str| git::ref_hash(&origin, full);
        run(&dir, &["checkout", "-q", "-b", "probe", "--track", "origin/main"]);
        for n in 1..=3 {
            commit(&dir, "p.txt", &format!("probe {n}"));
        }
        let main_before = on_origin("refs/heads/main");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(&dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        let idx = app.commits.iter().position(|c| c.message == "probe 2").unwrap();
        app.select_commit_idx(idx);
        let second = app.commits[idx].hash.clone();

        press(&mut app, KeyCode::Char('w'));
        let asked = choice(&app).clone();
        assert_eq!(asked.title, format!("Push probe up to {}", &second[..7]));
        assert_eq!(asked.lines[1], format!("2 commits would go into origin/main up to {}.", &second[..7]));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/main"), main_before, "origin/main as it was");
        assert_eq!(on_origin("refs/heads/probe").as_deref(), Some(second.as_str()), "{}", status(&app));
        assert_eq!(git::upstream_of(&dir, "probe").as_deref(), Some("origin/probe"));
        assert!(status(&app).contains("1 commit still local."), "{}", status(&app));
        cleanup(&dir);
    }

    /// The force-push question of a branch that tracks another name says so.
    #[test]
    fn the_force_push_question_names_a_branch_of_another_name() {
        let (mut app, dir) = app("net-force-other-name");
        rewrite_topic(&dir);
        run(&dir, &["branch", "-q", "work", "topic"]);
        app.execute_push(PushWhat::Branch {
            remote: "origin".into(),
            local: "work".into(),
            remote_branch: "topic".into(),
            set_upstream: false,
        });
        finish(&mut app);
        finish(&mut app);
        assert!(confirm_is(&app, true, false), "{}", status(&app));
        assert!(question(&app).contains("work tracks it: a branch with another name."), "{}", question(&app));
        press(&mut app, KeyCode::Enter);
        // Under its own name: the line is not there.
        app.execute_push(push_of("topic"));
        finish(&mut app);
        finish(&mut app);
        assert!(!question(&app).contains("another name"), "{}", question(&app));
        cleanup(&dir);
    }

    /// Let the background command end and its result land.
    fn finish(app: &mut App) {
        for _ in 0..500 {
            app.maybe_finish_net_job();
            if app.net_job.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the network command did not end");
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    /// A confirm is open, with this DANGER flag and this answer selected.
    fn confirm_is(app: &App, danger: bool, yes: bool) -> bool {
        matches!(app.mode(), Mode::Confirm(ConfirmAction::RefOp { danger: d, .. }, y)
            if *d == danger && *y == yes)
    }

    /// The text of the open confirm.
    fn question(app: &App) -> String {
        match app.mode() {
            Mode::Confirm(action, _) => action.prompt_lines().join("\n"),
            _ => panic!("no question asked: {:?}", app.status_message),
        }
    }

    /// A push git refuses because the remote has a commit ours does not
    /// build on: a force-push is offered where the settings allow it —
    /// DANGER, No preselected, the commit to be lost named — and goes
    /// through with a lease; `U` forces the old commit back.
    #[test]
    fn a_refused_push_offers_a_force_push() {
        let (mut app, dir) = app("net-force");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full: &str| git::ref_hash(&origin, full);
        let local = |full: &str| git::ref_hash(&dir, full);
        // topic has a pushed commit; rewrite it here.
        run(&dir, &["checkout", "-q", "topic"]);
        run(&dir, &["reset", "-q", "--hard", "origin/topic"]);
        run(&dir, &["commit", "-q", "--amend", "-m", "topic one, reworded"]);
        let theirs = on_origin("refs/heads/topic").unwrap();
        let ours = local("refs/heads/topic").unwrap();
        let push = |branch: &str| PushWhat::Branch {
            remote: "origin".into(),
            local: branch.into(),
            remote_branch: branch.into(),
            set_upstream: false,
        };

        // Offering switched off: the refusal is an error, nothing asked.
        app.settings.resolved.force_push = Some(crate::settings::ForcePush {
            offer: false,
            ..Default::default()
        });
        app.execute_push(push("topic"));
        finish(&mut app);
        assert!(matches!(app.mode(), Mode::Refs));
        assert!(status(&app).contains("Offering a force-push is off"), "{}", status(&app));
        assert_eq!(on_origin("refs/heads/topic").as_deref(), Some(theirs.as_str()));

        // On (the default): asked.
        app.settings.resolved.force_push = None;
        app.execute_push(push("topic"));
        finish(&mut app);
        assert!(confirm_is(&app, true, false), "DANGER, No preselected: {}", status(&app));
        let text = question(&app);
        assert!(text.contains("origin/topic has 1 commit"), "{text}");
        assert!(text.contains("\"topic one\" (Tester)"), "{text}");
        assert!(text.contains("Your 1 commit takes their place."), "{text}");
        assert!(!text.contains("main branch"), "{text}");
        // Enter is No.
        press(&mut app, KeyCode::Enter);
        assert!(app.net_job.is_none());
        assert_eq!(on_origin("refs/heads/topic").as_deref(), Some(theirs.as_str()));

        app.execute_push(push("topic"));
        finish(&mut app);
        press(&mut app, KeyCode::Char('y'));
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/topic").as_deref(), Some(ours.as_str()));
        assert!(status(&app).starts_with("Force-pushed topic"), "{}", status(&app));

        // Undo: DANGER too; the remote gets the old commit back.
        app.request_undo();
        assert!(confirm_is(&app, true, false));
        press(&mut app, KeyCode::Char('y'));
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/topic").as_deref(), Some(theirs.as_str()), "{}", status(&app));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The main branch and tags are not offered a force-push unless the
    /// settings allow it; the refusal names the setting.
    #[test]
    fn main_branch_and_tags_need_their_own_setting() {
        let (mut app, dir) = app("net-force-main");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full: &str| git::ref_hash(&origin, full);
        run(&dir, &["commit", "-q", "--amend", "-m", "main, reworded"]);
        let theirs = on_origin("refs/heads/main").unwrap();
        let main = PushWhat::Branch {
            remote: "origin".into(),
            local: "main".into(),
            remote_branch: "main".into(),
            set_upstream: false,
        };
        app.execute_push(main.clone());
        finish(&mut app);
        assert!(matches!(app.mode(), Mode::Refs));
        assert!(status(&app).contains("Force-push: allow on the main branch"), "{}", status(&app));
        assert_eq!(on_origin("refs/heads/main").as_deref(), Some(theirs.as_str()));

        let allow = |main: bool, tags: bool| crate::settings::ForcePush { offer: true, main, tags };
        app.settings.resolved.force_push = Some(allow(true, false));
        app.execute_push(main);
        finish(&mut app);
        assert!(confirm_is(&app, true, false));
        assert!(question(&app).contains("This is the main branch."), "{}", question(&app));
        press(&mut app, KeyCode::Char('n'));

        // A tag that is on the remote at another commit.
        run(&dir, &["push", "-q", "origin", "v1"]);
        run(&dir, &["tag", "-f", "v1", "topic"]);
        let tag = PushWhat::Tag {
            remote: "origin".into(),
            name: "v1".into(),
        };
        let there = on_origin("refs/tags/v1").unwrap();
        app.execute_push(tag.clone());
        finish(&mut app);
        assert!(status(&app).contains("Force-push: allow for tags"), "{}", status(&app));
        assert_eq!(on_origin("refs/tags/v1").as_deref(), Some(there.as_str()));

        app.settings.resolved.force_push = Some(allow(false, true));
        app.execute_push(tag);
        finish(&mut app);
        assert!(confirm_is(&app, true, false), "{}", status(&app));
        let text = question(&app);
        assert!(text.contains("tag v1 is on origin at another commit.") && text.contains("  from ") && text.contains("  to   "), "{text}");
        press(&mut app, KeyCode::Char('y'));
        finish(&mut app);
        assert_eq!(on_origin("refs/tags/v1"), git::tag_object(&dir, "v1"), "{}", status(&app));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `w` in the commit list pushes the current branch up to the selected
    /// commit and no further; what is newer stays local.
    #[test]
    fn push_up_to_the_selected_commit() {
        use crate::git::refs::testing::commit;
        let dir = repo("net-push-upto");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full: &str| git::ref_hash(&origin, full);
        let local = |full: &str| git::ref_hash(&dir, full);
        for n in 1..=4 {
            commit(&dir, "m.txt", &format!("local {n}"));
        }
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let reload = |app: &mut App| {
            let commits = git::load_commits(&dir, app.commit_sort).unwrap();
            app.replace_commits(commits);
        };
        let select = |app: &mut App, message: &str| -> String {
            let idx = (app.commits.iter())
                .position(|c| c.message == message)
                .unwrap_or_else(|| panic!("{message} not in the list"));
            app.select_commit_idx(idx);
            assert_eq!(app.selected_commit_index(), Some(idx));
            app.commits[idx].hash.clone()
        };
        let question = |app: &App| match app.mode() {
            Mode::Confirm(action, _) => action.prompt_lines().join("\n"),
            _ => panic!("no question asked: {:?}", app.status_message),
        };
        reload(&mut app);
        let tip = local("refs/heads/main").unwrap();
        let before = on_origin("refs/heads/main");

        // Two of the four: asked first, Yes preselected, No changes nothing.
        let second = select(&mut app, "local 2");
        press(&mut app, KeyCode::Char('w'));
        assert!(confirm_is(&app, false, true));
        let text = question(&app);
        assert!(text.contains(&format!("Push main to origin/main up to {}?", &second[..7])), "{text}");
        assert!(text.contains("\"local 2\" (Tester)"), "{text}");
        assert!(text.contains("2 commits go, 2 newer stay local."), "{text}");
        assert!(text.contains("U can undo it only when it creates the branch there."), "{text}");
        press(&mut app, KeyCode::Char('n'));
        assert!(app.net_job.is_none());
        assert_eq!(on_origin("refs/heads/main"), before);

        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Enter);
        assert!(app.net_job.as_ref().unwrap().label.contains("Pushing main up to"));
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/main").as_deref(), Some(second.as_str()));
        assert_eq!(local("refs/heads/main").as_deref(), Some(tip.as_str()), "local as it was");
        assert!(status(&app).contains("Pushed main up to") && status(&app).contains("2 commits still local."), "{}", status(&app));
        // The label of the remote branch is on that commit now.
        let labels = app.ref_labels.get(&second).cloned().unwrap_or_default();
        assert!(labels.iter().any(|label| label.name == "origin/main"), "{labels:?}");

        // What is on the remote already is not pushed again.
        select(&mut app, "local 1");
        press(&mut app, KeyCode::Char('w'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(status(&app).contains("already on origin/main"), "{}", status(&app));
        // One more, counted from what the remote has now.
        select(&mut app, "local 3");
        press(&mut app, KeyCode::Char('w'));
        assert!(question(&app).contains("1 commit goes, 1 newer stays local."), "{}", question(&app));
        press(&mut app, KeyCode::Esc);
        // No commit under the cursor; a detached HEAD.
        app.list_state.select(None);
        press(&mut app, KeyCode::Char('w'));
        assert!(status(&app).contains("Select the commit"));
        run(&dir, &["checkout", "-q", "--detach"]);
        select(&mut app, "local 3");
        press(&mut app, KeyCode::Char('w'));
        assert!(status(&app).contains("Not on a branch"));
        run(&dir, &["checkout", "-q", "main"]);
        // A commit of another branch is not on this one.
        let other = local("refs/heads/topic").unwrap();
        assert!(!git::is_ancestor(&dir, &other, "refs/heads/main"));

        // A branch that was never pushed: its first commit only, and it
        // tracks the remote branch afterwards.
        run(&dir, &["checkout", "-q", "-b", "fresh"]);
        commit(&dir, "f.txt", "fresh 1");
        commit(&dir, "f.txt", "fresh 2");
        reload(&mut app);
        let first = select(&mut app, "fresh 1");
        press(&mut app, KeyCode::Char('w'));
        let text = question(&app);
        assert!(text.contains("First push: fresh will track origin/fresh."), "{text}");
        assert!(text.contains("1 newer stays local."), "{text}");
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/fresh").as_deref(), Some(first.as_str()));
        assert_eq!(git::upstream_of(&dir, "fresh").as_deref(), Some("origin/fresh"));
        assert!(status(&app).contains("fresh tracks it now"), "{}", status(&app));

        // The remote branch is not under the commit: said before, refused
        // by git, nothing changed anywhere.
        run(&dir, &["checkout", "-q", "main"]);
        run(&dir, &["reset", "-q", "--hard", "HEAD~3"]);
        commit(&dir, "m.txt", "another way");
        reload(&mut app);
        let diverged = select(&mut app, "another way");
        press(&mut app, KeyCode::Char('w'));
        assert!(question(&app).contains("has other commits: git will refuse."), "{}", question(&app));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        // main: no force-push is offered for it unless the settings allow.
        assert!(status(&app).contains("Push refused, nothing changed"), "{}", status(&app));
        assert!(status(&app).contains("main branch is off"), "{}", status(&app));
        assert!(app.net_job.is_none() && !matches!(app.mode(), Mode::Confirm(..)));
        assert_eq!(on_origin("refs/heads/main").as_deref(), Some(second.as_str()));
        assert_eq!(local("refs/heads/main").as_deref(), Some(diverged.as_str()));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn push_asks_then_runs_in_the_background() {
        let (mut app, dir) = app("net-push");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full: &str| git::ref_hash(&origin, full);

        // In step: nothing to push, nothing asked.
        select(&mut app, RefGroup::Local, "main");
        press(&mut app, KeyCode::Char('w'));
        assert!(matches!(app.mode(), Mode::Refs));
        assert!(status(&app).contains("Nothing to push"));

        // One commit ahead: plain confirm, Yes preselected.
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('w'));
        assert!(confirm_is(&app, false, true));
        if let Mode::Confirm(action, _) = app.mode() {
            let text = action.prompt_lines().join("\n");
            assert!(text.contains("Push topic to origin/topic?"), "{text}");
            assert!(text.contains("1 commit to push."), "{text}");
        }
        press(&mut app, KeyCode::Enter);
        assert!(app.net_job.is_some(), "runs in the background");
        // A second command is refused while the first runs.
        press(&mut app, KeyCode::Char('f'));
        assert!(status(&app).contains("Still working") || app.net_job.is_none());
        finish(&mut app);
        assert_eq!(
            on_origin("refs/heads/topic"),
            git::ref_hash(&dir, "refs/heads/topic")
        );
        assert!(status(&app).contains("Pushed topic to origin/topic"));

        // Never pushed: first push sets the upstream.
        select(&mut app, RefGroup::Local, "done");
        press(&mut app, KeyCode::Char('w'));
        if let Mode::Confirm(action, _) = app.mode() {
            assert!(action.prompt_lines().join("\n").contains("First push"));
        }
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(
            git::upstream_of(&dir, "done").as_deref(),
            Some("origin/done")
        );

        // A tag.
        select(&mut app, RefGroup::Tag, "v2");
        press(&mut app, KeyCode::Char('w'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(git::tag_object(&origin, "v2"), git::tag_object(&dir, "v2"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn delete_on_the_remote_is_danger_and_can_be_pushed_back() {
        let (mut app, dir) = app("net-delete");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = |full: &str| git::ref_hash(&origin, full);
        let tip = on_origin("refs/heads/topic").unwrap();

        select(&mut app, RefGroup::Remote, "origin/topic");
        press(&mut app, KeyCode::Char('X'));
        assert!(confirm_is(&app, true, false), "DANGER, No preselected");
        press(&mut app, KeyCode::Enter);
        assert!(app.net_job.is_none() && on_origin("refs/heads/topic").is_some());

        press(&mut app, KeyCode::Char('X'));
        press(&mut app, KeyCode::Char('y'));
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/topic"), None);
        assert!(status(&app).contains("Deleted branch topic on origin"));
        assert!(
            git::ref_hash(&dir, "refs/heads/topic").is_some(),
            "local stays"
        );

        // Undo is outward too: DANGER, default No, then in the background.
        press(&mut app, KeyCode::Char('U'));
        assert!(confirm_is(&app, true, false));
        press(&mut app, KeyCode::Char('y'));
        finish(&mut app);
        assert_eq!(on_origin("refs/heads/topic"), Some(tip));
        assert_eq!(app.undo.len(), 0);

        // A local branch stands for the remote branch it tracks.
        select(&mut app, RefGroup::Local, "done");
        press(&mut app, KeyCode::Char('X'));
        assert!(matches!(app.mode(), Mode::Refs));
        assert!(status(&app).contains("no branch on a remote"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// `f` fetches from every numbered view, not only from the branches.
    #[test]
    fn f_fetches_from_every_view() {
        let (mut app, dir) = app("net-f-everywhere");
        for view in crate::app::features::views::VIEW_KEYS {
            press(&mut app, KeyCode::Char('1'));
            press(&mut app, KeyCode::Char(view));
            press(&mut app, KeyCode::Char('f'));
            assert_eq!(
                app.net_job.as_ref().map(|job| job.label.as_str()),
                Some("Fetching all remotes"),
                "f in view {view}"
            );
            finish(&mut app);
            assert!(
                status(&app).starts_with("Fetched:"),
                "view {view}: {}",
                status(&app)
            );
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn fetch_brings_new_and_prunes_gone_branches() {
        let (mut app, dir) = app("net-fetch");
        let origin = dir.parent().unwrap().join("origin.git");
        run(&origin, &["branch", "from-elsewhere", "main"]);
        run(&origin, &["branch", "-D", "topic"]);
        press(&mut app, KeyCode::Char('f'));
        assert_eq!(app.net_job.as_ref().unwrap().label, "Fetching all remotes");
        finish(&mut app);
        assert!(status(&app).contains("1 new") && status(&app).contains("1 pruned"));
        let refs = app.refs.as_ref().unwrap();
        let listed = |name: &str| refs.entries.iter().any(|entry| entry.name == name);
        assert!(listed("origin/from-elsewhere") && !listed("origin/topic"));
        assert!(refs.last_fetch.is_some());

        // A remote that cannot be reached: an error on the status line.
        run(
            &dir,
            &["remote", "set-url", "origin", "/nonexistent/ghh.git"],
        );
        press(&mut app, KeyCode::Char('f'));
        finish(&mut app);
        assert!(status(&app).contains("failed, nothing changed"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A push of `branch` to the branch of the same name on origin.
    fn push_of(branch: &str) -> PushWhat {
        PushWhat::Branch {
            remote: "origin".into(),
            local: branch.into(),
            remote_branch: branch.into(),
            set_upstream: false,
        }
    }

    /// topic rewritten here: its pushed commit amended. Returns what the
    /// remote holds and what is here.
    fn rewrite_topic(dir: &Path) -> (String, String) {
        run(dir, &["checkout", "-q", "topic"]);
        run(dir, &["reset", "-q", "--hard", "origin/topic"]);
        run(dir, &["commit", "-q", "--amend", "-m", "topic one, reworded"]);
        let theirs = git::ref_hash(dir, "refs/remotes/origin/topic").unwrap();
        (theirs, git::ref_hash(dir, "refs/heads/topic").unwrap())
    }

    /// The remote is asked about its tags when the Tags list is shown,
    /// not before; a reload keeps the answer, `r` and a push ask again.
    #[test]
    fn tags_are_checked_against_the_remote_beside_the_ui() {
        use crate::app::features::refs::{OnRemote, RemoteTags};
        let (mut app, dir) = app("net-remote-tags");
        // Poll until the remote has answered.
        let answered = |app: &mut App| {
            for _ in 0..500 {
                app.maybe_poll_refs();
                if !matches!(
                    app.refs.as_ref().unwrap().remote_tags,
                    RemoteTags::NotAsked | RemoteTags::Asking { .. }
                ) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the remote did not answer");
        };
        let on_remote = |app: &App, name: &str| {
            let refs = app.refs.as_ref().unwrap();
            let entry = refs.entries.iter().find(|entry| entry.name == name).unwrap();
            refs.on_remote(entry)
        };
        app.maybe_poll_refs();
        assert_eq!(app.refs.as_ref().unwrap().remote_tags, RemoteTags::NotAsked, "branches: no question");
        select(&mut app, RefGroup::Tag, "v2");
        answered(&mut app);
        assert_eq!(on_remote(&app, "v1"), OnRemote::No);
        assert_eq!(on_remote(&app, "v2"), OnRemote::No);

        // Pushed from outside: a reload does not ask, `r` does.
        run(&dir, &["push", "-q", "origin", "refs/tags/v2"]);
        app.reload_refs();
        answered(&mut app);
        assert_eq!(on_remote(&app, "v2"), OnRemote::No, "the answer is kept over a reload");
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(on_remote(&app, "v2"), OnRemote::Asking);
        answered(&mut app);
        assert_eq!(on_remote(&app, "v2"), OnRemote::Yes, "annotated: by its commit");
        assert_eq!(on_remote(&app, "v1"), OnRemote::No);

        // The tag moved here: the remote has another commit under the name.
        run(&dir, &["tag", "-f", "v2", "v1"]);
        app.reload_refs();
        assert!(matches!(on_remote(&app, "v2"), OnRemote::Differs(_)));

        // A remote that cannot be reached says nothing about any tag.
        run(&dir, &["remote", "set-url", "origin", "/nonexistent/ghh-test.git"]);
        press(&mut app, KeyCode::Char('r'));
        answered(&mut app);
        assert_eq!(on_remote(&app, "v1"), OnRemote::Unknown);
        run(&dir, &["remote", "remove", "origin"]);
        press(&mut app, KeyCode::Char('r'));
        answered(&mut app);
        assert_eq!(on_remote(&app, "v1"), OnRemote::NoRemote);

        // `tags_remote_check: false`: nothing is asked by itself, not
        // after a network command either; `r` on the tags asks.
        app.settings.resolved.tags_remote_check = Some(false);
        app.refs.as_mut().unwrap().ask_remote_tags_again();
        app.maybe_poll_refs();
        assert_eq!(app.refs.as_ref().unwrap().remote_tags, RemoteTags::NotAsked);
        press(&mut app, KeyCode::Char('r'));
        assert_ne!(app.refs.as_ref().unwrap().remote_tags, RemoteTags::NotAsked, "asked by hand");
        cleanup(&dir);
    }

    /// `w` where there is nothing to push or nowhere to push to: said on
    /// the status line, nothing asked, nothing started.
    #[test]
    fn w_says_why_it_does_not_push() {
        let (mut app, dir) = app("net-no-push");
        let refused = |app: &mut App, group: RefGroup, name: &str| -> String {
            app.status_message = None;
            select(app, group, name);
            press(app, KeyCode::Char('w'));
            assert!(matches!(app.mode(), Mode::Refs), "{name}: nothing asked");
            assert!(app.net_job.is_none(), "{name}: nothing started");
            status(app).to_string()
        };
        assert_eq!(
            refused(&mut app, RefGroup::Remote, "origin/topic"),
            "A remote branch is not pushed: select the local branch (2)."
        );
        assert_eq!(refused(&mut app, RefGroup::Local, "main"), "Nothing to push: main is in step.");
        // Only behind: a pull is what it needs.
        run(&dir, &["branch", "-f", "topic", "v1"]);
        app.reload_refs();
        assert_eq!(
            refused(&mut app, RefGroup::Local, "topic"),
            "Nothing to push: topic is 1 behind origin/topic."
        );

        // No remote at all.
        run(&dir, &["remote", "remove", "origin"]);
        app.reload_refs();
        assert_eq!(refused(&mut app, RefGroup::Local, "done"), "No remote to push to.");
        assert_eq!(refused(&mut app, RefGroup::Tag, "v1"), "No remote to push to.");
        app.status_message = None;
        press(&mut app, KeyCode::Char('X'));
        assert!(matches!(app.mode(), Mode::Refs));
        assert_eq!(status(&app), "No remote to delete the tag on.");
        select(&mut app, RefGroup::Local, "main");
        press(&mut app, KeyCode::Char('X'));
        assert!(matches!(app.mode(), Mode::Refs));
        assert_eq!(status(&app), "main has no branch on a remote to delete.");
        cleanup(&dir);
    }

    /// The push question says what will happen: a branch that is ahead
    /// and behind is announced as one git will refuse; a branch whose
    /// remote branch is gone is a first push again; a tag names where it
    /// points. No starts nothing.
    #[test]
    fn the_push_question_says_what_goes_where() {
        use crate::git::refs::testing::commit;
        let (mut app, dir) = app("net-push-question");
        let origin = dir.parent().unwrap().join("origin.git");
        // topic: one commit here that the remote branch is not under.
        run(&dir, &["checkout", "-q", "topic"]);
        run(&dir, &["reset", "-q", "--hard", "v1"]);
        commit(&dir, "t.txt", "another way");
        run(&dir, &["checkout", "-q", "main"]);
        app.reload_refs();
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('w'));
        assert!(confirm_is(&app, false, true));
        let text = question(&app);
        assert!(text.contains("Push topic to origin/topic?"), "{text}");
        assert!(text.contains("1 to push, but 1 behind: git will refuse."), "{text}");
        assert!(text.contains("U can undo it only when it creates the branch there."), "{text}");
        press(&mut app, KeyCode::Char('n'));
        assert!(app.net_job.is_none(), "No starts nothing");

        // The remote branch was deleted there: the next push creates it.
        let before = git::ref_hash(&origin, "refs/heads/topic");
        run(&origin, &["branch", "-q", "-D", "topic"]);
        run(&dir, &["fetch", "-q", "--prune", "origin"]);
        app.reload_refs();
        press(&mut app, KeyCode::Char('w'));
        assert!(question(&app).contains("First push: topic will track origin/topic."), "{}", question(&app));
        press(&mut app, KeyCode::Esc);
        assert_eq!(git::ref_hash(&origin, "refs/heads/topic"), None);
        assert!(before.is_some());

        select(&mut app, RefGroup::Tag, "v2");
        press(&mut app, KeyCode::Char('w'));
        assert!(confirm_is(&app, false, true));
        let text = question(&app);
        assert!(text.contains("Push tag v2 to origin?"), "{text}");
        assert!(text.contains("U can undo it only when it creates the tag there."), "{text}");
        press(&mut app, KeyCode::Char('n'));
        assert!(app.net_job.is_none());
        assert_eq!(git::tag_object(&origin, "v2"), None, "not pushed");
        cleanup(&dir);
    }

    /// One network command at a time: while one runs, fetch, pull and a
    /// confirmed push are refused, and the first one still ends.
    #[test]
    fn a_second_network_command_waits_for_the_first() {
        let (mut app, dir) = app("net-one-at-a-time");
        let origin = dir.parent().unwrap().join("origin.git");
        let on_origin = git::ref_hash(&origin, "refs/heads/topic");
        let (release, wait) = mpsc::channel::<()>();
        app.start_net_job("Waiting for the test".into(), NetDone::Refresh, move |_| {
            let _ = wait.recv();
            Ok("Waited.".into())
        });
        assert_eq!(app.status_message, None, "the label is what the status line shows");
        let busy = "Still working: Waiting for the test. Try again when it is done.";
        for key in ['f', 'F'] {
            app.status_message = None;
            press(&mut app, KeyCode::Char(key));
            assert_eq!(status(&app), busy, "{key}");
        }
        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('w'));
        app.status_message = None;
        press(&mut app, KeyCode::Enter);
        assert_eq!(status(&app), busy, "the push");
        app.maybe_finish_net_job();
        assert_eq!(app.net_job.as_ref().unwrap().label, "Waiting for the test", "still the first");

        release.send(()).unwrap();
        finish(&mut app);
        assert_eq!(status(&app), "Waited.");
        assert_eq!(git::ref_hash(&origin, "refs/heads/topic"), on_origin, "nothing was pushed");
        cleanup(&dir);
    }

    /// `X` on a tag: DANGER, No preselected, says it is gone for everyone
    /// and that the local tag stays. Yes deletes it there only; `U`
    /// pushes the same tag back after its own DANGER question.
    #[test]
    fn x_on_a_tag_deletes_it_on_the_remote_and_u_pushes_it_back() {
        let (mut app, dir) = app("net-delete-tag");
        let origin = dir.parent().unwrap().join("origin.git");
        run(&dir, &["push", "-q", "origin", "v2"]);
        let object = git::tag_object(&dir, "v2").unwrap();
        let there = || git::tag_object(&origin, "v2");
        assert_eq!(there().as_deref(), Some(object.as_str()));

        select(&mut app, RefGroup::Tag, "v2");
        press(&mut app, KeyCode::Char('X'));
        assert!(confirm_is(&app, true, false), "DANGER, No preselected");
        let text = question(&app);
        assert!(text.contains("Delete tag v2 on origin?"), "{text}");
        assert!(text.contains("It is gone for everyone using origin."), "{text}");
        assert!(text.contains("\"main two\""), "the commit is named: {text}");
        assert!(text.contains("What is local stays as it is."), "{text}");
        for no in [KeyCode::Enter, KeyCode::Char('n'), KeyCode::Esc] {
            press(&mut app, no);
            assert!(app.net_job.is_none(), "{no:?} starts nothing");
            assert!(there().is_some());
            press(&mut app, KeyCode::Char('X'));
        }
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(app.net_job.as_ref().unwrap().label, "Deleting tag v2 on origin");
        finish(&mut app);
        assert_eq!(there(), None);
        assert_eq!(git::tag_object(&dir, "v2").as_deref(), Some(object.as_str()), "local stays");
        assert_eq!(status(&app), "Deleted tag v2 on origin. U: undo");
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(entry.action.title(), "Deleted tag v2 on origin");
        assert!(entry.action.is_remote());

        press(&mut app, KeyCode::Char('U'));
        assert!(confirm_is(&app, true, false), "outward: DANGER, No preselected");
        let text = question(&app);
        assert!(text.contains("Pushes it back to origin (needs the network)."), "{text}");
        press(&mut app, KeyCode::Enter);
        assert!(app.net_job.is_none() && there().is_none(), "Enter is No");
        assert_eq!(app.undo.len(), 1);
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Char('y'));
        assert!(app.net_job.as_ref().unwrap().label.starts_with("Undoing \"Deleted tag v2"));
        finish(&mut app);
        assert_eq!(there().as_deref(), Some(object.as_str()), "the same tag object");
        assert_eq!(status(&app), "Undone: Pushed tag v2 back to origin.");
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// `X` on a local branch deletes the remote branch it tracks and
    /// leaves the local one. The undo is refused, and kept, when the
    /// branch exists on the remote again.
    #[test]
    fn x_on_a_local_branch_deletes_the_branch_it_tracks() {
        let (mut app, dir) = app("net-delete-tracked");
        let origin = dir.parent().unwrap().join("origin.git");
        let there = || git::ref_hash(&origin, "refs/heads/topic");
        let local = git::ref_hash(&dir, "refs/heads/topic");

        select(&mut app, RefGroup::Local, "topic");
        press(&mut app, KeyCode::Char('X'));
        assert!(confirm_is(&app, true, false));
        let text = question(&app);
        assert!(text.contains("Delete branch topic on origin?"), "{text}");
        assert!(text.contains("\"topic one\""), "what the remote has, not the local tip: {text}");
        press(&mut app, KeyCode::Char('y'));
        finish(&mut app);
        assert_eq!(there(), None);
        assert_eq!(git::ref_hash(&dir, "refs/heads/topic"), local, "local stays");
        assert_eq!(status(&app), "Deleted branch topic on origin. U: undo");
        let refs = app.refs.as_ref().unwrap();
        assert!(refs.entries.iter().all(|entry| entry.name != "origin/topic"), "lists reloaded");

        // Somebody pushed it again meanwhile.
        run(&dir, &["push", "-q", "origin", "topic"]);
        let pushed = there();
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Char('y'));
        finish(&mut app);
        assert!(status(&app).contains("failed, nothing changed"), "{}", status(&app));
        assert!(status(&app).contains("branch topic exists on origin again; nothing pushed"), "{}", status(&app));
        assert_eq!(there(), pushed, "not overwritten");
        assert_eq!(app.undo.len(), 1, "the entry stays");
        cleanup(&dir);
    }

    /// A force-push goes through only while the remote still holds what
    /// the question showed, and its undo only while the remote is where
    /// the force-push left it: otherwise nothing is pushed.
    #[test]
    fn a_force_push_and_its_undo_stop_when_the_remote_moved_again() {
        let (mut app, dir) = app("net-force-lease");
        let origin = dir.parent().unwrap().join("origin.git");
        let there = || git::ref_hash(&origin, "refs/heads/topic").unwrap();
        let (theirs, ours) = rewrite_topic(&dir);
        let main = git::ref_hash(&dir, "refs/heads/main").unwrap();
        let force = |app: &mut App, expect: &str| {
            app.execute_force_push(
                "origin".into(),
                "refs/heads/topic".into(),
                ours.clone(),
                expect.into(),
                "topic".into(),
            );
            finish(app);
        };

        // The question showed something the remote no longer holds.
        force(&mut app, &main);
        assert!(status(&app).contains("failed, nothing changed"), "{}", status(&app));
        assert!(status(&app).contains("topic on origin changed again since the question"), "{}", status(&app));
        assert_eq!(there(), theirs);
        assert_eq!(app.undo.len(), 0, "nothing recorded");

        force(&mut app, &theirs);
        assert_eq!(there(), ours);
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(entry.action.title(), "Force-pushed branch topic to origin");
        assert_eq!(
            entry.action,
            UndoAction::ForcePushed {
                remote: "origin".into(),
                full_ref: "refs/heads/topic".into(),
                before: theirs.clone(),
                after: ours.clone(),
            }
        );

        // Somebody pushed on top of the forced branch.
        run(&origin, &["update-ref", "refs/heads/topic", &main]);
        app.request_undo();
        assert!(confirm_is(&app, true, false));
        press(&mut app, KeyCode::Char('y'));
        finish(&mut app);
        assert!(
            status(&app).contains("branch topic on origin changed since the force-push; nothing pushed"),
            "{}",
            status(&app)
        );
        assert_eq!(there(), main, "what they pushed is still there");
        assert_eq!(app.undo.len(), 1, "the entry stays");
        cleanup(&dir);
    }

    /// The look at the remote before the force-push question: when the
    /// remote holds what is here, or turned out to be under it, or the
    /// branch is gone here, no DANGER question is asked.
    #[test]
    fn no_force_push_is_asked_about_when_none_is_needed() {
        let (mut app, dir) = app("net-force-unneeded");
        let origin = dir.parent().unwrap().join("origin.git");
        let here = git::ref_hash(&dir, "refs/heads/topic").unwrap();
        let there = git::ref_hash(&origin, "refs/heads/topic").unwrap();

        app.ask_force_push(push_of("topic"), here.clone());
        assert!(matches!(app.mode(), Mode::Refs) && app.net_job.is_none());
        assert_eq!(status(&app), "topic on origin is what you have. Nothing to push.");

        app.ask_force_push(push_of("no-such"), there.clone());
        assert!(matches!(app.mode(), Mode::Refs) && app.net_job.is_none());
        assert_eq!(status(&app), "no-such is not here any more. Nothing pushed.");

        // The remote is under ours: an ordinary push, not a forced one.
        app.ask_force_push(push_of("topic"), there);
        assert!(matches!(app.mode(), Mode::Refs), "nothing asked");
        assert_eq!(app.net_job.as_ref().unwrap().label, "Pushing topic to origin");
        finish(&mut app);
        assert_eq!(git::ref_hash(&origin, "refs/heads/topic"), Some(here));
        assert_eq!(status(&app), "Pushed topic to origin/topic.");
        assert_eq!(app.undo.len(), 0, "a push is not undoable");
        cleanup(&dir);
    }
}

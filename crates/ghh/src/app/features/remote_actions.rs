//! Fetch, push and delete on the remote, from the Refs screen. Each runs
//! on a background thread (`NetJob`): the screen stays usable, the status
//! line says what is running, and the result lands when it is done.
//! Ticket G-0013, phase 4.

use crate::app::App;
use crate::app::features::ref_actions::RefOp;
use crate::app::features::undo::UndoAction;
use crate::app::models::{ConfirmAction, Mode};
use crate::git::{self, RefGroup};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Instant;

/// What to push.
#[derive(Debug, Clone, PartialEq)]
pub enum PushWhat {
    Branch {
        remote: String,
        local: String,
        remote_branch: String,
        /// First push: the local branch tracks the remote one afterwards.
        set_upstream: bool,
    },
    Tag {
        remote: String,
        name: String,
    },
}

/// What happens in the app when a network command ended well.
pub(crate) enum NetDone {
    /// Lists and labels are read again.
    Refresh,
    /// The change is recorded for undo, then as `Refresh`.
    Record(UndoAction),
    /// The undo entry with this id was carried out: remove it.
    UndoDone { id: String },
}

/// A network command in flight.
pub struct NetJob {
    /// "Fetching all remotes" — shown on the status line while it runs.
    pub label: String,
    pub started: Instant,
    rx: Receiver<git::Result<String>>,
    done: NetDone,
}

fn short(hash: &str) -> &str {
    &hash[..7.min(hash.len())]
}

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
        match job.rx.try_recv() {
            Err(TryRecvError::Empty) => self.net_job = Some(job),
            Err(TryRecvError::Disconnected) => {
                self.status_message = Some(format!("{} stopped without a result.", job.label));
            }
            Ok(Err(e)) => {
                tracing::warn!("{} failed: {e}", job.label);
                // The lists are read again all the same: a refused push
                // changes nothing, a half-done fetch may have.
                self.after_ref_change(format!("{} failed, nothing changed: {e}", job.label));
            }
            Ok(Ok(said)) => {
                let repo = self.repo_path.clone();
                match job.done {
                    NetDone::Refresh => {}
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
        let cannot_undo = "Cannot be undone from ghh: nothing is ever forced.".to_string();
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
                    cannot_undo,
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
                    cannot_undo,
                ];
                self.confirm_net(
                    RefOp::Push(PushWhat::Branch {
                        remote,
                        local: entry.name,
                        remote_branch,
                        set_upstream,
                    }),
                    lines,
                    false,
                );
            }
        }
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

    fn confirm_net(&mut self, op: RefOp, lines: Vec<String>, danger: bool) {
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp { op, lines, danger },
            !danger,
        ));
    }

    /// The push confirm was answered Yes.
    pub(crate) fn execute_push(&mut self, what: PushWhat) {
        match what {
            PushWhat::Branch {
                remote,
                local,
                remote_branch,
                set_upstream,
            } => {
                let label = format!("Pushing {local} to {remote}");
                self.start_net_job(label, NetDone::Refresh, move |repo| {
                    git::push_branch(repo, &remote, &local, &remote_branch, set_upstream)?;
                    Ok(format!("Pushed {local} to {remote}/{remote_branch}."))
                });
            }
            PushWhat::Tag { remote, name } => {
                let label = format!("Pushing tag {name} to {remote}");
                self.start_net_job(label, NetDone::Refresh, move |repo| {
                    git::push_tag(repo, &remote, &name)?;
                    Ok(format!("Pushed tag {name} to {remote}."))
                });
            }
        }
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

    fn confirm_is(app: &App, danger: bool, yes: bool) -> bool {
        matches!(app.mode(), Mode::Confirm(ConfirmAction::RefOp { danger: d, .. }, y)
            if *d == danger && *y == yes)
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
}

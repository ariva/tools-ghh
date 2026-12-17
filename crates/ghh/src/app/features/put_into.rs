//! `A` in the commit list: what is staged goes into the selected commit of
//! the checked-out branch. The last commit has `m` in staging. The rewrite
//! itself is `git/put_into.rs`. Ticket G-0069.

use crate::app::App;
use crate::app::features::ref_actions::RefOp;
use crate::app::features::undo::UndoAction;
use crate::app::models::{ConfirmAction, Mode};
use crate::events::{ActionKind, AppEvent, EventTime};
use crate::git;

fn short(hash: &str) -> &str {
    &hash[..7.min(hash.len())]
}

impl App {
    /// Ask whether to put what is staged into the selected commit. Says
    /// why when it cannot, also when the change does not fit there: the
    /// question comes only when a Yes will work. A DANGER question, No
    /// preselected, when the commit is on the remote.
    pub(crate) fn ask_put_into(&mut self) {
        if self.full_history_required("changing a commit") {
            return;
        }
        // The row of the uncommitted changes and a "… hidden" row are no commit.
        let Some(hash) = self.selected_commit().map(|commit| commit.hash.clone()) else {
            self.status_message = Some("Select the commit the staged changes belong to.".into());
            return;
        };
        if let Some(state) = &self.pull_state {
            self.status_message = Some(state.refusal());
            return;
        }
        let repo = self.repo_path.clone();
        if let Some(operation) = git::operation_in_progress(&repo) {
            self.status_message = Some(format!(
                "Cannot change the commit: a {operation} is in progress. {}",
                self.how_to_end_operation()
            ));
            return;
        }
        let fit = match git::staged_fits(&repo, &hash) {
            Ok(fit) => fit,
            Err(error) => {
                self.status_message = Some(error.to_string());
                return;
            }
        };
        let (Some(head), Some(summary)) = (git::head_commit_hash(&repo), git::commit_summary(&repo, &hash)) else {
            return;
        };
        let branch = git::current_branch(&repo);
        let upstream = branch.as_ref().and_then(|branch| git::upstream_of(&repo, branch));
        let pushed_to = upstream.as_ref().filter(|name| git::is_ancestor(&repo, &hash, &format!("refs/remotes/{name}")));
        let date = self.selected_commit().map(|commit| commit.date_edit_text().chars().take(16).collect::<String>());
        let mut lines = vec![
            "Put the staged changes into this commit?".to_string(),
            String::new(),
            format!("  {summary}"),
            format!("  {}", date.unwrap_or_default()),
            String::new(),
            format!("{} file{} staged.", fit.files, if fit.files == 1 { "" } else { "s" }),
            "It keeps its message, author and date.".into(),
            match fit.above {
                0 => "It gets a new hash.".into(),
                1 => "It and the commit above it get new hashes.".into(),
                n => format!("It and the {n} commits above it get new hashes."),
            },
            "What is not staged stays as it is.".into(),
        ];
        match (&branch, &upstream, pushed_to) {
            (Some(_), _, Some(name)) => {
                lines.push(String::new());
                lines.push(format!("It is already on {name}: rewriting it"));
                lines.push("needs a force-push, and who pulled it has to".into());
                lines.push("repair their branch.".into());
            }
            (Some(_), None, _) => {
                lines.push(String::new());
                lines.push("Not known whether it is pushed: no upstream.".into());
            }
            _ => {}
        }
        lines.push(String::new());
        lines.push("U can undo this.".into());
        let danger = pushed_to.is_some();
        // `-y` answers a plain question, never a DANGER one.
        if self.yes && !danger {
            return self.execute_put_into(hash, head);
        }
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp { op: RefOp::PutInto { hash, head }, lines, danger },
            !danger,
        ));
    }

    /// The question was answered Yes. `head`: the last commit when it was
    /// asked. The cursor goes to the commit as it is now.
    pub(crate) fn execute_put_into(&mut self, hash: String, head: String) {
        let repo = self.repo_path.clone();
        let done = match git::put_staged_into(&repo, &hash, &head) {
            Ok(done) => done,
            Err(error) => {
                self.status_message = Some(format!("Nothing changed: {error}"));
                return;
            }
        };
        let branch = git::current_branch(&repo);
        self.undo.record(
            &repo,
            match &branch {
                Some(branch) => UndoAction::Amended {
                    branch: branch.clone(),
                    before: head.clone(),
                    after: done.head.clone(),
                    into: Some(done.commit.clone()),
                },
                None => UndoAction::DetachedMoved {
                    before: head.clone(),
                    after: done.head.clone(),
                    what: format!("Put staged changes into {}", short(&done.commit)),
                    staged: true,
                },
            },
        );
        // On the remote as it was: the branch and the remote differ now.
        let differs = (branch.as_deref())
            .and_then(|branch| git::upstream_of(&repo, branch))
            .filter(|name| git::is_ancestor(&repo, &hash, &format!("refs/remotes/{name}")))
            .map_or(String::new(), |name| format!(" {name} still has the old one: w pushes."));
        let lost = match git::load_commits(&repo, self.commit_sort) {
            Ok(commits) => {
                // The order of the list stays: every commit is where it was.
                let same_order = commits.len() == self.commits.len();
                self.replace_commits_moved(commits, same_order.then_some(&|idx: usize| idx))
            }
            Err(error) => format!(" Reload failed: {error}"),
        };
        if let Some(idx) = self.commit_position(&done.commit) {
            self.select_commit_idx(idx);
        }
        self.status_message = Some(format!(
            "Staged changes put into {}: it is {} now.{differs} U: undo{lost}",
            short(&hash),
            short(&done.commit),
        ));
        self.event_bus.emit(AppEvent::Action {
            kind: ActionKind::CommitModified,
            screen: self.current_screen(),
            at: EventTime::now(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::models::ContextMenuAction;
    use crate::git::refs::testing::{commit, repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::{Path, PathBuf};

    /// "one", "two" and "three" on main, each with a file of its own, and
    /// a change of the file of "one" staged; another one is not.
    fn staged(name: &str) -> (App, PathBuf) {
        let dir = repo(name);
        for name in ["one", "two", "three"] {
            commit(&dir, &format!("{name}.txt"), name);
        }
        std::fs::write(dir.join("one.txt"), "one, changed\n").unwrap();
        run(&dir, &["add", "one.txt"]);
        std::fs::write(dir.join("two.txt"), "not staged\n").unwrap();
        (open(&dir), dir)
    }

    fn open(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn select(app: &mut App, subject: &str) {
        let idx = app.commits.iter().position(|commit| commit.message == subject).unwrap();
        app.select_commit_idx(idx);
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    fn question(app: &App) -> (String, bool, bool) {
        match app.mode() {
            Mode::Confirm(ConfirmAction::RefOp { lines, danger, .. }, yes) => (lines.join("\n"), *danger, *yes),
            mode => panic!("{mode:?}, {}", status(app)),
        }
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn files(dir: &Path) -> Vec<(String, git::StageState)> {
        git::load_status(dir).unwrap().into_iter().map(|file| (file.path, file.stage_state)).collect()
    }

    #[test]
    fn the_staged_change_goes_into_the_selected_commit_and_back() {
        let (mut app, dir) = staged("into-plain");
        let before = git::head_commit_hash(&dir);
        let was = files(&dir);
        select(&mut app, "one");
        press(&mut app, KeyCode::Char('A'));
        let (text, danger, yes) = question(&app);
        assert!(text.contains("\"one\"") && text.contains("1 file staged.") && text.contains("It and the 2 commits above"), "{text}");
        assert!(!danger && yes);
        press(&mut app, KeyCode::Char('n'));
        assert_eq!((git::head_commit_hash(&dir), files(&dir)), (before.clone(), was.clone()), "No changes nothing");

        press(&mut app, KeyCode::Char('A'));
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(status(&app).starts_with("Staged changes put into "), "{}", status(&app));
        let selected = app.selected_commit().unwrap();
        assert_eq!(selected.message, "one");
        assert!(git::get_commit_diff(&dir, &selected.hash).unwrap().contains("+one, changed"));
        assert_eq!(files(&dir), [("two.txt".to_string(), git::StageState::Unstaged)]);
        assert!(app.undo.last().unwrap().action.title().starts_with("Put staged changes into "));

        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!((git::head_commit_hash(&dir), files(&dir)), (before, was), "{}", status(&app));
        cleanup(&dir);
    }

    #[test]
    fn a_commit_on_the_remote_is_a_danger_question() {
        let (mut app, dir) = staged("into-pushed");
        run(&dir, &["push", "-q", "-u", "origin", "main"]);
        select(&mut app, "one");
        press(&mut app, KeyCode::Char('A'));
        let (text, danger, yes) = question(&app);
        assert!(danger && !yes && text.contains("already on origin/main"), "{text}");
        press(&mut app, KeyCode::Char('y'));
        assert!(status(&app).contains("origin/main still has the old one: w pushes."), "{}", status(&app));
        cleanup(&dir);
    }

    #[test]
    fn what_cannot_be_done_is_said_and_not_asked() {
        let (mut app, dir) = staged("into-refused");
        let into = |app: &App| app.commit_list_context_actions().contains(&ContextMenuAction::PutStagedInto);
        app.working_tree.files = git::load_status(&dir).unwrap();
        assert!(into(&app), "something is staged");
        let refused = |app: &mut App, subject: &str| {
            select(app, subject);
            press(app, KeyCode::Char('A'));
            assert!(matches!(app.mode(), Mode::Normal), "{subject}");
            status(app).to_string()
        };
        // "one.txt" is not in the root commit.
        let text = refused(&mut app, "root");
        assert!(text.starts_with("Does not fit into ") && text.contains("\"one\" changed one.txt after it."), "{text}");
        run(&dir, &["reset", "-q"]);
        app.working_tree.files = git::load_status(&dir).unwrap();
        assert!(!into(&app), "nothing is staged");
        assert!(refused(&mut app, "one").starts_with("Nothing staged"));
        app.list_state.select(None);
        press(&mut app, KeyCode::Char('A'));
        assert!(status(&app).starts_with("Select the commit"));
        cleanup(&dir);
    }
}

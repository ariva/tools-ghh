//! Move mode (`Mode::Move`): pick a commit with `E`, slide it with ↑/↓ as a
//! live preview, Enter confirms and reorders history via `git rebase -i`.
//! A conflict leaves the rebase in progress; a popup offers continue/abort.
//! Deleting a commit (`D`) is the same rebase with the commit left out.

use crate::app::App;
use crate::app::features::pull::{conflict_lines, conflict_options};
use crate::app::features::ref_actions::{ChoiceAction, RefChoice, RefOp, option};
use crate::app::models::{ConfirmAction, Mode, MoveState, VisibleRow};
use crate::git::{self, RebaseOutcome};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

const CONFLICT_SAID: &str = "Rebase in progress — resolve the conflicts, then E: continue / abort.";

/// A rebase of ghh, kept until it has ended: it may stop on a conflict first.
pub(crate) struct RebaseRun {
    /// The branch's tip before it, and what is done: for the undo entry.
    before: String,
    what: String,
    /// The commit below the run, and what is picked on it, oldest first.
    base: Option<String>,
    todo: Vec<String>,
    /// The commit moved or deleted: where the cursor was.
    commit: String,
}

impl App {
    /// Row content while a move is previewed (identity otherwise).
    pub(crate) fn display_idx(&self, idx: usize) -> usize {
        self.move_state.as_ref().map_or(idx, |m| m.display_idx(idx))
    }

    /// `E`: start moving the selected commit — or, while a rebase is still
    /// stopped on a conflict from an earlier move, ask again whether to
    /// continue or abort it. Refused in a merge view or a filtered list,
    /// on a row that is no commit, when git says the commit cannot move
    /// (`git::movable_chain`) and when there is no other commit to pass.
    pub(crate) fn enter_move(&mut self) {
        if git::rebase_in_progress(&self.repo_path) {
            self.open_move_conflict("an earlier conflict".into());
            return;
        }
        if !self.drill_stack.is_empty() || self.search.filter_active {
            self.status_message =
                Some("Leave the drill view / search filter before moving.".into());
            return;
        }
        let Some(VisibleRow::Commit { idx, .. }) =
            self.list_state.selected().and_then(|i| self.visible.get(i))
        else {
            return;
        };
        let idx = *idx;
        let chain = match git::movable_chain(&self.repo_path, &self.commits[idx].hash) {
            Ok(chain) => chain,
            Err(e) => {
                self.status_message = Some(format!("Cannot move: {e}"));
                return;
            }
        };
        // Every chain commit must be a visible row, or the preview would skip rows.
        let chain: Option<Vec<usize>> = chain
            .iter()
            .map(|hash| self.commit_index.get(hash).copied())
            .collect();
        // A chain of one has nowhere to go.
        let Some(chain) = chain.filter(|c| c.len() > 1) else {
            self.status_message = Some("Cannot move: no other commit to move it past.".into());
            return;
        };
        let Some(from) = chain.iter().position(|&i| i == idx) else {
            return;
        };
        self.move_state = Some(MoveState {
            chain,
            from,
            pos: from,
        });
        self.nav.push(Mode::Move);
        self.status_message = Some(format!(
            "Moving {} — ↑/↓: move  Enter: apply  Esc: cancel",
            self.commits[idx].short_hash()
        ));
    }

    /// Keys of move mode. True = quit ghh (q, Ctrl+C). Nothing is written
    /// before Enter and its confirm.
    pub(crate) fn handle_move(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            // Cancel: the cursor returns to the row the commit came from.
            KeyCode::Esc => {
                if let Some(m) = self.move_state.take() {
                    self.select_commit_idx(m.chain[m.from]);
                }
                self.nav.pop();
                self.status_message = None;
            }
            KeyCode::Up | KeyCode::Char('k') => self.shift_move(false),
            KeyCode::Down | KeyCode::Char('j') => self.shift_move(true),
            KeyCode::Enter => self.confirm_move(),
            KeyCode::Char('v') => self.toggle_commit_diff(),
            _ => {}
        }
        false
    }

    /// Slide the previewed commit one place down or up inside its chain.
    /// At either end it stays and the status line says why. The cursor
    /// follows the commit.
    fn shift_move(&mut self, down: bool) {
        let Some(m) = self.move_state.as_mut() else {
            return;
        };
        let at_edge = if down {
            m.pos + 1 >= m.chain.len()
        } else {
            m.pos == 0
        };
        if at_edge {
            self.status_message = Some(if down {
                "Cannot move lower: merge commit or start of history below.".into()
            } else {
                "Already at the top (HEAD).".into()
            });
            return;
        }
        m.pos = if down { m.pos + 1 } else { m.pos - 1 };
        let (row, summary) = (m.chain[m.pos], self.move_summary());
        self.select_commit_idx(row);
        self.status_message = Some(format!("Moving {summary} — Enter: apply  Esc: cancel"));
    }

    /// "a1b2c3d 2 positions up"
    fn move_summary(&self) -> String {
        let Some(m) = &self.move_state else {
            return String::new();
        };
        let n = m.pos.abs_diff(m.from);
        format!(
            "{} {} position{} {}",
            self.commits[m.chain[m.from]].short_hash(),
            n,
            if n == 1 { "" } else { "s" },
            if m.pos < m.from { "up" } else { "down" }
        )
    }

    /// Enter: ask before the rewrite (No preselected). A commit that was
    /// not moved yet is not asked about: the status line says so.
    fn confirm_move(&mut self) {
        let Some(m) = &self.move_state else { return };
        if m.pos == m.from {
            self.status_message = Some("Not moved yet — use ↑/↓ first, Esc cancels.".into());
            return;
        }
        // Everything from the lowest affected row up to HEAD is re-picked,
        // oldest first, in the previewed order.
        let lowest = m.from.max(m.pos);
        let todo: Vec<String> = m.chain[..=lowest]
            .iter()
            .rev()
            .map(|&row| self.commits[m.display_idx(row)].hash.clone())
            .collect();
        let action = ConfirmAction::Move {
            lowest_hash: self.commits[m.chain[lowest]].hash.clone(),
            todo,
            summary: self.move_summary(),
        };
        // `false`: No is preselected, a history rewrite is not the default.
        self.nav.push(Mode::Confirm(action, false));
    }

    /// The confirm said yes: reorder with a rebase from `lowest_hash` up to
    /// HEAD, picking `todo` (oldest first). Ends move mode whatever
    /// happens; a conflict leaves the rebase open and asks what to do.
    pub(crate) fn execute_move(&mut self, lowest_hash: String, todo: Vec<String>) {
        let commit = (self.move_state.as_ref())
            .map_or_else(|| lowest_hash.clone(), |m| self.commits[m.chain[m.from]].hash.clone());
        self.move_before = git::head_commit_hash(&self.repo_path).map(|before| RebaseRun {
            before,
            what: format!("Moved {}", self.move_summary()),
            base: git::parent_of(&self.repo_path, &lowest_hash),
            todo: todo.clone(),
            commit,
        });
        self.move_state = None;
        self.nav.reset(Mode::Normal);
        let result = git::move_commit(&self.repo_path, &lowest_hash, &todo);
        self.after_rebase_step(result, "Commit moved.", "Move");
    }

    // ── App impl: delete a commit ────────────────────────────────────────

    /// `D` in the commit list, and "Delete commit" of the commit's menu:
    /// ask whether to drop the commit under the cursor from the current
    /// branch. Says why when it cannot. A DANGER question when the commit
    /// is already on the remote; No is preselected either way.
    pub(crate) fn ask_delete_commit(&mut self) {
        if self.settings.resolved.delete_commit == Some(false) {
            self.status_message =
                Some("Deleting commits is switched off (setting delete_commit, Options: O).".into());
            return;
        }
        let repo = self.repo_path.clone();
        // A rebase of ours stopped on a conflict: that question first, as `E`.
        if git::rebase_in_progress(&repo) {
            self.open_move_conflict("an earlier conflict".into());
            return;
        }
        // The row of the uncommitted changes and a "… hidden" row are no commit.
        let Some(hash) = self.selected_commit().map(|commit| commit.hash.clone()) else {
            self.status_message = Some("No commit selected.".into());
            return;
        };
        if let Some(state) = &self.pull_state {
            self.status_message = Some(state.refusal());
            return;
        }
        if let Some(operation) = git::operation_in_progress(&repo) {
            self.status_message = Some(format!(
                "Cannot delete: a {operation} is in progress. {}",
                self.how_to_end_operation()
            ));
            return;
        }
        // Read from the repository, not from the list: the list may be older.
        let chain = match git::movable_chain(&repo, &hash) {
            Ok(chain) => chain,
            Err(e) => {
                self.status_message = Some(format!("Cannot delete: {e}"));
                return;
            }
        };
        let above = chain.iter().position(|h| *h == hash).unwrap_or(0);
        // The first commit of the history with nothing above it: a branch
        // cannot be left without a commit.
        if above == 0 && git::commit_summary(&repo, &format!("{hash}^")).is_none() {
            self.status_message = Some("Cannot delete: it is the only commit.".into());
            return;
        }
        let at = &hash[..hash.len().min(7)];
        let branch = git::current_branch(&repo);
        // As the fixup does: on the remote when the branch it tracks has it.
        let pushed_to = branch
            .as_ref()
            .and_then(|branch| git::upstream_of(&repo, branch))
            .filter(|name| git::is_ancestor(&repo, &hash, &format!("refs/remotes/{name}")));
        let mut lines = vec![
            match &branch {
                Some(branch) => format!("Delete commit {at} from {branch}?"),
                None => format!("Delete commit {at}?"),
            },
            git::commit_summary(&repo, &hash)
                .unwrap_or_else(|| at.to_string())
                .chars()
                .take(60)
                .collect(),
            match above {
                0 => "Its changes are lost.".into(),
                1 => "Its changes are lost; the commit above it gets a new hash.".into(),
                n => format!("Its changes are lost; the {n} commits above it get new hashes."),
            },
        ];
        if let Some(upstream) = &pushed_to {
            lines.push(format!("It is on {upstream}: the next push must be forced."));
        }
        lines.push("U brings it back.".into());
        let todo = chain[..above].iter().rev().cloned().collect();
        // `false`: No is preselected, a history rewrite is not the default.
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: RefOp::DeleteCommit { hash, todo },
                lines,
                danger: pushed_to.is_some(),
            },
            false,
        ));
    }

    /// The question of `ask_delete_commit` was answered Yes: rebase from
    /// the commit, picking only `todo` (the commits above it, oldest
    /// first). A conflict leaves the rebase open and asks, as a move.
    pub(crate) fn execute_delete_commit(&mut self, hash: String, todo: Vec<String>) {
        let what = git::commit_summary(&self.repo_path, &hash)
            .unwrap_or_else(|| hash[..hash.len().min(7)].to_string());
        self.move_before = git::head_commit_hash(&self.repo_path).map(|before| RebaseRun {
            before,
            what: format!("Deleted {what}"),
            base: git::parent_of(&self.repo_path, &hash),
            todo: todo.clone(),
            commit: hash.clone(),
        });
        let result = git::move_commit(&self.repo_path, &hash, &todo);
        self.after_rebase_step(result, "Commit deleted.", "Delete");
    }

    /// Yes/No from the conflict popup.
    pub(crate) fn resolve_move_conflict(&mut self, continue_rebase: bool) {
        if continue_rebase {
            let result = git::rebase_continue(&self.repo_path);
            self.after_rebase_step(result, "Rebase completed.", "Rebase");
        } else {
            // Nothing was rewritten: nothing to undo, the cursor goes back.
            let cursor = self.move_before.take().map(|run| run.commit);
            let message = match git::rebase_abort(&self.repo_path) {
                Ok(()) => "Rebase aborted — original history restored.".to_string(),
                Err(e) => format!("Abort failed: {e}"),
            };
            self.reload_after_rewrite(message, &Default::default(), cursor);
        }
    }

    /// What a rebase step (a move, a delete, or a continue) led to: done —
    /// record it for undo and reload; conflict — reload and ask; error —
    /// say it, nothing is recorded. `done` is the success text, `failed`
    /// names the step in the error ("Move error: …").
    fn after_rebase_step(&mut self, result: git::Result<RebaseOutcome>, done: &str, failed: &str) {
        match result {
            Ok(RebaseOutcome::Done) => {
                let mut rewritten = git::Rewritten::default();
                let mut cursor = None;
                if let Some(run) = self.move_before.take() {
                    rewritten = git::replayed(&self.repo_path, run.base.as_deref(), &run.todo);
                    // A deleted commit: the one below it moves up into
                    // its row; below the first commit there is none.
                    let deleted = !run.todo.contains(&run.commit);
                    cursor = match (deleted, run.base) {
                        (true, Some(below)) => Some(below),
                        (true, None) => run.todo.first().and_then(|oldest| rewritten.get(oldest).cloned()),
                        (false, _) => rewritten.get(&run.commit).cloned(),
                    };
                    self.record_rewrite(Some(run.before), run.what);
                }
                // Nothing known about the new commits: the newest one.
                let cursor = cursor.or_else(|| git::head_commit_hash(&self.repo_path));
                self.reload_after_rewrite(format!("{done} U: undo"), &rewritten, cursor);
            }
            Ok(RebaseOutcome::Conflict(stopped_at)) => {
                let head = git::head_commit_hash(&self.repo_path);
                self.reload_after_rewrite(CONFLICT_SAID.into(), &Default::default(), head);
                self.open_move_conflict(stopped_at);
            }
            Err(e) => {
                self.move_before = None;
                self.status_message = Some(format!("{failed} error: {e}"));
            }
        }
    }

    /// The conflict popup: resolve, continue the rebase, abort it or wait.
    /// `stopped_at` names where it stopped.
    pub(crate) fn open_move_conflict(&mut self, stopped_at: String) {
        self.status_message = Some(CONFLICT_SAID.into());
        let files = git::conflict_files(&self.repo_path);
        let mut lines = vec![format!("The rebase stopped at {}.", crate::ui::helpers::truncate(&stopped_at, 38))];
        lines.extend(conflict_lines(&files));
        self.open_choice(RefChoice {
            title: "Rebase: conflict".into(),
            lines,
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            options: conflict_options(&files, ChoiceAction::MoveContinue, vec![
                option("Abort the rebase  (the old history is restored)", ChoiceAction::MoveAbort),
                option("Decide later      (E reopens this)", ChoiceAction::Cancel),
            ]),
            // Continue, or while files are in conflict: resolve them.
            selected: 0,
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::app::models::{ConfirmAction, Mode};
    use crate::git;
    use crate::git::refs::testing::{commit, repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::{Path, PathBuf};

    /// main: root, "main two", a merge of `topic`, then `above` commits
    /// ("work 1" … ) on top of the merge.
    fn repo_with_merge(name: &str, above: usize) -> PathBuf {
        let dir = repo(name);
        run(&dir, &["merge", "-q", "--no-ff", "-m", "merge topic", "topic"]);
        for n in 1..=above {
            commit(&dir, &format!("file{n}.txt"), &format!("work {n}"));
        }
        dir
    }

    fn open(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.status_message = None;
        app
    }

    fn conflict_asked(app: &App) -> bool {
        app.ref_choice.as_ref().is_some_and(|choice| choice.title == "Rebase: conflict")
    }

    fn abort(app: &mut App) {
        let choice = app.ref_choice.as_mut().unwrap();
        choice.selected = choice.options.iter().position(|option| option.label.starts_with("Abort")).unwrap();
        press(app, KeyCode::Enter);
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn press(app: &mut App, code: KeyCode) -> bool {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn select(app: &mut App, subject: &str) -> usize {
        let idx = app
            .commits
            .iter()
            .position(|commit| commit.message == subject)
            .unwrap_or_else(|| panic!("no commit {subject:?}"));
        app.select_commit_idx(idx);
        idx
    }

    fn selected_subject(app: &App) -> String {
        app.selected_commit().unwrap().message.clone()
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    /// Subjects of the first-parent line, newest first.
    fn log(dir: &Path) -> Vec<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["log", "--first-parent", "--format=%s"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(String::from)
            .collect()
    }

    #[test]
    fn shift_e_starts_a_move_of_a_commit_above_the_newest_merge() {
        let dir = repo_with_merge("move-start", 3);
        let mut app = open(&dir);
        let idx = select(&mut app, "work 2");
        let short = app.commits[idx].short_hash().to_string();
        press(&mut app, KeyCode::Char('E'));
        assert!(matches!(app.mode(), Mode::Move), "{:?}", app.status_message);
        let state = app.move_state.as_ref().unwrap();
        let chain: Vec<&str> = state
            .chain
            .iter()
            .map(|&i| app.commits[i].message.as_str())
            .collect();
        assert_eq!(chain, ["work 3", "work 2", "work 1"], "down to the merge");
        assert_eq!((state.from, state.pos), (1, 1));
        assert_eq!(
            status(&app),
            format!("Moving {short} — ↑/↓: move  Enter: apply  Esc: cancel")
        );
        assert_eq!(selected_subject(&app), "work 2");
        cleanup(&dir);
    }

    /// A rebase flattens merges: nothing at or below one is moved.
    #[test]
    fn commits_at_or_below_a_merge_cannot_be_moved() {
        let dir = repo_with_merge("move-below-merge", 3);
        let mut app = open(&dir);
        for subject in ["merge topic", "main two", "topic two", "root"] {
            select(&mut app, subject);
            app.status_message = None;
            press(&mut app, KeyCode::Char('E'));
            assert!(matches!(app.mode(), Mode::Normal), "{subject}");
            assert!(app.move_state.is_none(), "{subject}");
            assert_eq!(
                status(&app),
                "Cannot move: Only commits above the newest merge on the current branch can be moved or deleted",
                "{subject}"
            );
        }
        cleanup(&dir);
    }

    #[test]
    fn a_single_commit_above_the_merge_has_nowhere_to_go() {
        let dir = repo_with_merge("move-single", 1);
        let mut app = open(&dir);
        select(&mut app, "work 1");
        press(&mut app, KeyCode::Char('E'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(status(&app), "Cannot move: no other commit to move it past.");
        cleanup(&dir);
    }

    #[test]
    fn move_waits_for_the_full_history() {
        let dir = repo_with_merge("move-loading", 3);
        let mut app = open(&dir);
        select(&mut app, "work 2");
        app.history_loading = true;
        press(&mut app, KeyCode::Char('E'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(
            status(&app),
            "History still loading. Wait before moving commits."
        );
        cleanup(&dir);
    }

    /// The preview needs every commit of the run as a row: not in a merge
    /// view, not in a list filtered to the search matches.
    #[test]
    fn move_is_refused_in_a_merge_view_and_in_a_filtered_list() {
        let dir = repo_with_merge("move-scoped", 3);
        let mut app = open(&dir);
        let refused = "Leave the drill view / search filter before moving.";

        select(&mut app, "merge topic");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.drill_stack.len(), 1, "{:?}", app.status_message);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char('E'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(status(&app), refused);
        press(&mut app, KeyCode::Esc);

        let work_2 = select(&mut app, "work 2");
        app.search.matches = vec![work_2];
        press(&mut app, KeyCode::Char('z'));
        assert!(app.search.filter_active);
        press(&mut app, KeyCode::Char('E'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(status(&app), refused);

        // Filter off: the same commit moves.
        press(&mut app, KeyCode::Char('z'));
        press(&mut app, KeyCode::Char('E'));
        assert!(matches!(app.mode(), Mode::Move), "{:?}", app.status_message);
        cleanup(&dir);
    }

    #[test]
    fn uncommitted_changes_row_cannot_be_moved() {
        let dir = repo_with_merge("move-row0", 3);
        std::fs::write(dir.join("untracked.txt"), "x\n").unwrap();
        let mut app = open(&dir);
        app.set_working_tree(git::load_status(&dir).unwrap());
        app.list_state.select(Some(0));
        assert!(app.working_tree_selected());
        press(&mut app, KeyCode::Char('E'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(app.status_message, None);
        cleanup(&dir);
    }

    /// The cursor is on the moved commit, which has a new hash; after a
    /// deletion on the commit that moved up into the row. A collapsed
    /// merge below stays collapsed.
    #[test]
    fn the_cursor_finds_its_commit_after_a_move_and_a_deletion() {
        let dir = repo_with_merge("move-cursor", 4);
        let mut app = open(&dir);
        select(&mut app, "merge topic");
        app.toggle_collapse();
        let collapsed = app.collapsed_merges.clone();
        assert_eq!(collapsed.len(), 1);
        select(&mut app, "work 3");
        for code in [KeyCode::Char('E'), KeyCode::Down, KeyCode::Enter, KeyCode::Char('y')] {
            press(&mut app, code);
        }
        assert_eq!(log(&dir)[..4], ["work 4", "work 2", "work 3", "work 1"]);
        assert_eq!(status(&app), "Commit moved. U: undo");
        assert_eq!((selected_subject(&app).as_ref(), app.selected_commit_index()), ("work 3", Some(2)));
        assert_eq!(app.collapsed_merges, collapsed);

        press(&mut app, KeyCode::Char('D'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(log(&dir)[..3], ["work 4", "work 2", "work 1"]);
        assert_eq!(status(&app), "Commit deleted. U: undo");
        assert_eq!((selected_subject(&app).as_ref(), app.selected_commit_index()), ("work 1", Some(2)));
        assert_eq!(app.collapsed_merges, collapsed);
        cleanup(&dir);
    }

    /// Which commit became which is known only when git picked them all.
    #[test]
    fn a_commit_git_left_out_leaves_no_wrong_pairs() {
        let dir = repo_with_merge("move-replayed", 2);
        let head = git::head_commit_hash(&dir).unwrap();
        let below = git::parent_of(&dir, &head).unwrap();
        let base = git::parent_of(&dir, &below).unwrap();
        let todo = vec![below, head];
        let same = git::replayed(&dir, Some(&base), &todo);
        assert_eq!(same, todo.iter().map(|h| (h.clone(), h.clone())).collect());
        let three = [vec!["gone".to_string()], todo].concat();
        assert!(git::replayed(&dir, Some(&base), &three).is_empty());
        cleanup(&dir);
    }

    /// j / k slide the commit inside its run and say where it is now; the
    /// ends of the run say why it goes no further.
    #[test]
    fn move_keys_slide_the_commit_between_the_ends_of_its_run() {
        let dir = repo_with_merge("move-keys", 3);
        let mut app = open(&dir);
        let idx = select(&mut app, "work 2");
        let short = app.commits[idx].short_hash().to_string();
        press(&mut app, KeyCode::Char('E'));

        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.move_state.as_ref().unwrap().pos, 0);
        assert_eq!(
            status(&app),
            format!("Moving {short} 1 position up — Enter: apply  Esc: cancel")
        );
        assert_eq!(selected_subject(&app), "work 2", "the cursor follows the commit");
        assert_eq!(app.selected_commit_index(), Some(0), "on the first row");
        press(&mut app, KeyCode::Up);
        assert_eq!(app.move_state.as_ref().unwrap().pos, 0);
        assert_eq!(status(&app), "Already at the top (HEAD).");

        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.move_state.as_ref().unwrap().pos, 2);
        assert_eq!(
            status(&app),
            format!("Moving {short} 1 position down — Enter: apply  Esc: cancel")
        );
        press(&mut app, KeyCode::Down);
        assert_eq!(app.move_state.as_ref().unwrap().pos, 2);
        assert_eq!(
            status(&app),
            "Cannot move lower: merge commit or start of history below."
        );
        assert_eq!(log(&dir)[..3], ["work 3", "work 2", "work 1"], "a preview only");
        cleanup(&dir);
    }

    #[test]
    fn enter_on_a_commit_that_was_not_moved_applies_nothing() {
        let dir = repo_with_merge("move-not-moved", 3);
        let mut app = open(&dir);
        select(&mut app, "work 2");
        press(&mut app, KeyCode::Char('E'));
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Move));
        assert_eq!(status(&app), "Not moved yet — use ↑/↓ first, Esc cancels.");
        // Moved and moved back is not moved either.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::Move));
        cleanup(&dir);
    }

    #[test]
    fn esc_cancels_the_move_and_selects_the_commit_where_it_was() {
        let dir = repo_with_merge("move-esc", 3);
        let mut app = open(&dir);
        let idx = select(&mut app, "work 3");
        press(&mut app, KeyCode::Char('E'));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert!(status(&app).contains("2 positions down"), "{}", status(&app));
        assert!(!press(&mut app, KeyCode::Esc));
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(app.move_state.is_none());
        assert_eq!(app.selected_commit_index(), Some(idx));
        assert_eq!(selected_subject(&app), "work 3");
        assert_eq!(app.status_message, None);
        assert_eq!(log(&dir)[..3], ["work 3", "work 2", "work 1"]);
        cleanup(&dir);
    }

    /// Enter asks, with No preselected (history is rewritten): Enter and
    /// Esc on the question both leave everything as it is, still in move
    /// mode.
    #[test]
    fn applying_asks_with_no_preselected() {
        let dir = repo_with_merge("move-confirm", 3);
        let mut app = open(&dir);
        let idx = select(&mut app, "work 2");
        let short = app.commits[idx].short_hash().to_string();
        press(&mut app, KeyCode::Char('E'));
        press(&mut app, KeyCode::Down);
        for answer in [KeyCode::Enter, KeyCode::Esc, KeyCode::Char('n')] {
            press(&mut app, KeyCode::Enter);
            let Mode::Confirm(action, yes) = app.mode().clone() else {
                panic!("no question: {:?}", app.mode());
            };
            assert!(!yes, "No is preselected");
            assert!(action.is_dangerous());
            let ConfirmAction::Move { todo, summary, .. } = &action else {
                panic!("{action:?}");
            };
            assert_eq!(summary, &format!("{short} 1 position down"));
            let picked: Vec<&str> = todo
                .iter()
                .map(|hash| app.commit_by_hash(hash).unwrap().message.as_str())
                .collect();
            assert_eq!(picked, ["work 2", "work 1", "work 3"], "oldest first");
            assert_eq!(
                action.prompt_lines()[1],
                "Rewrites history: 3 commits get new hashes"
            );
            press(&mut app, answer);
            assert!(matches!(app.mode(), Mode::Move), "{answer:?}");
            assert_eq!(app.move_state.as_ref().unwrap().pos, 2, "{answer:?}");
            assert_eq!(log(&dir)[..3], ["work 3", "work 2", "work 1"], "{answer:?}");
        }
        cleanup(&dir);
    }

    /// Yes: the commits are in the previewed order, the merge and what is
    /// below it untouched, and the list is read again.
    #[test]
    fn confirmed_move_reorders_the_commits() {
        let dir = repo_with_merge("move-apply", 3);
        let mut app = open(&dir);
        select(&mut app, "work 2");
        let below: Vec<String> = log(&dir)[3..].to_vec();
        for code in [
            KeyCode::Char('E'),
            KeyCode::Down,
            KeyCode::Enter,
            KeyCode::Char('y'),
        ] {
            press(&mut app, code);
        }
        assert_eq!(status(&app), "Commit moved. U: undo");
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(app.move_state.is_none());
        assert_eq!(log(&dir)[..3], ["work 3", "work 1", "work 2"]);
        assert_eq!(log(&dir)[3..], below[..]);
        let shown: Vec<&str> = app.commits[..3]
            .iter()
            .map(|commit| commit.message.as_str())
            .collect();
        assert_eq!(shown, ["work 3", "work 1", "work 2"], "the list was read again");
        assert_eq!(selected_subject(&app), "work 2", "the cursor is on the moved commit");
        for n in 1..=3 {
            assert!(dir.join(format!("file{n}.txt")).exists());
        }
        cleanup(&dir);
    }

    /// A changed tracked file: the move is refused before anything is
    /// rewritten.
    #[test]
    fn move_needs_a_clean_working_tree() {
        let dir = repo_with_merge("move-dirty", 3);
        std::fs::write(dir.join("file1.txt"), "changed\n").unwrap();
        let mut app = open(&dir);
        select(&mut app, "work 2");
        for code in [
            KeyCode::Char('E'),
            KeyCode::Down,
            KeyCode::Enter,
            KeyCode::Char('y'),
        ] {
            press(&mut app, code);
        }
        assert_eq!(
            status(&app),
            "Move error: Working tree has uncommitted changes — commit or stash them before moving or deleting commits"
        );
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(log(&dir)[..3], ["work 3", "work 2", "work 1"]);
        assert_eq!(
            std::fs::read_to_string(dir.join("file1.txt")).unwrap(),
            "changed\n",
            "the change is still there"
        );
        assert!(app.move_before.is_none(), "nothing to undo");
        cleanup(&dir);
    }

    /// A conflict: Esc on its popup only hides it (the rebase stays open to
    /// be fixed), `E` asks again, No aborts and restores the history.
    #[test]
    fn esc_hides_the_conflict_popup_and_shift_e_asks_again() {
        let dir = repo("move-conflict-esc");
        commit(&dir, "x.txt", "alpha");
        commit(&dir, "x.txt", "beta");
        let before = git::head_commit_hash(&dir).unwrap();
        let mut app = open(&dir);
        select(&mut app, "beta");
        for code in [
            KeyCode::Char('E'),
            KeyCode::Down,
            KeyCode::Enter,
            KeyCode::Char('y'),
        ] {
            press(&mut app, code);
        }
        assert!(conflict_asked(&app), "{:?} {:?}", app.mode(), app.status_message);
        assert_eq!(
            status(&app),
            "Rebase in progress — resolve the conflicts, then E: continue / abort."
        );

        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(git::rebase_in_progress(&dir), "Esc does not abort");

        press(&mut app, KeyCode::Char('E'));
        assert!(conflict_asked(&app), "E asks again");
        let choice = app.ref_choice.as_ref().unwrap();
        assert_eq!(choice.lines[0], "The rebase stopped at an earlier conflict.");
        assert!(choice.options[choice.selected].label.starts_with("Resolve them"));
        assert!(!choice.options.iter().any(|option| option.label.starts_with("Continue")));
        assert!(app.move_state.is_none(), "no second move is started");

        abort(&mut app);
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(status(&app), "Rebase aborted — original history restored.");
        assert!(!git::rebase_in_progress(&dir));
        assert_eq!(git::head_commit_hash(&dir).unwrap(), before);
        assert_eq!(log(&dir)[..2], ["beta", "alpha"]);
        cleanup(&dir);
    }
    // ── Delete a commit (G-0045) ─────────────────────────────────────────

    /// The open question: its text, DANGER or not, and whether Yes is
    /// the answer on offer.
    fn question(app: &App) -> (String, bool, bool) {
        let Mode::Confirm(action, yes) = app.mode() else {
            panic!("no question: {:?}", app.status_message);
        };
        (action.prompt_lines().join("\n"), action.is_dangerous(), *yes)
    }

    /// `D` on a commit that is not pushed: a plain question with No
    /// preselected; Enter keeps the history, y deletes the commit and its
    /// file, the commits around it stay, and `U` brings it back.
    #[test]
    fn shift_d_deletes_a_commit_and_u_brings_it_back() {
        let dir = repo_with_merge("delete-apply", 3);
        let mut app = open(&dir);
        let before = log(&dir);
        select(&mut app, "work 2");
        press(&mut app, KeyCode::Char('D'));
        let (text, danger, yes) = question(&app);
        assert!(!danger && !yes, "not pushed: plain, No preselected");
        assert!(text.contains("from main?") && text.contains("\"work 2\""), "{text}");
        assert!(text.contains("the commit above it gets a new hash"), "{text}");
        press(&mut app, KeyCode::Enter);
        assert_eq!(log(&dir), before, "Enter is No");

        press(&mut app, KeyCode::Char('D'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(status(&app), "Commit deleted. U: undo");
        assert_eq!(log(&dir)[..2], ["work 3", "work 1"]);
        assert_eq!(log(&dir)[2..], before[3..]);
        assert!(!dir.join("file2.txt").exists() && dir.join("file3.txt").exists());
        assert_eq!(selected_subject(&app), "work 1", "the commit below took the row");

        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(log(&dir), before, "{}", status(&app));
        cleanup(&dir);
    }

    /// The newest commit has nothing above it to pick again.
    #[test]
    fn shift_d_deletes_the_newest_commit() {
        let dir = repo_with_merge("delete-head", 1);
        let mut app = open(&dir);
        select(&mut app, "work 1");
        press(&mut app, KeyCode::Char('D'));
        assert!(question(&app).0.contains("Its changes are lost."));
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(status(&app), "Commit deleted. U: undo");
        assert_eq!(log(&dir)[0], "merge topic");
        cleanup(&dir);
    }

    /// A commit the remote branch has: DANGER, and the question names
    /// the remote branch.
    #[test]
    fn shift_d_on_a_pushed_commit_is_a_danger_question() {
        let dir = repo_with_merge("delete-pushed", 2);
        run(&dir, &["push", "-q", "origin", "main"]);
        commit(&dir, "late.txt", "not pushed");
        let mut app = open(&dir);
        select(&mut app, "work 2");
        press(&mut app, KeyCode::Char('D'));
        let (text, danger, yes) = question(&app);
        assert!(danger && !yes, "DANGER, No preselected");
        assert!(text.contains("It is on origin/main: the next push must be forced."), "{text}");
        press(&mut app, KeyCode::Esc);
        select(&mut app, "not pushed");
        press(&mut app, KeyCode::Char('D'));
        assert!(!question(&app).1, "above what the remote has: plain");
        cleanup(&dir);
    }

    /// What is not deleted says why and asks nothing: a merge, a commit
    /// below it, the row of the uncommitted changes, and everything
    /// while the setting is off (the menu then has no entry either).
    #[test]
    fn shift_d_says_why_it_does_not_delete() {
        let dir = repo_with_merge("delete-refused", 1);
        let mut app = open(&dir);
        let not_movable =
            "Cannot delete: Only commits above the newest merge on the current branch can be moved or deleted";
        for subject in ["merge topic", "main two"] {
            select(&mut app, subject);
            press(&mut app, KeyCode::Char('D'));
            assert!(matches!(app.mode(), Mode::Normal), "{subject}");
            assert_eq!(status(&app), not_movable, "{subject}");
        }
        app.list_state.select(None);
        press(&mut app, KeyCode::Char('D'));
        assert_eq!(status(&app), "No commit selected.");

        use crate::app::models::ContextMenuAction::DeleteCommit;
        assert!(app.commit_list_context_actions().contains(&DeleteCommit));
        app.settings.resolved.delete_commit = Some(false);
        select(&mut app, "work 1");
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(status(&app).starts_with("Deleting commits is switched off"), "{}", status(&app));
        assert!(!app.commit_list_context_actions().contains(&DeleteCommit));
        cleanup(&dir);
    }

    /// The only commit of a repository stays.
    #[test]
    fn the_only_commit_is_not_deleted() {
        let dir = std::env::temp_dir().join(format!("ghh-delete-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        run(&work, &["init", "-q", "-b", "main"]);
        run(&work, &["config", "user.name", "Tester"]);
        run(&work, &["config", "user.email", "t@t"]);
        run(&work, &["config", "commit.gpgsign", "false"]);
        commit(&work, "a.txt", "root");
        let mut app = open(&work);
        select(&mut app, "root");
        press(&mut app, KeyCode::Char('D'));
        assert_eq!(status(&app), "Cannot delete: it is the only commit.");
        cleanup(&work);
    }

    /// A later commit changes the same file: the rebase stops, the
    /// conflict popup of a move asks, and Abort gives the old history back.
    #[test]
    fn delete_conflict_is_aborted_back_to_the_old_history() {
        let dir = repo_with_merge("delete-conflict", 1);
        commit(&dir, "file1.txt", "work 1 again");
        let mut app = open(&dir);
        let before = log(&dir);
        select(&mut app, "work 1");
        press(&mut app, KeyCode::Char('D'));
        press(&mut app, KeyCode::Char('y'));
        assert!(conflict_asked(&app), "{}", status(&app));
        abort(&mut app);
        assert_eq!(status(&app), "Rebase aborted — original history restored.");
        assert_eq!(log(&dir), before);
        assert!(app.move_before.is_none(), "nothing to undo");
        cleanup(&dir);
    }

}

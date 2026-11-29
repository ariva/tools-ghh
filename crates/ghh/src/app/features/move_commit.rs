//! Move mode (`Mode::Move`): pick a commit with `E`, slide it with ↑/↓ as a
//! live preview, Enter confirms and reorders history via `git rebase -i`.
//! A conflict leaves the rebase in progress; a popup offers continue/abort.

use crate::app::App;
use crate::app::models::{ConfirmAction, Mode, MoveState, VisibleRow};
use crate::git::{self, RebaseOutcome};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
        // The moved commit sits on the selected row in the preview: the
        // same row holds it after the reload.
        let row = self.list_state.selected();
        // For the undo: where the branch is now, and what is done. Kept
        // until the rebase ends — it may stop on a conflict first.
        self.move_before = git::head_commit_hash(&self.repo_path)
            .map(|before| (before, format!("Moved {}", self.move_summary())));
        self.move_state = None;
        self.nav.reset(Mode::Normal);
        let result = git::move_commit(&self.repo_path, &lowest_hash, &todo);
        self.after_rebase_step(result, "Commit moved.");
        if row.is_some() && !self.visible.is_empty() {
            self.list_state
                .select(row.map(|r| r.min(self.visible.len() - 1)));
        }
    }

    /// Yes/No from the conflict popup.
    pub(crate) fn resolve_move_conflict(&mut self, continue_rebase: bool) {
        if continue_rebase {
            let result = git::rebase_continue(&self.repo_path);
            self.after_rebase_step(result, "Move completed.");
        } else {
            // Nothing was rewritten: nothing to undo.
            self.move_before = None;
            let message = match git::rebase_abort(&self.repo_path) {
                Ok(()) => "Move aborted — original history restored.".to_string(),
                Err(e) => format!("Abort failed: {e}"),
            };
            self.reload_after_rebase();
            self.status_message = Some(message);
        }
    }

    /// What a rebase step (the move itself, or a continue) led to: done —
    /// record it for undo and reload; conflict — reload and ask; error —
    /// say it, nothing is recorded. `done` is the success text.
    fn after_rebase_step(&mut self, result: git::Result<RebaseOutcome>, done: &str) {
        match result {
            Ok(RebaseOutcome::Done) => {
                if let Some((before, what)) = self.move_before.take() {
                    self.record_rewrite(Some(before), what);
                }
                self.reload_after_rebase();
                self.status_message = Some(format!("{done} U: undo"));
            }
            Ok(RebaseOutcome::Conflict(stopped_at)) => {
                self.reload_after_rebase();
                self.open_move_conflict(stopped_at);
            }
            Err(e) => {
                self.move_before = None;
                self.status_message = Some(format!("Move error: {e}"));
            }
        }
    }

    /// The conflict question: continue the rebase or abort it. `stopped_at`
    /// names where it stopped, for the popup text.
    fn open_move_conflict(&mut self, stopped_at: String) {
        self.status_message = Some(
            "Rebase in progress — fix conflicts, stage them, then E: continue / abort.".into(),
        );
        self.nav.push(Mode::Confirm(
            ConfirmAction::MoveConflict { stopped_at },
            true,
        ));
    }

    /// Load the list again after the rebase changed (or restored) history.
    fn reload_after_rebase(&mut self) {
        match git::load_commits(&self.repo_path, self.commit_sort) {
            Ok(commits) => {
                // Nothing to say: a move leaves every merge as it is, so
                // no view or collapsed merge is lost by it.
                self.replace_commits(commits);
            }
            Err(e) => self.status_message = Some(format!("Reload failed: {e}")),
        }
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
                "Cannot move: Only commits above the newest merge on the current branch can be moved",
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
            "Move error: Working tree has uncommitted changes — commit or stash them before moving commits"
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
        let in_conflict = |app: &App| {
            matches!(
                app.mode(),
                Mode::Confirm(ConfirmAction::MoveConflict { .. }, true)
            )
        };
        assert!(in_conflict(&app), "{:?} {:?}", app.mode(), app.status_message);
        assert_eq!(
            status(&app),
            "Rebase in progress — fix conflicts, stage them, then E: continue / abort."
        );

        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(git::rebase_in_progress(&dir), "Esc does not abort");

        press(&mut app, KeyCode::Char('E'));
        assert!(in_conflict(&app), "E asks again");
        let Mode::Confirm(action, _) = app.mode().clone() else {
            unreachable!()
        };
        assert_eq!(action.prompt_lines()[0], "Rebase stopped at an earlier conflict");
        assert!(app.move_state.is_none(), "no second move is started");

        press(&mut app, KeyCode::Char('n'));
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(status(&app), "Move aborted — original history restored.");
        assert!(!git::rebase_in_progress(&dir));
        assert_eq!(git::head_commit_hash(&dir).unwrap(), before);
        assert_eq!(log(&dir)[..2], ["beta", "alpha"]);
        cleanup(&dir);
    }
}

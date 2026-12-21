//! Cherry-pick (`c` on a commit in the commits pane of the branches and
//! tags views): copy that commit onto the checked-out branch. Asks first.
//! Uncommitted changes are stashed before and put back afterwards.
//!
//! A pick that stops on a conflict is held as a `PickState` until the
//! user continues or aborts it. The state is also written to
//! `.git/ghh/pick.json`, so the stash made for the pick is not forgotten
//! when ghh is closed in between. The way through the conflict is the one
//! of a pull (`pull.rs`).
//!
//! Ticket G-0042.
//!
//! Revert (`R` on a commit in the commit list) goes the same way with
//! another git command: `PickState::operation` says which of the two is
//! unfinished, and the words of the messages follow it. Ticket G-0044.

use crate::app::App;
use crate::app::features::pull::{conflict_lines, conflict_options, put_stash_back};
use crate::app::features::ref_actions::{ChoiceAction, RefChoice, RefOp, option};
use crate::app::features::remote_actions::NetDone;
use crate::app::features::undo::UndoAction;
use crate::app::models::{ConfirmAction, Mode};
use crate::git;
use crate::git::Operation;

/// A cherry-pick, or a revert, that has started and is not finished.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PickState {
    /// Cherry-pick or revert. Not in a file written before G-0044: that
    /// is a cherry-pick.
    #[serde(default)]
    pub operation: Operation,
    /// The branch picked into: the one that was checked out.
    pub branch: String,
    /// The commit being picked or reverted, full hash.
    pub hash: String,
    /// Where the branch was before the pick: abort and undo go back here.
    pub before: String,
    /// The stash made for the pick, to put back when it ends either way.
    pub stash: Option<String>,
}

impl PickState {
    /// `.git/ghh/pick.json`; `None` outside a repository.
    fn file(repo: &std::path::Path) -> Option<std::path::PathBuf> {
        let repository = git2::Repository::discover(repo).ok()?;
        Some(repository.path().join("ghh").join("pick.json"))
    }

    /// Written before the pick starts, so the stash and the way back
    /// survive ghh being closed. A failure is only logged.
    fn save(&self, repo: &std::path::Path) {
        let Some(file) = Self::file(repo) else {
            return;
        };
        let written = file
            .parent()
            .map(std::fs::create_dir_all)
            .transpose()
            .ok()
            .and_then(|_| serde_json::to_string_pretty(self).ok())
            .map(|text| std::fs::write(&file, text));
        if !matches!(written, Some(Ok(()))) {
            tracing::warn!("pick state not written to {}", file.display());
        }
    }

    /// The unfinished pick an earlier ghh left, if any.
    pub(crate) fn load(repo: &std::path::Path) -> Option<Self> {
        serde_json::from_str(&std::fs::read_to_string(Self::file(repo)?).ok()?).ok()
    }

    /// The pick ended: remove the file.
    fn forget(repo: &std::path::Path) {
        if let Some(file) = Self::file(repo) {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// "Cherry-pick into main" / "Revert on main": how the operation is named
/// in the question, the conflict popup and the notice.
fn heading(operation: Operation, branch: &str) -> String {
    match operation {
        Operation::Pick => format!("Cherry-pick into {branch}"),
        Operation::Revert => format!("Revert on {branch}"),
    }
}

/// "Not picked" / "Not reverted": the start of a refusal.
fn not_done(operation: Operation) -> &'static str {
    match operation {
        Operation::Pick => "Not picked",
        Operation::Revert => "Not reverted",
    }
}

/// What the status line says while a pick or a revert is unfinished.
fn unfinished_notice(state: &PickState) -> String {
    format!(
        "{} is unfinished (stopped on a conflict). c: continue or cancel",
        heading(state.operation, &state.branch)
    )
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
    /// The notice of a pull or a cherry-pick that stopped on a conflict:
    /// every status line shows it until the operation is ended.
    pub(crate) fn unfinished_notice(&self) -> Option<String> {
        (self.pull_state.as_ref())
            .map(crate::app::features::pull::unfinished_notice)
            .or_else(|| self.pick_state.as_ref().map(unfinished_notice))
    }

    /// How an operation that stopped on a conflict is ended: the key of
    /// ghh when ghh started it.
    pub(crate) fn how_to_end_operation(&self) -> &'static str {
        match (&self.pull_state, self.pick_state.as_ref().map(|state| state.operation)) {
            (Some(state), _) => match state.asked() {
                "merge" => "F continues or aborts the merge.",
                "rebase" => "F continues or aborts the rebase.",
                _ => "F continues or aborts the pull.",
            },
            (_, Some(Operation::Pick)) => "c continues or cancels the cherry-pick.",
            (_, Some(Operation::Revert)) => "c continues or cancels the revert.",
            _ => "Finish or abort it first.",
        }
    }

    /// `c` in the Refs screen, and "Cherry-pick" of the commit's menu: ask
    /// whether to pick the commit under the cursor of the commits pane
    /// into the checked-out branch. Says why when it cannot.
    pub(crate) fn ask_pick(&mut self) {
        let shown = (self.refs_regions()).is_some_and(|(_, commits, ..)| commits.width > 0);
        let Some(refs) = self.refs.as_ref() else {
            return;
        };
        // The commit is the one selected in the commits pane, whichever
        // pane has the focus; with the pane off screen there is none.
        if !shown {
            self.status_message = Some(crate::app::features::refs::COMMITS_HIDDEN.into());
            return;
        }
        let Some(commit) = refs.preview.get(refs.side.selected).cloned() else {
            self.status_message = Some("No commit selected.".into());
            return;
        };
        let source = refs.selected().map(|entry| (entry.name.clone(), entry.full_name.clone()));
        self.ask_pick_of(commit, source);
    }

    /// Ask whether to cherry-pick `commit` into the checked-out branch,
    /// or say why not. `source`: name and full name of the ref it was
    /// found on, when it was found on one.
    pub(crate) fn ask_pick_of(&mut self, commit: git::RefLogLine, source: Option<(String, String)>) {
        let repo = self.repo_path.clone();
        if let Some(state) = &self.pull_state {
            self.status_message = Some(state.refusal());
            return;
        }
        if let Some(operation) = git::operation_in_progress(&repo) {
            self.status_message = Some(format!(
                "Cannot cherry-pick: a {operation} is in progress. Finish or abort it first."
            ));
            return;
        }
        let Some(branch) = git::current_branch(&repo) else {
            self.status_message =
                Some("Not on a branch (detached HEAD): nothing to cherry-pick into.".into());
            return;
        };
        if let Some((_, full_name)) = &source
            && *full_name == format!("refs/heads/{branch}")
        {
            self.status_message = Some(format!(
                "{branch} is the branch you are on: its commits are already here."
            ));
            return;
        }
        if git::is_merge(&repo, &commit.hash) {
            self.status_message = Some(format!(
                "{} is a merge: not picked. Its commits can be picked one by one.",
                commit.short_hash
            ));
            return;
        }
        let mut lines = vec![
            format!("Cherry-pick into {branch}?"),
            fit(&format!("{} \"{}\"", commit.short_hash, commit.subject)),
            fit(&format!("({}, {})", commit.author, commit.date)),
        ];
        if let Some((name, _)) = &source {
            lines.push(fit(&format!("from {name}")));
        }
        let changed = git::load_status(&repo).map_or(0, |files| files.len());
        if changed > 0 {
            lines.push(format!(
                "Your {changed} uncommitted change{} stashed first",
                if changed == 1 { " is" } else { "s are" }
            ));
            lines.push("and put back afterwards.".into());
        }
        // A commit of the branch itself can be picked again (after a
        // revert); it is the unusual wish, so No is the answer on offer.
        let already = git::is_ancestor(&repo, &commit.hash, "HEAD");
        if already {
            lines.push(fit(&format!("{branch} already has this commit:")));
            lines.push("picking it makes a second copy.".into());
        }
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: RefOp::Pick {
                    operation: Operation::Pick,
                    branch,
                    hash: commit.hash,
                },
                lines,
                danger: false,
            },
            !already,
        ));
    }

    /// `R` in the commit list, and "Revert commit" of the commit's menu:
    /// ask whether to revert the commit under the cursor on the
    /// checked-out branch (a new commit that takes its changes back).
    /// Says why when it cannot.
    pub(crate) fn ask_revert(&mut self) {
        let repo = self.repo_path.clone();
        // The row of the uncommitted changes and a "… hidden" row are no commit.
        let Some(hash) = self.selected_commit().map(|commit| commit.hash.clone()) else {
            self.status_message = Some("No commit selected.".into());
            return;
        };
        let at = short(&hash).to_string();
        if let Some(state) = &self.pull_state {
            self.status_message = Some(state.refusal());
            return;
        }
        if let Some(operation) = git::operation_in_progress(&repo) {
            self.status_message = Some(format!(
                "Cannot revert: a {operation} is in progress. {}",
                self.how_to_end_operation()
            ));
            return;
        }
        let Some(branch) = git::current_branch(&repo) else {
            self.status_message = Some("Not on a branch (detached HEAD): nothing to revert on.".into());
            return;
        };
        if git::is_merge(&repo, &hash) {
            self.status_message = Some(format!(
                "{at} is a merge: not reverted. git cannot tell which side to take back."
            ));
            return;
        }
        // The list may be older than the repository (a reset outside).
        if !git::is_ancestor(&repo, &hash, "HEAD") {
            self.status_message = Some(format!("{at} is not on {branch}: not reverted."));
            return;
        }
        let mut lines = vec![
            format!("{}?", heading(Operation::Revert, &branch)),
            fit(&git::commit_summary(&repo, &hash).unwrap_or(at)),
            "A new commit takes its changes back.".into(),
        ];
        let changed = git::load_status(&repo).map_or(0, |files| files.len());
        if changed > 0 {
            lines.push(format!(
                "Your {changed} uncommitted change{} stashed first",
                if changed == 1 { " is" } else { "s are" }
            ));
            lines.push("and put back afterwards.".into());
        }
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: RefOp::Pick {
                    operation: Operation::Revert,
                    branch,
                    hash,
                },
                lines,
                danger: false,
            },
            true,
        ));
    }

    /// The question of `ask_pick` or `ask_revert` was answered Yes: set
    /// uncommitted changes aside, then pick or revert in the background.
    pub(crate) fn execute_pick(&mut self, operation: Operation, branch: String, hash: String) {
        let repo = self.repo_path.clone();
        let not = not_done(operation);
        // Checked first: a stash made for a pick that then cannot start
        // would be left behind.
        if let Some(job) = &self.net_job {
            self.status_message = Some(format!(
                "Still working: {}. Try again when it is done.",
                job.label
            ));
            return;
        }
        // Asked before the answer; the world may have moved meanwhile.
        if git::current_branch(&repo).as_deref() != Some(branch.as_str()) {
            self.status_message = Some(format!("{not}: {branch} is no longer the checked-out branch."));
            return;
        }
        if let Some(open) = git::operation_in_progress(&repo) {
            self.status_message = Some(format!("{not}: a {open} is in progress."));
            return;
        }
        let Some(before) = git::ref_hash(&repo, &format!("refs/heads/{branch}")) else {
            return;
        };
        // Whatever is uncommitted is set aside first: git does not pick or
        // revert over staged changes, nor over a changed file the commit
        // rewrites.
        let stash_name = match operation {
            Operation::Pick => format!("ghh: before cherry-pick into {branch}"),
            Operation::Revert => format!("ghh: before revert on {branch}"),
        };
        let stash = match git::stash_all(&repo, &stash_name) {
            Ok(stash) => stash,
            Err(e) => {
                self.status_message = Some(format!("{not}: the changes could not be stashed: {e}"));
                return;
            }
        };
        let state = PickState {
            operation,
            branch: branch.clone(),
            hash: hash.clone(),
            before,
            stash,
        };
        // Saved before the job starts: if ghh dies in the middle, the next
        // one still knows about the stash and where the branch was.
        state.save(&repo);
        self.pick_state = Some(state);
        let label = match operation {
            Operation::Pick => format!("Cherry-picking {} into {branch}", short(&hash)),
            Operation::Revert => format!("Reverting {} on {branch}", short(&hash)),
        };
        let committer = self.pick_committer();
        self.start_net_job(label, NetDone::PickStep, move |repo| {
            git::cherry_pick(repo, operation, &hash, committer)
        });
    }

    /// The pick or revert, or its continuation, ended (`said` is what git printed).
    /// The repository says how: stopped on a conflict, nothing to pick,
    /// done, or refused.
    pub(crate) fn pick_step_done(&mut self, said: String) {
        let repo = self.repo_path.clone();
        let Some(state) = self.pick_state.clone() else {
            return self.after_ref_change(said);
        };
        let hash = short(&state.hash).to_string();
        let revert = state.operation == Operation::Revert;
        // Said when there was nothing to do: the branch is as it was.
        // True of both ways here: the branch had the change already, or
        // only its own side was taken in every conflict.
        let nothing = if revert {
            format!("Nothing reverted: without {hash} the result is the same as {}.", state.branch)
        } else {
            format!("Nothing picked: with {hash} the result is the same as {}.", state.branch)
        };
        if git::operation_in_progress(&repo).is_some() {
            if !git::pick_is_empty(&repo) {
                // The notice of the unfinished pick is on every status
                // line by itself; this is what happened.
                self.after_ref_change(format!(
                    "{}{hash} does not apply cleanly to {}.",
                    if revert { "The revert of " } else { "" },
                    state.branch
                ));
                return self.open_pick_conflict_popup(None);
            }
            // Nothing in conflict and nothing staged: the commit changes
            // nothing here. Not an empty commit: the pick is taken back.
            if let Err(e) = git::abort_pick(&repo, state.operation) {
                return self.after_ref_change(format!(
                    "The {} could not be aborted: {e}",
                    state.operation.verb()
                ));
            }
            let back = self.end_pick_state(&state);
            return self.after_ref_change(format!("{nothing}{back}"));
        }
        // No operation in progress: it is over. The branch moved: picked.
        // It did not: git refused, and says why.
        let now = git::ref_hash(&repo, &format!("refs/heads/{}", state.branch));
        let back = self.end_pick_state(&state);
        match now {
            Some(after) if after != state.before => {
                self.undo.record(
                    &repo,
                    UndoAction::Rewrote {
                        branch: state.branch.clone(),
                        before: state.before.clone(),
                        after: after.clone(),
                        what: format!("{} {hash}", if revert { "Reverted" } else { "Cherry-picked" }),
                    },
                );
                self.after_ref_change(format!(
                    "{} {} (now {}).{back} U: undo",
                    if revert { format!("Reverted {hash} on") } else { format!("Picked {hash} into") },
                    state.branch,
                    short(&after)
                ));
            }
            // A revert with nothing left to take back starts nothing:
            // git only says so (a cherry-pick stays open, see above).
            // ponytail: git's English text; under another locale this
            // falls through to "Revert failed" with git's own line.
            _ if revert && said.contains("nothing to commit") => {
                self.after_ref_change(format!("{nothing}{back}"));
            }
            _ => {
                // git's own reason is its `error:` line; the last line is
                // only "fatal: cherry-pick failed".
                let said = (said.lines().find(|line| line.starts_with("error:")))
                    .or_else(|| said.lines().last())
                    .unwrap_or("git gave no reason")
                    .to_string();
                self.after_ref_change(format!(
                    "{} failed, nothing changed: {said}.{back}",
                    if revert { "Revert" } else { "Cherry-pick" }
                ));
            }
        }
    }

    /// The pick is over, one way or the other: what was stashed for it
    /// goes back, and the state is forgotten. Returns what to say about
    /// the stash.
    fn end_pick_state(&mut self, state: &PickState) -> String {
        let repo = self.repo_path.clone();
        self.pick_state = None;
        PickState::forget(&repo);
        put_stash_back(&repo, &state.stash)
    }

    /// `c` while a pick is unfinished: the conflict popup again — or, when
    /// the cherry-pick was finished or aborted in a shell meanwhile, what
    /// is left to do (the stash, the undo entry).
    pub(crate) fn resume_pick(&mut self) {
        if git::operation_in_progress(&self.repo_path).is_some() {
            self.open_pick_conflict_popup(None);
        } else {
            self.pick_step_done("it was ended outside ghh".into());
        }
    }

    /// The conflict popup. `note`: why a "continue" was not carried out.
    fn open_pick_conflict_popup(&mut self, note: Option<String>) {
        let Some(state) = self.pick_state.clone() else {
            return;
        };
        let files = git::conflict_files(&self.repo_path);
        let mut lines: Vec<String> = note.into_iter().collect();
        lines.push(fit(
            &git::commit_summary(&self.repo_path, &state.hash)
                .unwrap_or_else(|| short(&state.hash).to_string()),
        ));
        lines.push("stopped on a conflict.".into());
        lines.extend(conflict_lines(&files));
        self.open_choice(RefChoice {
            title: format!("{}: conflict", heading(state.operation, &state.branch)),
            lines,
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            options: conflict_options(&files, ChoiceAction::PickContinue, vec![
                option(
                    match state.operation {
                        Operation::Pick => "Cancel the pick   (everything as it was before)",
                        Operation::Revert => "Cancel the revert (everything as it was before)",
                    },
                    ChoiceAction::PickAbort,
                ),
                option("Decide later      (c reopens this)", ChoiceAction::Cancel),
            ]),
            // Continue, or while files are in conflict: resolve them.
            selected: 0,
        });
    }

    /// The setting `cherry_pick_committer`; not set or unknown: keep.
    fn pick_committer(&self) -> git::Committer {
        match self.settings.resolved.cherry_pick_committer.as_deref() {
            Some("keep_date") => git::Committer::KeepDate,
            Some("git") => git::Committer::Git,
            _ => git::Committer::Keep,
        }
    }

    /// "Continue" in the conflict popup.
    pub(crate) fn continue_pick(&mut self) {
        let Some(state) = self.pick_state.clone() else {
            return;
        };
        let left = git::conflict_files(&self.repo_path);
        if !left.is_empty() {
            return self.open_pick_conflict_popup(Some(format!(
                "Not continued: {} still in conflict.",
                match left.len() {
                    1 => "1 file is".to_string(),
                    n => format!("{n} files are"),
                }
            )));
        }
        let committer = self.pick_committer();
        self.start_net_job(
            format!("{}: continuing", heading(state.operation, &state.branch)),
            NetDone::PickStep,
            move |repo| git::continue_pick(repo, state.operation, committer),
        );
    }

    /// "Cancel the pick": the branch back where it was, the stash back.
    pub(crate) fn abort_pick(&mut self) {
        let repo = self.repo_path.clone();
        let Some(state) = self.pick_state.clone() else {
            return;
        };
        if let Err(e) = git::abort_pick(&repo, state.operation) {
            // Still unfinished: the state stays, so does the stash.
            self.status_message = Some(format!("The {} could not be aborted: {e}", state.operation.verb()));
            return;
        }
        let back = self.end_pick_state(&state);
        self.after_ref_change(format!(
            "{} cancelled: {} is as it was before.{back}",
            if state.operation == Operation::Revert { "Revert" } else { "Cherry-pick" },
            state.branch
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::features::refs::RefsFocus;
    use crate::git::refs::testing::{repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::layout::Rect;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// An app on the test repository (main checked out; topic has "topic
    /// two" on "topic one", both writing t.txt, which main does not have),
    /// on a screen wide enough for the commits pane.
    fn app(name: &str) -> (App, PathBuf) {
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let dir = repo(name);
        (fresh(&dir), dir)
    }

    fn fresh(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    fn head(dir: &Path) -> String {
        git::ref_hash(dir, "refs/heads/main").unwrap()
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The branches view on `branch`, its commits read, the focus on the
    /// commits pane and the cursor on commit `row` (0: the newest).
    fn on_commit(app: &mut App, branch: &str, row: usize) {
        if app.refs.is_none() {
            press(app, KeyCode::Char('b'));
        }
        // From an earlier call the focus is on the commits: back to the list.
        if app.refs.as_ref().unwrap().side.focus != RefsFocus::List {
            press(app, KeyCode::Esc);
        }
        press(app, KeyCode::Char('g'));
        let name = |app: &App| app.refs.as_ref().unwrap().selected().map(|e| e.name.clone());
        while name(app).as_deref() != Some(branch) {
            let before = name(app);
            press(app, KeyCode::Char('j'));
            assert_ne!(name(app), before, "{branch} is not in the list");
        }
        let wanted = format!("refs/heads/{branch}");
        for _ in 0..500 {
            app.maybe_poll_refs();
            if app.refs.as_ref().unwrap().preview_for.as_deref() == Some(wanted.as_str()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        press(app, KeyCode::Tab);
        for _ in 0..row {
            press(app, KeyCode::Char('j'));
        }
    }

    /// Let a background step end.
    fn finish(app: &mut App) {
        for _ in 0..1000 {
            app.maybe_finish_net_job();
            if app.net_job.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the step did not end");
    }

    /// Pick option `index` of the popup on screen and let its work end.
    fn choose(app: &mut App, index: usize) {
        app.ref_choice.as_mut().expect("a popup").selected = index;
        press(app, KeyCode::Enter);
        finish(app);
    }

    fn popup(app: &App) -> (String, String, Vec<String>, usize) {
        let choice = app.ref_choice.clone().unwrap_or_else(|| panic!("no popup: {}", status(app)));
        let labels = choice.options.iter().map(|o| o.label.clone()).collect();
        (choice.title, choice.lines.join("\n"), labels, choice.selected)
    }

    /// The lines of the yes / no question, and whether Yes is selected.
    fn question(app: &App) -> (String, bool) {
        match app.mode() {
            Mode::Confirm(ConfirmAction::RefOp { lines, danger: false, .. }, yes) => (lines.join("\n"), *yes),
            _ => panic!("no question: {}", status(app)),
        }
    }

    /// The copy names the committer of its source and that one's date;
    /// with `cherry_pick_committer: "git"` the user, now.
    #[test]
    fn the_setting_decides_the_committer_of_the_copy() {
        let dir = repo("pick-committer");
        let before = head(&dir);
        // The commits of topic once more, committed by Bob long ago.
        let rewritten = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["rebase", "-q", "--force-rebase", "main", "topic"])
            .env("GIT_COMMITTER_NAME", "Bob")
            .env("GIT_COMMITTER_EMAIL", "bob@b")
            .env("GIT_COMMITTER_DATE", "@1100000000 -0500")
            .status()
            .unwrap();
        assert!(rewritten.success());
        run(&dir, &["checkout", "-q", "main"]);
        let committer = |rev: &str| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(["show", "-s", "--date=raw", "--format=%cn %ce %cd", rev])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        assert_eq!(committer("topic~1"), "Bob bob@b 1100000000 -0500");

        for (setting, same) in [(None, true), (Some("git"), false)] {
            crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
            let mut app = fresh(&dir);
            app.settings.resolved.cherry_pick_committer = setting.map(String::from);
            on_commit(&mut app, "topic", 1);
            press(&mut app, KeyCode::Char('c'));
            press(&mut app, KeyCode::Enter);
            finish(&mut app);
            assert!(status(&app).starts_with("Picked "), "{}", status(&app));
            assert_eq!(committer("main") == committer("topic~1"), same, "{setting:?}: {}", committer("main"));
            assert_eq!(committer("main").starts_with("Tester t@t "), !same, "{setting:?}");
            run(&dir, &["reset", "-q", "--hard", &before]);
        }
        cleanup(&dir);
    }

    /// `c` on a commit of another branch asks, picks it, keeps the
    /// uncommitted changes, and `U` takes it back. A commit whose changes
    /// are here already is not picked into an empty commit.
    #[test]
    fn c_asks_picks_and_can_be_undone() {
        let (mut app, dir) = app("pick-plain");
        let before = head(&dir);
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        on_commit(&mut app, "topic", 1);
        press(&mut app, KeyCode::Char('c'));
        let (text, yes) = question(&app);
        assert!(text.starts_with("Cherry-pick into main?\n"), "{text}");
        assert!(text.contains("\"topic one\"") && text.contains("from topic"), "{text}");
        assert!(text.contains("Your 1 uncommitted change is stashed first"), "{text}");
        assert!(yes);
        // No: nothing happens.
        press(&mut app, KeyCode::Esc);
        assert_eq!(head(&dir), before);

        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert!(status(&app).starts_with("Picked "), "{}", status(&app));
        assert!(status(&app).ends_with("Your changes are back. U: undo"), "{}", status(&app));
        assert_eq!(git::count_commits(&dir, &[&format!("{before}..main")]), 1);
        assert_eq!(std::fs::read_to_string(dir.join("t.txt")).unwrap(), "topic one\n");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");
        assert!(git::list_stashes(&dir).unwrap().is_empty());
        assert!(app.pick_state.is_none() && !dir.join(".git/ghh/pick.json").exists());
        let entry = app.undo.entries().last().unwrap().clone();
        assert!(entry.action.title().starts_with("Cherry-picked "), "{}", entry.action.title());
        let picked = head(&dir);

        // The same commit once more: its changes are here, nothing is made.
        on_commit(&mut app, "topic", 1);
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert!(status(&app).starts_with("Nothing picked: with ") && status(&app).contains("the result is the same as main."), "{}", status(&app));
        assert_eq!(head(&dir), picked);
        assert_eq!(git::operation_in_progress(&dir), None);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");

        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(head(&dir), before);
        assert!(!dir.join("t.txt").exists());
        cleanup(&dir);
    }

    /// `.` on the commits pane and a right click on a commit there open
    /// the commit's menu; its first entry asks as `c` does.
    #[test]
    fn menu_of_a_commit_offers_the_pick() {
        use crate::app::models::ContextMenuAction::{
            CompareMark, CompareWithDisk, PaneCommitCopyHash, PaneCommitCopySubject, PaneCommitFilter, PickCommit,
        };
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let (mut app, dir) = app("pick-menu");
        on_commit(&mut app, "topic", 0);
        press(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_ref().expect("the menu");
        assert_eq!(menu.actions, [PaneCommitCopyHash, PaneCommitCopySubject, PickCommit, CompareWithDisk, CompareMark, PaneCommitFilter]);
        // Copy, cherry-pick, compare and the filter are four sections.
        let sections: Vec<&str> = menu.actions.iter().map(|action| action.section()).collect();
        assert_eq!(sections, ["copy", "copy", "apply", "compare", "compare", "find"]);
        assert_eq!(menu.actions[0].section(), menu.actions[1].section());
        assert_eq!([menu.separator_label(1), menu.separator_label(2)], ["apply", "compare"]);
        press(&mut app, KeyCode::Esc);
        assert!(app.context_menu.is_none() && app.refs.is_some());

        // From the list of refs `.` is the menu of the ref; `c` asks the
        // same question, about the commit selected in the pane.
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.refs.as_ref().unwrap().side.focus, RefsFocus::List);
        press(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.as_ref().expect("the menu of the ref");
        assert!(!menu.actions.contains(&PickCommit) && menu.actions[0].label(true) == "Copy name  y");
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('c'));
        let (text, _) = question(&app);
        assert!(text.contains("\"topic two\""), "{text}");
        press(&mut app, KeyCode::Esc);

        // A right click on the second commit selects it and opens the menu.
        let (_, commits, ..) = app.refs_regions().unwrap();
        let y = (commits.y..commits.bottom())
            .find(|y| crate::app::layout::refs_commit_row_at(commits, *y) == Some(1))
            .unwrap();
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: commits.x + 3,
            row: y,
            modifiers: KeyModifiers::NONE,
        });
        let refs = app.refs.as_ref().unwrap();
        assert_eq!((refs.side.focus, refs.side.selected), (RefsFocus::Commits, 1));
        let menu = app.context_menu.as_mut().unwrap();
        assert_eq!(menu.actions[2], PickCommit);
        menu.selected = 2;
        press(&mut app, KeyCode::Enter);
        let (text, yes) = question(&app);
        assert!(text.contains("\"topic one\"") && yes, "{text}");
        cleanup(&dir);
    }

    /// What `c` does not pick, with the reason.
    #[test]
    fn c_says_why_it_does_not_pick() {
        let (mut app, dir) = app("pick-refusals");
        run(&dir, &["checkout", "-q", "-b", "merged"]);
        run(&dir, &["merge", "-q", "--no-ff", "--no-edit", "topic"]);
        run(&dir, &["checkout", "-q", "main"]);
        let before = head(&dir);

        // The commits pane is not on screen: no commit is pointed at.
        press(&mut app, KeyCode::Char('b'));
        press(&mut app, KeyCode::Char('v'));
        app.status_message = None;
        press(&mut app, KeyCode::Char('c'));
        assert_eq!(status(&app), crate::app::features::refs::COMMITS_HIDDEN);
        assert!(app.context_menu.is_none() && matches!(app.mode(), Mode::Refs));
        press(&mut app, KeyCode::Char('v'));

        on_commit(&mut app, "main", 0);
        press(&mut app, KeyCode::Char('c'));
        assert_eq!(status(&app), "main is the branch you are on: its commits are already here.");

        on_commit(&mut app, "merged", 0);
        press(&mut app, KeyCode::Char('c'));
        assert!(status(&app).ends_with("is a merge: not picked. Its commits can be picked one by one."), "{}", status(&app));

        // A commit main has: asked, with No on offer.
        on_commit(&mut app, "done", 0);
        press(&mut app, KeyCode::Char('c'));
        let (text, yes) = question(&app);
        assert!(text.contains("main already has this commit:"), "{text}");
        assert!(!yes);
        press(&mut app, KeyCode::Enter);

        run(&dir, &["checkout", "-q", "--detach"]);
        on_commit(&mut app, "topic", 0);
        press(&mut app, KeyCode::Char('c'));
        assert_eq!(status(&app), "Not on a branch (detached HEAD): nothing to cherry-pick into.");
        run(&dir, &["checkout", "-q", "main"]);

        // A rebase somebody started: nothing is picked into it.
        run(&dir, &["checkout", "-q", "topic"]);
        std::fs::write(dir.join("b.txt"), "topic's b\n").unwrap();
        run(&dir, &["add", "b.txt"]);
        run(&dir, &["commit", "-qm", "topic writes b"]);
        assert!(!std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["rebase", "main"])
            .output()
            .unwrap()
            .status
            .success());
        on_commit(&mut app, "done", 0);
        press(&mut app, KeyCode::Char('c'));
        assert_eq!(status(&app), "Cannot cherry-pick: a rebase is in progress. Finish or abort it first.");
        run(&dir, &["rebase", "--abort"]);
        assert_eq!(head(&dir), before);
        assert!(matches!(app.mode(), Mode::Refs));
        cleanup(&dir);
    }

    /// Our side taken in every conflict: the popup offers Continue once
    /// nothing is in conflict, and says that the branch stays as it is.
    #[test]
    fn only_our_side_taken_picks_nothing() {
        let (mut app, dir) = app("pick-ours-only");
        let before = head(&dir);
        on_commit(&mut app, "topic", 0);
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        let (_, _, labels, _) = popup(&app);
        assert!(!labels.iter().any(|label| label.starts_with("Continue")), "{labels:?}");
        // main does not have the file: our side is without it.
        run(&dir, &["rm", "-q", "t.txt"]);
        choose(&mut app, 0);
        let (_, _, labels, selected) = popup(&app);
        assert!(labels[selected].starts_with("Continue"), "resolved outside meanwhile: {labels:?}");
        choose(&mut app, selected);
        assert!(status(&app).contains("the result is the same as main."), "{}", status(&app));
        assert_eq!(head(&dir), before);
        assert!(app.pick_state.is_none());
        cleanup(&dir);
    }

    /// A conflict: the popup, later, `c` again from another view, continue
    /// refused, found by a new ghh, cancelled back to exactly before.
    #[test]
    fn conflict_can_wait_and_be_cancelled() {
        let (mut app, dir) = app("pick-conflict-cancel");
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        let before = head(&dir);
        on_commit(&mut app, "topic", 0);
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        let (title, text, labels, selected) = popup(&app);
        assert_eq!(title, "Cherry-pick into main: conflict");
        assert!(text.contains("\"topic two\"") && text.contains("In conflict: t.txt"), "{text}");
        assert!(labels.len() == 3 && labels[0].starts_with("Resolve them"), "{labels:?}");
        assert_eq!(selected, 0, "with a conflict open, resolving it is on offer");
        let state = app.pick_state.clone().unwrap();
        assert_eq!((state.branch.as_str(), state.before.as_str()), ("main", before.as_str()));
        assert!(state.stash.is_some(), "the uncommitted change was set aside");
        assert!(dir.join(".git/ghh/pick.json").exists());
        assert_eq!(
            app.unfinished_notice().as_deref(),
            Some("Cherry-pick into main is unfinished (stopped on a conflict). c: continue or cancel")
        );

        // Decide later; `c` in the commit list is the way back.
        choose(&mut app, 2);
        assert!(app.pick_state.is_some());
        press(&mut app, KeyCode::Char('1'));
        assert!(matches!(app.mode(), Mode::Normal));
        press(&mut app, KeyCode::Char('c'));
        assert_eq!(popup(&app).0, "Cherry-pick into main: conflict");
        // In conflict again after the popup offered to continue.
        app.continue_pick();
        let (_, text, _, _) = popup(&app);
        assert!(text.starts_with("Not continued: 1 file is still in conflict."), "{text}");
        assert_eq!(git::operation_in_progress(&dir), Some("cherry-pick"));

        // Another start of ghh knows about it at once.
        let mut again = fresh(&dir);
        assert_eq!(again.pick_state, Some(state));
        press(&mut again, KeyCode::Char('c'));
        choose(&mut again, 1);
        assert_eq!(head(&dir), before);
        assert_eq!(git::operation_in_progress(&dir), None);
        assert!(!dir.join("t.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");
        assert!(git::list_stashes(&dir).unwrap().is_empty());
        assert!(again.pick_state.is_none() && !dir.join(".git/ghh/pick.json").exists());
        assert!(
            status(&again).starts_with("Cherry-pick cancelled: main is as it was before. Your changes are back."),
            "{}",
            status(&again)
        );
        // Nothing unfinished: `c` in the commit list is no key.
        press(&mut again, KeyCode::Char('c'));
        assert!(again.ref_choice.is_none());
        cleanup(&dir);
    }

    /// A conflict resolved: marked in staging, no commit from there, `c`
    /// there continues. A pick ended in a shell is tidied up by `c`.
    #[test]
    fn conflict_resolved_in_staging_and_continued() {
        let (mut app, dir) = app("pick-conflict-continue");
        let before = head(&dir);
        on_commit(&mut app, "topic", 0);
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        press(&mut app, KeyCode::Esc);

        std::fs::write(dir.join("t.txt"), "both\n").unwrap();
        // (The history is read again after the pick; staging waits for it.)
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        press(&mut app, KeyCode::Char('4'));
        app.finish_staging_reading();
        let first = app.staging.as_ref().unwrap().selected_file().unwrap();
        assert_eq!((first.path.as_str(), first.status_char), ("t.txt", 'U'));
        press(&mut app, KeyCode::Char(' '));
        app.finish_staging_reading();
        assert!(git::conflict_files(&dir).is_empty());
        app.request_commit("message".into(), true);
        let said = app.staging.as_ref().unwrap().status_msg.clone().unwrap();
        assert_eq!(said, "A cherry-pick is in progress: no commit from here. c continues or cancels the cherry-pick.");
        assert_eq!(head(&dir), before);

        // Enter (commit) in staging is the same question as `c`: no
        // message is typed for a commit that would be refused.
        press(&mut app, KeyCode::Enter);
        assert!(app.commit_msg_editor.is_none());
        assert_eq!(popup(&app).0, "Cherry-pick into main: conflict");
        press(&mut app, KeyCode::Esc);
        // `c` in staging: the popup, Continue on offer.
        press(&mut app, KeyCode::Char('c'));
        let (_, text, _, selected) = popup(&app);
        assert!(text.contains("No file is in conflict any more: continue."), "{text}");
        assert_eq!(selected, 0);
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(git::operation_in_progress(&dir), None);
        assert!(app.pick_state.is_none());
        assert_eq!(git::count_commits(&dir, &[&format!("{before}..main")]), 1);
        assert_eq!(git::commit_summary(&dir, "main").unwrap().split('"').nth(1), Some("topic two"));
        assert_eq!(std::fs::read_to_string(dir.join("t.txt")).unwrap(), "both\n");
        assert!(status(&app).starts_with("Picked "), "{}", status(&app));

        // Ended in a shell: `c` notices, the stash goes back.
        run(&dir, &["reset", "-q", "--hard", &before]);
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        let mut app = fresh(&dir);
        on_commit(&mut app, "topic", 0);
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        press(&mut app, KeyCode::Esc);
        run(&dir, &["cherry-pick", "--abort"]);
        press(&mut app, KeyCode::Char('c'));
        assert!(app.pick_state.is_none());
        assert!(status(&app).starts_with("Cherry-pick failed, nothing changed"), "{}", status(&app));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n", "the stash is back");
        cleanup(&dir);
    }

    // ── Revert (G-0044) ──────────────────────────────────────────────────

    /// The commit list read from the repository, the cursor on the commit
    /// with this subject.
    fn on_list_commit(app: &mut App, dir: &Path, subject: &str) {
        let commits = git::load_commits(dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        let idx = (app.commits.iter())
            .position(|commit| commit.message == subject)
            .unwrap_or_else(|| panic!("no commit {subject:?}"));
        app.select_commit_idx(idx);
    }

    /// `R` on a commit of the list asks, makes the reverting commit, keeps
    /// the uncommitted changes, and `U` takes it back. A commit whose
    /// changes are gone already is said to be so. The menu asks the same.
    #[test]
    fn r_asks_reverts_and_can_be_undone() {
        let (mut app, dir) = app("revert-plain");
        let before = head(&dir);
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        on_list_commit(&mut app, &dir, "main two");
        press(&mut app, KeyCode::Char('R'));
        let (text, yes) = question(&app);
        assert!(text.starts_with("Revert on main?\n"), "{text}");
        assert!(text.contains("\"main two\"") && text.contains("A new commit takes its changes back."), "{text}");
        assert!(text.contains("Your 1 uncommitted change is stashed first"), "{text}");
        assert!(yes);
        // No: nothing happens.
        press(&mut app, KeyCode::Esc);
        assert_eq!(head(&dir), before);

        // From the menu: the same question.
        let menu = app.commit_list_context_actions();
        assert!(menu.contains(&crate::app::models::ContextMenuAction::RevertCommit));
        app.ask_revert();
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert!(status(&app).starts_with("Reverted "), "{}", status(&app));
        assert!(status(&app).contains(" on main (now "), "{}", status(&app));
        assert!(status(&app).ends_with("Your changes are back. U: undo"), "{}", status(&app));
        assert_eq!(git::count_commits(&dir, &[&format!("{before}..main")]), 1);
        assert_eq!(git::commit_summary(&dir, "main").unwrap().split('"').nth(1), Some("Revert "));
        assert!(!dir.join("b.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");
        assert!(git::list_stashes(&dir).unwrap().is_empty());
        assert!(app.pick_state.is_none() && !dir.join(".git/ghh/pick.json").exists());
        let entry = app.undo.entries().last().unwrap().clone();
        assert!(entry.action.title().starts_with("Reverted "), "{}", entry.action.title());
        let reverted = head(&dir);

        // The same commit once more: nothing is left of it to take back.
        on_list_commit(&mut app, &dir, "main two");
        press(&mut app, KeyCode::Char('R'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert!(status(&app).starts_with("Nothing reverted: without "), "{}", status(&app));
        assert!(status(&app).contains("the result is the same as main. Your changes are back."), "{}", status(&app));
        assert_eq!(head(&dir), reverted);
        assert_eq!(git::operation_in_progress(&dir), None);
        assert!(app.pick_state.is_none() && git::list_stashes(&dir).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");

        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(head(&dir), before);
        assert!(dir.join("b.txt").exists());
        cleanup(&dir);
    }

    /// What `R` does not revert, with the reason; nothing is touched.
    #[test]
    fn r_says_why_it_does_not_revert() {
        let (mut app, dir) = app("revert-refusals");
        run(&dir, &["merge", "-q", "--no-ff", "--no-edit", "topic"]);
        let before = head(&dir);

        on_list_commit(&mut app, &dir, "Merge branch 'topic'");
        press(&mut app, KeyCode::Char('R'));
        assert!(
            status(&app).ends_with("is a merge: not reverted. git cannot tell which side to take back."),
            "{}",
            status(&app)
        );

        // The row of the uncommitted changes is no commit.
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        on_list_commit(&mut app, &dir, "main two");
        app.set_working_tree(git::load_status(&dir).unwrap());
        let row = (app.visible.iter())
            .position(|row| matches!(row, crate::app::models::VisibleRow::WorkingTree))
            .expect("the row of the uncommitted changes");
        app.list_state.select(Some(row));
        press(&mut app, KeyCode::Char('R'));
        assert_eq!(status(&app), "No commit selected.");
        run(&dir, &["checkout", "-q", "a.txt"]);

        // A commit the branch no longer has (reset outside, list not read again).
        on_list_commit(&mut app, &dir, "topic two");
        run(&dir, &["reset", "-q", "--hard", "HEAD^"]);
        press(&mut app, KeyCode::Char('R'));
        assert!(status(&app).ends_with("is not on main: not reverted."), "{}", status(&app));
        run(&dir, &["reset", "-q", "--hard", &before]);

        run(&dir, &["checkout", "-q", "--detach"]);
        on_list_commit(&mut app, &dir, "main two");
        press(&mut app, KeyCode::Char('R'));
        assert_eq!(status(&app), "Not on a branch (detached HEAD): nothing to revert on.");
        run(&dir, &["checkout", "-q", "main"]);

        // A merge somebody started: nothing is reverted into it.
        run(&dir, &["checkout", "-q", "-b", "other", "v1"]);
        std::fs::write(dir.join("b.txt"), "other's b\n").unwrap();
        run(&dir, &["add", "b.txt"]);
        run(&dir, &["commit", "-qm", "other writes b"]);
        run(&dir, &["checkout", "-q", "main"]);
        assert!(!std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["merge", "other"])
            .output()
            .unwrap()
            .status
            .success());
        press(&mut app, KeyCode::Char('R'));
        assert_eq!(status(&app), "Cannot revert: a merge is in progress. Finish or abort it first.");
        run(&dir, &["merge", "--abort"]);
        assert_eq!(head(&dir), before);
        assert!(matches!(app.mode(), Mode::Normal));
        cleanup(&dir);
    }

    /// A revert that stops on a conflict: the popup, the notice, found by
    /// a new ghh, cancelled back to exactly before; then resolved and
    /// continued with `c`. A cherry-pick's key does not start a second
    /// operation meanwhile.
    #[test]
    fn revert_conflict_is_cancelled_or_continued() {
        let (mut app, dir) = app("revert-conflict");
        // "main two" wrote b.txt; a later commit writes it again.
        std::fs::write(dir.join("b.txt"), "changed since\n").unwrap();
        run(&dir, &["commit", "-qam", "main three"]);
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        let before = head(&dir);

        on_list_commit(&mut app, &dir, "main two");
        press(&mut app, KeyCode::Char('R'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        let (title, text, labels, selected) = popup(&app);
        assert_eq!(title, "Revert on main: conflict");
        assert!(text.contains("\"main two\"") && text.contains("In conflict: b.txt"), "{text}");
        assert!(labels[1].starts_with("Cancel the revert"), "{labels:?}");
        assert_eq!(selected, 0);
        let state = app.pick_state.clone().unwrap();
        assert_eq!(state.operation, Operation::Revert);
        assert!(state.stash.is_some());
        assert_eq!(
            app.unfinished_notice().as_deref(),
            Some("Revert on main is unfinished (stopped on a conflict). c: continue or cancel")
        );
        assert_eq!(app.how_to_end_operation(), "c continues or cancels the revert.");
        press(&mut app, KeyCode::Esc);

        // A second revert is not started over it.
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        on_list_commit(&mut app, &dir, "main three");
        press(&mut app, KeyCode::Char('R'));
        assert_eq!(
            status(&app),
            "Cannot revert: a revert is in progress. c continues or cancels the revert."
        );

        // Another start of ghh knows which operation it was; cancel.
        let mut again = fresh(&dir);
        assert_eq!(again.pick_state, Some(state));
        press(&mut again, KeyCode::Char('c'));
        assert_eq!(popup(&again).0, "Revert on main: conflict");
        choose(&mut again, 1);
        assert_eq!(head(&dir), before);
        assert_eq!(git::operation_in_progress(&dir), None);
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "changed since\n");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");
        assert!(git::list_stashes(&dir).unwrap().is_empty());
        assert!(again.pick_state.is_none() && !dir.join(".git/ghh/pick.json").exists());
        assert!(
            status(&again).starts_with("Revert cancelled: main is as it was before. Your changes are back."),
            "{}",
            status(&again)
        );

        // Again, resolved this time and continued.
        let mut app = fresh(&dir);
        on_list_commit(&mut app, &dir, "main two");
        press(&mut app, KeyCode::Char('R'));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        press(&mut app, KeyCode::Esc);
        std::fs::write(dir.join("b.txt"), "resolved\n").unwrap();
        run(&dir, &["add", "b.txt"]);
        press(&mut app, KeyCode::Char('c'));
        assert_eq!(popup(&app).3, 0, "nothing in conflict: Continue is on offer");
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(git::operation_in_progress(&dir), None);
        assert!(app.pick_state.is_none());
        assert_eq!(git::count_commits(&dir, &[&format!("{before}..main")]), 1);
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "resolved\n");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");
        assert!(status(&app).starts_with("Reverted "), "{}", status(&app));
        cleanup(&dir);
    }

    /// A state file of before G-0044 names no operation: a cherry-pick.
    #[test]
    fn state_without_operation_is_a_pick() {
        let state: PickState =
            serde_json::from_str(r#"{"branch":"main","hash":"abc","before":"def","stash":null}"#).unwrap();
        assert_eq!(state.operation, Operation::Pick);
    }
}

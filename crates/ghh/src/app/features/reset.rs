//! Soft reset to a commit (context menu of the commit list): the current
//! branch goes back to the selected commit, the commits above it leave
//! the branch and their changes stay, staged. It rewrites the branch, so
//! it asks with a DANGER confirm (No is the default) and is recorded for
//! undo. Uncommitted changes are looked at first: staged ones would mix
//! with what the reset stages, so stashing them is offered before.

use crate::app::App;
use crate::app::features::ref_actions::{ChoiceAction, RefChoice, RefOp, option};
use crate::app::features::undo::UndoAction;
use crate::app::models::{ConfirmAction, Mode};
use crate::git::{self, StageState};

/// A soft reset the user is being asked about.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingReset {
    /// The current branch: the one that is reset.
    pub branch: String,
    /// Where the branch is now; asked again right before the reset.
    pub before: String,
    /// The commit it goes back to.
    pub target: String,
    /// Stash the uncommitted changes first.
    pub stash: bool,
}

/// The first 7 characters of a hash, as shown in messages.
fn short(hash: &str) -> &str {
    &hash[..7.min(hash.len())]
}

/// A line of the question, cut to 52 columns.
fn fit(text: &str) -> String {
    crate::ui::helpers::truncate(text, 52)
}

/// "1 commit", "3 commits".
fn commits(n: usize) -> String {
    format!("{n} commit{}", if n == 1 { "" } else { "s" })
}

impl App {
    /// Context menu: "Reset branch to here, keep changes staged…".
    /// Refuses with a status line when there is nothing to reset (no
    /// branch, the tip itself, a commit that is not on the branch) or
    /// when a pull or a git operation is unfinished. Otherwise asks:
    /// about uncommitted changes first when there are any, then the
    /// DANGER confirm.
    pub(crate) fn ask_reset_soft_to_selected(&mut self) {
        let repo = self.repo_path.clone();
        let Some(commit) = self.selected_commit().cloned() else {
            self.status_message = Some("Select the commit to reset the branch to.".into());
            return;
        };
        if self.pull_state.is_some() {
            self.status_message = Some("A pull is unfinished: F continues or aborts it first.".into());
            return;
        }
        if let Some(state) = &self.pick_state {
            self.status_message = Some(format!(
                "A {} is unfinished: c continues or cancels it first.",
                state.operation.verb()
            ));
            return;
        }
        if let Some(operation) = git::operation_in_progress(&repo) {
            self.status_message = Some(format!(
                "Cannot reset: a {operation} is in progress. Finish or abort it first."
            ));
            return;
        }
        let Some(branch) = git::current_branch(&repo) else {
            self.status_message = Some("Not on a branch (detached HEAD): nothing to reset.".into());
            return;
        };
        let Some(before) = git::ref_hash(&repo, &format!("refs/heads/{branch}")) else {
            return;
        };
        // Only a commit below the tip of the current branch can be reset to.
        let at = short(&commit.hash).to_string();
        if commit.hash == before {
            self.status_message = Some(format!("{branch} is at {at} already: nothing to reset."));
            return;
        }
        if !git::is_ancestor(&repo, &commit.hash, &before) {
            self.status_message = Some(format!("{at} is not on {branch}: not reset."));
            return;
        }
        let pending = PendingReset {
            branch,
            before,
            target: commit.hash,
            stash: false,
        };
        // Uncommitted changes first: what is staged now would end up in
        // one index with the changes of the commits that are reset.
        let files = git::load_status(&repo).unwrap_or_default();
        if files.is_empty() {
            return self.confirm_reset_soft(pending);
        }
        let count = |state: StageState| files.iter().filter(|f| f.stage_state == state).count();
        let staged = count(StageState::Staged);
        let parts: Vec<String> = [
            (staged, "staged"),
            (count(StageState::Unstaged), "unstaged"),
            (count(StageState::Untracked), "untracked"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
        let going = git::count_commits(&repo, &[&format!("{}..{}", pending.target, pending.before)]);
        let stash = option(
            "Stash my changes first, then reset   (kept in the stash list)",
            ChoiceAction::ResetSoft(PendingReset {
                stash: true,
                ..pending.clone()
            }),
        );
        // Something staged: stashing is the first (default) option. Nothing
        // staged: leaving the changes alone is.
        let (lines, options) = if staged > 0 {
            (
                vec![
                    format!("You have uncommitted changes: {}.", parts.join(", ")),
                    format!("A soft reset stages the changes of {}:", commits(going)),
                    "what is staged now would be mixed in with them.".into(),
                ],
                vec![
                    stash,
                    option(
                        "Reset anyway   (staged changes mix)",
                        ChoiceAction::ResetSoft(pending.clone()),
                    ),
                    option("Cancel", ChoiceAction::Cancel),
                ],
            )
        } else {
            (
                vec![
                    format!("You have uncommitted changes: {}.", parts.join(", ")),
                    "A soft reset does not touch them; nothing is staged,".into(),
                    "so nothing mixes. Stash them to keep them apart?".into(),
                ],
                vec![
                    option(
                        "Reset, leave my changes where they are",
                        ChoiceAction::ResetSoft(pending.clone()),
                    ),
                    stash,
                    option("Cancel", ChoiceAction::Cancel),
                ],
            )
        };
        self.open_choice(RefChoice {
            title: format!("Reset {} to {at}", pending.branch),
            lines,
            input: None,
            cursor: 0,
            error: None,
            options,
            selected: 0,
        });
    }

    /// The DANGER confirm: what leaves the branch, and what that means.
    pub(crate) fn confirm_reset_soft(&mut self, pending: PendingReset) {
        let repo = self.repo_path.clone();
        let range = format!("{}..{}", pending.target, pending.before);
        let going = git::count_commits(&repo, &[&range]);
        let merges = git::count_commits(&repo, &["--merges", &range]);
        // Commits of the range the tracked branch has too.
        let upstream = git::upstream_of(&repo, &pending.branch)
            .filter(|name| git::ref_hash(&repo, &format!("refs/remotes/{name}")).is_some());
        let pushed = upstream.as_ref().map_or(0, |name| {
            // Commits of the range the tracked branch does not have.
            let unpushed = git::count_commits(
                &repo,
                &[&pending.before, "--not", &pending.target, &format!("refs/remotes/{name}")],
            );
            going.saturating_sub(unpushed)
        });
        let subject = git::commit_summary(&repo, &pending.target).unwrap_or_default();
        let mut lines = vec![
            fit(&format!(
                "Reset {} back to {} (soft)?",
                pending.branch,
                short(&pending.target)
            )),
            // `commit_summary` starts with the hash the line above has.
            fit(subject.split_once(' ').map_or(subject.as_str(), |(_, rest)| rest)),
            String::new(),
            fit(&format!(
                "{} leave{} {}; their changes stay, staged.",
                commits(going),
                if going == 1 { "s" } else { "" },
                pending.branch
            )),
        ];
        if merges > 0 {
            lines.push(fit(&format!(
                "{merges} of them {} a merge: its sides become one change.",
                if merges == 1 { "is" } else { "are" }
            )));
        }
        if let (Some(name), true) = (&upstream, pushed > 0) {
            lines.push(fit(&format!(
                "{pushed} of them {} on {name}:",
                if pushed == 1 { "is" } else { "are" }
            )));
            lines.push("a force-push will be needed.".into());
        }
        if pending.stash {
            lines.push("Your uncommitted changes are stashed first (S).".into());
        }
        lines.push(String::new());
        lines.push("U can undo this.".into());
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: RefOp::ResetSoft(pending),
                lines,
                danger: true,
            },
            false,
        ));
    }

    /// The DANGER confirm was answered Yes: stash when asked to, reset,
    /// record the undo. Nothing is reset when the branch moved since the
    /// question was asked.
    pub(crate) fn execute_reset_soft(&mut self, pending: PendingReset) {
        let repo = self.repo_path.clone();
        let head = format!("refs/heads/{}", pending.branch);
        // Asked a moment ago: nothing may have moved in between.
        if git::current_branch(&repo).as_deref() != Some(pending.branch.as_str())
            || git::ref_hash(&repo, &head).as_deref() != Some(pending.before.as_str())
        {
            return self.after_ref_change(format!(
                "{} changed since the question. Nothing reset.",
                pending.branch
            ));
        }
        // The hash of the stash made; `None` when none was asked for or there was nothing to stash.
        let stashed = if pending.stash {
            match git::stash_all(&repo, &format!("ghh: before reset of {}", pending.branch)) {
                Ok(hash) => hash,
                Err(e) => {
                    self.status_message =
                        Some(format!("Not reset: the changes could not be stashed: {e}"));
                    return;
                }
            }
        } else {
            None
        };
        if let Err(e) = git::reset_soft(&repo, &pending.target) {
            // What was stashed for a reset that did not happen goes back.
            let back = match &stashed {
                None => String::new(),
                Some(hash) => match git::stash_pop_hash(&repo, hash) {
                    Ok(()) => " Your changes are back.".to_string(),
                    Err(pop) => format!(" Your changes are in the stash (S): {pop}"),
                },
            };
            return self.after_ref_change(format!("Reset failed, nothing changed: {e}.{back}"));
        }
        let going = git::count_commits(&repo, &[&format!("{}..{}", pending.target, pending.before)]);
        self.undo.record(
            &repo,
            UndoAction::ResetSoft {
                branch: pending.branch.clone(),
                before: pending.before.clone(),
                after: pending.target.clone(),
                commits: going,
            },
        );
        self.after_ref_change(format!(
            "{} is back at {}: {} left the branch, their changes are staged (s).{} U: undo",
            pending.branch,
            short(&pending.target),
            commits(going),
            if stashed.is_some() {
                " Your own changes are in the stash (S)."
            } else {
                ""
            }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::models::ContextMenuAction;
    use crate::git::refs::testing::{commit, repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::Path;

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    /// Read the commit list and HEAD again, as the app does after a change.
    fn reload(app: &mut App, dir: &Path) {
        let commits = git::load_commits(dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.head_hash = git::head_commit_hash(dir);
    }

    /// Select the commit with this message; its hash.
    fn select(app: &mut App, message: &str) -> String {
        let idx = (app.commits.iter())
            .position(|c| c.message == message)
            .unwrap_or_else(|| panic!("{message} not in the list"));
        app.select_commit_idx(idx);
        app.commits[idx].hash.clone()
    }

    /// The open confirm: its text, whether it is DANGER, whether Yes is selected.
    fn question(app: &App) -> (String, bool, bool) {
        match app.mode() {
            Mode::Confirm(action, yes) => {
                (action.prompt_lines().join("\n"), action.is_dangerous(), *yes)
            }
            _ => panic!("no confirm: {}", status(app)),
        }
    }

    /// Paths of the files that have staged changes.
    fn staged(dir: &Path) -> Vec<String> {
        git::load_status(dir)
            .unwrap()
            .into_iter()
            .filter(|f| f.stage_state == StageState::Staged)
            .map(|f| f.path)
            .collect()
    }

    /// The branch goes back, the commits' changes are staged, the files
    /// are not touched; asked as DANGER with No first; undo brings it back.
    #[test]
    fn soft_reset_to_a_commit_and_undo() {
        let dir = repo("reset-soft");
        for n in 1..=3 {
            commit(&dir, &format!("f{n}.txt"), &format!("work {n}"));
        }
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        reload(&mut app, &dir);
        let tip = git::ref_hash(&dir, "refs/heads/main").unwrap();
        let branch = |dir: &Path| git::ref_hash(dir, "refs/heads/main").unwrap();

        // The menu has both new entries; reset is below the fence.
        let actions = app.commit_list_context_actions();
        assert!(actions.contains(&ContextMenuAction::Pull));
        assert_eq!(actions.last(), Some(&ContextMenuAction::ResetSoftHere));
        assert!(ContextMenuAction::ResetSoftHere.is_destructive());
        assert!(!ContextMenuAction::Pull.is_destructive());

        // Refusals: the tip itself; no commit selected.
        select(&mut app, "work 3");
        app.ask_reset_soft_to_selected();
        assert!(status(&app).contains("already: nothing to reset"), "{}", status(&app));
        app.list_state.select(None);
        app.ask_reset_soft_to_selected();
        assert!(status(&app).starts_with("Select the commit"));

        // Clean tree: straight to the DANGER confirm, No preselected.
        let target = select(&mut app, "work 1");
        app.ask_reset_soft_to_selected();
        let (text, danger, yes) = question(&app);
        assert!(danger && !yes, "DANGER, default No");
        assert!(text.contains(&format!("Reset main back to {} (soft)?", &target[..7])), "{text}");
        assert!(text.contains("\"work 1\" (Tester)"), "{text}");
        assert!(text.contains("2 commits leave main; their changes stay, staged."), "{text}");
        assert!(text.contains("U can undo this."), "{text}");
        assert!(!text.contains("force-push") && !text.contains("stashed"), "{text}");
        // Enter on the default answers No: nothing happened.
        press(&mut app, KeyCode::Enter);
        assert_eq!(branch(&dir), tip);

        app.ask_reset_soft_to_selected();
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(branch(&dir), target);
        assert_eq!(staged(&dir), ["f2.txt", "f3.txt"], "their changes, staged");
        assert!(dir.join("f2.txt").exists() && dir.join("f3.txt").exists(), "files untouched");
        assert!(
            status(&app).starts_with(&format!("main is back at {}: 2 commits left the branch", &target[..7])),
            "{}",
            status(&app)
        );
        assert!(status(&app).ends_with("U: undo"));

        // U: the branch is at its old tip again and nothing is left staged.
        let entry = app.undo.entries().last().unwrap().clone();
        assert_eq!(entry.action.title(), format!("Reset main to {} (2 commits)", &target[..7]));
        assert_eq!(entry.action.blocked(&dir), None);
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(branch(&dir), tip);
        assert!(git::load_status(&dir).unwrap().is_empty());

        // Reset again and commit on top: the undo is refused then.
        reload(&mut app, &dir);
        select(&mut app, "work 1");
        app.ask_reset_soft_to_selected();
        press(&mut app, KeyCode::Char('y'));
        let entry = app.undo.entries().last().unwrap().clone();
        run(&dir, &["commit", "-qm", "two as one"]);
        assert_eq!(entry.action.blocked(&dir).as_deref(), Some("main has moved since the reset"));
        // The old tip is kept alive for as long as the entry is there.
        assert!(git::commit_summary(&dir, &tip).is_some());

        // Not on this branch; no branch at all.
        reload(&mut app, &dir);
        let other = git::ref_hash(&dir, "refs/heads/topic").unwrap();
        assert!(!git::is_ancestor(&dir, &other, "refs/heads/main"));
        run(&dir, &["checkout", "-q", "--detach"]);
        select(&mut app, "work 1");
        app.ask_reset_soft_to_selected();
        assert!(status(&app).starts_with("Not on a branch"), "{}", status(&app));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The context menu moves like every list: Up / Down around the ends,
    /// page keys and Home / End up to them, the letters of each too.
    #[test]
    fn context_menu_takes_the_list_keys() {
        let dir = repo("menu-keys");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        reload(&mut app, &dir);
        app.select_commit_idx(0);
        let actions = app.commit_list_context_actions();
        let last = actions.len() - 1;
        assert!(last > 10, "a menu longer than two pages");
        app.open_context_menu(2, 2, actions);
        let at = |app: &App| app.context_menu.as_ref().expect("menu open").selected;
        assert_eq!(at(&app), 0);
        for (code, expected) in [
            (KeyCode::End, last),
            (KeyCode::PageDown, last),
            (KeyCode::Home, 0),
            (KeyCode::PageUp, 0),
            (KeyCode::PageDown, 5),
            (KeyCode::PageDown, 10),
            (KeyCode::PageUp, 5),
            (KeyCode::Char('G'), last),
            (KeyCode::Char('P'), last - 5),
            (KeyCode::Char('p'), last),
            (KeyCode::Char('g'), 0),
            (KeyCode::Char('j'), 1),
            (KeyCode::Char('k'), 0),
            // Up and Down still go around.
            (KeyCode::Up, last),
            (KeyCode::Down, 0),
        ] {
            press(&mut app, code);
            assert_eq!(at(&app), expected, "after {code:?}");
        }
        // Esc closes it; nothing was run by any of the keys.
        press(&mut app, KeyCode::Esc);
        assert!(app.context_menu.is_none() && matches!(app.mode(), Mode::Normal));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Uncommitted changes are looked at first: staged ones would mix, so
    /// stashing is offered (and preselected); pushed commits and merges
    /// are named in the confirm.
    #[test]
    fn soft_reset_checks_uncommitted_changes_and_what_is_shared() {
        let dir = repo("reset-dirty");
        for n in 1..=2 {
            commit(&dir, &format!("f{n}.txt"), &format!("work {n}"));
        }
        run(&dir, &["push", "-q", "origin", "main"]);
        commit(&dir, "f3.txt", "work 3");
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        reload(&mut app, &dir);
        let tip = git::ref_hash(&dir, "refs/heads/main").unwrap();
        let popup = |app: &App| {
            let choice = app.ref_choice.clone().unwrap_or_else(|| panic!("no popup: {}", status(app)));
            let labels: Vec<String> = choice.options.iter().map(|o| o.label.clone()).collect();
            (choice.title, choice.lines.join("\n"), labels, choice.selected)
        };

        // Staged and unstaged changes of my own.
        std::fs::write(dir.join("mine.txt"), "staged\n").unwrap();
        run(&dir, &["add", "mine.txt"]);
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        let target = select(&mut app, "main two");
        app.ask_reset_soft_to_selected();
        let (title, text, labels, selected) = popup(&app);
        assert_eq!(title, format!("Reset main to {}", &target[..7]));
        assert!(text.contains("You have uncommitted changes: 1 staged, 1 unstaged."), "{text}");
        assert!(text.contains("what is staged now would be mixed in with them."), "{text}");
        assert!(labels[0].starts_with("Stash my changes first, then reset"), "{labels:?}");
        assert!(labels[1].starts_with("Reset anyway"));
        assert_eq!((labels[2].as_str(), selected), ("Cancel", 0));
        // Esc: nothing asked further, nothing changed.
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(git::ref_hash(&dir, "refs/heads/main").unwrap(), tip);

        // Stash first: the DANGER confirm follows and says all of it.
        app.ask_reset_soft_to_selected();
        press(&mut app, KeyCode::Enter);
        let (text, danger, yes) = question(&app);
        assert!(danger && !yes);
        assert!(text.contains("3 commits leave main; their changes stay, staged."), "{text}");
        assert!(text.contains("2 of them are on origin/main:"), "{text}");
        assert!(text.contains("a force-push will be needed."), "{text}");
        assert!(text.contains("Your uncommitted changes are stashed first (S)."), "{text}");
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(git::ref_hash(&dir, "refs/heads/main").unwrap(), target);
        assert_eq!(staged(&dir), ["f1.txt", "f2.txt", "f3.txt"], "only the commits' changes");
        assert_eq!(git::list_stashes(&dir).unwrap().len(), 1, "my own changes are in the stash");
        assert!(!dir.join("mine.txt").exists());
        assert!(status(&app).contains("Your own changes are in the stash (S)."), "{}", status(&app));

        // Undo, take the stash back, and reset "anyway": everything is in
        // one index, as was said.
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::ref_hash(&dir, "refs/heads/main").unwrap(), tip);
        run(&dir, &["stash", "pop", "-q", "--index"]);
        reload(&mut app, &dir);
        select(&mut app, "work 2");
        app.ask_reset_soft_to_selected();
        app.ref_choice.as_mut().unwrap().selected = 1;
        press(&mut app, KeyCode::Enter);
        let (text, _, _) = question(&app);
        assert!(text.contains("1 commit leaves main"), "{text}");
        assert!(!text.contains("force-push") && !text.contains("stashed first"), "{text}");
        press(&mut app, KeyCode::Char('y'));
        assert_eq!(staged(&dir), ["f3.txt", "mine.txt"]);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited\n");

        // Nothing staged, only an edited file: resetting without a stash
        // is on top, stashing is still there.
        run(&dir, &["commit", "-qm", "again"]);
        reload(&mut app, &dir);
        select(&mut app, "work 2");
        app.ask_reset_soft_to_selected();
        let (_, text, labels, _) = popup(&app);
        assert!(text.contains("1 unstaged") && text.contains("nothing mixes"), "{text}");
        assert!(labels[0].starts_with("Reset, leave my changes"), "{labels:?}");
        assert!(labels[1].starts_with("Stash my changes first"));
        press(&mut app, KeyCode::Esc);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

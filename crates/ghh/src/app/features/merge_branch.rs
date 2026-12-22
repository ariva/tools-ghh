//! Merge or rebase (`M` in the branches and tags views): bring the
//! checked-out branch together with the branch or tag under the cursor.
//! Only the checked-out branch changes, the other one is read. One popup
//! asks how, and says under the answers what the one under the cursor
//! does; the main branch is never offered a rebase.
//!
//! What runs after the answer is the second half of a pull (`pull.rs`):
//! the stash around it, the way through a conflict, the undo entry. The
//! texts of the answers are shared with the question of a pull.
//!
//! Ticket G-0065.

use crate::app::App;
use crate::app::features::pull::{Integrate, Step, commits};
use crate::app::features::ref_actions::{ChoiceAction, ChoiceOption, RefChoice, RefOp, option};
use crate::app::models::{ConfirmAction, Mode};
use crate::git;

/// The commits a rebase would write anew.
pub(crate) struct Mine {
    pub count: usize,
    /// Those that are a merge: a rebase flattens them.
    pub merges: usize,
    /// Those on any remote branch.
    pub shared: usize,
}

impl Mine {
    /// The commits of `head` that are on none of `without`.
    pub(crate) fn count(repo: &std::path::Path, head: &str, without: &[&str]) -> Self {
        let count = |before: &[&str], after: &[&str]| {
            let args: Vec<&str> = [before, &[head, "--not"], without, after].concat();
            git::count_commits(repo, &args)
        };
        let all = count(&[], &[]);
        Self {
            count: all,
            merges: count(&["--merges"], &[]),
            shared: all.saturating_sub(count(&[], &["--remotes"])),
        }
    }

    /// Why merge is the better first answer; `None`: nothing speaks
    /// against a rebase.
    pub(crate) fn against_rebase(&self) -> Option<String> {
        let are = |n: usize| if n == 1 { "is" } else { "are" };
        if self.merges > 0 {
            return Some(format!("Preselected: {} of my commits {} a merge.", self.merges, are(self.merges)));
        }
        (self.shared > 0)
            .then(|| format!("Preselected: {} of my commits {} on the remote already.", self.shared, are(self.shared)))
    }
}

/// Why rebase is the first answer when nothing speaks against it.
pub(crate) const NOT_SHARED: &str = "Preselected: my commits are not on the remote yet.";

/// What a rebase does, for the lines under the answers.
pub(crate) fn rebase_help(mine: &Mine, base: &str, keep_merges: bool) -> Vec<String> {
    let go = if mine.count == 1 { "goes" } else { "go" };
    let mut help = vec![format!("My {} {go} on top of {base}, with new hashes.", commits(mine.count))];
    if mine.merges > 0 && !keep_merges {
        help.push(match mine.merges {
            1 => "1 of them is a merge: it is flattened.".into(),
            n => format!("{n} of them are merges: they are flattened."),
        });
    }
    if mine.shared > 0 {
        let are = if mine.shared == 1 { "is" } else { "are" };
        help.push(format!("{} of them {are} on the remote already.", mine.shared));
    }
    help
}

/// What a merge with a merge commit does.
pub(crate) fn merge_help(mine: usize, theirs: usize, base: &str) -> Vec<String> {
    let come = if theirs == 1 { "comes" } else { "come" };
    let mut help = vec![format!("{base}'s {} {come} in, with one merge commit.", commits(theirs))];
    match mine {
        0 => {}
        1 => help.push("My 1 commit keeps its hash.".into()),
        n => help.push(format!("My {n} commits keep their hashes.")),
    }
    help
}

/// What happens to `changed` uncommitted files; none: no line.
pub(crate) fn stash_help(changed: usize) -> Option<String> {
    match changed {
        0 => None,
        1 => Some("My 1 uncommitted change is stashed first and put back afterwards.".into()),
        n => Some(format!("My {n} uncommitted changes are stashed first and put back afterwards.")),
    }
}

/// The first two commits that come in, so that one sees what they are.
pub(crate) fn coming_in(repo: &std::path::Path, head: &str, base_ref: &str, behind: usize) -> String {
    let subjects: Vec<String> = git::subjects(repo, &format!("{head}..{base_ref}"), 2)
        .iter()
        .map(|subject| format!("\"{}\"", crate::ui::helpers::truncate(subject, 22)))
        .collect();
    let more = if behind > subjects.len() { ", \u{2026}" } else { "" };
    format!("Coming in: {}{more}", subjects.join(", "))
}

/// An answer with the lines that explain it: `help`, why it is the first
/// one, what happens to uncommitted changes, the git command.
pub(crate) fn explained(
    job: Integrate,
    mut help: Vec<String>,
    why: Option<String>,
    changed: usize,
) -> ChoiceOption {
    help.extend(why);
    help.extend(stash_help(changed));
    help.push(job.command());
    ChoiceOption {
        danger: job.rewrites.is_some(),
        help,
        ..option(job.words("Rebase", "Merge", "Move"), ChoiceAction::Integrate(job))
    }
}

/// `branch` is the main branch `main` (a full name), or the local one of
/// that remote branch.
fn is_main(branch: &str, main: &str) -> bool {
    main.strip_prefix("refs/heads/") == Some(branch)
        || (main.strip_prefix("refs/remotes/").and_then(|name| name.split_once('/')))
            .is_some_and(|(_, name)| name == branch)
}

impl App {
    /// `M` in the Refs screen: ask how to bring the ref under the cursor
    /// and the checked-out branch together, or say why there is nothing
    /// to ask. Goes on with an unfinished one when there is one, as `F`.
    pub(crate) fn ask_merge_or_rebase(&mut self) {
        if self.resume_unfinished_pull() {
            return;
        }
        match self.merge_question() {
            Ok(choice) => self.open_choice(choice),
            Err(reason) => self.status_message = Some(reason),
        }
    }

    /// The question of [`Self::ask_merge_or_rebase`]; `Err`: why not.
    fn merge_question(&self) -> Result<RefChoice, String> {
        let repo = &self.repo_path;
        let entry = (self.refs.as_ref()).and_then(|refs| refs.selected()).ok_or("Nothing selected.")?;
        if let Some(operation) = git::operation_in_progress(repo) {
            let how = self.how_to_end_operation();
            return Err(format!("Cannot merge or rebase: a {operation} is in progress. {how}"));
        }
        if let Some(job) = &self.net_job {
            return Err(format!("Still working: {}. Try again when it is done.", job.label));
        }
        let branch = git::current_branch(repo).ok_or("Not on a branch (detached HEAD): nothing to merge into.")?;
        if entry.is_head {
            return Err(format!("{branch} is the branch you are on: choose another one."));
        }
        let (base, base_ref) = (entry.name.clone(), entry.full_name.clone());
        let head = format!("refs/heads/{branch}");
        let (ahead, behind) = git::ahead_behind(repo, &head, &base_ref)
            .ok_or_else(|| format!("{branch} and {base} could not be compared."))?;
        if behind == 0 {
            return Err(format!("{branch} already has every commit of {base}."));
        }
        if !git::have_common_commit(repo, &head, &base_ref) {
            return Err(format!("{branch} and {base} have no commit in common: they cannot be combined here."));
        }

        let main = git::main_branch(repo, self.settings.resolved.main_branch.as_deref());
        let on_main = main.as_deref().is_some_and(|main| is_main(&branch, main));
        let changed = git::load_status(repo).map_or(0, |files| files.len());
        let job = |step| Integrate {
            branch: branch.clone(),
            base: base.clone(),
            base_ref: base_ref.clone(),
            pull: false,
            step,
            rewrites: None,
        };
        let mut lines = vec![format!("{base} has {} {branch} has not.", commits(behind))];
        let mut options = Vec::new();

        if ahead == 0 {
            lines.push(format!("{branch} has nothing {base} has not."));
            let moves = format!("{branch} just moves forward by {}, no merge commit.", commits(behind));
            // Git carries uncommitted changes along unless it has to
            // write one of their files.
            let touched = self.changed_files_touched(&head, &base_ref).len();
            let in_the_way = if touched == 0 { 0 } else { changed };
            options.push(explained(job(Step::Forward), vec![moves], None, in_the_way));
            options.push(explained(job(Step::Merge { commit: true }), merge_help(0, behind, &base), None, changed));
        } else {
            let all = Mine::count(repo, &head, &[&base_ref]);
            // The branch was made from the main branch and goes to another
            // one now: commits of main would come along.
            let main = main.filter(|main| !on_main && *main != base_ref);
            let own = (main.as_deref())
                .map(|main| (main, Mine::count(repo, &head, &[&base_ref, main])))
                .filter(|(main, own)| {
                    // `--onto` takes every commit main has not. Some of
                    // them in the base already: the plain form is right.
                    own.count > 0 && own.count < all.count && Mine::count(repo, &head, &[main]).count == own.count
                });
            match &own {
                Some((main, own)) => lines.push(format!(
                    "{branch} has {ahead} {base} has not: {} of its own, {} of {}.",
                    own.count,
                    all.count - own.count,
                    git::short_ref_name(main)
                )),
                None => lines.push(format!("{branch} has {ahead} of its own.")),
            }

            let rebase = |mine: &Mine, leave: Option<&str>| {
                let mut without = vec![base_ref.as_str()];
                without.extend(leave);
                let job = Integrate {
                    rewrites: self.pushed_commits(&branch, &head, &without, mine.count),
                    ..job(Step::Rebase { keep_merges: false, leave: leave.map(String::from) })
                };
                let mut help = rebase_help(mine, &base, false);
                if let Some(leave) = leave {
                    let left = all.count - mine.count;
                    let stay = if left == 1 { "stays" } else { "stay" };
                    help.insert(1, format!("The {} of {} {stay} behind.", commits(left), git::short_ref_name(leave)));
                }
                (job, help)
            };
            // What would be rebased first decides which answer is first.
            let first = own.as_ref().map_or(&all, |(_, own)| own);
            let against = first.against_rebase();
            let mut why = match against {
                Some(_) => None,
                None => Some(NOT_SHARED.to_string()),
            };
            if !on_main {
                if let Some((main, own)) = &own {
                    let (job, help) = rebase(own, Some(main));
                    let mut answer = explained(job, help, why.take(), changed);
                    answer.label.push_str(&format!(", only my {}", commits(own.count)));
                    options.push(answer);
                }
                let (job, help) = rebase(&all, None);
                let mut answer = explained(job, help, why.take(), changed);
                if own.is_some() {
                    answer.label.push_str(&format!(", all {}", commits(all.count)));
                }
                options.push(answer);
            }
            let mut help = merge_help(ahead, behind, &base);
            // On main there is one answer, and the way to the other one.
            if on_main && entry.group == git::RefGroup::Local {
                help.push(format!("To rebase {base} instead: switch to it, then M on {branch}."));
            } else if on_main && git::upstream_of(repo, &branch).as_ref() == Some(&base) {
                help.push("F pulls it, with a rebase too.".into());
            }
            let merge_first = against.is_some();
            let merge = explained(job(Step::Merge { commit: false }), help, against.filter(|_| !on_main), changed);
            options.insert(if merge_first { 0 } else { options.len() }, merge);
        }
        lines.push(coming_in(repo, &head, &base_ref, behind));
        // A local branch that is behind its remote: what is missing.
        if let Some((_, missing)) = entry.upstream_ahead_behind.filter(|(_, behind)| *behind > 0)
            && let Some(upstream) = &entry.upstream
        {
            lines.push(format!("{upstream} is {} ahead of {base}:", commits(missing)));
            lines.push(format!("choose {upstream} under Remote to get those too."));
        }
        options.push(option("Cancel", ChoiceAction::Cancel));
        Ok(RefChoice {
            title: format!("{branch} and {base}"),
            lines,
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            options,
            selected: 0,
        })
    }

    /// Commits a rebase rewrites that the remote branch of `branch` has:
    /// how many, and its name; `None` without any. `without`: the refs
    /// whose commits are not rewritten; `mine`: how many are.
    fn pushed_commits(&self, branch: &str, head: &str, without: &[&str], mine: usize) -> Option<(usize, String)> {
        let repo = &self.repo_path;
        let remote = git::upstream_of(repo, branch)
            .or_else(|| git::default_remote(repo).map(|remote| format!("{remote}/{branch}")))?;
        let full = format!("refs/remotes/{remote}");
        git::ref_hash(repo, &full)?;
        let args: Vec<&str> = [&[head, "--not"], without, &[full.as_str()]].concat();
        let pushed = mine.saturating_sub(git::count_commits(repo, &args));
        (pushed > 0).then_some((pushed, remote))
    }

    /// An answer was chosen. A rebase of commits the remote has asks once
    /// more; everything else starts.
    pub(crate) fn start_integrate(&mut self, mut job: Integrate) {
        let Some((pushed, remote)) = job.rewrites.take() else {
            return self.integrate(job);
        };
        let (are, hashes) = if pushed == 1 { ("is", "it gets a new hash") } else { ("are", "they get new hashes") };
        let lines = vec![
            format!("{}?", job.words("Rebase", "Merge", "Move")),
            format!("{pushed} of its commits {are} on {remote} already:"),
            format!("{hashes}, and the next push has to be a force-push."),
            "U can undo it here, not on the remote.".into(),
        ];
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp { op: RefOp::Integrate(job), lines, danger: true },
            false,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::RefGroup;
    use crate::git::refs::testing::{commit, repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::{Path, PathBuf};

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
        for _ in 0..1000 {
            app.maybe_finish_net_job();
            if app.net_job.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the step did not end");
    }

    /// `repo` (main with "main two"; topic with two commits, one pushed)
    /// with `branch` checked out and the branches on screen.
    fn app(name: &str, branch: &str) -> (App, PathBuf) {
        let dir = repo(name);
        run(&dir, &["checkout", "-q", branch]);
        (open(&dir), dir)
    }

    fn open(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_refs(RefGroup::Local);
        app
    }

    /// The cursor on `name`, then `M`.
    fn ask(app: &mut App, group: RefGroup, name: &str) {
        app.reload_refs();
        let refs = app.refs.as_mut().unwrap();
        refs.set_group(group);
        let row = refs.rows.iter().position(|&index| refs.entries[index].name == name).unwrap();
        let current = refs.list_state.selected().unwrap_or(0);
        refs.select_by(row as isize - current as isize);
        press(app, KeyCode::Char('M'));
    }

    fn labels(app: &App) -> Vec<String> {
        let choice = app.ref_choice.as_ref().unwrap_or_else(|| panic!("no popup: {}", status(app)));
        choice.options.iter().map(|option| option.label.clone()).collect()
    }

    /// The question and the explanation of the answer `index`.
    fn text(app: &App, index: usize) -> String {
        let choice = app.ref_choice.as_ref().unwrap();
        [choice.lines.clone(), choice.options[index].help.clone()].concat().join("\n")
    }

    fn choose(app: &mut App, index: usize) {
        app.ref_choice.as_mut().unwrap().selected = index;
        press(app, KeyCode::Enter);
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    fn hash(dir: &Path, name: &str) -> String {
        git::ref_hash(dir, name).unwrap()
    }

    fn undo(app: &mut App) {
        press(app, KeyCode::Char('U'));
        press(app, KeyCode::Enter);
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A work branch and main, nothing pushed: rebase first; uncommitted
    /// changes survive, main stays where it is, `U` takes it back.
    #[test]
    fn a_work_branch_is_rebased_based_on_main() {
        let (mut app, dir) = app("combine-rebase", "main");
        run(&dir, &["checkout", "-q", "-b", "work", "v1"]);
        commit(&dir, "w.txt", "work one");
        commit(&dir, "w.txt", "work two");
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        let (before, main) = (hash(&dir, "work"), hash(&dir, "main"));

        ask(&mut app, RefGroup::Local, "main");
        assert_eq!(labels(&app), ["Rebase work based on main", "Merge main into work", "Cancel"]);
        assert_eq!(app.ref_choice.as_ref().unwrap().title, "work and main");
        assert_eq!(
            text(&app, 0),
            "main has 1 commit work has not.\nwork has 2 of its own.\nComing in: \"main two\"\n\
             My 2 commits go on top of main, with new hashes.\n\
             Preselected: my commits are not on the remote yet.\n\
             My 1 uncommitted change is stashed first and put back afterwards.\ngit rebase main"
        );
        assert!(text(&app, 1).contains("main's 1 commit comes in, with one merge commit.\nMy 2 commits keep their hashes."));
        assert!(text(&app, 1).ends_with("\ngit merge main"));

        press(&mut app, KeyCode::Enter);
        let after = hash(&dir, "work");
        assert_eq!(
            status(&app),
            format!("Rebased work based on main: 2 commits (now {}). Your changes are back. U: undo", &after[..7])
        );
        assert!(git::is_ancestor(&dir, "main", "work") && hash(&dir, "main") == main);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited\n");
        assert!(app.pull_state.is_none() && !dir.join(".git/ghh/pull.json").exists());
        let entry = app.undo.entries().last().unwrap().clone();
        assert_eq!(entry.action.title(), "Rebased work based on main");

        undo(&mut app);
        assert_eq!(hash(&dir, "work"), before);
        assert!(status(&app).contains("(before the rebase)"), "{}", status(&app));

        // The other answer, into the same branch.
        ask(&mut app, RefGroup::Remote, "origin/main");
        assert_eq!(labels(&app)[1], "Merge origin/main into work");
        choose(&mut app, 1);
        assert!(status(&app).starts_with("Merged origin/main into work: 1 commit (now "), "{}", status(&app));
        assert_eq!(git::count_commits(&dir, &["--merges", "HEAD"]), 1);
        assert!(git::is_ancestor(&dir, &before, "HEAD"));
        cleanup(&dir);
    }

    /// Commits the remote branch has: merge is first, and the rebase asks
    /// once more, with No preselected.
    #[test]
    fn a_rebase_of_pushed_commits_asks_once_more() {
        let (mut app, dir) = app("combine-pushed", "topic");
        let before = hash(&dir, "topic");
        ask(&mut app, RefGroup::Local, "main");
        assert_eq!(labels(&app), ["Merge main into topic", "Rebase topic based on main", "Cancel"]);
        assert!(text(&app, 0).contains("Preselected: 1 of my commits is on the remote already."));
        assert!(app.ref_choice.as_ref().unwrap().options[1].danger);
        choose(&mut app, 1);
        let Mode::Confirm(action, yes) = app.mode().clone() else {
            panic!("not asked: {}", status(&app));
        };
        assert_eq!(
            action.prompt_lines().join("\n"),
            "Rebase topic based on main?\n1 of its commits is on origin/topic already:\n\
             it gets a new hash, and the next push has to be a force-push.\nU can undo it here, not on the remote."
        );
        assert!(!yes, "No is preselected");
        press(&mut app, KeyCode::Enter);
        assert_eq!(hash(&dir, "topic"), before);

        ask(&mut app, RefGroup::Local, "main");
        choose(&mut app, 1);
        press(&mut app, KeyCode::Left);
        press(&mut app, KeyCode::Enter);
        assert!(status(&app).starts_with("Rebased topic based on main: 2 commits"), "{}", status(&app));
        cleanup(&dir);
    }

    /// On main no rebase is offered, whatever the cursor is on; without
    /// commits of its own it can just move forward.
    #[test]
    fn main_is_never_rebased() {
        let (mut app, dir) = app("combine-main", "main");
        ask(&mut app, RefGroup::Local, "topic");
        assert_eq!(labels(&app), ["Merge topic into main", "Cancel"]);
        assert!(text(&app, 0).contains("To rebase topic instead: switch to it, then M on main."));
        press(&mut app, KeyCode::Esc);
        ask(&mut app, RefGroup::Remote, "origin/topic");
        assert_eq!(labels(&app), ["Merge origin/topic into main", "Cancel"]);
        press(&mut app, KeyCode::Esc);

        run(&dir, &["checkout", "-q", "-b", "ahead"]);
        commit(&dir, "n.txt", "new one");
        run(&dir, &["tag", "v3"]);
        run(&dir, &["checkout", "-q", "main"]);
        let before = hash(&dir, "main");
        // Not in the way of the move: it stays where it is, staged.
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        ask(&mut app, RefGroup::Tag, "v3");
        assert_eq!(labels(&app), ["Move main up to v3", "Merge v3 into main", "Cancel"]);
        assert!(text(&app, 0).ends_with("main just moves forward by 1 commit, no merge commit.\ngit merge --ff-only v3"));
        choose(&mut app, 0);
        assert!(status(&app).starts_with("Moved main up to v3: 1 commit (now "), "{}", status(&app));
        assert_eq!(hash(&dir, "main"), hash(&dir, "ahead"));
        assert!(git::has_staged_changes(&dir));
        undo(&mut app);
        assert_eq!(hash(&dir, "main"), before);

        ask(&mut app, RefGroup::Local, "ahead");
        choose(&mut app, 1);
        assert!(status(&app).starts_with("Merged ahead into main: 1 commit"), "{}", status(&app));
        assert_eq!(git::count_commits(&dir, &["--merges", "HEAD"]), 1, "a merge commit, as chosen");
        cleanup(&dir);
    }

    /// Made from main, now to be based on develop: the commits of main
    /// can stay behind. Without any of them there is only the plain form.
    #[test]
    fn commits_of_main_can_stay_behind() {
        let (mut app, dir) = app("combine-onto", "main");
        run(&dir, &["checkout", "-q", "-b", "develop", "v1"]);
        commit(&dir, "d.txt", "develop one");
        run(&dir, &["checkout", "-q", "-b", "work", "main"]);
        commit(&dir, "w.txt", "work one");
        ask(&mut app, RefGroup::Local, "develop");
        assert_eq!(labels(&app), [
            "Rebase work based on develop, only my 1 commit",
            "Rebase work based on develop, all 2 commits",
            "Merge develop into work",
            "Cancel",
        ]);
        let said = text(&app, 0);
        assert!(said.contains("work has 2 develop has not: 1 of its own, 1 of main."), "{said}");
        assert!(said.contains("The 1 commit of main stays behind."), "{said}");
        assert!(said.ends_with("git rebase --onto develop main"), "{said}");
        choose(&mut app, 0);
        assert!(status(&app).starts_with("Rebased work based on develop: 1 commit"), "{}", status(&app));
        assert!(dir.join("w.txt").exists() && dir.join("d.txt").exists() && !dir.join("b.txt").exists());

        // Now nothing of main is in it.
        run(&dir, &["checkout", "-q", "develop"]);
        commit(&dir, "d.txt", "develop two");
        run(&dir, &["checkout", "-q", "work"]);
        ask(&mut app, RefGroup::Local, "develop");
        assert_eq!(labels(&app).len(), 3, "{:?}", labels(&app));
        cleanup(&dir);
    }

    /// Nothing to ask: the reason is on the status line.
    #[test]
    fn refused_with_the_reason() {
        let (mut app, dir) = app("combine-refused", "main");
        ask(&mut app, RefGroup::Local, "main");
        assert_eq!(status(&app), "main is the branch you are on: choose another one.");
        ask(&mut app, RefGroup::Local, "done");
        assert_eq!(status(&app), "main already has every commit of done.");
        run(&dir, &["checkout", "-q", "--orphan", "alone"]);
        run(&dir, &["commit", "-qm", "no parent"]);
        run(&dir, &["checkout", "-q", "main"]);
        ask(&mut app, RefGroup::Local, "alone");
        assert!(status(&app).contains("no commit in common"), "{}", status(&app));
        run(&dir, &["checkout", "-q", "--detach"]);
        ask(&mut app, RefGroup::Local, "topic");
        assert_eq!(status(&app), "Not on a branch (detached HEAD): nothing to merge into.");
        assert!(app.ref_choice.is_none());
        cleanup(&dir);
    }

    /// A conflict speaks of a merge, not of a pull; it waits, also for
    /// another ghh; `M` and `F` both go on with it, whatever is selected.
    #[test]
    fn a_conflict_waits_and_is_aborted_or_continued() {
        let (mut app, dir) = app("combine-conflict", "topic");
        commit(&dir, "b.txt", "topic writes b");
        std::fs::write(dir.join("b.txt"), "topic\n").unwrap();
        run(&dir, &["commit", "-qam", "b as topic has it"]);
        let before = hash(&dir, "topic");
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        ask(&mut app, RefGroup::Local, "main");
        choose(&mut app, 0);
        assert_eq!(app.ref_choice.as_ref().unwrap().title, "Merge main into topic: conflict");
        assert!(labels(&app)[0].starts_with("Resolve them"), "{:?}", labels(&app));
        assert!(labels(&app)[1].starts_with("Abort the merge   (everything"), "{:?}", labels(&app));
        press(&mut app, KeyCode::Esc);
        assert_eq!(
            app.unfinished_notice().unwrap(),
            "Merge main into topic is unfinished (stopped on a conflict). F: continue or abort"
        );
        assert_eq!(app.how_to_end_operation(), "F continues or aborts the merge.");
        press(&mut app, KeyCode::Char('F'));
        assert!(app.ref_choice.is_some(), "F reopens it");
        drop(app);

        let mut again = open(&dir);
        press(&mut again, KeyCode::Char('M'));
        choose(&mut again, 1);
        assert_eq!(status(&again), "Merge aborted: topic is as it was before. Your changes are back.");
        assert_eq!(hash(&dir, "topic"), before);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited\n");

        ask(&mut again, RefGroup::Local, "main");
        choose(&mut again, 0);
        std::fs::write(dir.join("b.txt"), "both\n").unwrap();
        run(&dir, &["add", "b.txt"]);
        press(&mut again, KeyCode::Esc);
        press(&mut again, KeyCode::Char('M'));
        assert!(labels(&again)[0].starts_with("Continue"), "{:?}", labels(&again));
        choose(&mut again, 0);
        assert!(status(&again).starts_with("Merged main into topic: 1 commit"), "{}", status(&again));
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "both\n");
        cleanup(&dir);
    }

    /// The state and the undo entry an older ghh wrote still load, as a pull.
    #[test]
    fn files_of_an_older_ghh_are_pulls() {
        let state: crate::app::features::pull::PullState = serde_json::from_str(
            r#"{"branch":"main","upstream":"origin/main","rebase":true,"before":"abc","stash":null}"#,
        )
        .unwrap();
        assert_eq!(state.asked(), "pull");
        let action: crate::app::features::undo::UndoAction =
            serde_json::from_str(r#"{"Pulled":{"branch":"main","before":"a","after":"b","commits":2}}"#).unwrap();
        assert_eq!(action.title(), "Pulled 2 commits into main");
    }

    /// The explanation of the selected answer stands under a divider; the
    /// popup keeps its size when the cursor moves.
    #[test]
    fn the_popup_explains_the_selected_answer() {
        use ratatui::{Terminal, backend::TestBackend, layout::Rect};
        let (mut app, dir) = app("combine-popup", "topic");
        ask(&mut app, RefGroup::Local, "main");
        let draw = |app: &App| -> Vec<String> {
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            let choice = app.ref_choice.as_ref().unwrap();
            let area = Rect::new(0, 0, 80, 24);
            terminal
                .draw(|frame| {
                    let offer = Default::default();
                    crate::ui::popups::render_choice_popup(frame, choice, area, &Default::default(), &offer, None)
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..24).map(|y| (0..80).map(|x| buffer[(x, y)].symbol().to_string()).collect()).collect()
        };
        let row = |rows: &[String], text: &str| rows.iter().position(|row| row.contains(text));
        let first = draw(&app);
        let divider = row(&first, "├──").expect("a divider");
        assert!(first[divider].contains("──┤"));
        assert!(row(&first, "git merge main").unwrap() > divider && row(&first, "git rebase main").is_none());
        press(&mut app, KeyCode::Down);
        let second = draw(&app);
        assert!(row(&second, "git rebase main").unwrap() > divider && row(&second, "git merge main").is_none());
        assert_eq!((row(&second, "├──"), row(&second, "Esc cancel")), (Some(divider), row(&first, "Esc cancel")));
        cleanup(&dir);
    }
}

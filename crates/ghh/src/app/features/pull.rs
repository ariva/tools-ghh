//! Pull (`F`): bring the current branch up to date with the branch it
//! tracks. ghh fetches, looks at how the two stand, and does what needs
//! no decision by itself — nothing, or a fast-forward. Uncommitted
//! changes are never lost: left alone when the pull does not touch their
//! files, stashed and put back when the user says so.
//!
//! When both branches have new commits it asks one question — rebase or
//! merge — with the answer preselected from git's configuration or from
//! what the local commits are. A rebase or merge that stops on a conflict
//! is held as a `PullState` until the user continues or aborts it; the
//! state is also written to `.git/ghh/pull.json`, so a stash made for the
//! pull is not forgotten when ghh is closed in between.
//!
//! A merge or a rebase asked for with `M` (`merge_branch.rs`) goes the
//! same way from the answer on: `Integrate` says what, the `PullState`
//! and its texts which of the two it is.
//!
//! Tickets G-0015, phases 1 and 2, and G-0065.

use crate::app::App;
use crate::app::features::merge_branch::{Mine, NOT_SHARED, coming_in, explained, merge_help, rebase_help};
use crate::app::features::ref_actions::{ChoiceAction, ChoiceOption, RefChoice, RefOp, option};
use crate::app::features::remote_actions::NetDone;
use crate::app::features::undo::{UndoAction, Work};
use crate::app::models::{ConfirmAction, Mode};
use crate::git;

/// How the two are brought together.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// `leave`: the commits of this ref (a full name) stay behind.
    Rebase { keep_merges: bool, leave: Option<String> },
    /// `commit`: a merge commit also where the branch could just move.
    Merge { commit: bool },
    /// The branch has nothing of its own: move it forward.
    Forward,
}

/// Bring `base` and the checked-out `branch` together: an answer of the
/// question of a pull, or of `M`.
#[derive(Debug, Clone, PartialEq)]
pub struct Integrate {
    pub branch: String,
    /// `main`, `origin/main`, `v1.0`: for the texts.
    pub base: String,
    /// Its full name.
    pub base_ref: String,
    pub pull: bool,
    pub step: Step,
    /// How many commits the rebase rewrites that this remote branch has:
    /// asked about once more.
    pub rewrites: Option<(usize, String)>,
}

impl Integrate {
    /// "Rebase x based on main", "Merge main into x", "Move x up to
    /// main", with the verbs given (so also "Rebased …", "Rebasing …").
    pub(crate) fn words(&self, rebase: &str, merge: &str, forward: &str) -> String {
        let (branch, base) = (&self.branch, &self.base);
        match self.step {
            Step::Rebase { .. } => format!("{rebase} {branch} based on {base}"),
            Step::Merge { .. } => format!("{merge} {base} into {branch}"),
            Step::Forward => format!("{forward} {branch} up to {base}"),
        }
    }

    /// The command as one would type it.
    pub(crate) fn command(&self) -> String {
        let base = &self.base;
        match &self.step {
            Step::Rebase { leave: Some(leave), .. } => {
                format!("git rebase --onto {base} {}", git::short_ref_name(leave))
            }
            Step::Rebase { keep_merges: true, .. } => format!("git rebase --rebase-merges {base}"),
            Step::Rebase { .. } => format!("git rebase {base}"),
            Step::Merge { commit: true } => format!("git merge --no-ff {base}"),
            Step::Merge { .. } => format!("git merge {base}"),
            Step::Forward => format!("git merge --ff-only {base}"),
        }
    }

    fn run(&self, repo: &std::path::Path) -> git::Result<String> {
        match &self.step {
            Step::Rebase { keep_merges, leave } => {
                git::rebase_onto(repo, &self.base_ref, *keep_merges, leave.as_deref())
            }
            Step::Merge { commit: true } => git::merge_commit_from(repo, &self.base_ref),
            Step::Merge { .. } => git::merge_from(repo, &self.base_ref),
            Step::Forward => git::fast_forward(repo, &self.base_ref).map(|()| String::new()),
        }
    }
}

/// A rebase or merge, of a pull or of `M`, that has started and is not
/// finished.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PullState {
    /// The branch that changes: the one that was checked out.
    pub branch: String,
    /// `origin/main`; of `M` the name of the branch or tag.
    pub upstream: String,
    /// Rebase (true) or merge.
    pub rebase: bool,
    /// Where the branch was before the pull: abort and undo go back here.
    pub before: String,
    /// The stash made for the pull, to put back when it ends either way.
    pub stash: Option<String>,
    /// Set by `M`: the full name of `upstream`. `None`: a pull, also in
    /// the file an older ghh left.
    #[serde(default)]
    pub merged_ref: Option<String>,
}

impl PullState {
    /// `.git/ghh/pull.json`; `None` outside a repository.
    fn file(repo: &std::path::Path) -> Option<std::path::PathBuf> {
        let repository = git2::Repository::discover(repo).ok()?;
        Some(repository.path().join("ghh").join("pull.json"))
    }

    /// Written when the rebase / merge starts, so the stash and the way
    /// back survive ghh being closed. A failure is only logged.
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
            tracing::warn!("pull state not written to {}", file.display());
        }
    }

    /// The unfinished pull an earlier ghh left, if any.
    fn load(repo: &std::path::Path) -> Option<Self> {
        serde_json::from_str(&std::fs::read_to_string(Self::file(repo)?).ok()?).ok()
    }

    /// The pull ended: remove the file.
    fn forget(repo: &std::path::Path) {
        if let Some(file) = Self::file(repo) {
            let _ = std::fs::remove_file(file);
        }
    }

    /// "rebase" or "merge", for messages.
    fn way(&self) -> &'static str {
        if self.rebase { "rebase" } else { "merge" }
    }

    /// "pull", "rebase" or "merge": what the user asked for.
    pub(crate) fn asked(&self) -> &'static str {
        if self.merged_ref.is_some() { self.way() } else { "pull" }
    }

    /// The full name of `upstream`.
    fn base_ref(&self) -> String {
        (self.merged_ref.clone()).unwrap_or_else(|| format!("refs/remotes/{}", self.upstream))
    }

    /// "Pull main", "Merge main into x", "Rebase x based on main".
    fn heading(&self) -> String {
        match (&self.merged_ref, self.rebase) {
            (None, _) => format!("Pull {}", self.branch),
            (_, true) => format!("Rebase {} based on {}", self.branch, self.upstream),
            (_, false) => format!("Merge {} into {}", self.upstream, self.branch),
        }
    }

    /// Why something else has to wait.
    pub(crate) fn refusal(&self) -> String {
        format!("A {} is unfinished: F continues or aborts it first.", self.asked())
    }
}

/// What the status line says while a pull is unfinished.
pub(crate) fn unfinished_notice(state: &PullState) -> String {
    match state.merged_ref {
        None => format!(
            "Pull of {} is unfinished ({} stopped on a conflict). F: continue or abort",
            state.branch,
            state.way()
        ),
        Some(_) => format!("{} is unfinished (stopped on a conflict). F: continue or abort", state.heading()),
    }
}

/// What ghh stashed for an operation goes back when it ends, whichever
/// way: what to say about it. Empty when nothing was stashed.
pub(crate) fn put_stash_back(repo: &std::path::Path, stash: &Option<String>) -> String {
    match stash {
        None => String::new(),
        Some(hash) => match git::stash_pop_hash(repo, hash) {
            Ok(()) => " Your changes are back.".to_string(),
            Err(e) => format!(" Your changes are in the stash (S): {e}"),
        },
    }
}

/// The lines of a conflict popup about the files: up to three named,
/// and how they are resolved.
pub(crate) fn conflict_lines(files: &[String]) -> Vec<String> {
    if files.is_empty() {
        return vec!["No file is in conflict any more: continue.".into()];
    }
    let shown: Vec<&str> = files.iter().take(3).map(String::as_str).collect();
    let more = match files.len().saturating_sub(shown.len()) {
        0 => String::new(),
        n => format!(", and {n} more"),
    };
    vec![
        format!("In conflict: {}{more}", shown.join(", ")),
        "Resolve them here, or in your editor and mark each".into(),
        "resolved in staging (4, Space).".into(),
    ]
}

/// The answers of a conflict popup. The first one, selected, is the step
/// that can be done now: open the files while some are in conflict, and
/// `go_on` once none is. To continue is not offered before: it could only
/// be refused and bring the same popup back. `rest`: to abort, to decide
/// later.
pub(crate) fn conflict_options(
    files: &[String],
    go_on: ChoiceAction,
    mut rest: Vec<ChoiceOption>,
) -> Vec<ChoiceOption> {
    let first = match files.len() {
        0 => option("Continue          (every conflict is resolved)", go_on),
        1 => option("Resolve them      (1 file, opens the first)", ChoiceAction::ResolveConflicts),
        n => option(format!("Resolve them      ({n} files, opens the first)"), ChoiceAction::ResolveConflicts),
    };
    rest.insert(0, first);
    rest
}

/// The first 7 characters of a hash, as shown in messages.
fn short(hash: &str) -> &str {
    &hash[..7.min(hash.len())]
}

/// "Merge" of "merge".
fn capital(word: &str) -> String {
    let (first, rest) = word.split_at(1);
    first.to_uppercase() + rest
}

/// "1 commit", "3 commits".
pub(crate) fn commits(n: usize) -> String {
    format!("{n} commit{}", if n == 1 { "" } else { "s" })
}

impl App {
    /// `F`: pull into the checked-out branch. Goes on with an unfinished
    /// pull when there is one; otherwise fetches the remote of the tracked
    /// branch in the background — `pull_after_fetch` takes over when the
    /// fetch is in.
    pub(crate) fn pull(&mut self) {
        let repo = self.repo_path.clone();
        // A pull that stopped on a conflict: F is how to go on with it.
        if self.resume_unfinished_pull() {
            return;
        }
        if let Some(operation) = git::operation_in_progress(&repo) {
            self.status_message = Some(format!(
                "Cannot pull: a {operation} is in progress. Finish or abort it first."
            ));
            return;
        }
        let Some(branch) = git::current_branch(&repo) else {
            self.status_message =
                Some("Not on a branch (detached HEAD): nothing to pull into.".into());
            return;
        };
        let Some((remote, remote_branch)) = git::tracked_branch(&repo, &branch) else {
            self.pull_without_upstream(branch);
            return;
        };
        self.start_net_job(
            format!("Fetching {remote}"),
            NetDone::Pull {
                branch,
                remote: remote.clone(),
                remote_branch,
            },
            move |repo| git::fetch_remote(repo, &remote).map(|()| String::new()),
        );
    }

    /// An unfinished pull, merge or rebase, also one an earlier ghh left:
    /// go on with it. `false`: there is none.
    pub(crate) fn resume_unfinished_pull(&mut self) -> bool {
        if self.pull_state.is_none() {
            self.pull_state = PullState::load(&self.repo_path);
        }
        let unfinished = self.pull_state.is_some();
        // While its git command runs there is nothing to ask yet.
        if unfinished && let Some(job) = &self.net_job {
            self.status_message = Some(format!("Still working: {}. Try again when it is done.", job.label));
        } else if unfinished {
            self.resume_pull();
        }
        unfinished
    }

    /// The branch tracks nothing: propose the branch of the same name on
    /// the remote when there is one, else say where an upstream is set.
    fn pull_without_upstream(&mut self, branch: String) {
        let repo = self.repo_path.clone();
        let upstream = git::default_remote(&repo)
            .map(|remote| format!("{remote}/{branch}"))
            .filter(|name| git::ref_hash(&repo, &format!("refs/remotes/{name}")).is_some());
        let Some(upstream) = upstream else {
            self.status_message = Some(format!(
                "{branch} tracks no remote branch: nothing to pull from. ^ in the branches view (2) sets one."
            ));
            return;
        };
        let lines = vec![
            format!("{branch} tracks no remote branch."),
            format!("Track {upstream} and pull from it?"),
        ];
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: RefOp::TrackAndPull { branch, upstream },
                lines,
                danger: false,
            },
            true,
        ));
    }

    /// The confirm of `pull_without_upstream` was answered Yes.
    pub(crate) fn track_and_pull(&mut self, branch: String, upstream: String) {
        let repo = self.repo_path.clone();
        // What the branch tracked before, for the undo entry.
        let before = git::upstream_of(&repo, &branch);
        if let Err(e) = git::set_upstream(&repo, &branch, Some(&upstream)) {
            self.status_message = Some(format!("Upstream not set, nothing pulled: {e}"));
            return;
        }
        self.undo.record(
            &repo,
            UndoAction::UpstreamSet {
                branch,
                before,
                after: Some(upstream),
            },
        );
        self.pull();
    }

    /// The fetch of a pull ended well: look at how the branches stand now
    /// and take the way that needs no decision, or say what is in it.
    pub(crate) fn pull_after_fetch(&mut self, branch: String, remote: String, remote_branch: String) {
        let repo = self.repo_path.clone();
        let upstream = format!("{remote}/{remote_branch}");
        let upstream_ref = format!("refs/remotes/{upstream}");
        // Asked before the fetch; the world may have moved while it ran.
        if git::current_branch(&repo).as_deref() != Some(branch.as_str()) {
            return self.after_ref_change(format!(
                "Fetched {remote}. Not pulled: {branch} is no longer the checked-out branch."
            ));
        }
        if let Some(operation) = git::operation_in_progress(&repo) {
            return self.after_ref_change(format!(
                "Fetched {remote}. Not pulled: a {operation} is in progress."
            ));
        }
        if git::ref_hash(&repo, &upstream_ref).is_none() {
            return self.after_ref_change(format!(
                "{upstream} is gone on the remote: nothing to pull. ^ in the branches view (2) sets another upstream."
            ));
        }
        let head = format!("refs/heads/{branch}");
        match git::ahead_behind(&repo, &head, &upstream_ref) {
            None => self.after_ref_change(format!(
                "Fetched {remote}. Not pulled: {branch} and {upstream} could not be compared."
            )),
            Some((0, 0)) => {
                self.after_ref_change(format!("Already up to date with {upstream}."))
            }
            Some((ahead, 0)) => self.after_ref_change(format!(
                "Nothing to pull: {branch} is {ahead} ahead of {upstream} (w in the branches view pushes)."
            )),
            Some((0, behind)) => {
                // Uncommitted changes in files the pull rewrites are the
                // only thing in the way of a fast-forward.
                let touched = self.changed_files_touched(&head, &upstream_ref);
                if touched.is_empty() {
                    self.fast_forward_pull(branch, upstream, false);
                } else {
                    self.ask_stash_for_pull(branch, upstream, behind, &touched);
                }
            }
            // Both have new commits: the one real choice of a pull.
            Some((ahead, behind)) => self.ask_rebase_or_merge(branch, upstream, ahead, behind),
        }
    }

    /// Uncommitted files (staged, unstaged, untracked) that differ between
    /// the branch and what it would be moved to.
    pub(crate) fn changed_files_touched(&self, from: &str, to: &str) -> Vec<String> {
        let changed: std::collections::HashSet<String> = git::load_status(&self.repo_path)
            .unwrap_or_default()
            .into_iter()
            .map(|file| file.path)
            .collect();
        if changed.is_empty() {
            return Vec::new();
        }
        git::files_between(&self.repo_path, from, to)
            .into_iter()
            .filter(|path| changed.contains(path))
            .collect()
    }

    /// A fast-forward would rewrite files that have uncommitted changes:
    /// offer to stash them around the pull. Names up to three of the files.
    fn ask_stash_for_pull(&mut self, branch: String, upstream: String, behind: usize, touched: &[String]) {
        let shown: Vec<&str> = touched.iter().take(3).map(String::as_str).collect();
        let more = match touched.len().saturating_sub(shown.len()) {
            0 => String::new(),
            n => format!(", and {n} more"),
        };
        let are = if touched.len() == 1 { "is" } else { "are" };
        self.open_choice(RefChoice {
            title: format!("Pull {branch}"),
            lines: vec![
                // "3 commits" becomes "3 new commits".
                format!("{upstream} has {} (fast-forward).", commits(behind).replace(' ', " new ")),
                format!("{} of your uncommitted files {are} changed by them:", touched.len()),
                format!("{}{more}", shown.join(", ")),
            ],
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option(
                    "Stash my changes, pull, put them back",
                    ChoiceAction::PullStash { branch, upstream },
                ),
                option("Cancel", ChoiceAction::Cancel),
            ],
            selected: 0,
        });
    }

    /// Move the branch forward to its upstream. `stash`: the user chose to
    /// have the uncommitted changes set aside and put back around it.
    pub(crate) fn fast_forward_pull(&mut self, branch: String, upstream: String, stash: bool) {
        let repo = self.repo_path.clone();
        let upstream_ref = format!("refs/remotes/{upstream}");
        let Some(before) = git::ref_hash(&repo, &format!("refs/heads/{branch}")) else {
            return;
        };
        // The hash of the stash made; `None` when none was asked for or there
        // was nothing to stash.
        let stashed = if stash {
            match git::stash_all(&repo, &format!("ghh: before pull of {branch}")) {
                Ok(hash) => hash,
                Err(e) => {
                    self.status_message = Some(format!("Not pulled: the changes could not be stashed: {e}"));
                    return;
                }
            }
        } else {
            None
        };
        // What ghh stashed goes back, whether the pull went through or not.
        let put_back = |stashed: &Option<String>| put_stash_back(&repo, stashed);
        if let Err(e) = git::fast_forward(&repo, &upstream_ref) {
            let back = put_back(&stashed);
            return self.after_ref_change(format!("Pull failed, nothing changed: {e}.{back}"));
        }
        let back = put_back(&stashed);
        let Some(after) = git::ref_hash(&repo, &format!("refs/heads/{branch}")) else {
            return;
        };
        let count = git::count_commits(&repo, &[&format!("{before}..{after}")]);
        self.undo.record(
            &repo,
            UndoAction::Pulled {
                branch: branch.clone(),
                before,
                after: after.clone(),
                commits: count,
                work: None,
            },
        );
        self.after_ref_change(format!(
            "Pulled {} into {branch} from {upstream} (fast-forward, now {}).{back} U: undo",
            commits(count),
            short(&after)
        ));
    }
}

// ── Diverged: rebase or merge, and the way through a conflict ─────────────

impl App {
    /// Both sides have new commits. One question, with the answer the
    /// user most likely wants preselected and the reason for it shown.
    fn ask_rebase_or_merge(&mut self, branch: String, upstream: String, ahead: usize, behind: usize) {
        let repo = self.repo_path.clone();
        let head = format!("refs/heads/{branch}");
        let upstream_ref = format!("refs/remotes/{upstream}");
        let mine = Mine::count(&repo, &head, &[&upstream_ref]);
        // What git's configuration says, with the key that says it: the
        // branch's own setting wins over `pull.rebase`.
        let configured = git::config_value(&repo, &format!("branch.{branch}.rebase"))
            .map(|value| (value, format!("branch.{branch}.rebase")))
            .or_else(|| git::config_value(&repo, "pull.rebase").map(|v| (v, "pull.rebase".into())));
        let keep_merges = matches!(&configured, Some((value, _)) if value == "merges");
        // ghh's own setting, when git's configuration says nothing.
        let mode = match self.settings.resolved.pull_mode.as_deref() {
            Some(mode @ ("rebase" | "merge")) if configured.is_none() => Some(mode),
            _ => None,
        };
        let job = |step| Integrate {
            branch: branch.clone(),
            base: upstream.clone(),
            base_ref: upstream_ref.clone(),
            pull: true,
            step,
            rewrites: None,
        };
        // Set to one way, and nothing to warn about: no question.
        match mode {
            Some("merge") => return self.integrate(job(Step::Merge { commit: false })),
            Some("rebase") if mine.merges == 0 && mine.shared == 0 => {
                return self.integrate(job(Step::Rebase { keep_merges: false, leave: None }));
            }
            _ => {}
        }
        // Which answer is preselected, and the line that says why: git's
        // configuration first, then ghh's setting, then what the local
        // commits are (a merge or shared commits speak for merging).
        let (rebase_first, why) = match &configured {
            Some((value, key)) => (value != "false", format!("Preselected: {key} = {value} in git's config.")),
            // Only "rebase" gets here: it is preselected as asked for, and
            // its explanation says what speaks against it.
            None if mode.is_some() => (true, "Preselected: pull_mode = rebase in ghh's settings.".into()),
            None => match mine.against_rebase() {
                Some(why) => (false, why),
                None => (true, NOT_SHARED.into()),
            },
        };
        let lines = vec![
            format!("{branch} and {upstream} have diverged:"),
            format!("{ahead} only here, {behind} only on {upstream}."),
            coming_in(&repo, &head, &upstream_ref, behind),
        ];
        let changed = git::load_status(&repo).map_or(0, |files| files.len());
        // The reason stands with the answer it is about.
        let why = |first: bool| first.then(|| why.clone());
        let rebase = explained(
            job(Step::Rebase { keep_merges, leave: None }),
            rebase_help(&mine, &upstream, keep_merges),
            why(rebase_first),
            changed,
        );
        let merge = explained(
            job(Step::Merge { commit: false }),
            merge_help(ahead, behind, &upstream),
            why(!rebase_first),
            changed,
        );
        self.open_choice(RefChoice {
            title: format!("Pull {branch}"),
            lines,
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            // Both are always there; the preselected one is on top.
            options: match rebase_first {
                true => vec![rebase, merge, option("Cancel", ChoiceAction::Cancel)],
                false => vec![merge, rebase, option("Cancel", ChoiceAction::Cancel)],
            },
            selected: 0,
        });
    }

    /// The answer: set uncommitted changes aside, then run it in the
    /// background.
    pub(crate) fn integrate(&mut self, job: Integrate) {
        let repo = self.repo_path.clone();
        let Integrate { branch, base, .. } = &job;
        let (not, what) = match job.pull {
            true => ("Not pulled", "pull"),
            false => ("Nothing changed", if matches!(job.step, Step::Rebase { .. }) { "rebase" } else { "merge" }),
        };
        // Before anything is set aside: the job would be refused after it.
        if let Some(running) = &self.net_job {
            self.status_message = Some(format!("{not}. Still working: {}.", running.label));
            return;
        }
        if git::current_branch(&repo).as_deref() != Some(branch.as_str()) {
            self.status_message = Some(format!("{not}: {branch} is no longer the checked-out branch."));
            return;
        }
        let head = format!("refs/heads/{branch}");
        let Some(before) = git::ref_hash(&repo, &head) else {
            return;
        };
        // Whatever is uncommitted is set aside first: git does not start a
        // rebase over uncommitted changes. A move forward takes them
        // along, unless it has to write one of their files.
        let stash = if job.step == Step::Forward && self.changed_files_touched(&head, &job.base_ref).is_empty() {
            None
        } else {
            match git::stash_all(&repo, &format!("ghh: before {what} of {branch}")) {
                Ok(stash) => stash,
                Err(e) => {
                    self.status_message = Some(format!("{not}: the changes could not be stashed: {e}"));
                    return;
                }
            }
        };
        let state = PullState {
            branch: branch.clone(),
            upstream: base.clone(),
            rebase: matches!(job.step, Step::Rebase { .. }),
            before,
            stash,
            merged_ref: (!job.pull).then(|| job.base_ref.clone()),
        };
        // Saved before the job starts: if ghh dies in the middle, the next
        // one still knows about the stash and where the branch was.
        state.save(&repo);
        self.pull_state = Some(state);
        let label = match job.pull {
            true => format!("Pulling {branch}: {}", job.words("rebasing", "merging", "moving")),
            false => job.words("Rebasing", "Merging", "Moving"),
        };
        self.start_net_job(label, NetDone::PullStep, move |repo| job.run(repo));
    }

    /// A step of the rebase / merge ended (`said` is what git printed).
    /// The repository says how: stopped on a conflict, done, or nothing
    /// happened at all.
    pub(crate) fn pull_step_done(&mut self, said: String) {
        let repo = self.repo_path.clone();
        let Some(state) = self.pull_state.clone() else {
            return self.after_ref_change(said);
        };
        if git::operation_in_progress(&repo).is_some() {
            let what = match state.merged_ref {
                None => format!("Pull of {}", state.branch),
                Some(_) => state.heading(),
            };
            self.after_ref_change(format!("{what}: stopped on a conflict. F: continue or abort"));
            return self.open_conflict_popup(None);
        }
        // No operation in progress: it is over. The branch moved: pulled.
        // It did not: git refused, and its last line says why.
        let now = git::ref_hash(&repo, &format!("refs/heads/{}", state.branch));
        let back = self.end_pull_state(&state);
        match now {
            Some(after) if after != state.before => {
                // The commits that came in: those of the upstream the branch did
                // not have before.
                let base = state.base_ref();
                let behind = git::count_commits(&repo, &[&format!("{}..{base}", state.before)]);
                let moved = git::ref_hash(&repo, &base).as_ref() == Some(&after);
                let work = state.merged_ref.is_some().then(|| match (state.rebase, moved) {
                    (true, _) => Work::Rebased { base: state.upstream.clone() },
                    (_, true) => Work::Moved { base: state.upstream.clone() },
                    _ => Work::Merged { base: state.upstream.clone() },
                });
                let said = match &work {
                    None => format!(
                        "Pulled {} into {} from {} ({}, now {})",
                        commits(behind),
                        state.branch,
                        state.upstream,
                        if state.rebase { "your commits rebased on top" } else { "merged" },
                        short(&after)
                    ),
                    // Of a rebase the commits that are new: mine.
                    Some(work) => {
                        let count = match state.rebase {
                            true => git::count_commits(&repo, &[&format!("{base}..{after}")]),
                            false => behind,
                        };
                        format!("{}: {} (now {})", work.title(&state.branch), commits(count), short(&after))
                    }
                };
                self.undo.record(
                    &repo,
                    UndoAction::Pulled {
                        branch: state.branch.clone(),
                        before: state.before.clone(),
                        after,
                        commits: behind,
                        work,
                    },
                );
                self.after_ref_change(format!("{said}.{back} U: undo"));
            }
            _ => {
                let said = said.lines().last().unwrap_or("git gave no reason").to_string();
                let what = capital(state.asked());
                self.after_ref_change(format!("{what} failed, nothing changed: {said}.{back}"));
            }
        }
    }

    /// The pull is over, one way or the other: what was stashed for it
    /// goes back, and the state is forgotten. Returns what to say about
    /// the stash.
    fn end_pull_state(&mut self, state: &PullState) -> String {
        let repo = self.repo_path.clone();
        self.pull_state = None;
        PullState::forget(&repo);
        put_stash_back(&repo, &state.stash)
    }

    /// `F` while a pull is unfinished: the conflict popup again — or, when
    /// the rebase / merge was finished or aborted in a shell meanwhile,
    /// what is left to do (the stash, the undo entry).
    pub(crate) fn resume_pull(&mut self) {
        if git::operation_in_progress(&self.repo_path).is_some() {
            self.open_conflict_popup(None);
        } else {
            self.pull_step_done("it was ended outside ghh".into());
        }
    }

    /// The conflict popup. `note`: why a "continue" was not carried out.
    fn open_conflict_popup(&mut self, note: Option<String>) {
        let Some(state) = self.pull_state.clone() else {
            return;
        };
        let files = git::conflict_files(&self.repo_path);
        let mut lines: Vec<String> = note.into_iter().collect();
        lines.push(format!(
            "The {} with {} stopped on a conflict.",
            state.way(),
            state.upstream
        ));
        lines.extend(conflict_lines(&files));
        self.open_choice(RefChoice {
            title: format!("{}: conflict", state.heading()),
            lines,
            input: None,
            cursor: 0,
            error: None,
            warn_first: false,
            options: conflict_options(&files, ChoiceAction::PullContinue, vec![
                option(
                    format!("{:<18}(everything as it was before)", format!("Abort the {}", state.asked())),
                    ChoiceAction::PullAbort,
                ),
                option(
                    match state.merged_ref {
                        None => "Decide later      (F reopens this)",
                        Some(_) => "Decide later      (F, or M in Branches, reopens this)",
                    },
                    ChoiceAction::Cancel,
                ),
            ]),
            // Continue, or while files are in conflict: resolve them.
            selected: 0,
        });
    }

    /// "Continue" in the conflict popup.
    pub(crate) fn continue_pull(&mut self) {
        let repo = self.repo_path.clone();
        let Some(state) = self.pull_state.clone() else {
            return;
        };
        let left = git::conflict_files(&repo);
        if !left.is_empty() {
            return self.open_conflict_popup(Some(format!(
                "Not continued: {} still in conflict.",
                match left.len() {
                    1 => "1 file is".to_string(),
                    n => format!("{n} files are"),
                }
            )));
        }
        let label = match state.merged_ref {
            None => format!("Pulling {}: continuing the {}", state.branch, state.way()),
            Some(_) => format!("{}: continuing", state.heading()),
        };
        let rebase = state.rebase;
        self.start_net_job(label, NetDone::PullStep, move |repo| match rebase {
            true => git::continue_rebase(repo),
            false => git::conclude_merge(repo),
        });
    }

    /// "Abort the pull" (merge, rebase): the branch back where it was, the stash back.
    pub(crate) fn abort_pull(&mut self) {
        let repo = self.repo_path.clone();
        let Some(state) = self.pull_state.clone() else {
            return;
        };
        let aborted = match state.rebase {
            true => git::abort_rebase(&repo),
            false => git::abort_merge(&repo),
        };
        if let Err(e) = aborted {
            // Still unfinished: the state stays, so does the stash.
            self.status_message = Some(format!("The {} could not be aborted: {e}", state.way()));
            return;
        }
        let back = self.end_pull_state(&state);
        self.after_ref_change(format!(
            "{} aborted: {} is as it was before.{back}",
            capital(state.asked()),
            state.branch
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    fn app(name: &str) -> (App, PathBuf) {
        let dir = repo(name);
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        (app, dir)
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// `F`, and the fetch behind it landed.
    fn pull(app: &mut App) {
        press(app, KeyCode::Char('F'));
        for _ in 0..500 {
            app.maybe_finish_net_job();
            if app.net_job.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the fetch did not end");
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    /// Someone else's clone: writes `file`, commits and pushes `branch`.
    fn remote_commit(dir: &Path, branch: &str, file: &str, content: &str) {
        let root = dir.parent().unwrap();
        let other = root.join("other");
        if !other.exists() {
            let origin = root.join("origin.git");
            run(root, &["clone", "-q", origin.to_str().unwrap(), "other"]);
            run(&other, &["config", "user.name", "Other"]);
            run(&other, &["config", "user.email", "o@o"]);
            run(&other, &["config", "commit.gpgsign", "false"]);
        }
        run(&other, &["fetch", "-q", "--prune"]);
        run(&other, &["checkout", "-q", "-B", branch, &format!("origin/{branch}")]);
        std::fs::write(other.join(file), content).unwrap();
        run(&other, &["add", file]);
        run(&other, &["commit", "-qm", &format!("remote: {file}")]);
        run(&other, &["push", "-q", "origin", branch]);
    }

    fn local(dir: &Path, name: &str) -> Option<String> {
        git::ref_hash(dir, name)
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Nothing to do, a fast-forward, and the undo of it.
    #[test]
    fn pull_fast_forwards_and_can_be_undone() {
        let (mut app, dir) = app("pull-ff");
        pull(&mut app);
        assert_eq!(status(&app), "Already up to date with origin/main.");
        assert!(matches!(app.mode(), Mode::Normal));

        let before = local(&dir, "refs/heads/main").unwrap();
        remote_commit(&dir, "main", "r1.txt", "one\n");
        remote_commit(&dir, "main", "r2.txt", "two\n");
        pull(&mut app);
        assert!(matches!(app.mode(), Mode::Normal), "no question for a fast-forward");
        let after = local(&dir, "refs/heads/main").unwrap();
        assert_ne!(after, before);
        assert_eq!(Some(after.clone()), local(&dir, "refs/remotes/origin/main"));
        assert!(dir.join("r1.txt").exists() && dir.join("r2.txt").exists());
        assert!(
            status(&app).starts_with("Pulled 2 commits into main from origin/main (fast-forward"),
            "{}",
            status(&app)
        );
        assert!(status(&app).ends_with("U: undo"));
        assert_eq!(app.head_hash.as_deref(), Some(after.as_str()), "the list follows");

        // U: asked, then the branch is where it was and the files are gone.
        let entry = app.undo.entries().last().unwrap().clone();
        assert_eq!(entry.action.title(), "Pulled 2 commits into main");
        assert_eq!(entry.action.blocked(&dir), None);
        press(&mut app, KeyCode::Char('U'));
        assert!(matches!(app.mode(), Mode::Confirm(..)));
        press(&mut app, KeyCode::Enter);
        assert_eq!(local(&dir, "refs/heads/main"), Some(before.clone()));
        assert!(!dir.join("r1.txt").exists());
        assert!(status(&app).contains("main is back at"), "{}", status(&app));
        // And F brings them again.
        pull(&mut app);
        assert_eq!(local(&dir, "refs/heads/main"), Some(after.clone()));

        // The undo is refused once the branch has moved on.
        let entry = app.undo.entries().last().unwrap().clone();
        crate::git::refs::testing::commit(&dir, "mine.txt", "local work");
        assert_eq!(
            entry.action.blocked(&dir).as_deref(),
            Some("main has moved since the pull")
        );
        // One commit here, none there: nothing to pull, said with the count.
        pull(&mut app);
        assert!(
            status(&app).starts_with("Nothing to pull: main is 1 ahead of origin/main"),
            "{}",
            status(&app)
        );
        // Both sides have commits: asked, and Esc changes nothing.
        let here = local(&dir, "refs/heads/main");
        remote_commit(&dir, "main", "r3.txt", "three\n");
        pull(&mut app);
        assert!(matches!(app.mode(), Mode::RefChoice));
        press(&mut app, KeyCode::Esc);
        assert_eq!(local(&dir, "refs/heads/main"), here);
        assert!(app.pull_state.is_none());
        cleanup(&dir);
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
        let help = choice.options.iter().flat_map(|option| option.help.clone());
        let text: Vec<String> = choice.lines.into_iter().chain(help).collect();
        (choice.title, text.join("\n"), labels, choice.selected)
    }

    fn local_commit(dir: &Path, file: &str, content: &str, message: &str) {
        std::fs::write(dir.join(file), content).unwrap();
        run(dir, &["add", file]);
        run(dir, &["commit", "-qm", message]);
    }

    fn subject(dir: &Path, rev: &str) -> String {
        git::commit_summary(dir, rev).unwrap_or_default()
    }

    /// Both sides have commits: one question, rebase or merge, with the
    /// answer preselected by what the local commits are or by git's config.
    #[test]
    fn diverged_asks_rebase_or_merge() {
        let (mut app, dir) = app("pull-diverged");
        local_commit(&dir, "l.txt", "mine\n", "local work");
        remote_commit(&dir, "main", "r.txt", "theirs\n");
        let before = local(&dir, "refs/heads/main").unwrap();

        pull(&mut app);
        let (title, text, labels, selected) = popup(&app);
        assert_eq!(title, "Pull main");
        assert!(text.contains("main and origin/main have diverged:"), "{text}");
        assert!(text.contains("1 only here, 1 only on origin/main."), "{text}");
        assert!(text.contains("Coming in: \"remote: r.txt\""), "{text}");
        assert!(text.contains("Preselected: my commits are not on the remote yet."), "{text}");
        assert!(!text.contains("uncommitted"), "clean tree: nothing said about a stash");
        assert_eq!(selected, 0);
        assert!(labels[0].starts_with("Rebase main based on origin/main"), "{labels:?}");
        assert!(labels[1].starts_with("Merge origin/main into main"));
        assert_eq!(labels[2], "Cancel");

        // Rebase: the remote's commit under mine, no merge commit.
        choose(&mut app, 0);
        assert!(app.pull_state.is_none() && matches!(app.mode(), Mode::Normal));
        assert!(git::is_ancestor(&dir, "refs/remotes/origin/main", "refs/heads/main"));
        assert!(subject(&dir, "HEAD").contains("local work"));
        assert_eq!(git::count_commits(&dir, &["--merges", "HEAD"]), 0);
        assert!(dir.join("r.txt").exists() && dir.join("l.txt").exists());
        assert!(status(&app).contains("your commits rebased on top"), "{}", status(&app));
        assert!(status(&app).starts_with("Pulled 1 commit into main from origin/main"));

        // U: back at the commit before, which the rebase left on no branch.
        press(&mut app, KeyCode::Char('U'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(local(&dir, "refs/heads/main"), Some(before.clone()));
        assert!(!dir.join("r.txt").exists());

        // Merge, with an uncommitted change: stashed, said so, put back.
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        pull(&mut app);
        let (_, text, _, _) = popup(&app);
        assert!(text.contains("My 1 uncommitted change is stashed first"), "{text}");
        choose(&mut app, 1);
        assert_eq!(git::count_commits(&dir, &["--merges", "HEAD"]), 1, "a merge commit");
        assert!(git::is_ancestor(&dir, &before, "HEAD"));
        assert!(git::is_ancestor(&dir, "refs/remotes/origin/main", "HEAD"));
        assert!(status(&app).contains("(merged,") && status(&app).contains("Your changes are back."), "{}", status(&app));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");
        assert!(git::list_stashes(&dir).unwrap().is_empty());
        run(&dir, &["checkout", "-q", "a.txt"]);

        // A local merge commit among mine: merge is on top, and says why.
        remote_commit(&dir, "main", "r2.txt", "more\n");
        pull(&mut app);
        let (_, text, labels, _) = popup(&app);
        assert!(text.contains("Preselected: 1 of my commits is a merge."), "{text}");
        assert!(labels[0].starts_with("Merge origin/main into main"), "{labels:?}");
        assert!(labels[1].starts_with("Rebase main based on"));
        press(&mut app, KeyCode::Esc);

        // git's own configuration comes first.
        run(&dir, &["config", "pull.rebase", "true"]);
        pull(&mut app);
        let (_, text, labels, _) = popup(&app);
        assert!(text.contains("Preselected: pull.rebase = true in git's config."), "{text}");
        assert!(labels[0].starts_with("Rebase main based on"));
        press(&mut app, KeyCode::Esc);
        run(&dir, &["config", "branch.main.rebase", "false"]);
        pull(&mut app);
        let (_, text, labels, _) = popup(&app);
        assert!(text.contains("Preselected: branch.main.rebase = false"), "{text}");
        assert!(labels[0].starts_with("Merge"));
        press(&mut app, KeyCode::Esc);
        cleanup(&dir);
    }

    /// Commits of mine that are already on another remote branch: a rebase
    /// would rewrite them, so merge is on top and rebase says what it does.
    #[test]
    fn shared_commits_preselect_merge() {
        let (mut app, dir) = app("pull-shared");
        local_commit(&dir, "l.txt", "mine\n", "local work");
        run(&dir, &["push", "-q", "origin", "main:refs/heads/review"]);
        run(&dir, &["fetch", "-q"]);
        remote_commit(&dir, "main", "r.txt", "theirs\n");
        pull(&mut app);
        let (_, text, labels, _) = popup(&app);
        assert!(text.contains("Preselected: 1 of my commits is on the remote already."), "{text}");
        assert!(labels[0].starts_with("Merge"), "{labels:?}");
        assert!(labels[1].starts_with("Rebase main"), "{labels:?}");
        press(&mut app, KeyCode::Esc);

        // pull_mode = rebase: asked all the same, because it would rewrite
        // a shared commit; rebase is on top, the reason is the setting.
        app.settings.resolved.pull_mode = Some("rebase".into());
        pull(&mut app);
        let (_, text, labels, _) = popup(&app);
        assert!(text.contains("pull_mode = rebase in ghh's settings."), "{text}");
        assert!(labels[0].starts_with("Rebase main") && text.contains("1 of them is on the remote already."));
        press(&mut app, KeyCode::Esc);
        // pull_mode = merge: nothing speaks against a merge, no question.
        app.settings.resolved.pull_mode = Some("merge".into());
        pull(&mut app);
        finish(&mut app);
        assert!(matches!(app.mode(), Mode::Normal));
        assert_eq!(git::count_commits(&dir, &["--merges", "HEAD"]), 1);
        assert!(status(&app).contains("(merged,"), "{}", status(&app));
        // pull_mode = rebase with plain, unshared commits: no question.
        app.settings.resolved.pull_mode = Some("rebase".into());
        run(&dir, &["push", "-q", "origin", "main"]);
        local_commit(&dir, "l2.txt", "mine\n", "more local work");
        remote_commit(&dir, "main", "r2.txt", "theirs\n");
        pull(&mut app);
        finish(&mut app);
        assert!(matches!(app.mode(), Mode::Normal), "{}", status(&app));
        assert!(status(&app).contains("your commits rebased on top"), "{}", status(&app));
        // git's configuration beats the setting.
        run(&dir, &["config", "pull.rebase", "false"]);
        local_commit(&dir, "l3.txt", "mine\n", "even more");
        remote_commit(&dir, "main", "r3.txt", "theirs\n");
        pull(&mut app);
        let (_, text, labels, _) = popup(&app);
        assert!(text.contains("pull.rebase = false in git's config."), "{text}");
        assert!(labels[0].starts_with("Merge"));
        press(&mut app, KeyCode::Esc);
        cleanup(&dir);
    }

    /// A conflict: named, left for later, refused to continue while it is
    /// open, aborted back to exactly before — uncommitted changes included.
    #[test]
    fn conflict_can_wait_and_be_aborted() {
        let (mut app, dir) = app("pull-conflict-abort");
        local_commit(&dir, "c.txt", "mine\n", "local writes c");
        remote_commit(&dir, "main", "c.txt", "theirs\n");
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        let before = local(&dir, "refs/heads/main").unwrap();

        pull(&mut app);
        choose(&mut app, 0); // rebase
        let (title, text, labels, selected) = popup(&app);
        assert_eq!(title, "Pull main: conflict");
        assert!(text.contains("The rebase with origin/main stopped on a conflict."), "{text}");
        assert!(text.contains("In conflict: c.txt"), "{text}");
        assert!(text.contains("resolved in staging (4, Space)"), "{text}");
        assert_eq!(crate::app::features::views::view_of_key('4'), Some(5), "4 opens staging, view 5");
        assert!(labels.len() == 3 && labels[1].starts_with("Abort the pull"), "no Continue yet: {labels:?}");
        assert!(labels[0].starts_with("Resolve them") && selected == 0, "changes nothing yet, so preselected");
        let state = app.pull_state.clone().expect("held until it ends");
        assert_eq!((state.branch.as_str(), state.rebase, state.before.as_str()), ("main", true, before.as_str()));
        assert!(state.stash.is_some(), "the uncommitted change was set aside");
        assert!(dir.join(".git/ghh/pull.json").exists());
        assert!(unfinished_notice(&state).starts_with("Pull of main is unfinished (rebase stopped"));

        // Decide later: the popup goes, the pull stays unfinished; F is the
        // way back to it and fetches nothing.
        choose(&mut app, 2);
        assert!(matches!(app.mode(), Mode::Normal) && app.pull_state.is_some());
        press(&mut app, KeyCode::Char('F'));
        assert!(app.net_job.is_none());
        assert_eq!(popup(&app).0, "Pull main: conflict");

        // The file in conflict is first in the list of uncommitted files.
        let files = git::load_status(&dir).unwrap();
        assert_eq!((files[0].path.as_str(), files[0].status_char), ("c.txt", 'U'));
        // In conflict again after the popup offered to continue: refused,
        // said why.
        app.continue_pull();
        let (_, text, _, _) = popup(&app);
        assert!(text.starts_with("Not continued: 1 file is still in conflict."), "{text}");
        assert_eq!(git::operation_in_progress(&dir), Some("rebase"));

        // Another start of ghh finds the unfinished pull.
        let mut again = App::new(dir.clone(), false);
        again.initial_history_loader_rx = None;
        again.history_loading = false;
        assert!(again.pull_state.is_none());
        press(&mut again, KeyCode::Char('F'));
        assert_eq!(popup(&again).0, "Pull main: conflict");
        assert_eq!(again.pull_state, Some(state));

        // Abort: the branch, the tree and the uncommitted change as before.
        choose(&mut again, 1);
        assert_eq!(local(&dir, "refs/heads/main"), Some(before));
        assert_eq!(git::operation_in_progress(&dir), None);
        assert_eq!(std::fs::read_to_string(dir.join("c.txt")).unwrap(), "mine\n");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");
        assert!(git::list_stashes(&dir).unwrap().is_empty());
        assert!(again.pull_state.is_none() && !dir.join(".git/ghh/pull.json").exists());
        assert!(status(&again).starts_with("Pull aborted: main is as it was before. Your changes are back."), "{}", status(&again));
        cleanup(&dir);
    }

    /// A conflict resolved: marked in staging, no commit from there while
    /// the merge is open, continued with F.
    #[test]
    fn conflict_resolved_in_staging_and_continued() {
        let (mut app, dir) = app("pull-conflict-continue");
        local_commit(&dir, "c.txt", "mine\n", "local writes c");
        remote_commit(&dir, "main", "c.txt", "theirs\n");
        let before = local(&dir, "refs/heads/main").unwrap();
        pull(&mut app);
        choose(&mut app, 1); // merge
        assert_eq!(popup(&app).0, "Pull main: conflict");
        press(&mut app, KeyCode::Esc);

        // Resolve in the editor, mark resolved in staging with Space.
        std::fs::write(dir.join("c.txt"), "both\n").unwrap();
        // (The history is read again after the fetch; staging waits for it.)
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        press(&mut app, KeyCode::Char('4'));
        app.finish_staging_reading();
        let staging = app.staging.as_ref().unwrap();
        let first = staging.selected_file().unwrap();
        assert_eq!((first.path.as_str(), first.status_char), ("c.txt", 'U'));
        press(&mut app, KeyCode::Char(' '));
        app.finish_staging_reading();
        assert!(git::conflict_files(&dir).is_empty());
        // A commit from here would end the merge as a plain commit.
        app.request_commit("message".into(), true);
        let said = app.staging.as_ref().unwrap().status_msg.clone().unwrap();
        assert!(said.starts_with("A merge is in progress: no commit from here. F continues"), "{said}");
        assert_eq!(local(&dir, "refs/heads/main"), Some(before.clone()));

        // F from staging: nothing in conflict, Continue is preselected.
        press(&mut app, KeyCode::Char('F'));
        let (_, text, _, selected) = popup(&app);
        assert!(text.contains("No file is in conflict any more: continue."), "{text}");
        assert_eq!(selected, 0);
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(git::operation_in_progress(&dir), None);
        assert!(app.pull_state.is_none());
        assert_eq!(git::count_commits(&dir, &["--merges", "HEAD"]), 1);
        assert!(git::is_ancestor(&dir, &before, "HEAD"));
        assert_eq!(std::fs::read_to_string(dir.join("c.txt")).unwrap(), "both\n");
        assert!(status(&app).starts_with("Pulled 1 commit into main from origin/main (merged"), "{}", status(&app));

        // Ended in a shell instead: F notices and tidies up.
        local_commit(&dir, "c.txt", "mine again\n", "local again");
        remote_commit(&dir, "main", "c.txt", "theirs again\n");
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        pull(&mut app);
        choose(&mut app, 0); // merge is on top here: a merge commit is among mine
        assert_eq!(popup(&app).0, "Pull main: conflict");
        press(&mut app, KeyCode::Esc);
        run(&dir, &["merge", "--abort"]);
        press(&mut app, KeyCode::Char('F'));
        assert!(app.pull_state.is_none());
        assert!(status(&app).starts_with("Pull failed, nothing changed"), "{}", status(&app));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n", "the stash is back");
        cleanup(&dir);
    }

    /// Uncommitted changes: left alone when the pull does not touch their
    /// files; asked about when it does; never lost.
    #[test]
    fn pull_keeps_uncommitted_changes() {
        let (mut app, dir) = app("pull-dirty");
        let ten: String = (1..=10).map(|n| format!("line {n}\n")).collect();
        remote_commit(&dir, "main", "big.txt", &ten);
        pull(&mut app);
        assert_eq!(std::fs::read_to_string(dir.join("big.txt")).unwrap(), ten);

        // Another file is edited here: the pull goes through, no question.
        std::fs::write(dir.join("a.txt"), "edited here\n").unwrap();
        remote_commit(&dir, "main", "big.txt", &ten.replace("line 1\n", "line one\n"));
        pull(&mut app);
        assert!(matches!(app.mode(), Mode::Normal));
        assert!(status(&app).starts_with("Pulled 1 commit into main"), "{}", status(&app));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited here\n");
        run(&dir, &["checkout", "-q", "a.txt"]);

        // The same file is edited here (its last line) and there (its
        // second): asked first, and Esc changes nothing.
        let mine = std::fs::read_to_string(dir.join("big.txt")).unwrap() + "my line\n";
        std::fs::write(dir.join("big.txt"), &mine).unwrap();
        let theirs = ten.replace("line 1\n", "line one\n").replace("line 2\n", "line two\n");
        remote_commit(&dir, "main", "big.txt", &theirs);
        let before = local(&dir, "refs/heads/main");
        pull(&mut app);
        assert!(matches!(app.mode(), Mode::RefChoice));
        let choice = app.ref_choice.clone().unwrap();
        let text = choice.lines.join("\n");
        assert!(text.contains("origin/main has 1 new commit (fast-forward)."), "{text}");
        assert!(text.contains("1 of your uncommitted files is changed by them:"), "{text}");
        assert!(text.contains("big.txt"), "{text}");
        assert_eq!(choice.selected, 0);
        assert!(choice.options[0].label.starts_with("Stash my changes"));
        assert!(choice.options.iter().all(|o| !o.danger), "nothing to lose here");
        press(&mut app, KeyCode::Esc);
        assert_eq!(local(&dir, "refs/heads/main"), before);
        assert_eq!(std::fs::read_to_string(dir.join("big.txt")).unwrap(), mine);

        // Stash, pull, put back: both changes are in the file, no stash left.
        pull(&mut app);
        press(&mut app, KeyCode::Enter);
        assert_eq!(local(&dir, "refs/heads/main"), local(&dir, "refs/remotes/origin/main"));
        assert!(status(&app).contains("Your changes are back."), "{}", status(&app));
        assert_eq!(
            std::fs::read_to_string(dir.join("big.txt")).unwrap(),
            theirs.clone() + "my line\n"
        );
        assert!(git::list_stashes(&dir).unwrap().is_empty());

        // Changes that do not go back cleanly (the same line edited on
        // both sides): the pull is done, the changes are in the stash.
        std::fs::write(dir.join("big.txt"), theirs.replace("line 10\n", "line TEN mine\n")).unwrap();
        remote_commit(&dir, "main", "big.txt", &theirs.replace("line 10\n", "line ten theirs\n"));
        pull(&mut app);
        press(&mut app, KeyCode::Enter);
        assert_eq!(local(&dir, "refs/heads/main"), local(&dir, "refs/remotes/origin/main"));
        assert!(status(&app).contains("Your changes are in the stash (S)"), "{}", status(&app));
        assert_eq!(git::list_stashes(&dir).unwrap().len(), 1, "kept, not lost");
        cleanup(&dir);
    }

    /// The refusals, and a branch that tracks nothing yet.
    #[test]
    fn pull_says_why_it_does_not() {
        let (mut app, dir) = app("pull-refuse");
        // A branch that tracks nothing and has no namesake on the remote.
        run(&dir, &["checkout", "-q", "done"]);
        press(&mut app, KeyCode::Char('F'));
        assert!(app.net_job.is_none());
        assert!(status(&app).starts_with("done tracks no remote branch"), "{}", status(&app));

        // The namesake exists: proposed, and Yes tracks it and pulls.
        run(&dir, &["push", "-q", "origin", "done"]);
        press(&mut app, KeyCode::Char('F'));
        match app.mode() {
            Mode::Confirm(action, true) => {
                let text = action.prompt_lines().join("\n");
                assert!(text.contains("Track origin/done and pull from it?"), "{text}");
            }
            _ => panic!("no question: {}", status(&app)),
        }
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(git::upstream_of(&dir, "done"), None, "No changes nothing");
        press(&mut app, KeyCode::Char('F'));
        press(&mut app, KeyCode::Enter);
        for _ in 0..500 {
            app.maybe_finish_net_job();
            if app.net_job.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(git::upstream_of(&dir, "done").as_deref(), Some("origin/done"));
        assert_eq!(status(&app), "Already up to date with origin/done.");

        // What it tracks was deleted on the remote.
        run(&dir, &["checkout", "-q", "topic"]);
        run(&dir.parent().unwrap().join("origin.git"), &["branch", "-D", "topic"]);
        let before = local(&dir, "refs/heads/topic");
        pull(&mut app);
        assert!(status(&app).starts_with("origin/topic is gone on the remote"), "{}", status(&app));
        assert_eq!(local(&dir, "refs/heads/topic"), before);

        // No branch at all.
        run(&dir, &["checkout", "-q", "--detach"]);
        press(&mut app, KeyCode::Char('F'));
        assert!(app.net_job.is_none());
        assert!(status(&app).starts_with("Not on a branch"), "{}", status(&app));

        // F is pull from every numbered view.
        run(&dir, &["checkout", "-q", "main"]);
        for view in crate::app::features::views::VIEW_KEYS {
            press(&mut app, KeyCode::Char('1'));
            press(&mut app, KeyCode::Char(view));
            pull(&mut app);
            assert_eq!(status(&app), "Already up to date with origin/main.", "view {view}");
        }
        cleanup(&dir);
    }

    /// Refused before anything runs while a rebase is open; and when the
    /// world moved during the fetch — another branch checked out — the
    /// fetch is kept and nothing is pulled.
    #[test]
    fn pull_is_refused_during_a_rebase_and_after_a_switch_in_between() {
        use crate::git::refs::testing::commit;
        let (mut app, dir) = app("pull-in-progress");
        let main = local(&dir, "refs/heads/main");
        // The fetch was started on topic; main is checked out when it ends.
        app.pull_after_fetch("topic".into(), "origin".into(), "topic".into());
        assert_eq!(
            status(&app),
            "Fetched origin. Not pulled: topic is no longer the checked-out branch."
        );
        assert!(matches!(app.mode(), Mode::Normal));

        run(&dir, &["checkout", "-q", "topic"]);
        commit(&dir, "b.txt", "topic side");
        let rebase = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["rebase", "main"])
            .output()
            .unwrap();
        assert!(!rebase.status.success(), "conflict expected");
        press(&mut app, KeyCode::Char('F'));
        assert!(app.net_job.is_none(), "nothing fetched");
        assert_eq!(
            status(&app),
            "Cannot pull: a rebase is in progress. Finish or abort it first."
        );
        assert!(app.pull_state.is_none(), "not a pull of ghh: nothing to continue");
        assert_eq!(local(&dir, "refs/heads/main"), main);
        assert_eq!(app.undo.len(), 0);
        cleanup(&dir);
    }

    /// The upstream a pull set ("track it and pull?") is a change of its
    /// own in the undo list: `U` removes it again.
    #[test]
    fn the_upstream_set_for_a_pull_can_be_undone() {
        let (mut app, dir) = app("pull-track-undo");
        run(&dir, &["checkout", "-q", "done"]);
        run(&dir, &["push", "-q", "origin", "done"]);
        press(&mut app, KeyCode::Char('F'));
        assert!(
            matches!(app.mode(), Mode::Confirm(ConfirmAction::RefOp { danger: false, .. }, true)),
            "a plain question, Yes preselected"
        );
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(git::upstream_of(&dir, "done").as_deref(), Some("origin/done"));
        let entry = app.undo.last().unwrap().clone();
        assert_eq!(
            entry.action,
            UndoAction::UpstreamSet {
                branch: "done".into(),
                before: None,
                after: Some("origin/done".into()),
            }
        );
        press(&mut app, KeyCode::Char('U'));
        match app.mode() {
            Mode::Confirm(action, true) => {
                let text = action.prompt_lines().join("\n");
                assert!(text.contains("Removes the upstream again."), "{text}");
            }
            _ => panic!("no question: {}", status(&app)),
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(git::upstream_of(&dir, "done"), None);
        assert_eq!(status(&app), "Undone: done tracks nothing again.");
        cleanup(&dir);
    }
}

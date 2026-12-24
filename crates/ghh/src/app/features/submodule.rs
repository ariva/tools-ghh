//! Staging: a git repository inside the working tree is made a submodule
//! (`Space` on its row), and a submodule that is added and not committed
//! is taken back (`Space` on it, or `A`). The questions asked on the way;
//! the work itself is `git/submodule.rs`.

use crate::app::App;
use crate::app::features::ref_actions::{ChoiceAction, RefChoice, RefOp, option};
use crate::app::features::staging::StagingFocus;
use crate::app::models::{ConfirmAction, Mode};
use crate::git;

const GITMODULES: &str = ".gitmodules";

impl App {
    /// Say it under the panes of staging.
    pub(crate) fn say_in_staging(&mut self, text: String) {
        match self.staging.as_mut() {
            Some(staging) => staging.status_msg = Some(text),
            None => self.status_message = Some(text),
        }
    }

    /// `Space` in the file list of staging, before the file is toggled.
    /// `true`: the row had to do with a submodule and the key is dealt
    /// with (a question is open, or the status line says why not).
    pub(crate) fn space_on_submodule_row(&mut self) -> bool {
        let Some(file) = (self.staging.as_ref())
            .filter(|staging| staging.focus == StagingFocus::FileList)
            .and_then(|staging| staging.selected_file().cloned())
        else {
            return false;
        };
        match file.stage_state {
            git::StageState::NestedRepo => {
                self.request_submodule(&file.path);
                true
            }
            // Asked of git now: the list on screen may be a reading old.
            git::StageState::Staged if file.status_char == 'A' || file.path == GITMODULES => {
                let added = git::added_submodules(&self.repo_path);
                if added.contains(&file.path) {
                    self.request_take_back(vec![file.path], false);
                    true
                } else if file.path == GITMODULES && !added.is_empty() {
                    // Unstaged alone it would leave the submodule in the
                    // index without its entry here.
                    self.say_in_staging(format!(
                        ".gitmodules is staged for the submodule {}: Space on that row takes both back.",
                        added.join(", ")
                    ));
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    /// `A` in the file list of staging. `true`: submodules are among what
    /// is staged, and the question that takes them back is open.
    pub(crate) fn unstage_all_asks_about_submodules(&mut self) -> bool {
        if !(self.staging.as_ref()).is_some_and(|staging| staging.focus == StagingFocus::FileList) {
            return false;
        }
        // Inside a folder `A` is for that folder alone.
        let below = (self.staging.as_ref()).and_then(|staging| staging.folder()).unwrap_or("").to_string();
        let mut added = git::added_submodules(&self.repo_path);
        added.retain(|path| path.starts_with(&below));
        if added.is_empty() {
            return false;
        }
        self.request_take_back(added, true);
        true
    }

    /// `Space` on a nested repository: check what is in the way, find the
    /// URL (its only remote, a choice of several, or typed), then ask.
    fn request_submodule(&mut self, path: &str) {
        let repo = self.repo_path.clone();
        let nested = match git::nested_repo(&repo, path) {
            Ok(nested) => nested,
            Err(e) => return self.say_in_staging(format!("Error: {path} could not be read: {e}")),
        };
        if let Some(why) = git::submodule_refusal(&repo, &nested) {
            // Not an error and nothing done: its own line, in the
            // warning colour, gone with the next key.
            if let Some(staging) = self.staging.as_mut() {
                staging.status_msg = None;
                staging.refusal = Some(why);
            }
            return;
        }
        let folder = &nested.path;
        match &nested.remotes[..] {
            [(name, url)] => {
                let from = format!("{name} of {folder}/");
                self.confirm_submodule(&nested, url.clone(), from);
            }
            [] => self.open_choice(RefChoice {
                title: "Submodule URL".into(),
                lines: vec![
                    format!("{folder}/ has no remote to take the URL from."),
                    "Type or paste the URL others will clone it from.".into(),
                    "Nothing is contacted and nothing is written yet.".into(),
                ],
                input: Some(("URL".into(), String::new())),
                cursor: 0,
                error: None,
                warn_first: false,
                options: vec![
                    option("Continue", ChoiceAction::SubmoduleUrlTyped { path: folder.clone() }),
                    option("Cancel", ChoiceAction::Cancel),
                ],
                selected: 0,
            }),
            several => {
                let mut options: Vec<_> = several
                    .iter()
                    .map(|(name, url)| {
                        option(
                            crate::ui::helpers::truncate(&format!("{name}  {url}"), 60),
                            ChoiceAction::SubmoduleUrl {
                                path: folder.clone(),
                                url: url.clone(),
                                from: name.clone(),
                            },
                        )
                    })
                    .collect();
                options.push(option("Cancel", ChoiceAction::Cancel));
                self.open_choice(RefChoice {
                    title: "Submodule URL".into(),
                    lines: vec![
                        format!("{folder}/ has several remotes."),
                        "Which URL goes into .gitmodules?".into(),
                    ],
                    input: None,
                    cursor: 0,
                    error: None,
                    warn_first: false,
                    options,
                    // `origin` is first when there is one.
                    selected: 0,
                });
            }
        }
    }

    /// The URL was picked from the remotes of the nested repository, or
    /// typed (`from` says which): ask, with everything that will happen.
    pub(crate) fn submodule_url_chosen(&mut self, path: &str, url: String, from: String) {
        match git::nested_repo(&self.repo_path, path) {
            Ok(nested) => self.confirm_submodule(&nested, url, from),
            Err(e) => self.say_in_staging(format!("Error: {path} could not be read: {e}")),
        }
    }

    /// The one question before anything is written.
    fn confirm_submodule(&mut self, nested: &git::NestedRepo, url: String, from: String) {
        let folder = &nested.path;
        let (hash, subject) = nested.head.clone().unwrap_or_default();
        let mut lines = vec![
            format!("Add {folder}/ as a submodule?"),
            String::new(),
            format!("  URL     {url}"),
            format!("          ({from})"),
            format!("  Commit  {hash} \"{subject}\""),
            String::new(),
            "Writes .gitmodules, .git/config and the index.".into(),
            format!("Files in {folder}/ are not touched."),
            "Space on the staged row takes it back.".into(),
        ];
        let mut warn = |text: &[&str]| {
            lines.push(String::new());
            lines.extend(text.iter().map(|line| line.to_string()));
        };
        if git::submodule_url_is_local(&url) {
            warn(&["The URL is a path on this machine:", "others who clone cannot reach it."]);
        }
        if !nested.head_on_remote {
            warn(&[
                "This commit is on no remote branch of it:",
                "others cannot check it out until it is pushed.",
            ]);
        }
        if nested.dirty {
            warn(&[
                "It has changes that are not committed inside it:",
                "they are not part of what is added.",
            ]);
        }
        let op = RefOp::SubmoduleAdd {
            path: folder.clone(),
            url,
        };
        if self.yes {
            return self.execute_ref_op(op);
        }
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op,
                lines,
                danger: false,
            },
            true,
        ));
    }

    /// The question was answered Yes. Checked again inside: time has
    /// passed since it was asked.
    pub(crate) fn execute_submodule_add(&mut self, path: String, url: String) {
        let said = match git::add_nested_as_submodule(&self.repo_path, &path, &url) {
            Ok(()) => format!("Added {path} as a submodule ({url}). Space on it takes it back."),
            Err(e) => format!("Error: {path} not added, nothing changed: {e}"),
        };
        self.after_submodule_change(said);
    }

    /// Ask before submodules are taken back; `unstage_all`: it was `A`,
    /// and everything else staged is unstaged with them.
    fn request_take_back(&mut self, paths: Vec<String>, unstage_all: bool) {
        let mut lines = vec![match unstage_all {
            true => "Unstage everything? Submodules are among it:".to_string(),
            false => "Take back the submodule?".to_string(),
        }];
        lines.push(String::new());
        lines.extend(paths.iter().map(|path| format!("  {path}")));
        lines.push(String::new());
        lines.extend([
            "It leaves the index; its section leaves .gitmodules".to_string(),
            "and .git/config. Other lines of .gitmodules stay.".into(),
            "The folder is not touched: it is a git repository".into(),
            "inside this one again.".into(),
        ]);
        let op = RefOp::SubmoduleTakeBack { paths, unstage_all };
        if self.yes {
            return self.execute_ref_op(op);
        }
        self.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op,
                lines,
                danger: false,
            },
            true,
        ));
    }

    /// The take back was answered Yes.
    pub(crate) fn execute_submodule_take_back(&mut self, paths: Vec<String>, unstage_all: bool) {
        let repo = self.repo_path.clone();
        let mut taken = Vec::new();
        let mut failed = None;
        for path in paths {
            match git::take_back_submodule(&repo, &path) {
                Ok(()) => taken.push(path),
                Err(e) => failed = Some(format!("Error: {path} not taken back: {e}")),
            }
        }
        // Only when every submodule is out: a plain unstage would leave
        // one in `.gitmodules` without its gitlink.
        // `A` inside a folder: only what is staged below it.
        let below = (self.staging.as_ref()).and_then(|staging| staging.folder()).map(String::from);
        if unstage_all && failed.is_none() {
            let unstaged = git::IndexJob::unstage_all(&repo, below.as_deref()).wait();
            failed = unstaged.err().map(|e| format!("Error: {e}"));
        }
        let said = failed.unwrap_or_else(|| {
            let what = match (unstage_all, &below) {
                (true, Some(folder)) => format!("Unstaged all in {folder}. No submodule any more"),
                (true, None) => "Unstaged everything. No submodule any more".into(),
                (false, _) => "Taken back, no submodule any more".to_string(),
            };
            format!("{what}: {}. .gitmodules has its section no longer.", taken.join(", "))
        });
        self.after_submodule_change(said);
    }

    /// Say what happened and read the working tree again.
    fn after_submodule_change(&mut self, said: String) {
        self.say_in_staging(said);
        // A reading started before the change would put the old list back.
        self.repo_watch.discard_pending();
        self.refresh_staging();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::StageState::{NestedRepo, Staged, Untracked};
    use crate::git::refs::testing::{repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::{Path, PathBuf};

    const URL: &str = "https://example.invalid/team/inner.git";

    /// A repository with a nested one at `inner` (one commit, the given
    /// remotes), staging open on it.
    fn app_with_nested(name: &str, remotes: &[(&str, &str)]) -> (App, PathBuf) {
        let dir = repo(name);
        let inner = dir.join("inner");
        std::fs::create_dir(&inner).unwrap();
        run(&inner, &["init", "-q"]);
        std::fs::write(inner.join("x.txt"), "x\n").unwrap();
        run(&inner, &["add", "x.txt"]);
        run(
            &inner,
            &["-c", "user.name=T", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "inner one"],
        );
        for (remote, url) in remotes {
            run(&inner, &["remote", "add", remote, url]);
        }
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_staging();
        app.finish_staging_reading();
        (app, dir)
    }

    fn key(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
        app.finish_staging_reading();
    }

    fn rows(app: &App) -> Vec<(String, git::StageState)> {
        let staging = app.staging.as_ref().unwrap();
        (staging.files.iter()).map(|f| (f.path.clone(), f.stage_state.clone())).collect()
    }

    fn row(path: &str, state: git::StageState) -> (String, git::StageState) {
        (path.to_string(), state)
    }

    fn status(app: &App) -> String {
        app.staging.as_ref().unwrap().status_msg.clone().unwrap_or_default()
    }

    fn refusal(app: &App) -> String {
        app.staging.as_ref().unwrap().refusal.clone().unwrap_or_default()
    }

    /// The text of the open two-button question.
    fn question(app: &App) -> String {
        match app.mode() {
            Mode::Confirm(ConfirmAction::RefOp { lines, danger, .. }, yes) => {
                assert!(!danger && *yes, "a plain question, Yes selected");
                lines.join("\n")
            }
            other => panic!("no question open: {other:?}"),
        }
    }

    fn select(app: &mut App, path: &str) {
        let staging = app.staging.as_mut().unwrap();
        let at = staging.files.iter().position(|f| f.path == path).unwrap();
        staging.list_state.select(Some(at));
    }

    /// What a submodule touches outside the folder.
    fn state(dir: &Path) -> (Vec<(String, git::StageState)>, Option<String>, String) {
        let (files, nested) = git::load_status_with_nested_repos(dir).unwrap();
        (
            (files.iter().chain(&nested)).map(|f| (f.path.clone(), f.stage_state.clone())).collect(),
            std::fs::read_to_string(dir.join(GITMODULES)).ok(),
            std::fs::read_to_string(dir.join(".git/config")).unwrap(),
        )
    }

    fn done(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// One remote: its URL is taken without asking for one. One question,
    /// then the submodule and its `.gitmodules` are staged. Space on
    /// `.gitmodules` alone is refused; Space on the submodule asks and
    /// puts everything back.
    #[test]
    fn space_adds_a_nested_repository_and_space_takes_it_back() {
        let (mut app, dir) = app_with_nested("sm-one-remote", &[("origin", URL)]);
        let before = state(&dir);
        assert_eq!(rows(&app), [row("inner/", NestedRepo)]);

        key(&mut app, KeyCode::Char(' '));
        let asked = question(&app);
        assert!(asked.starts_with("Add inner/ as a submodule?"), "{asked}");
        assert!(asked.contains(URL) && asked.contains("(origin of inner/)"), "{asked}");
        assert!(asked.contains("\"inner one\""), "{asked}");
        assert!(asked.contains("on no remote branch"), "never pushed: {asked}");
        assert!(!asked.contains("path on this machine") && !asked.contains("not committed inside"), "{asked}");
        assert_eq!(state(&dir), before, "nothing written before the answer");
        // No: nothing happens.
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(state(&dir), before);

        key(&mut app, KeyCode::Char(' '));
        key(&mut app, KeyCode::Enter);
        assert_eq!(status(&app), format!("Added inner as a submodule ({URL}). Space on it takes it back."));
        assert_eq!(rows(&app), [row(".gitmodules", Staged), row("inner", Staged)]);
        assert_eq!(app.staging.as_ref().unwrap().added_submodules, ["inner"]);

        select(&mut app, ".gitmodules");
        key(&mut app, KeyCode::Char(' '));
        assert_eq!(
            status(&app),
            ".gitmodules is staged for the submodule inner: Space on that row takes both back."
        );
        assert_eq!(rows(&app), [row(".gitmodules", Staged), row("inner", Staged)]);

        select(&mut app, "inner");
        key(&mut app, KeyCode::Char(' '));
        assert!(question(&app).starts_with("Take back the submodule?\n\n  inner\n"));
        key(&mut app, KeyCode::Enter);
        assert!(status(&app).starts_with("Taken back, no submodule any more: inner."), "{}", status(&app));
        assert_eq!(rows(&app), [row("inner/", NestedRepo)]);
        assert_eq!(state(&dir), before);
        done(&dir);
    }

    /// No remote: the URL is typed or pasted. An empty one keeps the
    /// popup open; a path on this machine is taken with a warning.
    #[test]
    fn without_a_remote_the_url_is_typed() {
        let (mut app, dir) = app_with_nested("sm-no-remote", &[]);
        std::fs::write(dir.join("inner/y.txt"), "not committed\n").unwrap();
        key(&mut app, KeyCode::Char(' '));
        assert!(matches!(app.mode(), Mode::RefChoice), "{:?}", app.mode());
        let popup = app.ref_choice.clone().unwrap();
        assert_eq!(popup.title, "Submodule URL");
        assert_eq!(popup.input.as_ref().unwrap().0, "URL");

        key(&mut app, KeyCode::Enter);
        assert!(matches!(app.mode(), Mode::RefChoice), "an empty URL is not taken");
        assert_eq!(
            app.ref_choice.as_ref().unwrap().error.as_deref(),
            Some("Type the URL the submodule is cloned from.")
        );

        app.handle_paste("/srv/git/inner.git\n".into());
        key(&mut app, KeyCode::Enter);
        let asked = question(&app);
        assert!(asked.contains("/srv/git/inner.git") && asked.contains("(typed)"), "{asked}");
        assert!(asked.contains("path on this machine"), "{asked}");
        assert!(asked.contains("not committed inside it"), "{asked}");
        key(&mut app, KeyCode::Enter);
        // git lists a submodule with changes inside as modified too
        // (`git status`: "modified: inner (untracked content)").
        assert_eq!(
            rows(&app),
            [row(".gitmodules", Staged), row("inner", Staged), row("inner", git::StageState::Unstaged)]
        );
        let written = std::fs::read_to_string(dir.join(GITMODULES)).unwrap();
        // Git for Windows puts its own folder before a path that begins
        // with `/`: the end of the line is the same everywhere.
        let url = written.lines().find_map(|line| line.trim().strip_prefix("url = ")).unwrap_or_default();
        assert!(url.ends_with("/srv/git/inner.git"), "{written}");
        assert!(dir.join("inner/y.txt").exists(), "the folder is not touched");
        done(&dir);
    }

    /// Several remotes: a choice, `origin` first and selected.
    #[test]
    fn several_remotes_are_offered_origin_first() {
        let (mut app, dir) = app_with_nested("sm-remotes", &[("backup", "git@example.invalid:b/inner.git"), ("origin", URL)]);
        key(&mut app, KeyCode::Char(' '));
        let popup = app.ref_choice.clone().unwrap();
        let labels: Vec<&str> = popup.options.iter().map(|option| option.label.as_str()).collect();
        assert_eq!(
            labels,
            [format!("origin  {URL}").as_str(), "backup  git@example.invalid:b/inner.git", "Cancel"]
        );
        assert!(popup.input.is_none() && popup.selected == 0);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        let asked = question(&app);
        assert!(asked.contains("git@example.invalid:b/inner.git") && asked.contains("(backup of inner/)"), "{asked}");
        key(&mut app, KeyCode::Esc);
        assert_eq!(rows(&app), [row("inner/", NestedRepo)], "No: nothing added");
        done(&dir);
    }

    /// What is in the way is said under the panes; no question opens.
    #[test]
    fn a_nested_repository_without_a_commit_is_refused() {
        let dir = repo("sm-refused");
        std::fs::create_dir(dir.join("inner")).unwrap();
        run(&dir.join("inner"), &["init", "-q"]);
        std::fs::write(dir.join("inner/x.txt"), "x\n").unwrap();
        let mut app = App::new(dir.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.enter_staging();
        app.finish_staging_reading();
        key(&mut app, KeyCode::Char(' '));
        assert!(matches!(app.mode(), Mode::Staging));
        assert_eq!(refusal(&app), "inner/ has no commit yet: commit inside it first.");
        assert_eq!(status(&app), "", "not said as a message of the screen");
        // Another row, or any other key: the refusal is about the key
        // before and goes.
        key(&mut app, KeyCode::Up);
        assert_eq!(refusal(&app), "");
        done(&dir);
    }

    /// `A` with a submodule among what is staged: one question, then the
    /// submodule is taken back whole and the rest is unstaged. `a` after
    /// it stages the file and leaves the nested repository out again.
    #[test]
    fn unstage_all_takes_submodules_back_with_the_rest() {
        let (mut app, dir) = app_with_nested("sm-unstage-all", &[("origin", URL)]);
        std::fs::write(dir.join("n.txt"), "new\n").unwrap();
        let before = state(&dir);
        key(&mut app, KeyCode::Char('r'));
        select(&mut app, "inner/");
        key(&mut app, KeyCode::Char(' '));
        key(&mut app, KeyCode::Enter);
        select(&mut app, "n.txt");
        key(&mut app, KeyCode::Char(' '));
        assert_eq!(rows(&app), [row(".gitmodules", Staged), row("inner", Staged), row("n.txt", Staged)]);

        app.process_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT));
        let asked = question(&app);
        assert!(asked.starts_with("Unstage everything? Submodules are among it:\n\n  inner\n"), "{asked}");
        key(&mut app, KeyCode::Enter);
        assert!(status(&app).starts_with("Unstaged everything. No submodule any more: inner."), "{}", status(&app));
        assert_eq!(rows(&app), [row("n.txt", Untracked), row("inner/", NestedRepo)]);
        assert_eq!(state(&dir), before);

        // An untracked file: `a` asks first.
        key(&mut app, KeyCode::Char('a'));
        key(&mut app, KeyCode::Enter);
        assert_eq!(rows(&app), [row("n.txt", Staged), row("inner/", NestedRepo)]);
        done(&dir);
    }
}

//! The page of a commit, a branch, a tag or a pull request on GitHub,
//! GitLab, Bitbucket or Codeberg: the "on GitHub" section of the menus
//! opens it in the browser or copies its address. Ticket G-0070.
//!
//! Which page it is comes from `git::WebSite`. The browser is started
//! without a shell, by a thread of its own: nothing here waits for it.

use crate::app::App;
use crate::app::features::refs::{OnRemote, RefsFocus};
use crate::app::models::{ContextMenuAction, Mode};
use crate::git::{self, RefGroup, WebKind, WebPage, WebSite};
use std::borrow::Cow;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

/// How long the program that opens the page is watched for a failure.
/// Some stay as long as the browser does.
const WATCH_BROWSER: Duration = Duration::from_secs(3);

/// What an entry of the menu is about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WebWhat {
    Commit,
    Branch,
    Tag,
    PullRequest(u32),
    NewPullRequest,
    /// The address of the commit, branch or tag, to the clipboard.
    Copy,
}

/// One entry of the section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WebEntry {
    pub what: WebWhat,
    /// The server, for the name of the section.
    kind: Option<WebKind>,
}

impl WebEntry {
    pub fn section(self) -> &'static str {
        match self.kind {
            Some(WebKind::GitHub) => "on GitHub",
            Some(WebKind::GitLab) => "on GitLab",
            Some(WebKind::Bitbucket) => "on Bitbucket",
            Some(WebKind::Codeberg) => "on Codeberg / Gitea",
            None => "on the web",
        }
    }

    pub fn label(self) -> &'static str {
        match self.what {
            WebWhat::Commit => "Open the commit in the browser",
            WebWhat::Branch => "Open the branch in the browser",
            WebWhat::Tag => "Open the tag in the browser",
            WebWhat::PullRequest(_) => "Open its pull request in the browser",
            WebWhat::NewPullRequest => "New pull request from it, in the browser",
            WebWhat::Copy => "Copy the web address",
        }
    }

    /// `label`, with the number of the pull request.
    pub fn text(self) -> Cow<'static, str> {
        match self.what {
            WebWhat::PullRequest(number) => format!("Open pull request #{number} in the browser").into(),
            _ => self.label().into(),
        }
    }
}

/// How the way to the browser ended.
pub(crate) enum WebDone {
    Opened { url: String },
    /// To the clipboard. `why`: what was to happen instead.
    Copy { url: String, why: Option<String> },
    /// The page is not there: said as it is.
    Refused(String),
}

/// The program that shows a page to the user of this terminal. `None`
/// over ssh, where the browser would open on the other machine, and
/// without a desktop, where a text browser would take the terminal.
pub(crate) fn find_browser() -> Option<String> {
    // No test opens a page by accident.
    if cfg!(test) {
        return None;
    }
    browser_for(std::env::consts::OS, |name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// On Windows: the program that opens an address with what the user set
/// for it. `explorer` would do it too, but it ends as failed when it
/// has opened the page.
const WINDOWS_OPENER: &str = "rundll32";

/// `system`: `std::env::consts::OS`.
fn browser_for(system: &str, is_set: impl Fn(&str) -> bool) -> Option<String> {
    if is_set("SSH_CONNECTION") || is_set("SSH_TTY") {
        return None;
    }
    match system {
        "macos" => Some("open".into()),
        "windows" => Some(WINDOWS_OPENER.into()),
        _ => (is_set("DISPLAY") || is_set("WAYLAND_DISPLAY")).then(|| "xdg-open".into()),
    }
}

/// Start `program` with the address. An error when it cannot be started
/// or says within `WATCH_BROWSER` that it failed.
fn open_page(program: &str, url: &str) -> Result<(), String> {
    let mut command = Command::new(program);
    if cfg!(windows) && program == WINDOWS_OPENER {
        command.arg("url.dll,FileProtocolHandler");
    }
    command.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // A group of its own: Ctrl+C and the end of ghh do not reach it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().map_err(|error| format!("{program}: {error}"))?;
    let started = Instant::now();
    while started.elapsed() < WATCH_BROWSER {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(format!("{program} could not open it")),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => return Err(format!("{program}: {error}")),
        }
    }
    // Still running: the browser itself. Waited for, so that it leaves no
    // zombie behind.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// `url` with the first `length` characters of the hash it ends in.
fn cut_hash(url: &str, length: usize) -> &str {
    match url.rsplit_once('/') {
        Some((_, hash)) if hash.len() >= 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            &url[..url.len() - hash.len() + length]
        }
        _ => url,
    }
}

/// An address for the status line: without `https://`, the hash short.
fn shown(url: &str) -> String {
    let url = cut_hash(url, 7);
    url.split_once("://").map_or(url, |(_, rest)| rest).to_string()
}

/// What the menu was opened on.
enum Target {
    Commit { hash: String, short: String },
    Ref(git::RefEntry),
}

impl App {
    /// The commit or ref under the cursor of the view on screen. None in
    /// the Repositories view: its commits are of another repository.
    fn web_target(&self) -> Option<Target> {
        let commit = |hash: &str, short: &str| Target::Commit { hash: hash.into(), short: short.into() };
        match self.mode() {
            Mode::Normal => self.selected_commit().map(|it| commit(&it.hash, it.short_hash())),
            Mode::Refs if self.refs.as_ref()?.side.focus == RefsFocus::List => {
                self.refs.as_ref()?.selected().cloned().map(Target::Ref)
            }
            Mode::Refs => self.pane_commit().map(|it| commit(&it.hash, &it.short_hash)),
            _ => None,
        }
    }

    /// The remote whose page is meant: the one the branch tracks (the
    /// selected one, else the checked-out one), else the usual one.
    fn web_remote(&self) -> Option<String> {
        let repo = &self.repo_path;
        let selected = self.refs.as_ref().filter(|_| matches!(self.mode(), Mode::Refs)).and_then(|refs| refs.selected());
        let tracked = match selected {
            Some(entry) if entry.group == RefGroup::Remote => git::split_remote_branch(repo, &entry.name),
            Some(entry) if entry.group == RefGroup::Local => git::tracked_branch(repo, &entry.name),
            Some(_) => None,
            None => git::current_branch(repo).and_then(|branch| git::tracked_branch(repo, &branch)),
        };
        tracked.map(|(remote, _)| remote).or_else(|| git::default_remote(repo))
    }

    fn web_site(&self, remote: &str) -> Option<WebSite> {
        git::web_site(&self.repo_path, remote, &self.settings.layers.web_hosts)
    }

    /// The number of the pull request `hash` came with: in its own
    /// message, or in that of the merge that brought it to the main line.
    fn pull_request_of(&self, kind: WebKind, hash: &str) -> Option<u32> {
        let at = self.commit_position(hash)?;
        // Where the merges are not worked out yet, only its own message.
        let merge = (self.merge_points.as_ref()).and_then(|points| self.commits.get(*points.get(at)? as usize));
        [self.commits.get(at), merge].into_iter().flatten().find_map(|commit| match kind {
            // GitLab names it in the last line; the list has the first.
            WebKind::GitLab if commit.is_merge => {
                kind.pull_request_in(&git::get_commit_full_message(&self.repo_path, &commit.hash).ok()?)
            }
            _ => kind.pull_request_in(&commit.message),
        })
    }

    /// The section of the menus of a commit, a branch and a tag. Empty
    /// without a remote that is on a web server.
    pub(crate) fn web_entries(&self) -> Vec<ContextMenuAction> {
        let (Some(target), Some(site)) =
            (self.web_target(), self.web_remote().and_then(|remote| self.web_site(&remote)))
        else {
            return Vec::new();
        };
        let kind = site.kind;
        let mut what = Vec::new();
        match target {
            Target::Commit { hash, .. } => {
                what.push(WebWhat::Commit);
                what.extend(kind.and_then(|kind| self.pull_request_of(kind, &hash)).map(WebWhat::PullRequest));
            }
            Target::Ref(entry) if entry.group == RefGroup::Tag => what.push(WebWhat::Tag),
            Target::Ref(entry) => {
                what.push(WebWhat::Branch);
                // The main branch is where pull requests go to.
                if self.refs.as_ref().is_some_and(|refs| refs.always_pinned(&entry).is_none()) {
                    what.push(WebWhat::NewPullRequest);
                }
            }
        }
        what.push(WebWhat::Copy);
        what.into_iter().map(|what| ContextMenuAction::Web(WebEntry { what, kind })).collect()
    }

    /// The name `entry` has on `remote`, when it is there.
    fn name_on_remote(&self, entry: &git::RefEntry, remote: &str) -> Option<String> {
        let repo = &self.repo_path;
        match entry.group {
            RefGroup::Remote => git::split_remote_branch(repo, &entry.name).map(|(_, branch)| branch),
            RefGroup::Local => {
                let tracked = git::tracked_branch(repo, &entry.name).filter(|(of, _)| of == remote);
                let name = tracked.map_or_else(|| entry.name.clone(), |(_, branch)| branch);
                git::ref_hash(repo, &format!("refs/remotes/{remote}/{name}")).map(|_| name)
            }
            // Only the remote knows its tags: not there when it said so.
            RefGroup::Tag => {
                let known = self.refs.as_ref().map(|refs| refs.on_remote(entry));
                (!matches!(known, Some(OnRemote::No))).then(|| entry.name.clone())
            }
        }
    }

    /// Open the page of the entry, or copy its address.
    pub(crate) fn run_web_entry(&mut self, entry: WebEntry) {
        let (Some(target), Some(remote)) = (self.web_target(), self.web_remote()) else {
            return;
        };
        let Some(site) = self.web_site(&remote) else {
            return;
        };
        let missing = |name: &str| format!("{name} is not on {remote} yet: push it first (w).");
        // What has to be on the remote for the page to exist.
        let mut commit = None;
        let page = match (entry.what, &target) {
            (WebWhat::PullRequest(number), _) => WebPage::PullRequest(number),
            (_, Target::Commit { hash, short }) => {
                commit = Some((hash.clone(), missing(short)));
                WebPage::Commit(hash.clone())
            }
            (what, Target::Ref(on)) => {
                let Some(name) = self.name_on_remote(on, &remote) else {
                    self.status_message = Some(missing(&on.name));
                    return;
                };
                match on.group {
                    RefGroup::Tag => WebPage::Tag(name),
                    _ if what == WebWhat::NewPullRequest => WebPage::NewPullRequest(name),
                    _ => WebPage::Branch(name),
                }
            }
        };
        let Some(url) = site.address(&page) else {
            self.status_message =
                Some(format!("{}: which kind of server? Set global.web_hosts in the settings file.", site.host));
            return;
        };
        let copy = entry.what == WebWhat::Copy;
        let (repo, browser) = (self.repo_path.clone(), self.browser.clone());
        let (tx, rx) = mpsc::channel();
        self.web_job = Some(rx);
        self.status_message = Some(format!("{} {}\u{2026}", if copy { "Copying" } else { "Opening" }, shown(&url)));
        std::thread::spawn(move || {
            let done = match commit {
                // An error of git: not known, so not refused.
                Some((hash, missing)) if matches!(git::is_on_remote(&repo, &remote, &hash), Ok(false)) => {
                    WebDone::Refused(missing)
                }
                _ if copy => WebDone::Copy { url, why: None },
                _ => match browser.map(|program| open_page(&program, &url)) {
                    Some(Ok(())) => WebDone::Opened { url },
                    Some(Err(why)) => WebDone::Copy { url, why: Some(why) },
                    None => WebDone::Copy { url, why: Some("No browser here".into()) },
                },
            };
            let _ = tx.send(done);
        });
    }

    /// Once per main loop turn: say how it went, and copy the address
    /// when it is for the clipboard.
    pub(crate) fn maybe_finish_web_job(&mut self) {
        let Some(job) = self.web_job.take() else {
            return;
        };
        let done = match job.try_recv() {
            Ok(done) => done,
            Err(TryRecvError::Empty) => {
                self.web_job = Some(job);
                return;
            }
            Err(TryRecvError::Disconnected) => return,
        };
        self.status_message = Some(match done {
            WebDone::Opened { url } => format!("Opened {}", shown(&url)),
            WebDone::Refused(why) => why,
            WebDone::Copy { url, why } => {
                let why = why.map_or(String::new(), |why| format!("{why}. "));
                // Without a clipboard either, the address is there to read:
                // a server finds the commit by a part of its hash too.
                match self.write_clipboard_text(&url) {
                    true => format!("{why}Copied {url}"),
                    false => format!("{why}No clipboard: {}", cut_hash(&url, 12)),
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::git::refs::testing::commit;
    use crate::git::refs::testing::{repo, run};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::layout::Rect;
    use std::path::{Path, PathBuf};

    /// An app on the test repository, whose `origin` says it is at `url`;
    /// what is known of its branches stays.
    fn app(name: &str, url: &str) -> (App, PathBuf) {
        crate::app::layout::TEST_SCREEN.with(|area| area.set(Some(Rect::new(0, 0, 160, 40))));
        let dir = repo(name);
        run(&dir, &["remote", "set-url", "origin", url]);
        (open(&dir), dir)
    }

    fn open(dir: &Path) -> App {
        let mut app = App::new(dir.to_path_buf(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        let commits = git::load_commits(dir, app.commit_sort).unwrap();
        app.replace_commits(commits);
        app.list_state.select(Some(0));
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// The section of the menu of `.`: its name and its entries.
    fn section(app: &mut App) -> (Vec<&'static str>, Vec<String>) {
        press(app, KeyCode::Char('.'));
        let menu = app.context_menu.clone().expect("a menu");
        let web: Vec<_> = menu.actions.into_iter().filter(|action| matches!(action, ContextMenuAction::Web(_))).collect();
        let mut names: Vec<_> = web.iter().map(|action| action.section()).collect();
        names.dedup();
        (names, web.iter().map(|action| action.text(true).into_owned()).collect())
    }

    /// Run the entry of the open menu whose text starts so.
    fn choose(app: &mut App, text: &str) -> String {
        let menu = app.context_menu.as_mut().expect("a menu");
        menu.selected = menu.actions.iter().position(|action| action.text(true).starts_with(text)).expect("the entry");
        press(app, KeyCode::Enter);
        for _ in 0..500 {
            app.maybe_finish_web_job();
            if app.web_job.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        app.status_message.clone().unwrap_or_default()
    }

    /// The branches view (`b`) or the tags view with the cursor on `name`.
    #[cfg(unix)]
    fn on_ref(app: &mut App, view: char, name: &str) {
        // Pressed in its own view, `b` goes to the other list of it.
        if app.refs.is_none() || view != 'b' {
            press(app, KeyCode::Char(view));
        }
        press(app, KeyCode::Char('g'));
        for _ in 0..10 {
            if app.refs.as_ref().unwrap().selected().is_some_and(|entry| entry.name == name) {
                return;
            }
            press(app, KeyCode::Char('j'));
        }
        panic!("{name} is not in the list");
    }

    /// A program in place of the browser: it writes down each argument.
    #[cfg(unix)]
    fn stand_in(app: &mut App, dir: &Path, end: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let (program, log) = (dir.join("../browser"), dir.join("../opened"));
        std::fs::write(&program, format!("#!/bin/sh\nprintf '[%s]' \"$@\" > '{}'\n{end}\n", log.display())).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        app.browser = Some(program.display().to_string());
        log
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn the_page_of_a_commit_opens_once_the_commit_is_on_the_remote() {
        let (mut app, dir) = app("web-commit", "https://me:secret@github.com/org/repo.git");
        let log = stand_in(&mut app, &dir, "exit 0");
        let hash = git::head_commit_hash(&dir).unwrap();
        assert_eq!(section(&mut app), (vec!["on GitHub"], vec![
            "Open the commit in the browser".to_string(), "Copy the web address".into(),
        ]));
        assert_eq!(choose(&mut app, "Open the commit"), format!("Opened github.com/org/repo/commit/{}", &hash[..7]));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), format!("[https://github.com/org/repo/commit/{hash}]"));
        std::fs::remove_file(&log).unwrap();

        commit(&dir, "new.txt", "only here");
        let mut app = open(&dir);
        stand_in(&mut app, &dir, "exit 0");
        let short = git::head_commit_hash(&dir).unwrap()[..7].to_string();
        for entry in ["Open the commit", "Copy the web"] {
            section(&mut app);
            assert_eq!(choose(&mut app, entry), format!("{short} is not on origin yet: push it first (w)."));
        }
        assert!(!log.exists(), "nothing was opened");
        cleanup(&dir);
    }

    /// A message is text of others: it gives a number and nothing else.
    #[cfg(unix)]
    #[test]
    fn the_pull_request_comes_from_the_commit_or_from_its_merge() {
        let (_, dir) = app("web-pr", "git@github.com:org/repo.git");
        run(&dir, &["merge", "-q", "--no-ff", "topic", "-m", "Merge pull request #42 from org/topic"]);
        commit(&dir, "s.txt", "squashed (#43)");
        let mut app = open(&dir);
        let log = stand_in(&mut app, &dir, "exit 0");
        for (subject, number) in [("squashed (#43)", Some(43)), ("Merge pull request #42 from org/topic", Some(42)),
            ("topic two", Some(42)), ("root", None)] {
            let at = app.commits.iter().position(|commit| commit.message == subject).unwrap();
            app.select_commit_idx(at);
            let entries = section(&mut app).1;
            let text = number.map(|number| format!("Open pull request #{number} in the browser"));
            assert_eq!(entries.iter().find(|entry| entry.contains("pull request")), text.as_ref(), "{subject}");
            if let Some(text) = text {
                // Not pushed, but the number says that the page is there.
                choose(&mut app, &text);
                let url = format!("[https://github.com/org/repo/pull/{}]", number.unwrap());
                assert_eq!(std::fs::read_to_string(&log).unwrap(), url);
            } else {
                press(&mut app, KeyCode::Esc);
            }
        }
        cleanup(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn branches_and_tags_have_their_pages() {
        let (mut app, dir) = app("web-refs", "git@gitlab.com:org/repo.git");
        run(&dir, &["update-ref", "refs/remotes/origin/a;id&b#c", "main"]);
        run(&dir, &["branch", "a;id&b#c", "main"]);
        let log = stand_in(&mut app, &dir, "exit 0");
        on_ref(&mut app, 'b', "topic");
        assert_eq!(section(&mut app), (vec!["on GitLab"], vec![
            "Open the branch in the browser".to_string(), "New pull request from it, in the browser".into(),
            "Copy the web address".into(),
        ]));
        assert_eq!(choose(&mut app, "Open the branch"), "Opened gitlab.com/org/repo/-/tree/topic");
        section(&mut app);
        choose(&mut app, "New pull request");
        assert!(std::fs::read_to_string(&log).unwrap().ends_with("new?merge_request%5Bsource_branch%5D=topic]"));
        // What a shell or the browser could read as something else.
        on_ref(&mut app, 'b', "a;id&b#c");
        section(&mut app);
        choose(&mut app, "Open the branch");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "[https://gitlab.com/org/repo/-/tree/a%3Bid%26b%23c]");
        std::fs::remove_file(&log).unwrap();

        on_ref(&mut app, 'b', "main");
        assert_eq!(section(&mut app).1.len(), 2, "no pull request from the main branch");
        press(&mut app, KeyCode::Esc);
        on_ref(&mut app, 'b', "done");
        section(&mut app);
        assert_eq!(choose(&mut app, "Open the branch"), "done is not on origin yet: push it first (w).");
        assert!(!log.exists());

        on_ref(&mut app, '3', "v1");
        section(&mut app);
        assert_eq!(choose(&mut app, "Open the tag"), "Opened gitlab.com/org/repo/-/tags/v1");
        cleanup(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_browser_that_fails_leaves_the_address() {
        let (mut app, dir) = app("web-fails", "git@github.com:org/repo.git");
        stand_in(&mut app, &dir, "exit 3");
        section(&mut app);
        let said = choose(&mut app, "Open the commit");
        assert!(said.contains("could not open it. ") && said.contains("https://github.com/org/repo/commit/"), "{said}");
        app.browser = Some("/no/such/program".into());
        section(&mut app);
        assert!(choose(&mut app, "Open the commit").starts_with("/no/such/program: "));
        app.browser = None;
        section(&mut app);
        assert!(choose(&mut app, "Open the commit").starts_with("No browser here. "));
        cleanup(&dir);
    }

    #[test]
    fn an_unknown_server_is_named_and_the_setting_makes_it_known() {
        let (mut app, dir) = app("web-host", "https://git.example.com/org/repo.git");
        assert_eq!(section(&mut app).0, ["on the web"]);
        assert_eq!(
            choose(&mut app, "Open the commit"),
            "git.example.com: which kind of server? Set global.web_hosts in the settings file."
        );
        app.settings.layers.web_hosts.insert("git.example.com".into(), "gitlab".into());
        assert_eq!(section(&mut app).0, ["on GitLab"]);
        press(&mut app, KeyCode::Esc);
        // A remote that is a folder has no page.
        run(&dir, &["remote", "set-url", "origin", "../origin.git"]);
        assert!(section(&mut app).1.is_empty());
        cleanup(&dir);
    }

    #[test]
    fn only_a_whole_hash_is_cut() {
        let hash = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(shown(&format!("https://github.com/o/r/commit/{hash}")), "github.com/o/r/commit/0123456");
        assert_eq!(shown("https://github.com/o/r/tree/deadbeef"), "github.com/o/r/tree/deadbeef");
        assert_eq!(cut_hash(&format!("https://h.org/o/r/commit/{hash}"), 12), "https://h.org/o/r/commit/0123456789ab");
    }

    #[test]
    fn a_browser_needs_a_screen_of_its_own() {
        let with = |system: &str, set: &[&str]| browser_for(system, |name| set.contains(&name));
        assert_eq!(with("linux", &["DISPLAY"]).as_deref(), Some("xdg-open"));
        assert_eq!(with("linux", &["WAYLAND_DISPLAY"]).as_deref(), Some("xdg-open"));
        assert_eq!(with("linux", &[]), None);
        assert_eq!(with("linux", &["DISPLAY", "SSH_CONNECTION"]), None);
        assert_eq!(with("macos", &[]).as_deref(), Some("open"));
        assert_eq!(with("macos", &["SSH_TTY"]), None);
        assert_eq!(with("windows", &[]).as_deref(), Some("rundll32"));
        assert_eq!(with("windows", &["SSH_CONNECTION"]), None);
    }
}

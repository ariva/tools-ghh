//! Repositories view (`Mode::Repos`, key `i`): the repositories ghh was
//! used in, most recent first (`recent.rs`). Enter opens the one under
//! the cursor in this ghh, `A` adds one by its path, `x` takes one off
//! the list. Beside the list: the last commits of the repository under
//! the cursor and the changes of one of them, read and drawn by the
//! `RefsState` of the branches screen pointed at that repository's `HEAD`.
//!
//! The view only asks for the switch (`App::switch_request`); the main
//! loop closes this repository as a quit does and opens the other one.

use crate::app::App;
use crate::app::editor::line::{LineEdit, edit_line};
use crate::app::features::input_history::{Note, Offer};
use crate::app::features::ref_actions::{ChoiceAction, RefChoice, RefOp, option};
use crate::app::features::refs::{RefsFocus, RefsState};
use crate::app::models::{ConfirmAction, ContextMenuAction, Mode};
use crate::{git, recent};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Commits of the selected repository the commits pane shows.
pub(crate) const COMMITS: usize = 30;

/// How long the cursor rests on a row before its commits are read: a
/// held `j` reads the row it stops on, not every row it passes.
const REST: Duration = Duration::from_millis(120);

/// What is at the path of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoLook {
    /// The folder is gone (deleted, or a disk that is not mounted).
    Missing,
    /// What is checked out, and the URL of `origin`.
    Repo { head: String, origin: Option<String> },
}

/// One repository of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRow {
    /// Its root folder, as the file has it.
    pub path: String,
    /// The name of that folder.
    pub name: String,
    /// When it was last opened, seconds since the epoch; 0: never.
    pub opened: u64,
    /// The repository this ghh has open.
    pub current: bool,
    pub look: RepoLook,
}

/// What the "Repository switched" popup says. The name of the
/// repository switched to is `App::repo_name`.
pub struct SwitchedNotice {
    /// Folder name and root of the repository that was left.
    pub from_name: String,
    pub from_path: String,
    /// Root of the one that is open now.
    pub to_path: String,
    /// Its branch (`git::repo_glance`).
    pub branch: Option<String>,
}

/// What the Repositories view shows.
pub struct ReposState {
    /// The file the list is read from and written to.
    pub file: PathBuf,
    /// Every repository of the file, in its order.
    pub all: Vec<RepoRow>,
    /// The rows on screen: indices into `all` the filter leaves.
    pub rows: Vec<usize>,
    pub list_state: ListState,
    /// Words that must all be in the name or the path of a row.
    pub filter: String,
    /// Cursor in the filter, in characters.
    pub filter_cursor: usize,
    /// The filter is being typed.
    pub filter_input: bool,
    /// The panes beside the list: the commits of what is checked out in
    /// the repository under the cursor (`RefsState::of_head`), the
    /// changes of one of them, the pane that has the keys and `v`.
    pub side: RefsState,
    /// Path of the row `side` is about.
    pub side_for: Option<String>,
    /// When the cursor came to that row.
    pub moved_at: Instant,
}

impl ReposState {
    /// Read `file`; `current` is the root of the open repository. The
    /// error is why the file could not be read: the list is empty then.
    /// A folder that is no repository any more is not a row, and is
    /// taken out of the file; one that is gone stays (its disk may only
    /// be not mounted) and says so.
    fn read(file: PathBuf, current: Option<&Path>) -> (Self, Option<recent::Error>) {
        let (list, error) = match recent::load(&file) {
            Ok(list) => (list, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let mut all: Vec<RepoRow> = (list.into_iter())
            .filter_map(|repo| {
                let root = Path::new(&repo.path);
                let look = match (root.is_dir(), git::repo_glance(root)) {
                    (false, _) => RepoLook::Missing,
                    (true, None) => {
                        // Not written (`--no-save`, a file that cannot
                        // be): the row is left out all the same.
                        if let Err(error) = recent::remove(&file, &repo.path) {
                            tracing::warn!("list of repositories not written: {error}");
                        }
                        return None;
                    }
                    (true, Some((head, origin))) => RepoLook::Repo { head, origin },
                };
                Some(RepoRow {
                    name: (root.file_name())
                        .map_or_else(|| repo.path.clone(), |name| name.to_string_lossy().into_owned()),
                    current: current == Some(root),
                    opened: repo.opened,
                    path: repo.path,
                    look,
                })
            })
            .collect();
        // The open repository is the first row whatever the file says:
        // a repository added, another ghh or `--no-save` leave it lower
        // there. The file keeps its order.
        if let Some(at) = all.iter().position(|row| row.current) {
            all[..=at].rotate_right(1);
        }
        let mut state = Self {
            file,
            all,
            rows: Vec::new(),
            list_state: ListState::default(),
            filter: String::new(),
            filter_cursor: 0,
            filter_input: false,
            side: RefsState::empty(git::RefGroup::Local),
            side_for: None,
            moved_at: Instant::now(),
        };
        state.refresh_rows();
        (state, error)
    }

    /// Point the side panes at the repository under the cursor when it
    /// is another one than before: they are empty until `poll` reads.
    /// Focus and `v` stay.
    fn follow_cursor(&mut self) {
        let wanted = self.selected().map(|row| row.path.clone());
        if wanted == self.side_for {
            return;
        }
        let mut side = match self.selected().map(|row| &row.look) {
            Some(RepoLook::Repo { head, .. }) => RefsState::of_head(head, COMMITS),
            // No folder, no repository: nothing to read.
            _ => RefsState::empty(git::RefGroup::Local),
        };
        (side.side.focus, side.side.hidden) = (self.side.side.focus, self.side.side.hidden);
        self.side = side;
        self.side_for = wanted;
        self.moved_at = Instant::now();
    }

    /// Once per main loop turn: read the commits of the repository the
    /// cursor rests on, then the changes of the commit under the cursor
    /// of the commits pane; both on threads (`RefsState::poll`).
    pub fn poll(&mut self) {
        self.follow_cursor();
        if self.moved_at.elapsed() < REST || self.side.entries.is_empty() {
            return;
        }
        if let Some(path) = self.side_for.clone() {
            self.side.poll(Path::new(&path), false);
        }
    }

    /// What the Details pane says of `row`, as text to copy.
    fn info_text(row: &RepoRow) -> String {
        let mut lines = vec![format!("Name:   {}", row.name), format!("Path:   {}", row.path)];
        if let RepoLook::Repo { head, origin } = &row.look {
            lines.push(format!("On:     {head}"));
            lines.push(format!("Origin: {}", origin.as_deref().unwrap_or("none")));
        }
        lines.join("\n")
    }

    /// Apply the filter; the cursor stays on its repository when the
    /// filter leaves it, else it goes to the first row.
    pub(crate) fn refresh_rows(&mut self) {
        let kept = self.selected().map(|row| row.path.clone());
        let words: Vec<String> = (self.filter.split_whitespace()).map(str::to_lowercase).collect();
        self.rows = (self.all.iter().enumerate())
            .filter(|(_, row)| {
                let text = format!("{} {}", row.name, row.path).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .map(|(index, _)| index)
            .collect();
        self.list_state.select((!self.rows.is_empty()).then_some(0));
        if let Some(path) = kept {
            self.select_path(&path);
        }
    }

    /// The repository under the cursor.
    pub fn selected(&self) -> Option<&RepoRow> {
        let row = self.rows.get(self.list_state.selected()?)?;
        self.all.get(*row)
    }

    /// Move the cursor by `delta` rows, stopping at the first and last.
    pub fn select_by(&mut self, delta: isize) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let row = self.list_state.selected().unwrap_or(0);
        self.list_state.select(Some(row.saturating_add_signed(delta).min(last)));
    }

    /// Put the cursor on the row of `path`. False when no row on screen
    /// has it.
    fn select_path(&mut self, path: &str) -> bool {
        let at = self.rows.iter().position(|row| self.all[*row].path == path);
        if at.is_some() {
            self.list_state.select(at);
        }
        at.is_some()
    }
}

/// A path as it was typed: `~` is the home folder, a relative one starts
/// at `base`.
pub(crate) fn typed_path(text: &str, base: &Path) -> PathBuf {
    let home = crate::settings::home_dir;
    match text.strip_prefix('~') {
        Some("") => home().unwrap_or_else(|| base.to_path_buf()),
        Some(rest) if rest.starts_with(std::path::is_separator) => match home() {
            Some(home) => home.join(rest.trim_start_matches(std::path::is_separator)),
            None => base.join(text),
        },
        // `join` keeps an absolute path as it is.
        _ => base.join(text),
    }
}

/// Title of the add popup. `input_history.rs` and the popup's drawing
/// tell the path input by it.
pub(crate) const ADD_TITLE: &str = "Add repository";

/// What is typed, cut after its last `/` (on Windows `\` as well): the
/// folder to look in (as typed) and the start of a name in it.
pub(crate) fn split_typed(text: &str) -> (&str, &str) {
    text.split_at(text.rfind(std::path::is_separator).map_or(0, |at| at + 1))
}

/// The folders the typed path could go on with, sorted (the shortest
/// first once a part of the name is typed), each as its
/// name with `/` at the end. A name matches when it starts with the last
/// part of `text`: case as typed, and when no folder does, case ignored.
/// Folders that start with `.` only when that part does. A folder that
/// cannot be read gives none.
pub(crate) fn path_candidates(text: &str, base: &Path) -> Vec<String> {
    // Bounded: a key must not wait for a folder of 100 000 entries.
    const MOST_READ: usize = 20_000;
    const MOST: usize = 500;
    let (head, part) = split_typed(text);
    let Ok(entries) = std::fs::read_dir(typed_path(head, base)) else {
        return Vec::new();
    };
    let lower = part.to_lowercase();
    let mut names: Vec<String> = (entries.flatten().take(MOST_READ))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let wanted = name.to_lowercase().starts_with(&lower) && (part.starts_with('.') || !name.starts_with('.'));
            // A link is followed (one `stat`) only when its name matches.
            let folder = wanted
                && (entry.file_type().ok())
                    .is_some_and(|kind| kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()));
            folder.then_some(name)
        })
        .collect();
    if names.iter().any(|name| name.starts_with(part)) {
        names.retain(|name| name.starts_with(part));
    }
    names.sort();
    // The shortest first, as every row of suggestions; nothing typed of
    // the name: the folder as it is listed.
    if !part.is_empty() {
        names.sort_by_key(|name| name.chars().count());
    }
    names.truncate(MOST);
    names.into_iter().map(|name| format!("{name}/")).collect()
}

/// `text` with what all `candidates` have in common after its last `/`;
/// `None` when that adds nothing.
pub(crate) fn grown_path(text: &str, candidates: &[String]) -> Option<String> {
    let (head, part) = split_typed(text);
    let first = candidates.first()?;
    let shared = (candidates.iter())
        .map(|name| first.chars().zip(name.chars()).take_while(|(a, b)| a == b).count())
        .min()?;
    (shared > part.chars().count()).then(|| format!("{head}{}", first.chars().take(shared).collect::<String>()))
}

/// What stands under the input of the add popup for the path typed: the
/// folders it could go on with (repositories among them marked) and what
/// is at the path itself. Advice only: `add_repo` checks again on Enter.
fn path_offer(text: &str, base: &Path) -> Offer {
    let candidates = path_candidates(text, base);
    let (head, part) = split_typed(text);
    let folder = typed_path(head, base);
    // ponytail: a `.git` entry is the mark (one `stat` per candidate); a
    // bare repository is not marked. `Repository::open` if that matters.
    let repositories = (candidates.iter())
        .filter(|name| folder.join(name).join(".git").exists())
        .cloned()
        .collect();
    let path = typed_path(text, base);
    let note = if text.is_empty() {
        None
    } else if path.is_dir() {
        match git::repo_root(&path) {
            Ok(root) => {
                // The popup has 54 cells for the root: a long one keeps
                // its end, where the name of the repository is.
                let root = crate::ui::helpers::short_path(&root.to_string_lossy());
                let root = crate::ui::helpers::fit_path(&root, 52);
                Some((Note::Good, format!("Repository: {root}")))
            }
            // Folders below it are the way down to a repository.
            Err(_) if candidates.is_empty() => Some((Note::Quiet, "Not a git repository".into())),
            Err(_) => None,
        }
    } else if candidates.is_empty() {
        Some((Note::Bad, "No such folder".into()))
    } else {
        None
    };
    Offer {
        candidates,
        typed: part.to_string(),
        note,
        repositories,
        ..Default::default()
    }
}

impl App {
    /// Open the Repositories view (`i`), the cursor on the
    /// repository that is open.
    pub(crate) fn enter_repos(&mut self) {
        let current = git::repo_root(&self.repo_path).ok();
        let (mut state, error) = ReposState::read(self.repos_file.clone(), current.as_deref());
        if let Some(current) = current.as_ref() {
            state.select_path(&current.to_string_lossy());
        }
        self.status_message = match error {
            Some(error) => Some(format!(
                "The list cannot be read ({}): {error}",
                state.file.display()
            )),
            None if state.all.is_empty() => Some("No repositories yet. A adds one by its path.".into()),
            None => None,
        };
        state.side.show_side(self.side_panes.repos);
        self.repos = Some(state);
        self.nav.push(Mode::Repos);
    }

    /// Once per main loop turn while the view is open.
    pub(crate) fn maybe_poll_repos(&mut self) {
        if let Some(view) = self.repos.as_mut() {
            view.poll();
        }
    }

    /// The filter of the Repositories view is being typed: letters are
    /// text, not keys.
    pub(crate) fn repos_typing(&self) -> bool {
        matches!(self.mode(), Mode::Repos)
            && (self.repos.as_ref()).is_some_and(|view| view.filter_input || view.side.side.commit_filter_input)
    }

    /// Read the list again, keeping filter and cursor.
    fn reload_repos(&mut self) {
        let Some(old) = self.repos.take() else {
            return;
        };
        let current = git::repo_root(&self.repo_path).ok();
        let (mut state, _) = ReposState::read(old.file.clone(), current.as_deref());
        (state.filter, state.filter_cursor) = (old.filter.clone(), old.filter_cursor);
        // The panes keep their focus and `v`; what they show is read
        // again (`side_for` is not kept).
        (state.side.side.focus, state.side.side.hidden) = (old.side.side.focus, old.side.side.hidden);
        state.refresh_rows();
        let at = old.list_state.selected().unwrap_or(0);
        if !old.selected().is_some_and(|row| state.select_path(&row.path)) {
            // Its row is gone: the one that took its place.
            state.list_state.select((!state.rows.is_empty()).then(|| at.min(state.rows.len() - 1)));
        }
        self.repos = Some(state);
    }

    /// Keys of the Repositories view (they are described in `help.rs`).
    /// `true`: quit ghh.
    pub(crate) fn handle_repos(&mut self, key: KeyEvent) -> bool {
        let Some(view) = self.repos.as_mut() else {
            self.nav.reset(Mode::Normal);
            return false;
        };
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        if view.filter_input {
            match key.code {
                KeyCode::Enter | KeyCode::Down | KeyCode::Up => view.filter_input = false,
                KeyCode::Esc => {
                    view.filter_input = false;
                    view.filter.clear();
                    view.filter_cursor = 0;
                    view.refresh_rows();
                }
                _ => {
                    if edit_line(&mut view.filter, &mut view.filter_cursor, key) == LineEdit::Changed {
                        view.refresh_rows();
                    }
                }
            }
            return false;
        }
        // The same for the filter of the commits pane.
        if view.side.side.commit_filter_input {
            view.side.type_commit_filter(key);
            return false;
        }
        // The keys every view shares (digits, arrows, U, f, F).
        if self.handle_view_key(key) {
            return false;
        }
        let regions = self.repos_regions();
        let files_pct = self.splits.files_pct;
        let Some(view) = self.repos.as_mut() else {
            return false;
        };
        // The side panes are there when shown and the terminal is wide enough.
        let side = regions.filter(|(_, commits, ..)| commits.width > 0);
        if side.is_none() {
            view.side.side.focus = RefsFocus::List;
        }
        let focus = view.side.side.focus;
        let page_of = |rect| crate::app::layout::pane_page_step(rect) as isize;
        // The Files column and the patch inside the Changes pane.
        let split = side.map(|(_, _, changes, _)| crate::app::layout::files_split(changes, files_pct));
        let page = match (focus, regions) {
            (RefsFocus::List, Some((list, ..))) => page_of(list),
            (RefsFocus::Commits, Some((_, commits, ..))) => page_of(commits),
            (RefsFocus::Files, _) => split.map_or(10, |(files, _)| page_of(files)),
            (RefsFocus::Changes, _) => split.map_or(10, |(_, patch)| page_of(patch)),
            _ => 10,
        };
        // One rule in every view: the movement keys drive the pane that
        // has the focus.
        let step = |view: &mut ReposState, delta: isize| match view.side.side.focus {
            RefsFocus::List => view.select_by(delta),
            RefsFocus::Commits => view.side.select_commit_by(delta),
            RefsFocus::Files => view.side.move_file_by(delta),
            RefsFocus::Changes => view.side.scroll_changes(delta),
        };
        match key.code {
            KeyCode::Char('q') => return true,
            // Esc goes back one step at a time: the filter of the commits
            // off, the focus to the list, the filter of the list off,
            // then out of the view.
            KeyCode::Esc | KeyCode::Backspace
                if focus == RefsFocus::Commits && !view.side.side.commit_filter.is_empty() =>
            {
                view.side.side.commit_filter.clear();
                view.side.side.selected = 0;
            }
            KeyCode::Esc | KeyCode::Backspace if focus != RefsFocus::List => {
                view.side.side.focus = RefsFocus::List;
            }
            KeyCode::Esc | KeyCode::Backspace if !view.filter.is_empty() => {
                view.filter.clear();
                view.filter_cursor = 0;
                view.refresh_rows();
            }
            KeyCode::Esc | KeyCode::Backspace => self.switch_view_to(self.home_view()),
            KeyCode::Tab | KeyCode::BackTab if side.is_some() => {
                let order = [RefsFocus::List, RefsFocus::Commits, RefsFocus::Files, RefsFocus::Changes];
                let at = order.iter().position(|pane| *pane == focus).unwrap_or(0);
                // Among four panes, three forward is one back (BackTab).
                let to = if key.code == KeyCode::Tab { at + 1 } else { at + 3 };
                view.side.side.focus = order[to % 4];
            }
            KeyCode::Char('v') => {
                self.side_panes.repos = !self.side_panes.repos;
                view.side.show_side(self.side_panes.repos);
            }
            KeyCode::Down | KeyCode::Char('j') => step(view, 1),
            KeyCode::Up | KeyCode::Char('k') => step(view, -1),
            KeyCode::PageDown | KeyCode::Char('p') => step(view, page),
            KeyCode::PageUp | KeyCode::Char('P') => step(view, -page),
            KeyCode::Home | KeyCode::Char('g') => step(view, isize::MIN),
            KeyCode::End | KeyCode::Char('G') => step(view, isize::MAX),
            KeyCode::Char('/') if focus == RefsFocus::Commits => self.open_commit_filter(),
            KeyCode::Char('/') => {
                view.filter_input = true;
                view.filter_cursor = view.filter.chars().count();
                view.side.side.focus = RefsFocus::List;
            }
            KeyCode::Char('r') => {
                self.reload_repos();
                self.status_message = Some("List of repositories read again.".into());
            }
            KeyCode::Char('y') => self.run_repo_menu_action(ContextMenuAction::RepoCopyName),
            KeyCode::Enter => self.run_repo_menu_action(ContextMenuAction::RepoOpen),
            KeyCode::Char('A') => self.ask_add_repo(),
            KeyCode::Char('x') => self.run_repo_menu_action(ContextMenuAction::RepoForget),
            // The menu of the pane that has the keys, at its corner: of
            // the repository, or of the commit of the commits pane.
            KeyCode::Char('.') => match (focus, regions) {
                (RefsFocus::Commits, Some((_, commits, ..))) => {
                    self.open_pane_commit_menu(commits.x.saturating_add(1), commits.y.saturating_add(1))
                }
                (_, Some((list, ..))) => self.open_repo_menu(list.x.saturating_add(1), list.y.saturating_add(1), true),
                _ => {}
            },
            _ => {}
        }
        false
    }

    /// The menu of the repository under the cursor, at cell (`x`, `y`):
    /// what can be copied of it and, with `actions`, what the keys of
    /// the list do (the menu of the Details pane has the copies only).
    pub(crate) fn open_repo_menu(&mut self, x: u16, y: u16, actions: bool) {
        if self.repos.as_ref().and_then(|view| view.selected()).is_none() {
            self.status_message = Some("No repository selected.".into());
            return;
        }
        let mut entries = vec![
            ContextMenuAction::RepoCopyName,
            ContextMenuAction::RepoCopyPath,
            ContextMenuAction::RepoCopyBranch,
            ContextMenuAction::RepoCopyOrigin,
            ContextMenuAction::RepoCopyInfo,
        ];
        if actions {
            entries.extend([
                ContextMenuAction::RepoOpen,
                ContextMenuAction::RepoAdd,
                ContextMenuAction::RepoForget,
            ]);
        }
        self.open_context_menu(x, y, entries);
    }

    /// Run an entry of that menu on the repository under the cursor; the
    /// keys of the list that do the same come here too.
    pub(crate) fn run_repo_menu_action(&mut self, action: ContextMenuAction) {
        if action == ContextMenuAction::RepoAdd {
            return self.ask_add_repo();
        }
        let Some(row) = self.repos.as_ref().and_then(|view| view.selected()).cloned() else {
            return;
        };
        let (head, origin) = match &row.look {
            RepoLook::Repo { head, origin } => (Some(head.clone()), origin.clone()),
            _ => (None, None),
        };
        // What to copy, and what is missing when there is nothing.
        let (text, what) = match action {
            ContextMenuAction::RepoOpen => return self.open_listed_repo(&row),
            ContextMenuAction::RepoForget => {
                self.nav.push(Mode::Confirm(
                    ConfirmAction::RefOp {
                        op: RefOp::ForgetRepo { path: row.path.clone() },
                        lines: vec![
                            format!("Take {} off the list?", row.name),
                            row.path,
                            "The repository itself is not touched.".into(),
                        ],
                        danger: false,
                    },
                    true,
                ));
                return;
            }
            ContextMenuAction::RepoCopyName => (Some(row.name.clone()), "name"),
            ContextMenuAction::RepoCopyPath => (Some(row.path.clone()), "path"),
            ContextMenuAction::RepoCopyBranch => (head, "branch"),
            ContextMenuAction::RepoCopyOrigin => (origin, "origin"),
            ContextMenuAction::RepoCopyInfo => (Some(ReposState::info_text(&row)), "details"),
            _ => return,
        };
        self.status_message = Some(match text {
            None => format!("This repository has no {what} to copy."),
            Some(text) => match self.write_clipboard_text(&text) {
                // All of the details is several lines: named, not shown.
                true if action == ContextMenuAction::RepoCopyInfo => format!("Copied the details of {}.", row.name),
                true => format!("Copied: {text}"),
                false => "Clipboard unavailable.".into(),
            },
        });
    }

    /// Enter on a row: open that repository, or say why not.
    fn open_listed_repo(&mut self, row: &RepoRow) {
        match row.look {
            RepoLook::Missing => {
                self.status_message =
                    Some(format!("No such folder: {}. x takes it off the list.", row.path));
            }
            _ => self.request_switch(Path::new(&row.path)),
        }
    }

    /// Why no other repository can be opened now, for the status line;
    /// `None` when one can. A running job would be cut by the switch. A
    /// push is not over when its command ended: its question (push, or
    /// force-push after git refused) is part of it, and a switch would
    /// drop the question with the `App`. The question can be under the
    /// menu of the list, whose keys come first (`input::dispatch`).
    pub(crate) fn switch_blocked(&self) -> Option<String> {
        let still = |job: &str| format!("Still working: {job}. Try again when it is done.");
        if let Some(job) = &self.staging_job {
            return Some(still(&job.doing()));
        }
        if let Some(job) = &self.net_job {
            return Some(match job.push_target() {
                Some(to) => format!("Push to {to} in progress. Try again when it is done."),
                None => still(&job.label),
            });
        }
        let asked = self.nav.modes().find_map(|mode| match mode {
            Mode::Confirm(ConfirmAction::RefOp { op: RefOp::Push(what), .. }, _) => Some(what.target()),
            Mode::Confirm(ConfirmAction::RefOp { op: RefOp::ForcePush { remote, label, .. }, .. }, _) => {
                Some(format!("{remote}/{label}"))
            }
            _ => None,
        })?;
        Some(format!("Push to {asked} waits for your answer. Answer it, then switch."))
    }

    /// Ask the main loop to open the repository `path` is in, in place
    /// of this one. Refused, with the reason on the status line, when it
    /// is no repository or while the switch is blocked (`switch_blocked`).
    /// The repository that is open already: back to its commit list.
    pub(crate) fn request_switch(&mut self, path: &Path) {
        // Checked before anything is closed: a switch that cannot end in
        // an open repository must not start.
        let Ok(root) = git::repo_root(path) else {
            self.status_message = Some(format!("Not a git repository: {}.", path.display()));
            return;
        };
        if git::repo_root(&self.repo_path).is_ok_and(|current| current == root) {
            self.switch_view_to(1);
            return;
        }
        if let Some(why) = self.switch_blocked() {
            self.status_message = Some(why);
            return;
        }
        // The session is saved as a quit saves it, so the question of a
        // quit comes first when another ghh saved one meanwhile.
        if self.ask_about_session_conflict(Some(root.clone())) {
            return;
        }
        self.switch_to(root);
    }

    /// The switch is decided: the main loop takes the request before
    /// the next frame. The view stays as it is, so the session of this
    /// repository is saved with the list of repositories on screen and
    /// coming back to it starts there, as with every other view.
    pub(crate) fn switch_to(&mut self, root: PathBuf) {
        self.switch_request = Some(root);
    }

    /// `A`: the popup that takes the path of a repository to add. The
    /// input starts with the folder the open repository is in: its
    /// neighbours are suggested at once.
    fn ask_add_repo(&mut self) {
        let parent = self.repo_path.parent().unwrap_or(Path::new("/")).to_string_lossy();
        let start = crate::ui::helpers::short_path(&parent);
        let start = format!("{}{}", start.trim_end_matches(std::path::is_separator), std::path::MAIN_SEPARATOR);
        self.open_choice(RefChoice {
            title: ADD_TITLE.into(),
            lines: vec![
                "A folder of the repository; ~ is the home folder, a path".into(),
                "that is not absolute starts at the repository that is open.".into(),
            ],
            input: Some(("Path".into(), start)),
            cursor: 0,
            error: None,
            warn_first: false,
            options: vec![
                option("Add and open", ChoiceAction::AddRepo { open: true }),
                option("Add only", ChoiceAction::AddRepo { open: false }),
                option("Cancel", ChoiceAction::Cancel),
            ],
            selected: 0,
        });
        // The folder may have changed since the popup was open last.
        self.add_offer = None;
        self.refresh_path_offer();
    }

    /// The path in the add popup changed: find again what stands under
    /// it. Once per change, not per frame: it reads a folder and looks
    /// for a repository.
    pub(crate) fn refresh_path_offer(&mut self) {
        let text = (self.ref_choice.as_ref())
            .filter(|choice| choice.title == ADD_TITLE)
            .and_then(|choice| Some(choice.input.as_ref()?.1.clone()));
        match text {
            None => self.add_offer = None,
            Some(text) if self.add_offer.as_ref().is_some_and(|(typed, _)| *typed == text) => {}
            Some(text) => {
                let offer = path_offer(&text, &self.repo_path);
                self.add_offer = Some((text, offer));
            }
        }
    }

    /// `Tab` in the add popup, as a shell completes a path: the input
    /// grows to what its candidates share, the whole name and `/` when
    /// there is one. `Some(false)`: nothing to grow, the key is the
    /// popup's. `None`: another popup.
    pub(crate) fn complete_path(&mut self) -> Option<bool> {
        self.refresh_path_offer();
        let (text, offer) = self.add_offer.as_ref()?;
        let Some(grown) = grown_path(text, &offer.candidates) else {
            return Some(false);
        };
        if let Some(choice) = self.ref_choice.as_mut()
            && let Some((_, input)) = choice.input.as_mut()
        {
            *input = grown;
            choice.cursor = input.chars().count();
            choice.error = None;
        }
        self.refresh_path_offer();
        Some(true)
    }

    /// The path typed into the add popup. The repository it is in goes
    /// on top of the list, under the open one (one that is listed keeps
    /// its place) and gets the cursor. Returns its root; the error is
    /// the reason shown under the input.
    pub(crate) fn add_repo(&mut self, text: &str) -> Result<PathBuf, String> {
        if text.is_empty() {
            return Err("Type the path of a repository.".into());
        }
        // The reasons name what was typed: the popup has no room for the
        // whole path, and the input above shows it.
        let path = typed_path(text, &self.repo_path);
        if !path.is_dir() {
            return Err(format!("No such folder: {text}"));
        }
        let root = git::repo_root(&path).map_err(|_| format!("Not a git repository: {text}"))?;
        let listed = root.to_string_lossy().into_owned();
        let file = self.repos_file.clone();
        let known = (self.repos.as_ref()).is_some_and(|view| view.all.iter().any(|row| row.path == listed));
        if !known {
            recent::put_on_top(&file, &listed, 0).map_err(|error| format!("The list cannot be written: {error}"))?;
            self.reload_repos();
        }
        if let Some(view) = self.repos.as_mut() {
            // A filter would hide the row the cursor goes to.
            view.filter.clear();
            view.filter_cursor = 0;
            view.refresh_rows();
            view.select_path(&listed);
        }
        self.status_message = Some(match known {
            true => format!("{listed} is in the list already."),
            false => format!("Added {listed}."),
        });
        Ok(root)
    }

    /// `x`, answered Yes: the row is taken off the list.
    pub(crate) fn forget_repo(&mut self, path: &str) {
        let file = self.repos_file.clone();
        self.status_message = Some(match recent::remove(&file, path) {
            Ok(()) => format!("Taken off the list: {path}"),
            Err(error) => format!("The list cannot be written: {error}"),
        });
        self.reload_repos();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::repo;

    /// Two repositories and a ghh on the first, its list in a scratch
    /// file that names both, the first on top.
    fn app(name: &str) -> (App, PathBuf, PathBuf) {
        let (one, two) = (repo(&format!("{name}-one")), repo(&format!("{name}-two")));
        let (one, two) = (git::real_path(&one).unwrap(), git::real_path(&two).unwrap());
        let mut app = App::new(one.clone(), false);
        app.initial_history_loader_rx = None;
        app.history_loading = false;
        app.repos_file = one.parent().unwrap().join("ghh-repos.json");
        recent::put_on_top(&app.repos_file, two.to_str().unwrap(), 100).unwrap();
        recent::put_on_top(&app.repos_file, one.to_str().unwrap(), 200).unwrap();
        (app, one, two)
    }

    fn cleanup(dirs: &[&Path]) {
        for dir in dirs {
            let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        }
    }

    fn press(app: &mut App, code: KeyCode) -> bool {
        app.process_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    fn status(app: &App) -> &str {
        app.status_message.as_deref().unwrap_or("")
    }

    /// Paths of the rows on screen, top to bottom.
    fn listed(app: &App) -> Vec<String> {
        let view = app.repos.as_ref().unwrap();
        view.rows.iter().map(|row| view.all[*row].path.clone()).collect()
    }

    fn selected(app: &App) -> String {
        app.repos.as_ref().unwrap().selected().unwrap().path.clone()
    }

    /// The open repository is the first row also when the file has it
    /// lower; the others keep the order of the file, which is not
    /// written.
    #[test]
    fn the_open_repository_is_the_first_row() {
        let (mut app, one, two) = app("repos-current-first");
        recent::put_on_top(&app.repos_file, "/no/such/ghh-folder", 300).unwrap();
        recent::put_on_top(&app.repos_file, two.to_str().unwrap(), 400).unwrap();
        let file = std::fs::read_to_string(&app.repos_file).unwrap();
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(listed(&app), [one.to_str().unwrap(), two.to_str().unwrap(), "/no/such/ghh-folder"]);
        assert_eq!(selected(&app), one.to_str().unwrap());
        assert_eq!(std::fs::read_to_string(&app.repos_file).unwrap(), file);
        cleanup(&[&one, &two]);
    }

    /// `i` opens the list with the cursor on the repository
    /// that is open; Enter on another one asks the main loop for it and
    /// stays in the view (the session is saved with it), Enter on the
    /// open one only goes back.
    #[test]
    fn enter_asks_for_the_switch_and_the_open_one_only_goes_back() {
        let (mut app, one, two) = app("repos-open");
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(app.current_view(), Some(9));
        assert_eq!(listed(&app), [one.to_str().unwrap(), two.to_str().unwrap()]);
        assert_eq!(selected(&app), one.to_str().unwrap());
        let row = app.repos.as_ref().unwrap().selected().unwrap().clone();
        assert!(row.current && row.name == "work" && row.opened == 200);
        assert!(matches!(&row.look, RepoLook::Repo { head, origin } if head == "main" && origin.is_some()));

        press(&mut app, KeyCode::Enter);
        assert_eq!((app.current_view(), app.switch_request.clone()), (Some(1), None));

        press(&mut app, KeyCode::Char('i'));
        assert_eq!(app.current_view(), Some(9), "i");
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.switch_request.as_deref(), Some(two.as_path()));
        // Not left: this view is what the session is saved with.
        assert_eq!(app.base_view(), 9);
        cleanup(&[&one, &two]);
    }

    /// Polls until the commits pane of the view shows what `ready` wants.
    fn wait_for(app: &mut App, ready: impl Fn(&ReposState) -> bool) {
        let started = Instant::now();
        loop {
            app.maybe_poll_repos();
            if ready(app.repos.as_ref().unwrap()) {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "the panes were not read");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Beside the list: the last commits of what is checked out in the
    /// repository under the cursor, then the changes of the commit under
    /// the cursor of that pane. Tab moves the keys through the panes,
    /// Esc gives them back to the list before it leaves the view.
    #[test]
    fn the_panes_show_the_repository_under_the_cursor_and_take_the_keys() {
        use crate::app::features::commit_list::testing::set_screen;
        let (mut app, one, two) = app("repos-panes");
        set_screen(160, 40);
        crate::git::refs::testing::run(&two, &["commit", "-q", "--allow-empty", "-m", "only in two"]);
        press(&mut app, KeyCode::Char('i'));
        // Nothing is read before the cursor rests on the row.
        app.maybe_poll_repos();
        assert!(app.repos.as_ref().unwrap().side.preview.is_empty());
        wait_for(&mut app, |view| !view.side.preview.is_empty() && view.side.changes_shown());
        let view = app.repos.as_ref().unwrap();
        assert_eq!(view.side_for.as_deref(), one.to_str());
        assert!(view.side.preview.len() <= COMMITS);
        assert!(view.side.preview.iter().all(|commit| commit.subject != "only in two"));
        assert!(!view.side.side.changes.is_empty());

        // Another row: its commits, not those of the row before.
        press(&mut app, KeyCode::Char('j'));
        app.maybe_poll_repos();
        assert!(app.repos.as_ref().unwrap().side.preview.is_empty(), "not the commits of the first one");
        wait_for(&mut app, |view| !view.side.preview.is_empty());
        let view = app.repos.as_ref().unwrap();
        assert_eq!(view.side_for.as_deref(), two.to_str());
        assert_eq!(view.side.preview[0].subject, "only in two");

        // Tab: the commits pane has the keys, the list keeps its row.
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('j'));
        let view = app.repos.as_ref().unwrap();
        assert_eq!((view.side.side.focus, view.side.side.selected), (RefsFocus::Commits, 1));
        assert_eq!(selected(&app), two.to_str().unwrap());
        assert_eq!(app.hint_pane(9), crate::app::models::HintPane::Commits);
        press(&mut app, KeyCode::BackTab);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.repos.as_ref().unwrap().side.side.focus, RefsFocus::Changes);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.repos.as_ref().unwrap().side.side.focus, RefsFocus::List);
        assert_eq!(app.current_view(), Some(9), "the first Esc only gives the keys back");

        // `v` hides the panes, in this view only, and the list keeps the keys.
        press(&mut app, KeyCode::Char('v'));
        assert!(!app.side_panes.repos && app.side_panes.local);
        assert_eq!(app.repos_regions().unwrap().1.width, 0);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.repos.as_ref().unwrap().side.side.focus, RefsFocus::List);
        press(&mut app, KeyCode::Char('v'));
        assert!(app.repos_regions().unwrap().1.width > 0);
        // Too narrow for them: the same.
        set_screen(90, 40);
        assert_eq!(app.repos_regions().unwrap().1.width, 0);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.current_view(), Some(1));
        cleanup(&[&one, &two]);
    }

    /// `.` opens the menu of the pane that has the keys: of the
    /// repository (what to copy, then what the keys of the list do), or
    /// of the commit (the two copies and the filter of the pane; no
    /// cherry-pick of a commit of another repository). The right button does the same where it is
    /// pressed, and on the Details pane offers the copies only.
    #[test]
    fn the_menus_copy_what_the_panes_show() {
        use crate::app::features::commit_list::testing::set_screen;
        use ContextMenuAction::*;
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let (mut app, one, two) = app("repos-menus");
        set_screen(160, 40);
        press(&mut app, KeyCode::Char('i'));
        let copied = |app: &App, text: &str| {
            let said = status(app);
            // Without a display nothing is copied; the menus of the
            // repository and of the commit say so in two wordings.
            let unavailable = ["Clipboard unavailable.", "Clipboard copy unavailable."];
            assert!(said == format!("Copied: {text}") || unavailable.contains(&said), "{said}");
        };
        let copies = [RepoCopyName, RepoCopyPath, RepoCopyBranch, RepoCopyOrigin, RepoCopyInfo];

        press(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.clone().expect("the menu of the repository");
        assert_eq!(menu.actions, [&copies[..], &[RepoOpen, RepoAdd, RepoForget]].concat());
        // 2: the path.
        press(&mut app, KeyCode::Char('2'));
        assert!(app.context_menu.is_none());
        copied(&app, one.to_str().unwrap());
        press(&mut app, KeyCode::Char('y'));
        copied(&app, "work");
        // The last entry is `x`: it asks.
        press(&mut app, KeyCode::Char('.'));
        press(&mut app, KeyCode::Char('8'));
        assert!(matches!(app.mode(), Mode::Confirm(..)));
        press(&mut app, KeyCode::Esc);

        // The commits pane: no commit before they are read, then the copies.
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('.'));
        assert!(app.context_menu.is_none());
        assert_eq!(status(&app), "No commit selected.");
        wait_for(&mut app, |view| !view.side.preview.is_empty());
        press(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.clone().expect("the menu of the commit");
        // No cherry-pick: the commit is of another repository.
        assert_eq!(menu.actions, [PaneCommitCopyHash, PaneCommitCopySubject, PaneCommitFilter]);
        press(&mut app, KeyCode::Char('1'));
        let hash = app.repos.as_ref().unwrap().side.preview[0].hash.clone();
        assert_eq!(hash.len(), 40);
        copied(&app, &hash);

        // The right button: on the second row it selects it first.
        let (list, commits, _, details) = app.repos_regions().unwrap();
        let right = |app: &mut App, column: u16, row: u16| {
            app.context_menu = None;
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Right),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
            app.context_menu.as_ref().map(|menu| menu.actions.clone())
        };
        assert_eq!(right(&mut app, list.x + 5, list.y + 2).map(|actions| actions.len()), Some(8));
        assert_eq!(selected(&app), two.to_str().unwrap());
        assert_eq!(app.repos.as_ref().unwrap().side.side.focus, RefsFocus::List);
        assert_eq!(right(&mut app, list.x + 5, list.y + 9), None, "under the last row");
        assert_eq!(right(&mut app, details.x + 5, details.y + 1), Some(copies.to_vec()));
        wait_for(&mut app, |view| !view.side.preview.is_empty());
        assert_eq!(
            right(&mut app, commits.x + 5, commits.y + 1),
            Some(vec![PaneCommitCopyHash, PaneCommitCopySubject, PaneCommitFilter])
        );
        assert_eq!(app.repos.as_ref().unwrap().side.side.focus, RefsFocus::Commits);
        cleanup(&[&one, &two]);
    }

    /// What the panes of the branches views can do, these can: every
    /// border is dragged and kept in sizes of this view, `/` filters the
    /// commits, searches the files and the changes, and the menu of a
    /// file gives its path in the repository under the cursor.
    #[test]
    fn the_panes_are_resized_filtered_and_searched_as_in_the_branches_views() {
        use crate::app::features::commit_list::testing::set_screen;
        use ContextMenuAction::*;
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let (mut app, one, two) = app("repos-parity");
        set_screen(160, 40);
        crate::git::refs::testing::commit(&two, "two.txt", "only in two");
        press(&mut app, KeyCode::Char('i'));
        press(&mut app, KeyCode::Char('j'));
        wait_for(&mut app, |view| !view.side.preview.is_empty() && view.side.changes_shown());

        // The four borders.
        let mouse = |app: &mut App, kind: MouseEventKind, column: u16, row: u16| {
            app.handle_mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE });
        };
        let drag = |app: &mut App, from: (u16, u16), to: (u16, u16)| {
            mouse(app, MouseEventKind::Down(MouseButton::Left), from.0, from.1);
            mouse(app, MouseEventKind::Drag(MouseButton::Left), to.0, to.1);
            mouse(app, MouseEventKind::Up(MouseButton::Left), to.0, to.1);
        };
        let before = app.splits;
        let (list, commits, changes, details) = app.repos_regions().unwrap();
        drag(&mut app, (commits.x, list.y + 3), (64, list.y + 3));
        assert_eq!(app.splits.repos.list_pct, 40);
        let (_, commits, changes_now, _) = app.repos_regions().unwrap();
        assert_eq!((commits.x, changes_now.y), (64, changes.y));
        drag(&mut app, (commits.x + 5, changes.y), (commits.x + 5, changes.y + 4));
        assert!(app.splits.repos.top_pct > before.repos.top_pct);
        drag(&mut app, (10, details.y), (10, details.y - 2));
        assert_eq!(app.splits.repos.details_height, before.repos.details_height + 2);
        let (files, _) = app.files_patch_regions().unwrap();
        drag(&mut app, (files.right(), files.y + 2), (files.right() + 6, files.y + 2));
        assert!(app.splits.files_pct > before.files_pct);
        // Sizes of this view only.
        assert_eq!((app.splits.refs, app.splits.list_pct), (before.refs, before.list_pct));

        // `/` on the commits: only those that match, of the whole history.
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "only q");
        assert!(app.repos_typing(), "q is text");
        wait_for(&mut app, |view| view.side.preview.is_empty() && !view.side.preview_reading());
        for _ in 0..2 {
            press(&mut app, KeyCode::Backspace);
        }
        press(&mut app, KeyCode::Enter);
        wait_for(&mut app, |view| view.side.preview.len() == 1);
        assert_eq!(app.repos.as_ref().unwrap().side.preview[0].subject, "only in two");
        press(&mut app, KeyCode::Esc);
        let view = app.repos.as_ref().unwrap();
        assert!(view.side.side.commit_filter.is_empty() && view.side.side.focus == RefsFocus::Commits);
        wait_for(&mut app, |view| view.side.preview.len() > 1 && view.side.changes_shown());

        // The file of that commit: its menu knows the other repository.
        press(&mut app, KeyCode::Tab);
        assert!(app.files_pane_focused());
        press(&mut app, KeyCode::Char('.'));
        let menu = app.context_menu.clone().expect("the menu of the file");
        assert!(menu.actions.starts_with(&[CopyFilePath, CopyFileFullPath, CopyFileName]), "{:?}", menu.actions);
        assert!(!menu.actions.contains(&FindFileInHistory), "the history of the open repository");
        assert!(menu.actions.contains(&OpenInEditor), "the file is in the folder of the other one");
        press(&mut app, KeyCode::Char('2'));
        let said = status(&app).to_string();
        let full = format!("Copied: {}", two.join("two.txt").display());
        assert_eq!(said, full);

        // `/` there and on the changes: the find bars of every view.
        press(&mut app, KeyCode::Char('/'));
        assert!(app.file_find_typing());
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Char('/'));
        assert!(app.diff_find_typing());
        type_text(&mut app, "two");
        press(&mut app, KeyCode::Enter);
        assert!(!app.diff_look.find.text.is_empty() && app.current_view() == Some(9));
        cleanup(&[&one, &two]);
    }

    /// The filter takes words of name and path, and letters are text
    /// while it is typed; a row whose folder is gone says so and is not
    /// opened; `x` asks, then takes the row off the list and the file.
    #[test]
    fn filter_missing_rows_and_taking_a_row_off() {
        let (mut app, one, two) = app("repos-rows");
        recent::put_on_top(&app.repos_file, "/no/such/ghh-folder", 300).unwrap();
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(listed(&app).len(), 3);

        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "rows-two q");
        assert!(app.repos_typing() && listed(&app).is_empty(), "q is text, and matches nothing");
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Enter);
        assert_eq!(listed(&app), [two.to_str().unwrap()]);
        press(&mut app, KeyCode::Esc);
        assert_eq!((listed(&app).len(), app.current_view()), (3, Some(9)), "Esc clears the filter first");

        // Newest in the file, under the open repository.
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(selected(&app), "/no/such/ghh-folder");
        assert_eq!(app.repos.as_ref().unwrap().selected().unwrap().look, RepoLook::Missing);
        press(&mut app, KeyCode::Enter);
        assert_eq!(status(&app), "No such folder: /no/such/ghh-folder. x takes it off the list.");
        assert!(app.switch_request.is_none() && app.current_view() == Some(9));

        press(&mut app, KeyCode::Char('x'));
        assert!(matches!(app.mode(), Mode::Confirm(ConfirmAction::RefOp { danger: false, .. }, true)));
        press(&mut app, KeyCode::Enter);
        assert_eq!(listed(&app), [one.to_str().unwrap(), two.to_str().unwrap()]);
        assert_eq!(recent::load(&app.repos_file).unwrap().len(), 2);
        assert_eq!(selected(&app), two.to_str().unwrap(), "the row that took its place");
        cleanup(&[&one, &two]);
    }

    /// A listed folder that is no repository any more (its `.git` is
    /// gone) is no row and leaves the file; one that is gone stays.
    #[test]
    fn a_folder_that_is_no_repository_any_more_leaves_the_list() {
        let (mut app, one, two) = app("repos-norepo");
        recent::put_on_top(&app.repos_file, "/no/such/ghh-folder", 300).unwrap();
        std::fs::remove_dir_all(two.join(".git")).unwrap();
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(listed(&app), [one.to_str().unwrap(), "/no/such/ghh-folder"]);
        let on_file: Vec<String> =
            recent::load(&app.repos_file).unwrap().into_iter().map(|repo| repo.path).collect();
        assert_eq!(on_file, ["/no/such/ghh-folder", one.to_str().unwrap()]);
        cleanup(&[&one, &two]);
    }

    /// `A`: a path that is no folder or no repository is refused in the
    /// popup; a subfolder adds the root of its repository, under the
    /// open one and with the cursor; one that is listed only gets the cursor; "Add
    /// and open" asks for the switch.
    #[test]
    fn a_repository_is_added_by_a_path_inside_it() {
        let (mut app, one, two) = app("repos-add");
        let three = git::real_path(&repo("repos-add-three")).unwrap();
        std::fs::create_dir_all(three.join("src/deep")).unwrap();
        let error = |app: &App| app.ref_choice.as_ref().unwrap().error.clone().unwrap_or_default();
        let add = |app: &mut App, path: &str, answer: usize| {
            press(app, KeyCode::Char('A'));
            // Over the folder the input starts with.
            app.process_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            type_text(app, path);
            for _ in 0..answer {
                press(app, KeyCode::Down);
            }
            press(app, KeyCode::Enter);
        };
        press(&mut app, KeyCode::Char('i'));

        add(&mut app, "/no/such/ghh-folder", 1);
        assert_eq!(error(&app), "No such folder: /no/such/ghh-folder");
        press(&mut app, KeyCode::Esc);
        add(&mut app, three.parent().unwrap().to_str().unwrap(), 1);
        assert!(error(&app).starts_with("Not a git repository: "), "{}", error(&app));
        press(&mut app, KeyCode::Esc);

        // "Add only", a folder inside the repository.
        add(&mut app, three.join("src/deep").to_str().unwrap(), 1);
        assert!(app.ref_choice.is_none() && app.switch_request.is_none());
        assert_eq!(listed(&app)[..2], [one.to_str().unwrap(), three.to_str().unwrap()]);
        assert_eq!(selected(&app), three.to_str().unwrap());
        assert_eq!(app.repos.as_ref().unwrap().selected().unwrap().opened, 0);
        assert_eq!(status(&app), format!("Added {}.", three.display()));

        // Listed already, by a path relative to the open repository.
        add(&mut app, "../../", 1);
        assert!(error(&app).starts_with("Not a git repository"), "above the repository: {}", error(&app));
        press(&mut app, KeyCode::Esc);
        add(&mut app, two.to_str().unwrap(), 1);
        assert_eq!(listed(&app).len(), 3);
        assert_eq!(selected(&app), two.to_str().unwrap());
        assert!(status(&app).ends_with("is in the list already."));

        // "Add and open" is the first answer.
        add(&mut app, three.to_str().unwrap(), 0);
        assert_eq!(app.switch_request.as_deref(), Some(three.as_path()));
        assert_eq!(app.current_view(), Some(9));
        cleanup(&[&one, &two, &three]);
    }

    /// While a fetch runs the switch is refused; when another ghh saved
    /// a session meanwhile the question of a quit is asked for the
    /// switch, and its answer goes on with it.
    #[test]
    fn a_switch_waits_for_a_running_job_and_asks_about_another_session() {
        use crate::app::features::session::Session;
        let (mut app, one, two) = app("repos-busy");
        app.begin_session(false, false);
        app.fetch_remotes();
        assert!(app.net_job.is_some());
        app.request_switch(&two);
        assert_eq!(status(&app), "Still working: Fetching all remotes. Try again when it is done.");
        assert!(app.switch_request.is_none());
        app.net_job = None;

        // Another ghh on the same repository saves its session.
        let mut other = App::new(one.clone(), false);
        other.begin_session(false, false);
        other.save_session_guarded();
        assert!(Session::load(&one).is_some());

        press(&mut app, KeyCode::Char('i'));
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Enter);
        let choice = app.ref_choice.clone().expect("the question");
        assert_eq!(choice.title, "Switch");
        assert!(choice.options[0].label.starts_with("Switch, keep the other session"));
        assert!(choice.options[2].label.ends_with("(stay in this repository)"));
        assert!(app.switch_request.is_none());
        // Cancel: nothing is switched, and a later q is a quit again.
        press(&mut app, KeyCode::Esc);
        assert!(!press(&mut app, KeyCode::Char('q')));
        assert_eq!(app.ref_choice.as_ref().map(|choice| choice.title.as_str()), Some("Quit"));
        assert!(app.switch_pending.is_none());
        press(&mut app, KeyCode::Esc);

        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.switch_request.as_deref(), Some(two.as_path()));
        assert!(!app.quit_now && app.repos.is_some());
        cleanup(&[&one, &two]);
    }

    /// A push holds the switch until it is over: while its command runs,
    /// and while its question is open, also under the menu of the list
    /// (the menu was open when the question came). Answered No, the
    /// switch works again.
    #[test]
    fn a_switch_waits_for_a_push_and_its_question() {
        use crate::app::features::remote_actions::{NetDone, PushWhat};
        let (mut app, one, two) = app("repos-push");
        let what = PushWhat::Branch {
            remote: "origin".into(),
            local: "work".into(),
            remote_branch: "main".into(),
            set_upstream: false,
        };
        press(&mut app, KeyCode::Char('i'));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.switch_blocked(), None);

        app.start_net_job("Pushing work to origin".into(), NetDone::Pushed(what.clone(), Default::default()), |_| {
            Ok(String::new())
        });
        press(&mut app, KeyCode::Enter);
        assert_eq!(status(&app), "Push to origin/main in progress. Try again when it is done.");
        assert!(app.switch_request.is_none());
        app.net_job = None;

        // The menu is open when the question comes: its keys come first.
        press(&mut app, KeyCode::Char('.'));
        app.nav.push(Mode::Confirm(
            ConfirmAction::RefOp {
                op: RefOp::Push(what),
                lines: vec!["Push work to origin/main?".into()],
                danger: false,
            },
            true,
        ));
        let menu = app.context_menu.as_mut().expect("the menu of the repository");
        menu.selected = menu.actions.iter().position(|action| *action == ContextMenuAction::RepoOpen).unwrap();
        press(&mut app, KeyCode::Enter);
        assert_eq!(status(&app), "Push to origin/main waits for your answer. Answer it, then switch.");
        assert!(app.switch_request.is_none() && app.context_menu.is_none());
        assert!(matches!(app.mode(), Mode::Confirm(..)), "the question is still asked");

        // No: nothing is pushed, and the switch is free again.
        press(&mut app, KeyCode::Esc);
        assert!(matches!(app.mode(), Mode::Repos));
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.switch_request.as_deref(), Some(two.as_path()));
        cleanup(&[&one, &two]);
    }

    /// A scratch tree: `Alpha/`, `alpine/`, `beta/`, `.hidden/`, a file
    /// `alfile`, a link `allink` to `beta/`, and a repository `gitty/`.
    fn tree(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ghh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["Alpha", "alpine/sub", "beta", ".hidden", "gitty/src"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        std::fs::write(dir.join("alfile"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("beta"), dir.join("allink")).unwrap();
        // A link needs a right on Windows that not every user has: a
        // folder of that name, so the tests find the same names.
        #[cfg(not(unix))]
        std::fs::create_dir(dir.join("allink")).unwrap();
        git2::Repository::init(dir.join("gitty")).unwrap();
        git::real_path(&dir).unwrap()
    }

    /// Folders only (a link to one too), by the start of the name: case
    /// as typed, case ignored when nothing matches; hidden ones on a `.`.
    #[test]
    fn folders_are_candidates_for_the_typed_path() {
        let dir = tree("path-candidates");
        let found = |text: &str| path_candidates(text, &dir);
        assert_eq!(found(""), ["Alpha/", "allink/", "alpine/", "beta/", "gitty/"]);
        assert_eq!(found("al"), ["allink/", "alpine/"], "the file alfile is none; Alpha is another case");
        assert_eq!(found("Al"), ["Alpha/"]);
        assert_eq!(found("ALP"), ["Alpha/", "alpine/"], "nothing as typed: case ignored");
        assert_eq!(found("."), [".hidden/"]);
        assert_eq!(found("alpine/"), ["sub/"], "relative: starts at the base");
        assert_eq!(found(&format!("{}/be", dir.display())), ["beta/"], "absolute");
        assert!(found("zz").is_empty());
        assert!(found("no-such-folder/").is_empty(), "cannot be read: none");
        assert!(found("alfile/").is_empty());
        if let Some(home) = crate::settings::home_dir().filter(|home| home.is_dir()) {
            assert_eq!(path_candidates("~/", &dir), path_candidates(&format!("{}/", home.display()), &dir));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The row under the input, by what the typed path is.
    #[test]
    fn the_typed_path_is_checked_while_it_is_typed() {
        let dir = tree("path-offer");
        let note = |text: &str| path_offer(text, &dir).note;
        assert_eq!(note(""), None, "nothing typed: suggestions only");
        // As the row shows it: the real path (the temp folder is behind a
        // link on macOS), cut when it is longer than the popup has room.
        let root = git::real_path(&dir.join("gitty")).unwrap();
        let root = crate::ui::helpers::fit_path(&crate::ui::helpers::short_path(root.to_str().unwrap()), 52);
        assert_eq!(note("gitty"), Some((Note::Good, format!("Repository: {root}"))));
        assert_eq!(note("gitty/src/"), Some((Note::Good, format!("Repository: {root}"))), "inside: its root");
        assert_eq!(note("alpine/"), None, "no repository, folders below: they are suggested");
        assert_eq!(path_offer("alpine/", &dir).candidates, ["sub/"]);
        assert_eq!(note("beta/"), Some((Note::Quiet, "Not a git repository".into())));
        assert_eq!(note("al"), None, "no folder, but the start of two");
        assert_eq!(note("zz"), Some((Note::Bad, "No such folder".into())));
        // Repositories among the suggestions are marked; the typed part
        // is what is picked out in them.
        let offer = path_offer("", &dir);
        assert_eq!(offer.repositories, ["gitty/"]);
        assert_eq!(path_offer("gitty/s", &dir).typed, "s");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `a` starts with the folder the open repository is in. Tab grows
    /// the path to what the candidates share, completes a single one
    /// with `/`, and moves to the answers when there is nothing to grow.
    #[test]
    fn tab_completes_the_path_in_the_add_popup() {
        let (mut app, one, two) = app("repos-tab");
        let input = |app: &App| app.ref_choice.as_ref().unwrap().input.as_ref().unwrap().1.clone();
        let chosen = |app: &App| app.ref_choice.as_ref().unwrap().selected;
        press(&mut app, KeyCode::Char('i'));
        press(&mut app, KeyCode::Char('A'));
        let parent = crate::ui::helpers::short_path(one.parent().unwrap().to_str().unwrap());
        assert_eq!(input(&app), format!("{parent}{}", std::path::MAIN_SEPARATOR));
        let dir = tree("path-tab");
        let retype = |app: &mut App, text: &str| {
            app.process_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            type_text(app, &format!("{}/{text}", dir.display()));
        };
        let typed = |app: &App| input(app).strip_prefix(&format!("{}/", dir.display())).unwrap().to_string();
        // Two folders start with it: the input grows to what they share.
        retype(&mut app, "a");
        let offer = app.choice_offer();
        assert_eq!((offer.candidates.len(), offer.note.is_none()), (2, true), "{offer:?}");
        // A click on a folder under the input: it goes after what was
        // typed before the last `/`.
        let (row, _) = app.offer_row().unwrap();
        let parts = crate::app::layout::offer_parts(&offer, usize::from(row.width));
        let second = parts.iter().find(|part| part.piece == crate::app::layout::OfferPiece::Candidate(1)).unwrap();
        assert!(app.click_offer(row.x + second.x as u16, row.y));
        assert_eq!(typed(&app), offer.candidates[1]);
        retype(&mut app, "a");
        press(&mut app, KeyCode::Tab);
        assert_eq!(typed(&app), "al");
        assert_eq!(chosen(&app), 0);
        // Nothing more to grow: Tab is the answers'.
        press(&mut app, KeyCode::Tab);
        assert_eq!((typed(&app), chosen(&app)), ("al".to_string(), 1));
        // One candidate: the whole name and `/`.
        retype(&mut app, "");
        assert_eq!(app.choice_offer().repositories, ["gitty/"], "marked among the folders");
        type_text(&mut app, "gi");
        press(&mut app, KeyCode::Tab);
        assert_eq!(typed(&app), "gitty/");
        let said = app.choice_offer().note.unwrap();
        assert_eq!(said.0, Note::Good);
        assert!(said.1.starts_with("Repository: "), "{said:?}");
        press(&mut app, KeyCode::Tab);
        assert_eq!(typed(&app), "gitty/src/", "the only folder below");
        // No folder starts with it: said while typing, and again by
        // Enter, which names what was typed.
        type_text(&mut app, "zz");
        assert_eq!(app.choice_offer().note, Some((Note::Bad, "No such folder".into())));
        press(&mut app, KeyCode::Enter);
        let error = app.ref_choice.as_ref().unwrap().error.clone().unwrap_or_default();
        assert!(error.starts_with("No such folder: ") && error.ends_with("gitty/src/zz"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
        cleanup(&[&one, &two]);
    }

    /// `~` and relative paths of the add popup.
    #[test]
    fn typed_paths_start_at_home_or_at_the_open_repository() {
        let base = Path::new("/work/repo");
        assert_eq!(typed_path("/abs/x", base), Path::new("/abs/x"));
        assert_eq!(typed_path("../other", base), Path::new("/work/repo/../other"));
        if let Some(home) = crate::settings::home_dir() {
            assert_eq!(typed_path("~", base), home);
            assert_eq!(typed_path("~/dev/x", base), home.join("dev/x"));
        }
        // No user of that name is looked up: a folder called `~x`.
        assert_eq!(typed_path("~x", base), Path::new("/work/repo/~x"));
    }
}
